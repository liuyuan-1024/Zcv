//! 切换行注释（`Cmd+/` / `Ctrl+/`）：按当前行语言作用域计算行注释或块注释编辑计划并单事务提交。
//!
//! 语言注释策略统一来自 `zcv_language::InputScope::comment_toggle_policy`，本模块不硬编码任何语言分支。

use std::sync::Arc;

use gpui::{Context, Window};
use zcv_actions::ToggleComments;
use zcv_language::CommentTogglePolicy;
use zcv_multi_buffer::{MultiBufferOffset, MultiBufferRange, MultiBufferSnapshot};
use zcv_text::{CoordinateError, Line, TextResult};

use super::{Editor, edit_metadata, editing::touched_lines};
use crate::selection::{Selection, SelectionSet, apply_targeted_edits};

impl Editor {
    pub(crate) fn handle_toggle_comments(
        &mut self,
        _: &ToggleComments,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only(cx) || self.propagate_if_single_line(cx) {
            return;
        }
        self.break_undo_group();
        self.composition = None;
        let before_selections = self.resolved_selections(cx);
        let snapshot = self.text_snapshot(cx);
        let Ok(targets) = comment_toggle_targets(&snapshot, &before_selections) else {
            return;
        };
        if targets.is_empty() {
            return;
        }
        let after_selections = map_selections_through_edits(&before_selections, &targets);
        let metadata = edit_metadata("切换行注释");
        let _ = self.change_with_after_post(
            before_selections,
            metadata,
            cx,
            |buffer| Ok((apply_targeted_edits(buffer, targets)?, after_selections)),
            |after, _| Ok(after),
        );
        self.break_undo_group();
    }
}

struct LineInfo {
    line: Line,
    start: MultiBufferOffset,
    text: String,
    leading_ws: usize,
    policy: Option<CommentTogglePolicy>,
}

impl LineInfo {
    fn is_blank(&self) -> bool {
        self.leading_ws == self.text.len()
    }
}

fn comment_toggle_targets(
    snapshot: &MultiBufferSnapshot,
    selections: &SelectionSet,
) -> TextResult<Vec<(Selection, Arc<str>)>> {
    let lines = collect_line_infos(snapshot, selections)?;
    let mut targets = Vec::new();
    let mut group_start = 0usize;

    while group_start < lines.len() {
        let policy = lines[group_start].policy;
        let mut group_end = group_start + 1;
        while group_end < lines.len()
            && lines[group_end].line.get() == lines[group_end - 1].line.get() + 1
            && lines[group_end].policy == policy
        {
            group_end += 1;
        }
        if let Some(policy) = policy {
            let group = &lines[group_start..group_end];
            match policy {
                CommentTogglePolicy::Line {
                    prefix,
                    protected_prefixes,
                } => plan_line_comments(group, prefix, protected_prefixes, &mut targets),
                CommentTogglePolicy::Block { start, end } => {
                    plan_block_comment(group, start, end, &mut targets)
                }
            }
        }
        group_start = group_end;
    }

    Ok(targets)
}

fn collect_line_infos(
    snapshot: &MultiBufferSnapshot,
    selections: &SelectionSet,
) -> TextResult<Vec<LineInfo>> {
    let touched = touched_lines(snapshot, selections)?;
    let mut infos = Vec::with_capacity(touched.len());
    for line in touched {
        let range = snapshot
            .line_content_byte_range(line)
            .ok_or(CoordinateError::LineOutOfBounds(line))?;
        let start = range.start;
        let text = snapshot.text_for_range(
            MultiBufferRange::new(range.start, range.end).expect("逻辑行范围必须合法"),
        )?;
        let leading_ws = text.len() - text.trim_start_matches([' ', '\t']).len();
        let scope_offset = MultiBufferOffset::new(start.get() + leading_ws);
        let policy = snapshot
            .input_scope_at(scope_offset)
            .and_then(|scope| scope.comment_toggle_policy());
        infos.push(LineInfo {
            line,
            start,
            text,
            leading_ws,
            policy,
        });
    }
    Ok(infos)
}

fn plan_line_comments(
    group: &[LineInfo],
    prefix: &'static str,
    protected_prefixes: &[&'static str],
    targets: &mut Vec<(Selection, Arc<str>)>,
) {
    let non_blank: Vec<&LineInfo> = group.iter().filter(|line| !line.is_blank()).collect();
    if non_blank.is_empty() {
        let insertion: Arc<str> = Arc::from(prefix);
        for line in group {
            let offset = MultiBufferOffset::new(line.start.get() + line.leading_ws);
            targets.push((Selection::caret(offset), Arc::clone(&insertion)));
        }
        return;
    }

    let matched_removals: Vec<Option<usize>> = non_blank
        .iter()
        .map(|line| {
            matched_line_comment_len(&line.text[line.leading_ws..], prefix, protected_prefixes)
        })
        .collect();

    if matched_removals.iter().all(Option::is_some) {
        let empty: Arc<str> = Arc::from("");
        for (line, remove_len) in non_blank.into_iter().zip(matched_removals) {
            let remove_len = remove_len.expect("已检查全部非空行均命中行注释");
            let from = MultiBufferOffset::new(line.start.get() + line.leading_ws);
            let to = MultiBufferOffset::new(from.get() + remove_len);
            targets.push((Selection::new(from, to), Arc::clone(&empty)));
        }
    } else {
        let min_indent = non_blank
            .iter()
            .map(|line| line.leading_ws)
            .min()
            .unwrap_or(0);
        let insertion: Arc<str> = Arc::from(prefix);
        for line in non_blank {
            let offset = MultiBufferOffset::new(line.start.get() + min_indent);
            targets.push((Selection::caret(offset), Arc::clone(&insertion)));
        }
    }
}

/// 检查行内容（已跳过前导空白）是否以普通行注释开头，返回应移除的字节长度。
///
/// 若命中了扩展默认标记的保护前缀（如 Rust 的 `///`、`//!` 扩展了 `//`），返回 `None`，
/// 让调用方将其当作普通内容在外层套注释而不是误删文档注释。
fn matched_line_comment_len(
    after_ws: &str,
    prefix: &str,
    protected_prefixes: &[&str],
) -> Option<usize> {
    let marker = prefix.trim_end();
    if marker.is_empty() || !after_ws.starts_with(marker) {
        return None;
    }
    let hits_protected = protected_prefixes.iter().any(|other| {
        let other_marker = other.trim_end();
        other_marker.starts_with(marker)
            && other_marker.len() > marker.len()
            && after_ws.starts_with(other_marker)
    });
    if hits_protected {
        return None;
    }
    if after_ws.starts_with(prefix) {
        Some(prefix.len())
    } else {
        Some(marker.len())
    }
}

fn plan_block_comment(
    group: &[LineInfo],
    open: &'static str,
    close: &'static str,
    targets: &mut Vec<(Selection, Arc<str>)>,
) {
    let first = group
        .iter()
        .find(|line| !line.is_blank())
        .or_else(|| group.first());
    let last = group
        .iter()
        .rfind(|line| !line.is_blank())
        .or_else(|| group.last());
    let (Some(first), Some(last)) = (first, last) else {
        return;
    };

    let open_marker = open.trim_end();
    let close_marker = close.trim_start();
    if open_marker.is_empty() || close_marker.is_empty() {
        return;
    }

    let first_start = first.start.get() + first.leading_ws;
    let first_after_ws = &first.text[first.leading_ws..];
    let last_trimmed = last.text.trim_end_matches([' ', '\t']);
    let last_end = last.start.get() + last_trimmed.len();

    let already_wrapped = first_after_ws.starts_with(open_marker)
        && last_trimmed.ends_with(close_marker)
        && last_end >= first_start + open_marker.len() + close_marker.len();

    if already_wrapped {
        let empty: Arc<str> = Arc::from("");
        let mut open_remove_end = first_start + open_marker.len();
        let mut close_remove_start = last_end - close_marker.len();
        if first_after_ws[open_marker.len()..].starts_with(' ')
            && open_remove_end < close_remove_start
        {
            open_remove_end += 1;
        }
        if last_trimmed[..last_trimmed.len() - close_marker.len()].ends_with(' ')
            && close_remove_start > open_remove_end
        {
            close_remove_start -= 1;
        }
        targets.push((
            Selection::new(
                MultiBufferOffset::new(first_start),
                MultiBufferOffset::new(open_remove_end),
            ),
            Arc::clone(&empty),
        ));
        targets.push((
            Selection::new(
                MultiBufferOffset::new(close_remove_start),
                MultiBufferOffset::new(last_end),
            ),
            empty,
        ));
    } else {
        let open_insert: Arc<str> = Arc::from(format!("{open_marker} "));
        let close_insert: Arc<str> = Arc::from(format!(" {close_marker}"));
        targets.push((
            Selection::caret(MultiBufferOffset::new(first_start)),
            open_insert,
        ));
        targets.push((
            Selection::caret(MultiBufferOffset::new(last_end)),
            close_insert,
        ));
    }
}

fn map_selections_through_edits(
    selections: &SelectionSet,
    targets: &[(Selection, Arc<str>)],
) -> SelectionSet {
    let mapped = selections
        .as_slice()
        .iter()
        .map(|selection| {
            let tail = map_offset_through_edits(selection.tail(), targets);
            let head = map_offset_through_edits(selection.head(), targets);
            Selection::new(tail, head)
        })
        .collect();
    SelectionSet::new(mapped)
}

fn map_offset_through_edits(
    offset: MultiBufferOffset,
    targets: &[(Selection, Arc<str>)],
) -> MultiBufferOffset {
    let pos = offset.get();
    let mut delta: isize = 0;
    for (selection, replacement) in targets {
        let range = selection.range();
        let start = range.start().get();
        let end = range.end().get();
        let inserted = replacement.len();
        if end <= pos {
            delta += inserted as isize - (end - start) as isize;
        } else if start < pos {
            let clamped = (start + inserted) as isize + delta;
            return MultiBufferOffset::new(clamped.max(0) as usize);
        } else {
            break;
        }
    }
    MultiBufferOffset::new((pos as isize + delta).max(0) as usize)
}
