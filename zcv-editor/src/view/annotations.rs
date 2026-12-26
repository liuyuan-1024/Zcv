//! 标注投影只保存展开状态、草稿及交互位置，正文与源锚点归项目所有。

mod card;
mod draft;

use super::*;
use crate::custom_blocks::{BlockPlacement, BlockStyle, CustomBlockId, CustomBlockProperties};
use card::annotation_color;
use draft::Draft;
use std::collections::{HashMap, HashSet};
use zcv_actions::{NextAnnotation, PrevAnnotation, ToggleAllAnnotations, ToggleAnnotationAtCursor};
use zcv_project::{AnnotationId, AnnotationStatus, Attachment, Project, ProjectEvent};

#[derive(Default)]
pub(super) struct AnnotationView {
    pub(super) project: Option<Entity<Project>>,
    subscription: Option<Subscription>,
    expansion_overrides: HashMap<(PathBuf, AnnotationId), bool>,
    originals: HashSet<(PathBuf, AnnotationId)>,
    draft: Option<Draft>,
    drag: Option<Line>,
    block_ids: HashSet<CustomBlockId>,
    draft_block_id: Option<CustomBlockId>,
    selected_scope: Option<AnnotationNavigationScope>,
}

#[cfg(test)]
impl AnnotationView {
    pub(super) fn input(&self) -> Option<&Entity<Editor>> {
        self.draft.as_ref().map(|d| &d.input)
    }
}

/// 由编辑器当前可见标注派生的统计摘要（不保存影子副本）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct AnnotationSummary {
    pub(crate) total: usize,
    pub(crate) pending: usize,
    pub(crate) needs_review: usize,
    pub(crate) note: usize,
    pub(crate) resolved: usize,
}

/// 标注导航的筛选范围。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnnotationNavigationScope {
    /// 全部可见标注。
    All,
    /// 未收口标注（待处理或待验收）。
    Actionable,
    /// 仅待处理（不含待验收）。
    Pending,
    /// 仅待验收。
    NeedsReview,
    /// 仅备注。
    Note,
    /// 仅已解决。
    Resolved,
}

impl AnnotationNavigationScope {
    /// 根据统计摘要决定工具栏标签对应的默认跳转范围。
    pub(crate) fn for_summary(summary: AnnotationSummary) -> Self {
        match (summary.pending > 0, summary.needs_review > 0) {
            (true, true) => Self::Actionable,
            (false, true) => Self::NeedsReview,
            (true, false) => Self::Pending,
            (false, false) => Self::All,
        }
    }

    pub(crate) fn count(self, summary: AnnotationSummary) -> usize {
        match self {
            Self::All => summary.total,
            Self::Actionable => summary.pending + summary.needs_review,
            Self::Pending => summary.pending,
            Self::NeedsReview => summary.needs_review,
            Self::Note => summary.note,
            Self::Resolved => summary.resolved,
        }
    }

    fn matches(self, mark: &Mark) -> bool {
        match self {
            Self::All => true,
            Self::Actionable => mark.needs_review || mark.status == AnnotationStatus::Pending,
            Self::Pending => !mark.needs_review && mark.status == AnnotationStatus::Pending,
            Self::NeedsReview => mark.needs_review,
            Self::Note => !mark.needs_review && mark.status == AnnotationStatus::Note,
            Self::Resolved => !mark.needs_review && mark.status == AnnotationStatus::Resolved,
        }
    }
}

pub(crate) struct Mark {
    pub(crate) range: Range<MultiBufferOffset>,
    pub(crate) line: Line,
    pub(crate) end_line: Line,
    pub(crate) color: gpui::Rgba,
    pub(crate) expanded: bool,
    status: AnnotationStatus,
    needs_review: bool,
    path: PathBuf,
    id: AnnotationId,
}

impl Mark {
    pub(crate) fn covers_line(&self, line: Line) -> bool {
        self.line <= line && line <= self.end_line
    }

    fn key(&self) -> (PathBuf, String) {
        (self.path.clone(), self.id.clone())
    }
}

fn active_mark_index(
    marks: &[Mark],
    head: MultiBufferOffset,
    cursor_line: Option<Line>,
) -> Option<usize> {
    if let Some(index) = marks.iter().position(|m| m.range.start == head) {
        return Some(index);
    }
    if let Some((index, _)) = marks
        .iter()
        .enumerate()
        .filter(|(_, m)| m.range.start <= head && head <= m.range.end)
        .min_by_key(|(_, m)| m.range.end.get() - m.range.start.get())
    {
        return Some(index);
    }
    let line = cursor_line?;
    marks
        .iter()
        .enumerate()
        .filter(|(_, m)| m.covers_line(line))
        .min_by_key(|(_, m)| m.range.end.get() - m.range.start.get())
        .map(|(index, _)| index)
}

// 选区的末端为开区间，结束于下一行行首时该行不属于标注。
fn last_line(s: &MultiBufferSnapshot, range: &Range<MultiBufferOffset>) -> Line {
    let (line, column) = s.byte_to_point(range.end).expect("标注位于当前快照");
    if column == 0 && !range.is_empty() {
        Line::new(line.get() - 1)
    } else {
        line
    }
}

fn line_anchor(s: &MultiBufferSnapshot, range: &Range<MultiBufferOffset>) -> MultiBufferAnchor {
    let line = last_line(s, range);
    s.line_start_byte(line)
        .map(|p| s.anchor_at(p, Affinity::Before))
        .unwrap_or(MultiBufferAnchor::Max)
}

impl Editor {
    pub fn bind_annotations(&mut self, project: Entity<Project>, cx: &mut Context<Self>) {
        self.annotations.subscription = Some(cx.subscribe(&project, |editor, _, event, cx| {
            if matches!(event, ProjectEvent::AnnotationsChanged) {
                editor.sync_annotations(cx);
            }
            if let ProjectEvent::PathChanged { from, to } = event {
                editor.annotations.expansion_overrides = editor
                    .annotations
                    .expansion_overrides
                    .drain()
                    .map(|((path, id), expanded)| {
                        ((zcv_project::translate_path(&path, from, to), id), expanded)
                    })
                    .collect();
                editor.annotations.originals = editor
                    .annotations
                    .originals
                    .drain()
                    .map(|(path, id)| (zcv_project::translate_path(&path, from, to), id))
                    .collect();
                if let Some(d) = editor.annotations.draft.as_mut() {
                    d.path = zcv_project::translate_path(&d.path, from, to);
                }
                editor.sync_annotations(cx);
            }
        }));
        self.annotations.project = Some(project);
        self.sync_annotations(cx);
    }

    pub(crate) fn annotation_project(&self) -> Option<Entity<Project>> {
        self.annotations.project.clone()
    }

    pub(crate) fn can_annotate(&self) -> bool {
        self.annotations.project.is_some()
    }

    pub(crate) fn annotation_marks(&self, cx: &App) -> Vec<Mark> {
        let mut marks = vec![];
        let Some(project) = &self.annotations.project else {
            return marks;
        };
        if !project.read(cx).has_annotations() {
            return marks;
        }
        let s = self.text_snapshot(cx);

        let mut seen = HashSet::new();
        for excerpt in s.excerpts() {
            let path = excerpt.file_path();
            let start = excerpt.output_range().start();
            for a in project.read(cx).annotations_for_path(path) {
                let key = (path.to_owned(), a.id.clone());
                if seen.contains(&key) {
                    continue;
                }
                if a.attachment == Attachment::Detached {
                    continue;
                }
                let Some((owner, anchors)) = a.source_anchors() else {
                    continue;
                };
                let Some(range) = s.project_source_anchors(excerpt.buffer_id(), *owner, anchors)
                else {
                    continue;
                };
                if range.start < start || range.end > excerpt.output_range().end() {
                    continue;
                }
                let Ok(line) = s.byte_to_line(range.start) else {
                    continue;
                };
                let end_line = last_line(&s, &range).max(line);
                let color = annotation_color(a, cx);
                let editing = self
                    .annotations
                    .draft
                    .as_ref()
                    .is_some_and(|d| d.path == key.0 && d.id.as_ref() == Some(&key.1));
                let expanded = editing
                    || self
                        .annotations
                        .expansion_overrides
                        .get(&key)
                        .copied()
                        .unwrap_or(a.status == AnnotationStatus::Pending);
                marks.push(Mark {
                    range,
                    line,
                    end_line,
                    color,
                    expanded,
                    status: a.status,
                    needs_review: a.attachment == Attachment::NeedsReview,
                    path: key.0.clone(),
                    id: key.1.clone(),
                });
                seen.insert(key);
            }
        }
        marks.sort_by_key(|m| m.range.start);
        marks
    }

    pub(crate) fn annotation_summary(&self, cx: &App) -> AnnotationSummary {
        let mut summary = AnnotationSummary::default();
        for mark in self.annotation_marks(cx) {
            summary.total += 1;
            if mark.needs_review {
                summary.needs_review += 1;
            } else {
                match mark.status {
                    AnnotationStatus::Pending => summary.pending += 1,
                    AnnotationStatus::Note => summary.note += 1,
                    AnnotationStatus::Resolved => summary.resolved += 1,
                }
            }
        }
        summary
    }

    /// 返回当前生效的标注筛选范围；显式选择的范围归零时自动回落。
    pub(crate) fn annotation_navigation_scope(&self, cx: &App) -> AnnotationNavigationScope {
        let summary = self.annotation_summary(cx);
        self.annotations
            .selected_scope
            .filter(|scope| scope.count(summary) > 0)
            .unwrap_or_else(|| AnnotationNavigationScope::for_summary(summary))
    }

    /// 设置当前编辑器的标注筛选范围（工具栏按钮与上下跳转快捷键共用）。
    pub(crate) fn set_annotation_navigation_scope(
        &mut self,
        scope: Option<AnnotationNavigationScope>,
        cx: &mut Context<Self>,
    ) {
        if self.annotations.selected_scope != scope {
            self.annotations.selected_scope = scope;
            cx.notify();
        }
    }

    fn scoped_marks_with_active(
        &self,
        scope: AnnotationNavigationScope,
        cx: &App,
    ) -> (Vec<Mark>, MultiBufferOffset, Option<usize>) {
        let marks: Vec<Mark> = self
            .annotation_marks(cx)
            .into_iter()
            .filter(|m| scope.matches(m))
            .collect();
        let head = self.resolved_selections(cx).primary().head();
        let active = if marks.is_empty() {
            None
        } else {
            let cursor_line = self.text_snapshot(cx).byte_to_line(head).ok();
            active_mark_index(&marks, head, cursor_line)
        };
        (marks, head, active)
    }

    /// 返回当前光标在指定筛选范围内的标注位置（0-based 当前索引，范围总数）。
    /// 光标未落在范围内任何标注上时，当前索引为 `None`。
    pub(crate) fn annotation_position_in_scope(
        &self,
        scope: AnnotationNavigationScope,
        cx: &App,
    ) -> (Option<usize>, usize) {
        let (marks, _, active) = self.scoped_marks_with_active(scope, cx);
        (active, marks.len())
    }

    pub(super) fn sync_annotations(&mut self, cx: &mut Context<Self>) {
        if !self.can_annotate() {
            return;
        }
        let s = self.text_snapshot(cx);
        let marks = self.annotation_marks(cx);
        if self
            .annotations
            .selected_scope
            .is_some_and(|scope| !marks.iter().any(|m| scope.matches(m)))
        {
            self.annotations.selected_scope = None;
        }
        let mut blocks = Vec::new();
        let mut has_draft = false;

        for m in marks {
            if !m.expanded {
                continue;
            }
            if self
                .annotations
                .draft
                .as_ref()
                .is_some_and(|d| d.path == m.path && d.id.as_ref() == Some(&m.id))
            {
                continue;
            }
            let anchor = line_anchor(&s, &m.range);
            let path = m.path;
            let id = m.id;
            let render_path = path.clone();
            blocks.push(CustomBlockProperties {
                anchor,
                placement: BlockPlacement::Below,
                priority: 0,
                height: None,
                style: BlockStyle::AlignedToText,
                file_path: Some(path),
                render: Arc::new(move |ctx, window, cx| {
                    Editor::annotation_card(
                        ctx.editor,
                        ctx.block_id,
                        &render_path,
                        Some(&id),
                        window,
                        cx,
                    )
                }),
            });
        }

        if let Some(d) = &self.annotations.draft
            && let Some(range) = d.range(&s)
        {
            has_draft = true;
            let anchor = line_anchor(&s, &range);
            let path = d.path.clone();
            let render_path = path.clone();
            blocks.push(CustomBlockProperties {
                anchor,
                placement: BlockPlacement::Below,
                priority: 1,
                height: None,
                style: BlockStyle::AlignedToText,
                file_path: Some(path),
                render: Arc::new(move |ctx, window, cx| {
                    Editor::annotation_card(
                        ctx.editor,
                        ctx.block_id,
                        &render_path,
                        None,
                        window,
                        cx,
                    )
                }),
            });
        }

        let old_ids = std::mem::take(&mut self.annotations.block_ids);
        let inserted = self
            .display_map
            .update(cx, |map, cx| map.replace_blocks(&old_ids, blocks, cx));
        self.annotations.draft_block_id = has_draft.then(|| inserted.last().copied()).flatten();
        self.annotations.block_ids = inserted.into_iter().collect();
        self.sync_annotation_decorations(cx);
        self.advance_snapshots(cx);
        cx.notify();
    }

    /// 把 Editor 拥有的标注锚点解析结果交给显示链投影；输入未变化时 DisplayMap 快速返回。
    pub(super) fn sync_annotation_decorations(&mut self, cx: &mut Context<Self>) {
        if !self.can_annotate() {
            self.display_map.update(cx, |map, cx| {
                map.set_annotation_decorations(Arc::from([]), cx)
            });
            return;
        }
        let decorations: Arc<[crate::display_map::AnnotationDecoration]> = self
            .annotation_marks(cx)
            .into_iter()
            .filter_map(|m| {
                let range =
                    zcv_multi_buffer::MultiBufferRange::new(m.range.start, m.range.end).ok()?;
                Some(crate::display_map::AnnotationDecoration {
                    range,
                    start_line: m.line,
                    end_line: m.end_line,
                    color: m.color,
                    expanded: m.expanded,
                })
            })
            .collect();
        self.display_map.update(cx, |map, cx| {
            map.set_annotation_decorations(decorations, cx)
        });
    }

    fn toggle_marks(&mut self, marks: Vec<Mark>, cx: &mut Context<Self>) {
        let expand = marks.iter().any(|m| !m.expanded);
        for m in marks {
            self.annotations.expansion_overrides.insert(m.key(), expand);
        }
        self.sync_annotations(cx);
    }

    pub(crate) fn toggle_annotation(
        &mut self,
        _: &ToggleAnnotationAtCursor,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(line) = self
            .text_snapshot(cx)
            .byte_to_line(self.resolved_selections(cx).primary().head())
        {
            self.toggle_line_annotations(line, cx);
        }
    }

    pub(crate) fn toggle_line_annotations(&mut self, line: Line, cx: &mut Context<Self>) {
        let marks = self
            .annotation_marks(cx)
            .into_iter()
            .filter(|m| m.covers_line(line))
            .collect();
        self.toggle_marks(marks, cx);
    }

    pub(crate) fn toggle_all_annotations(
        &mut self,
        _: &ToggleAllAnnotations,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_marks(self.annotation_marks(cx), cx);
    }

    pub(crate) fn navigate_annotation_in_scope(
        &mut self,
        forward: bool,
        scope: AnnotationNavigationScope,
        cx: &mut Context<Self>,
    ) -> bool {
        let (marks, head, active) = self.scoped_marks_with_active(scope, cx);
        if marks.is_empty() {
            return false;
        }
        let m = if let Some(index) = active {
            let next_index = if forward {
                (index + 1) % marks.len()
            } else {
                (index + marks.len() - 1) % marks.len()
            };
            &marks[next_index]
        } else if forward {
            marks
                .iter()
                .find(|m| m.range.start > head)
                .unwrap_or(&marks[0])
        } else {
            marks
                .iter()
                .rev()
                .find(|m| m.range.start < head)
                .unwrap_or(&marks[marks.len() - 1])
        };
        if self.is_file_folded(&m.path, cx) {
            self.set_file_folded(&m.path, false, cx);
        }
        self.annotations.expansion_overrides.insert(m.key(), true);
        self.sync_annotations(cx);
        let at = m.range.start.get();
        self.select_byte_range(at..at, cx);
        self.request_autoscroll(cx);
        true
    }

    pub(crate) fn next_annotation(
        &mut self,
        _: &NextAnnotation,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.annotation_navigation_scope(cx);
        let _ = self.navigate_annotation_in_scope(true, scope, cx);
    }

    pub(crate) fn prev_annotation(
        &mut self,
        _: &PrevAnnotation,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.annotation_navigation_scope(cx);
        let _ = self.navigate_annotation_in_scope(false, scope, cx);
    }

    pub(crate) fn annotation_line_range(
        &self,
        a: Line,
        b: Line,
        cx: &App,
    ) -> Option<(Range<MultiBufferOffset>, Line, Line)> {
        let start_line = a.min(b);
        let end_line = a.max(b);
        let snapshot = self.text_snapshot(cx);
        let first = snapshot.line_content_byte_range(start_line)?;
        let last = snapshot.line_content_byte_range(end_line)?;
        Some((first.start..last.end, start_line, end_line))
    }

    fn annotation_operation(
        &mut self,
        key: (PathBuf, String),
        op: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.annotations.project.clone() else {
            return;
        };
        let (path, id) = &key;
        match op {
            Operation::Edit => {
                let body = project
                    .read(cx)
                    .annotations_for_path(path)
                    .find(|a| a.id == *id)
                    .map(|a| a.body.clone());
                if let Some(m) = self
                    .annotation_marks(cx)
                    .into_iter()
                    .find(|m| m.key() == key)
                    && let Some(body) = body
                {
                    self.start_annotation(m.range, Some((id.clone(), body)), window, cx);
                }
            }
            Operation::Original => {
                if !self.annotations.originals.remove(&key) {
                    self.annotations.originals.insert(key);
                }
            }
            Operation::Status(status) => {
                self.annotations.expansion_overrides.remove(&key);
                project.update(cx, |p, cx| p.set_annotation_status(path, id, status, cx));
            }
            Operation::Accept => {
                project.update(cx, |p, cx| p.accept_updated_code(path, id, cx));
            }
            Operation::Delete => {
                self.annotations.expansion_overrides.remove(&key);
                self.annotations.originals.remove(&key);
                project.update(cx, |p, cx| p.delete_annotation(path, id, cx));
            }
        }
        self.sync_annotations(cx);
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Edit,
    Original,
    Status(AnnotationStatus),
    Accept,
    Delete,
}
