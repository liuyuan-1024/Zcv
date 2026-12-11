//! 编辑命令与选区历史：删除、缩进、换行、行移动、剪贴板与 Undo/Redo。
//!
//! 所有文本修改统一经 `Editor::change` 族提交编辑事务，handler 仅做参数翻译。

use std::{collections::BTreeSet, sync::Arc};

use gpui::{App, ClipboardItem, Context, Window};
use zcv_language::InputScope;
use zcv_multi_buffer::{MultiBufferOffset, MultiBufferRange, MultiBufferSnapshot};
use zcv_settings::AutoIndentMode;
use zcv_text::{Line, MovementDirection, MovementUnit, TextError, TextResult};

use super::*;
use crate::selection::{Selection, SelectionSet, apply_targeted_edits, replace_selections};

const WHOLE_LINE_CLIPBOARD_METADATA: &str = "zcv:whole-line";

struct WholeLineEditPlan {
    targets: Vec<(Selection, Arc<str>)>,
    after_selections: SelectionSet,
}

impl Editor {
    fn delete(
        &mut self,
        direction: MovementDirection,
        unit: MovementUnit,
        description: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only(cx) {
            return;
        }
        self.composition = None;
        let before_selections = self.resolved_selections(cx);
        let targets = self.delete_targets(&before_selections, Some((direction, unit)), cx);
        let group_attempt = (matches!(unit, MovementUnit::Grapheme)
            && before_selections
                .as_slice()
                .iter()
                .all(|selection| selection.is_caret()))
        .then(|| {
            self.begin_undo_group(
                match direction {
                    MovementDirection::Previous => UndoGroupKind::Backspace,
                    MovementDirection::Next => UndoGroupKind::Delete,
                },
                cx,
            )
        });
        self.apply_deletion(targets, description, group_attempt, cx);
    }

    fn delete_to_line_edge(
        &mut self,
        direction: MovementDirection,
        description: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only(cx) {
            return;
        }
        self.composition = None;
        let before_selections = self.resolved_selections(cx);
        let targets = {
            let display_snapshot = self.display_snapshot(cx);
            let buffer = display_snapshot.buffer_snapshot();
            before_selections
                .as_slice()
                .iter()
                .map(|selection| {
                    let range = selection.range();
                    let pivot = match direction {
                        MovementDirection::Previous => range.start(),
                        MovementDirection::Next => range.end(),
                    };
                    let pivot_char = buffer.byte_to_char(pivot)?;
                    let mut boundary = buffer.char_to_byte(buffer.movement_boundary(
                        pivot_char,
                        direction,
                        MovementUnit::LineEdge,
                    )?)?;
                    if selection.is_caret() && boundary == pivot {
                        boundary = buffer.char_to_byte(buffer.movement_boundary(
                            pivot_char,
                            direction,
                            MovementUnit::Grapheme,
                        )?)?;
                    }
                    Ok(match direction {
                        MovementDirection::Previous => Selection::new(boundary, range.end()),
                        MovementDirection::Next => Selection::new(range.start(), boundary),
                    })
                })
                .collect::<TextResult<Vec<_>>>()
                .map(SelectionSet::new)
        };
        self.apply_deletion(targets, description, None, cx);
    }

    /// 删除命令尾部：替换层显式返回删除起点的 caret，不依赖旧选区端点映射。
    fn apply_deletion(
        &mut self,
        targets: TextResult<SelectionSet>,
        description: &'static str,
        group_attempt: Option<UndoGroupAttempt>,
        cx: &mut Context<Self>,
    ) {
        let before_selections = self.resolved_selections(cx);
        let mut metadata = edit_metadata(description);
        if group_attempt.is_some_and(|attempt| attempt.merge_with_previous) {
            metadata = metadata.with_merge_policy(TransactionMergePolicy::MergeWithPrevious);
        }
        let outcome = self.change_with_after(before_selections, metadata.clone(), cx, |buffer| {
            let targets = targets?;
            replace_selections(buffer, &targets, "")
        });
        if outcome.is_ok() {
            if let Some(attempt) = group_attempt {
                self.finish_undo_group(attempt, cx);
            }
        } else {
            self.break_undo_group();
        }
    }

    /// 单行模式下的命令守卫：换行/缩进等编辑在单行输入框内由外层处理。
    pub(super) fn propagate_if_single_line(&self, cx: &mut Context<Self>) -> bool {
        if self.mode == EditorMode::SingleLine {
            cx.propagate();
            true
        } else {
            false
        }
    }

    fn delete_targets(
        &self,
        selections: &SelectionSet,
        caret_motion: Option<(MovementDirection, MovementUnit)>,
        cx: &App,
    ) -> TextResult<SelectionSet> {
        let display_snapshot = self.display_snapshot(cx);
        let buffer = display_snapshot.buffer_snapshot();
        let mut targets = Vec::new();
        for selection in selections.as_slice() {
            if !selection.is_caret() {
                targets.push(*selection);
                continue;
            }
            let Some((direction, unit)) = caret_motion else {
                continue;
            };
            let head_char = buffer.byte_to_char(selection.head())?;
            let boundary =
                buffer.char_to_byte(buffer.movement_boundary(head_char, direction, unit)?)?;
            if boundary != selection.head() {
                targets.push(match direction {
                    MovementDirection::Previous => Selection::new(boundary, selection.head()),
                    MovementDirection::Next => Selection::new(selection.head(), boundary),
                });
            }
        }
        if targets.is_empty() {
            Ok(selections.clone())
        } else {
            Ok(SelectionSet::new(targets))
        }
    }

    pub(super) fn indent(&mut self, cx: &mut Context<Self>) {
        if self.is_read_only(cx) || self.propagate_if_single_line(cx) {
            return;
        }
        let before = self.resolved_selections(cx).normalized();
        let snapshot = self.text_snapshot(cx);
        let all_carets = before
            .as_slice()
            .iter()
            .all(|selection| selection.is_caret());
        let targets = if all_carets {
            before
                .as_slice()
                .iter()
                .map(|selection| {
                    let tab = self
                        .display_snapshot(cx)
                        .buffer_snapshot()
                        .language_settings_at(selection.head())
                        .tab;
                    let text: Arc<str> = if tab.insert_spaces {
                        let column = self
                            .display_snapshot(cx)
                            .offset_to_display_point(selection.head())
                            .map_err(|error| TextError::InvariantViolation {
                                location: "Editor::indent",
                                detail: error.to_string(),
                            })?
                            .column()
                            .get();
                        let width = tab.tab_size();
                        Arc::from(" ".repeat(width - column % width))
                    } else {
                        Arc::from("\t")
                    };
                    Ok((*selection, text))
                })
                .collect::<TextResult<Vec<_>>>()
        } else {
            touched_lines(&snapshot, &before).map(|lines| {
                lines
                    .into_iter()
                    .map(|line| {
                        let offset = snapshot
                            .line_start_byte(line)
                            .expect("已验证逻辑行必须有行首");
                        let tab = self
                            .display_snapshot(cx)
                            .buffer_snapshot()
                            .language_settings_at(offset)
                            .tab;
                        let text: Arc<str> = if tab.insert_spaces {
                            Arc::from(" ".repeat(tab.tab_size()))
                        } else {
                            Arc::from("\t")
                        };
                        (Selection::caret(offset), text)
                    })
                    .collect()
            })
        };
        let metadata = edit_metadata("增加缩进");
        let _ = self.change_with_after(before.clone(), metadata.clone(), cx, |buffer| {
            let targets = targets?;
            let outcome = apply_targeted_edits(buffer, targets)?;
            let after = outcome.position_map().map_or_else(
                || before.clone(),
                |position_map| before.map_through_position_map(position_map),
            );
            Ok((outcome, after))
        });
    }

    pub(super) fn outdent(&mut self, cx: &mut Context<Self>) {
        if self.is_read_only(cx) || self.propagate_if_single_line(cx) {
            return;
        }
        let before = self.resolved_selections(cx);
        let snapshot = self.text_snapshot(cx);
        let targets = touched_lines(&snapshot, &before).and_then(|lines| {
            lines
                .into_iter()
                .filter_map(|line| {
                    let offset = snapshot.line_start_byte(line).unwrap_or_default();
                    let tab_size = self
                        .display_snapshot(cx)
                        .buffer_snapshot()
                        .language_settings_at(offset)
                        .tab
                        .tab_size();
                    match leading_indent_range(&snapshot, line, tab_size) {
                        Ok(Some(selection)) => Some(Ok((selection, Arc::from("")))),
                        Ok(None) => None,
                        Err(error) => Some(Err(error)),
                    }
                })
                .collect::<TextResult<Vec<_>>>()
        });
        let metadata = edit_metadata("减少缩进");
        let _ = self.change_with_after(before.clone(), metadata.clone(), cx, |buffer| {
            let targets = targets?;
            let outcome = apply_targeted_edits(buffer, targets)?;
            let after = outcome.position_map().map_or_else(
                || before.clone(),
                |position_map| before.map_through_position_map(position_map),
            );
            Ok((outcome, after))
        });
    }

    pub(super) fn insert_newline(&mut self, cx: &mut Context<Self>) {
        if self.is_read_only(cx) || self.propagate_if_single_line(cx) {
            return;
        }
        let composition_active = self.composition.is_some();
        self.composition = None;
        self.advance_snapshots(cx);
        let before = self.resolved_selections(cx).normalized();
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        // 每个选区在同一份组合快照上读取自己的语法作用域与语言设置，最后只提交一个事务。
        let plans = before
            .as_slice()
            .iter()
            .map(|selection| {
                let offset = selection.start();
                let scope = snapshot.input_scope_at(offset);
                let settings = snapshot.language_settings_at(offset);
                let suggestion = self
                    .display_snapshot(cx)
                    .buffer_snapshot()
                    .suggested_newline_indent(offset)?;
                let additional_levels = match settings.auto_indent {
                    AutoIndentMode::SyntaxAware => suggestion.additional_levels,
                    AutoIndentMode::PreserveIndent | AutoIndentMode::None => 0,
                };
                let base_indent = match settings.auto_indent {
                    AutoIndentMode::None => String::new(),
                    AutoIndentMode::PreserveIndent | AutoIndentMode::SyntaxAware => {
                        suggestion.base_indent.clone()
                    }
                };
                let indent = if additional_levels > 0 {
                    if settings.tab.insert_spaces {
                        " ".repeat(settings.tab.tab_size() * additional_levels)
                    } else {
                        "\t".repeat(additional_levels)
                    }
                } else {
                    String::new()
                };
                newline_plan(
                    &snapshot,
                    *selection,
                    scope.as_ref(),
                    &settings,
                    &base_indent,
                    &indent,
                    !composition_active,
                )
            })
            .collect::<TextResult<Vec<_>>>();
        let metadata = edit_metadata("插入换行");
        let _ = self.change_with_after(before.clone(), metadata.clone(), cx, |buffer| {
            let plans = plans?;
            let targets = plans
                .iter()
                .map(|plan| (plan.target, Arc::clone(&plan.text)))
                .collect();
            let outcome = apply_targeted_edits(buffer, targets)?;
            let position_map = outcome.position_map().cloned().unwrap_or_default();
            let after = SelectionSet::new(
                plans
                    .as_slice()
                    .iter()
                    .map(|plan| {
                        let start = position_map
                            .map_old_position_with_affinity(
                                plan.target.start().into(),
                                Affinity::Before,
                            )
                            .value();
                        let offset = start.get() + plan.cursor_offset;
                        Selection::caret(MultiBufferOffset::new(offset))
                    })
                    .collect(),
            );
            Ok((outcome, after))
        });
    }

    fn selected_text(&self, cx: &App) -> Option<String> {
        let display_snapshot = self.display_snapshot(cx);
        let snapshot = display_snapshot.buffer_snapshot();
        let mut parts = Vec::new();
        for selection in self.resolved_selections(cx).as_slice() {
            if selection.is_caret() {
                continue;
            }
            parts.push(snapshot.text_for_range(selection.range()).ok()?);
        }
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    pub(super) fn undo(&mut self, cx: &mut Context<Self>) {
        self.replay_history(false, cx);
    }

    pub(super) fn redo(&mut self, cx: &mut Context<Self>) {
        self.replay_history(true, cx);
    }

    /// 回放文本历史（undo/redo）并恢复对应选区的共享实现。
    ///
    /// 历史回放不经过编辑事务会话（`change` 会开启新会话并记录选区），这里直接回放 MultiBuffer 历史并以被回放事务的身份只读恢复 SelectionHistory。
    fn replay_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        self.break_undo_group();
        if self.is_read_only(cx) {
            return;
        }
        let action = if redo { "Redo" } else { "Undo" };
        let outcome = self.multi_buffer.update(cx, |buffer, cx| {
            if redo {
                buffer.redo(cx)
            } else {
                buffer.undo(cx)
            }
        });
        match outcome {
            Ok(Some(outcome)) => {
                self.composition = None;
                self.advance_snapshots(cx);
                let snapshot = self.text_snapshot(cx);
                let history = self.selection_history.transaction(outcome.transaction_id());
                if redo {
                    match history.map(|history| history.resolve_redo(&snapshot)) {
                        Some(Ok(Some(selections))) => self.apply_selection_change(selections, cx),
                        Some(Err(error)) => {
                            cx.emit(EditorEvent::Error(format!("重做后恢复选区失败：{error:#}")))
                        }
                        Some(Ok(None)) | None => {
                            self.request_autoscroll(cx);
                            self.input_layout = None;
                            cx.notify();
                        }
                    }
                } else if let Some(selections) = history.map(|history| history.undo().clone()) {
                    self.replace_anchored_selections(selections, cx);
                } else {
                    self.request_autoscroll(cx);
                    self.input_layout = None;
                    cx.notify();
                }
                // 撤销/重做与普通编辑共用同一事件出口，携带真实事务身份。
                cx.emit(EditorEvent::Edited {
                    transaction_id: outcome.transaction_id(),
                });
            }
            Ok(None) => {}
            Err(error) => cx.emit(EditorEvent::Error(format!(
                "编辑动作 {action} 失败：{error:#}"
            ))),
        }
    }

    pub(crate) fn handle_backspace(
        &mut self,
        _: &Backspace,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 光标贴着自动补全的闭合符时先扩展选区覆盖整对，一次退格删除整对。
        self.select_autoclose_pair(cx);
        self.delete(
            MovementDirection::Previous,
            MovementUnit::Grapheme,
            "向后删除",
            cx,
        );
    }

    pub(crate) fn handle_delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.delete(
            MovementDirection::Next,
            MovementUnit::Grapheme,
            "向前删除",
            cx,
        );
    }

    pub(crate) fn handle_delete_to_previous_word_start(
        &mut self,
        _: &DeleteToPreviousWordStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete(
            MovementDirection::Previous,
            MovementUnit::Word,
            "删除到前一个词",
            cx,
        );
    }

    pub(crate) fn handle_delete_to_next_word_end(
        &mut self,
        _: &DeleteToNextWordEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete(
            MovementDirection::Next,
            MovementUnit::Word,
            "删除到后一个词",
            cx,
        );
    }

    pub(crate) fn handle_delete_to_beginning_of_line(
        &mut self,
        _: &DeleteToBeginningOfLine,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to_line_edge(MovementDirection::Previous, "删除到行首", cx);
    }

    pub(crate) fn handle_delete_to_end_of_line(
        &mut self,
        _: &DeleteToEndOfLine,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to_line_edge(MovementDirection::Next, "删除到行尾", cx);
    }

    pub(crate) fn handle_newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        self.insert_newline(cx);
    }

    pub(crate) fn handle_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        self.undo(cx);
    }

    pub(crate) fn handle_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        self.redo(cx);
    }

    fn whole_line_clipboard_item(&self, cx: &App) -> Option<ClipboardItem> {
        if self.mode == EditorMode::SingleLine {
            return None;
        }
        let snapshot = self.text_snapshot(cx);
        if snapshot.len_bytes().get() == 0 {
            return None;
        }
        let selections = self.resolved_selections(cx);
        let text = whole_lines_text(&snapshot, &selections).ok()?;
        Some(ClipboardItem::new_string_with_metadata(
            text,
            WHOLE_LINE_CLIPBOARD_METADATA.to_owned(),
        ))
    }

    pub(crate) fn handle_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.active_file_block.is_some() {
            return;
        }
        if let Some(text) = self.selected_text(cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        } else if let Some(item) = self.whole_line_clipboard_item(cx) {
            cx.write_to_clipboard(item);
        }
    }

    pub(crate) fn handle_cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_read_only(cx) {
            return;
        }
        if let Some(text) = self.selected_text(cx) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.composition = None;
            let before_selections = self.resolved_selections(cx);
            let metadata = edit_metadata("剪切");
            let _ = self.change_with_after(before_selections.clone(), metadata, cx, |buffer| {
                replace_selections(buffer, &before_selections, "")
            });
            return;
        }
        let Some(item) = self.whole_line_clipboard_item(cx) else {
            return;
        };
        let snapshot = self.text_snapshot(cx);
        let before_selections = self.resolved_selections(cx);
        let Ok(blocks) = line_blocks(&snapshot, &before_selections) else {
            return;
        };
        let Ok(WholeLineEditPlan {
            targets,
            after_selections,
        }) = whole_line_cut_plan(&snapshot, &blocks)
        else {
            return;
        };
        cx.write_to_clipboard(item);
        self.composition = None;
        let metadata = edit_metadata("剪切整行");
        let _ = self.change_with_after_post(
            before_selections,
            metadata,
            cx,
            |buffer| Ok((apply_targeted_edits(buffer, targets)?, after_selections)),
            |after, _| Ok(after),
        );
    }

    pub(crate) fn handle_paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let Some(text) = item.text() else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let is_whole_line = self.mode != EditorMode::SingleLine
            && item.metadata().map(String::as_str) == Some(WHOLE_LINE_CLIPBOARD_METADATA);
        if is_whole_line
            && self
                .resolved_selections(cx)
                .as_slice()
                .iter()
                .all(|selection| selection.is_caret())
        {
            self.paste_whole_lines(&text, cx);
        } else {
            self.replace_pasted_text(&text, cx);
        }
    }

    fn paste_whole_lines(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.is_read_only(cx) {
            return;
        }
        self.break_undo_group();
        self.composition = None;
        let before_selections = self.resolved_selections(cx);
        let snapshot = self.text_snapshot(cx);
        let Ok(WholeLineEditPlan {
            targets,
            after_selections,
        }) = whole_line_paste_plan(&snapshot, &before_selections, text)
        else {
            return;
        };
        let metadata = edit_metadata("粘贴整行");
        let _ = self.change_with_after_post(
            before_selections,
            metadata,
            cx,
            |buffer| Ok((apply_targeted_edits(buffer, targets)?, after_selections)),
            |after, _| Ok(after),
        );
        self.break_undo_group();
    }

    pub(crate) fn handle_indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        self.indent(cx);
    }

    pub(crate) fn handle_outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        self.outdent(cx);
    }

    pub(crate) fn handle_move_line_up(
        &mut self,
        _: &MoveLineUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_lines(MovementDirection::Previous, cx);
    }

    pub(crate) fn handle_move_line_down(
        &mut self,
        _: &MoveLineDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_lines(MovementDirection::Next, cx);
    }

    /// 把选区所在行块整体上移或下移一行。
    ///
    /// 上移：把行块前面一行的文本（含换行符）移到行块之后；
    /// 下移：把行块文本（含换行符）移到后面一行之后。
    /// 所有行块在同一个事务内完成，选区由 position_map 自动映射跟随行块。
    fn move_lines(&mut self, direction: MovementDirection, cx: &mut Context<Self>) {
        if self.is_read_only(cx) || self.propagate_if_single_line(cx) {
            return;
        }
        self.composition = None;
        let before = self.resolved_selections(cx);
        let description = match direction {
            MovementDirection::Previous => "移动行到上方",
            MovementDirection::Next => "移动行到下方",
        };
        let snapshot = self.text_snapshot(cx);
        let metadata = edit_metadata(description);
        let _ = self.change_with_after_post(
            before.clone(),
            metadata.clone(),
            cx,
            |buffer| {
                let (targets, plans) = line_blocks(&snapshot, &before).and_then(|blocks| {
                    let targets = move_line_targets(&snapshot, &blocks, direction)?;
                    let plans = pending_selection_shift(&snapshot, &before, &blocks, direction)?;
                    Ok((targets, plans))
                })?;
                Ok((apply_targeted_edits(buffer, targets)?, plans))
            },
            |plans, snapshot| resolve_selection_shift(snapshot, &before, &plans),
        );
    }
}

#[derive(Clone, Debug)]
struct NewlinePlan {
    target: Selection<MultiBufferOffset>,
    text: Arc<str>,
    cursor_offset: usize,
}

fn newline_plan(
    snapshot: &MultiBufferSnapshot,
    selection: Selection<MultiBufferOffset>,
    scope: Option<&InputScope<'_>>,
    settings: &zcv_language::LanguageSettings,
    base_indent: &str,
    additional_indent: &str,
    allow_continuations: bool,
) -> TextResult<NewlinePlan> {
    let offset = selection.start();
    let line = snapshot.byte_to_line(offset)?;
    let line_start = snapshot.line_start_byte(line)?;
    let line_end = if line.get() + 1 < snapshot.line_count() {
        snapshot.line_start_byte(Line::new(line.get() + 1))?
    } else {
        snapshot.len_bytes()
    };
    let line_range = MultiBufferRange::new(line_start, line_end).expect("逻辑行范围必须合法");
    let line_text = snapshot.text_for_range(line_range)?;
    let content = line_text.trim_end_matches(['\n', '\r']);
    let cursor = offset
        .get()
        .saturating_sub(line_start.get())
        .min(content.len());

    if allow_continuations && selection.is_caret() {
        if settings.extend_comment_on_newline
            && let Some(scope) = scope
            && let Some(prefix) = line_comment_continuation(content, cursor, scope)
        {
            let text = format!("\n{}{prefix}", base_indent);
            let cursor_offset = text.len();
            return Ok(NewlinePlan {
                target: selection,
                text: Arc::from(text),
                cursor_offset,
            });
        }

        if settings.extend_comment_on_newline
            && let Some(scope) = scope
            && let Some(doc) = documentation_comment_continuation(content, cursor, scope)
        {
            let text = format!(
                "\n{}{additional}{prefix}{extra}",
                base_indent,
                additional = doc.additional_indent,
                prefix = doc.prefix,
                extra = doc.extra_line,
            );
            let cursor_offset = text.len() - doc.extra_line.len();
            return Ok(NewlinePlan {
                target: selection,
                text: Arc::from(text),
                cursor_offset,
            });
        }

        let leading_len = content.len() - content.trim_start_matches([' ', '\t']).len();
        // 列表政策属于标记所在的源作用域，正文中的注入层不能改写它。
        let list_scope = (settings.extend_list_on_newline && cursor >= leading_len)
            .then(|| {
                MultiBufferRange::new(
                    MultiBufferOffset::new(line_start.get() + leading_len),
                    offset,
                )
                .expect("行首标记到光标的范围必须正序")
            })
            .and_then(|range| snapshot.input_scope_at_range_start(range));
        if let Some(marker_scope) = list_scope
            && let Some(list) =
                list_continuation(content, cursor, &marker_scope, settings.tab.tab_size())
        {
            let (target, text) = match list {
                ListContinuation::Continue(prefix) => {
                    (selection, format!("\n{}{prefix}", base_indent))
                }
                ListContinuation::Clear => {
                    (Selection::new(line_start, selection.end()), String::new())
                }
                ListContinuation::Unindent(prefix) => {
                    (Selection::new(line_start, selection.end()), prefix)
                }
            };
            let cursor_offset = text.len();
            return Ok(NewlinePlan {
                target,
                text: Arc::from(text),
                cursor_offset,
            });
        }
    }

    let range = selection.range();
    let extra = allow_continuations
        && extra_newline_in_pair(snapshot, range, scope)
        && !matches!(settings.auto_indent, AutoIndentMode::None);
    let text = if extra {
        format!("\n{}{additional_indent}\n{}", base_indent, base_indent)
    } else {
        format!("\n{}{additional_indent}", base_indent)
    };
    let cursor_offset = if extra {
        text.len() - 1 - base_indent.len()
    } else {
        text.len()
    };
    Ok(NewlinePlan {
        target: selection,
        text: Arc::from(text),
        cursor_offset,
    })
}

fn extra_newline_in_pair(
    snapshot: &MultiBufferSnapshot,
    range: MultiBufferRange,
    scope: Option<&InputScope<'_>>,
) -> bool {
    let Some(scope) = scope else {
        return false;
    };
    scope
        .pairs()
        .any(|pair| pair.newline && snapshot.newline_input_pair_at(range, pair.start, pair.end))
        || snapshot.newline_only_bracket_at(range)
}

fn line_comment_continuation(line: &str, cursor: usize, scope: &InputScope<'_>) -> Option<String> {
    let leading = line.len() - line.trim_start_matches([' ', '\t']).len();
    let prefix = scope
        .line_comment_prefixes()
        .iter()
        .filter(|prefix| line[leading..].starts_with(prefix.trim_end()))
        .max_by_key(|prefix| prefix.trim_end().len())?;
    let marker = prefix.trim_end();
    if cursor < leading + marker.len() {
        return None;
    }
    if scope.block_comment().is_some_and(|block| {
        block.start.trim_end().starts_with(marker)
            && line[leading..].starts_with(block.start.trim_end())
    }) {
        return None;
    }
    Some((*prefix).to_owned())
}

#[derive(Clone, Debug)]
struct DocumentationContinuation {
    prefix: String,
    additional_indent: String,
    extra_line: String,
}

fn documentation_comment_continuation(
    line: &str,
    cursor: usize,
    scope: &InputScope<'_>,
) -> Option<DocumentationContinuation> {
    if scope.override_name() != Some("comment") {
        return None;
    }
    let config = scope.documentation_comment()?;
    let leading = line.len() - line.trim_start_matches([' ', '\t']).len();
    let after_indent = &line[leading..];
    let after_start =
        after_indent.starts_with(config.start) && cursor >= leading + config.start.len();
    let marker = config.prefix.trim_end();
    let after_prefix =
        !marker.is_empty() && after_indent.starts_with(marker) && cursor >= leading + marker.len();
    if !after_start && !after_prefix {
        return None;
    }
    let end_tag = line.find(config.end);
    if end_tag.is_some_and(|end| cursor > end) {
        return None;
    }
    let indent = " ".repeat(config.tab_size);
    let extra_line = if after_start && end_tag.is_some() {
        let closing_indent = if end_tag == Some(cursor) { &indent } else { "" };
        format!("\n{closing_indent}")
    } else {
        String::new()
    };
    Some(DocumentationContinuation {
        prefix: config.prefix.to_owned(),
        additional_indent: if after_start { indent } else { String::new() },
        extra_line,
    })
}

#[derive(Clone, Debug)]
enum ListContinuation {
    Continue(String),
    Clear,
    Unindent(String),
}

fn list_continuation(
    line: &str,
    cursor: usize,
    scope: &InputScope<'_>,
    tab_size: usize,
) -> Option<ListContinuation> {
    let leading_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let body = &line[leading_len..];
    let task = scope.task_list().into_iter().flat_map(|task| {
        task.prefixes
            .iter()
            .map(move |prefix| (*prefix, task.continuation))
    });
    let unordered = scope
        .unordered_list()
        .iter()
        .map(|prefix| (*prefix, *prefix));
    if let Some((marker, continuation)) = task
        .chain(unordered)
        .filter(|(marker, _)| body.starts_with(marker))
        .max_by_key(|(marker, _)| marker.len())
    {
        return list_action(
            line,
            cursor,
            leading_len,
            marker.len(),
            continuation,
            continuation,
            tab_size,
        );
    }
    for config in scope.ordered_list() {
        let regex = regex::Regex::new(config.pattern).expect("内置有序列表正则必须合法");
        let Some(captures) = regex.captures(body) else {
            continue;
        };
        let Some(matched) = captures.get(0) else {
            continue;
        };
        if matched.start() != 0 {
            continue;
        }
        let number = captures.get(1)?.as_str().parse::<u64>().ok()?;
        let continuation = config
            .format
            .replace("{1}", &number.checked_add(1)?.to_string());
        let empty_continuation = config.format.replace("{1}", "1");
        return list_action(
            line,
            cursor,
            leading_len,
            matched.len(),
            &continuation,
            &empty_continuation,
            tab_size,
        );
    }
    None
}

fn list_action(
    line: &str,
    cursor: usize,
    leading_len: usize,
    marker_len: usize,
    continuation: &str,
    empty_continuation: &str,
    tab_size: usize,
) -> Option<ListContinuation> {
    let marker_end = leading_len + marker_len;
    if cursor >= marker_end
        && line[marker_end..]
            .chars()
            .any(|character| !character.is_whitespace())
    {
        return Some(ListContinuation::Continue(continuation.to_owned()));
    }
    if cursor != marker_end {
        return None;
    }
    if leading_len == 0 {
        return Some(ListContinuation::Clear);
    }
    let outdent = if line.starts_with('\t') {
        1
    } else {
        leading_len.min(tab_size)
    };
    Some(ListContinuation::Unindent(format!(
        "{}{}",
        &line[..leading_len - outdent],
        empty_continuation
    )))
}

/// 选区涉及的行合并为不相邻的行块（相邻行并成一块），返回 (起始行, 末行)。
fn line_blocks(
    snapshot: &MultiBufferSnapshot,
    selections: &SelectionSet,
) -> TextResult<Vec<(usize, usize)>> {
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for line in touched_lines(snapshot, selections)? {
        let row = line.get();
        if let Some((_, end)) = blocks.last_mut()
            && row == *end + 1
        {
            *end = row;
        } else {
            blocks.push((row, row));
        }
    }
    Ok(blocks)
}

/// 行块末行行尾的字节偏移（含换行符；最后一行无换行则到文档末尾）。
fn line_block_end(snapshot: &MultiBufferSnapshot, end: usize) -> TextResult<MultiBufferOffset> {
    let line_count = snapshot.line_count();
    if end + 1 < line_count {
        snapshot.line_start_byte(Line::new(end + 1))
    } else {
        Ok(MultiBufferOffset::new(snapshot.len_bytes().get()))
    }
}

/// 行内容末尾的字节偏移（不含换行符）。
pub(super) fn line_content_end(
    snapshot: &MultiBufferSnapshot,
    line: usize,
) -> TextResult<MultiBufferOffset> {
    let end = line_block_end(snapshot, line)?;
    if line + 1 < snapshot.line_count() {
        Ok(MultiBufferOffset::new(end.get().saturating_sub(1)))
    } else {
        Ok(end)
    }
}

/// 生成行移动的编辑目标。
///
/// 上移把前面一行移到行块后，下移把行块移到后面一行后。
fn move_line_targets(
    snapshot: &MultiBufferSnapshot,
    blocks: &[(usize, usize)],
    direction: MovementDirection,
) -> TextResult<Vec<(Selection, Arc<str>)>> {
    let line_count = snapshot.line_count();
    // 只处理实际会移动的行块：首行不能上移、末行不能下移。
    // 选区平移也必须基于这份子集，否则 no-op 行块的端点会越界。
    let movable = blocks
        .iter()
        .copied()
        .filter(|&(start, end)| match direction {
            MovementDirection::Previous => start > 0,
            MovementDirection::Next => end + 1 < line_count,
        })
        .collect::<Vec<_>>();
    let mut targets = Vec::new();
    for (start, end) in &movable {
        let (start, end) = (*start, *end);
        // 删除交换方整行（含换行符），在对方行尾（不含换行）插入前导换行 + 交换方内容：末行没有换行符，只能靠前导换行分隔。
        match direction {
            MovementDirection::Previous => {
                let previous_start = snapshot.line_start_byte(Line::new(start - 1))?;
                let previous_end = snapshot.line_start_byte(Line::new(start))?;
                let content = snapshot.text_for_range(
                    MultiBufferRange::new(previous_start, line_content_end(snapshot, start - 1)?)
                        .expect("完整行范围必须合法"),
                )?;
                let insertion = line_content_end(snapshot, end)?;
                targets.push((Selection::new(previous_start, previous_end), Arc::from("")));
                targets.push((
                    Selection::caret(insertion),
                    Arc::from(format!("\n{content}")),
                ));
            }
            MovementDirection::Next => {
                let block_start = snapshot.line_start_byte(Line::new(start))?;
                let block_end = line_block_end(snapshot, end)?;
                let content = snapshot.text_for_range(
                    MultiBufferRange::new(block_start, line_content_end(snapshot, end)?)
                        .expect("完整行范围必须合法"),
                )?;
                let insertion = line_content_end(snapshot, end + 1)?;
                targets.push((Selection::new(block_start, block_end), Arc::from("")));
                targets.push((
                    Selection::caret(insertion),
                    Arc::from(format!("\n{content}")),
                ));
            }
        }
    }
    Ok(targets)
}

/// 编辑前记录每个选区端点的 (行内字节偏移, 目标行号)，供编辑后定位。
///
/// 行内容整体移动，行内字节偏移编辑前后一致；
/// 行号平移只在端点行属于实际移动的行块时发生（选区端点所在行必有选区，理论上一概在行块内）。
fn pending_selection_shift(
    snapshot: &MultiBufferSnapshot,
    selections: &SelectionSet,
    blocks: &[(usize, usize)],
    direction: MovementDirection,
) -> TextResult<Vec<(usize, usize)>> {
    let delta = match direction {
        MovementDirection::Previous => -1i64,
        MovementDirection::Next => 1i64,
    };
    selections
        .as_slice()
        .iter()
        .flat_map(|selection| [selection.tail(), selection.head()])
        .map(|offset| {
            let line = snapshot.byte_to_line(offset)?.get();
            let line_start = snapshot.line_start_byte(Line::new(line))?.get();
            let target_line = if blocks
                .iter()
                .any(|(start, end)| line >= *start && line <= *end)
            {
                (line as i64 + delta) as usize
            } else {
                line
            };
            Ok((offset.get() - line_start, target_line))
        })
        .collect()
}

/// 按编辑后的快照把 (行内偏移, 目标行) 还原为字节偏移；新行较短时钳制到行尾。
fn resolve_selection_shift(
    snapshot: &MultiBufferSnapshot,
    selections: &SelectionSet,
    plans: &[(usize, usize)],
) -> TextResult<SelectionSet> {
    let shifted = selections
        .as_slice()
        .iter()
        .zip(plans.chunks(2))
        .map(|(selection, plan)| {
            let anchor = resolve_point(snapshot, plan[0])?;
            let head = resolve_point(snapshot, plan[1])?;
            Ok(Selection::new(anchor, head).with_goal(selection.goal()))
        })
        .collect::<TextResult<Vec<_>>>()?;
    Ok(SelectionSet::new_with_primary(
        shifted,
        selections.primary_index(),
    ))
}

fn resolve_point(
    snapshot: &MultiBufferSnapshot,
    (offset_in_line, target_line): (usize, usize),
) -> TextResult<MultiBufferOffset> {
    let line_start = snapshot.line_start_byte(Line::new(target_line))?.get();
    let content_len = line_content_end(snapshot, target_line)?.get() - line_start;
    Ok(MultiBufferOffset::new(
        line_start + offset_in_line.min(content_len),
    ))
}

pub(super) fn touched_lines(
    snapshot: &MultiBufferSnapshot,
    selections: &SelectionSet,
) -> TextResult<Vec<Line>> {
    let mut lines = BTreeSet::new();
    for selection in selections.as_slice() {
        let range = selection.range();
        let start = snapshot.byte_to_line(range.start())?;
        let mut end = snapshot.byte_to_line(range.end())?;
        if !range.is_empty() && end > start && snapshot.line_start_byte(end)? == range.end() {
            end = Line::new(end.get() - 1);
        }
        lines.extend((start.get()..=end.get()).map(Line::new));
    }
    Ok(lines.into_iter().collect())
}

fn leading_indent_range(
    snapshot: &MultiBufferSnapshot,
    line: Line,
    tab_size: usize,
) -> TextResult<Option<Selection>> {
    let start = snapshot.line_start_byte(line)?;
    let end = line_block_end(snapshot, line.get())?;
    let content =
        snapshot.text_for_range(MultiBufferRange::new(start, end).expect("逻辑行范围必须合法"))?;
    let end = if content.starts_with('\t') {
        start.checked_add(1)
    } else {
        let spaces = content
            .bytes()
            .take(tab_size)
            .take_while(|byte| *byte == b' ')
            .count();
        start.checked_add(spaces)
    };
    Ok(end
        .filter(|end| *end > start)
        .map(|end| Selection::new(start, end)))
}

fn whole_lines_text(
    snapshot: &MultiBufferSnapshot,
    selections: &SelectionSet,
) -> TextResult<String> {
    let mut text = String::new();
    for line in touched_lines(snapshot, selections)? {
        let start = snapshot.line_start_byte(line)?;
        let end = line_content_end(snapshot, line.get())?;
        let content = snapshot
            .text_for_range(MultiBufferRange::new(start, end).expect("逻辑行范围必须合法"))?;
        text.push_str(&content);
        text.push('\n');
    }
    Ok(text)
}

fn whole_line_cut_plan(
    snapshot: &MultiBufferSnapshot,
    blocks: &[(usize, usize)],
) -> TextResult<WholeLineEditPlan> {
    let line_count = snapshot.line_count();
    let doc_end = MultiBufferOffset::new(snapshot.len_bytes().get());
    let empty: Arc<str> = Arc::from("");
    let mut targets = Vec::with_capacity(blocks.len());
    let mut carets = Vec::with_capacity(blocks.len());
    let mut removed_bytes = 0usize;
    for &(start, end) in blocks {
        let range = if end + 1 < line_count {
            let from = snapshot.line_start_byte(Line::new(start))?;
            let to = snapshot.line_start_byte(Line::new(end + 1))?;
            Selection::new(from, to)
        } else if start > 0 {
            let from = line_content_end(snapshot, start - 1)?;
            Selection::new(from, doc_end)
        } else {
            Selection::new(MultiBufferOffset::new(0), doc_end)
        };
        let r = range.range();
        carets.push(Selection::caret(MultiBufferOffset::new(
            r.start().get() - removed_bytes,
        )));
        removed_bytes += r.end().get() - r.start().get();
        targets.push((range, Arc::clone(&empty)));
    }
    Ok(WholeLineEditPlan {
        targets,
        after_selections: SelectionSet::new(carets),
    })
}

fn whole_line_paste_plan(
    snapshot: &MultiBufferSnapshot,
    selections: &SelectionSet,
    text: &str,
) -> TextResult<WholeLineEditPlan> {
    let line_text: Arc<str> = if text.ends_with('\n') {
        Arc::from(text)
    } else {
        let mut owned = String::with_capacity(text.len() + 1);
        owned.push_str(text);
        owned.push('\n');
        Arc::from(owned)
    };
    let mut insertion_offsets = Vec::new();
    let mut targets = Vec::new();
    for line in touched_lines(snapshot, selections)? {
        let start = snapshot.line_start_byte(line)?;
        insertion_offsets.push(start);
        targets.push((Selection::caret(start), Arc::clone(&line_text)));
    }
    let inserted_len = line_text.len();
    let after_selections = selections
        .as_slice()
        .iter()
        .map(|selection| {
            let head = selection.head();
            let preceding = insertion_offsets
                .iter()
                .take_while(|offset| **offset <= head)
                .count();
            Selection::caret(MultiBufferOffset::new(
                head.get() + preceding * inserted_len,
            ))
        })
        .collect();
    Ok(WholeLineEditPlan {
        targets,
        after_selections: SelectionSet::new(after_selections),
    })
}
