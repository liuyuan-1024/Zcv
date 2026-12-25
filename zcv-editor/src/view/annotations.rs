//! 标注投影只保存展开状态、草稿及交互位置，正文与源锚点归项目所有。

mod card;
mod draft;

use super::*;
use crate::file_blocks::{BlockContent, FileBlock, FileBlockId, FileBlockProperties};
use card::{CARD_MAX_WIDTH, CardMetrics, annotation_color, card_body, card_header_height};
use draft::{Draft, draft_rows};
use gpui::{AvailableSpace, size};
use std::collections::HashSet;
use zcv_actions::{NextAnnotation, PrevAnnotation, ToggleAllAnnotations, ToggleAnnotationAtCursor};
use zcv_project::{AnnotationId, AnnotationStatus, Attachment, Project, ProjectEvent};
use zcv_theme::scale;

#[derive(Default)]
pub(super) struct AnnotationView {
    pub(super) project: Option<Entity<Project>>,
    subscription: Option<Subscription>,
    expanded: HashSet<(PathBuf, AnnotationId)>,
    originals: HashSet<(PathBuf, AnnotationId)>,
    draft: Option<Draft>,
    drag: Option<Line>,
    measured_at: Option<CardMetrics>,
}

#[cfg(test)]
impl AnnotationView {
    pub(super) fn input(&self) -> Option<&Entity<Editor>> {
        self.draft.as_ref().map(|d| &d.input)
    }
}

pub(crate) struct Mark {
    pub(crate) range: Range<MultiBufferOffset>,
    pub(crate) line: Line,
    pub(crate) end_line: Line,
    pub(crate) color: gpui::Rgba,
    pub(crate) expanded: bool,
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

// 选区的末端为开区间，结束于下一行行首时该行不属于标注。
fn last_line(s: &MultiBufferSnapshot, range: &Range<MultiBufferOffset>) -> Line {
    let (line, column) = s.byte_to_point(range.end).expect("标注位于当前快照");
    if column == 0 && !range.is_empty() {
        Line::new(line.get() - 1)
    } else {
        line
    }
}

fn after_line(s: &MultiBufferSnapshot, range: Range<MultiBufferOffset>) -> MultiBufferAnchor {
    let line = last_line(s, &range);
    s.line_start_byte(Line::new(line.get() + 1))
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
                for set in [
                    &mut editor.annotations.expanded,
                    &mut editor.annotations.originals,
                ] {
                    *set = set
                        .drain()
                        .map(|(path, id)| (zcv_project::translate_path(&path, from, to), id))
                        .collect();
                }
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
                marks.push(Mark {
                    range,
                    line,
                    end_line,
                    color,
                    expanded: self.annotations.expanded.contains(&key) || editing,
                    path: key.0.clone(),
                    id: key.1.clone(),
                });
                seen.insert(key);
            }
        }
        marks.sort_by_key(|m| m.range.start);
        marks
    }

    pub(super) fn sync_annotations(&mut self, cx: &mut Context<Self>) {
        self.annotations.measured_at = None;
        self.project_annotations(None, cx);
        cx.notify();
    }

    fn project_annotations(
        &mut self,
        mut layout: Option<(&mut Window, CardMetrics)>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_annotate() {
            return;
        }
        let s = self.text_snapshot(cx);
        let marks = self.annotation_marks(cx);
        let mut blocks = vec![];
        let mut push = |cx: &App, path: PathBuf, id: Option<String>, anchor, body_rows| {
            let content = BlockContent::Annotation { id };
            let block_id = self
                .display_map
                .read(cx)
                .annotation_block_id(&path, &content)
                .unwrap_or_else(|| {
                    let id = FileBlockId(self.next_file_block_id);
                    self.next_file_block_id += 1;
                    id
                });
            blocks.push(FileBlock {
                id: block_id,
                properties: FileBlockProperties {
                    display_path: path.clone(),
                    path,
                    content,
                    header: false,
                    anchor,
                    body_rows,
                },
            });
        };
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
            let anchor = after_line(&s, m.range.clone());
            let mut rows = 2;
            if let Some((window, metrics)) = layout.as_mut() {
                let outer_py = scale::to_pixels(scale::S4, window) * 2.;
                let inner_py = scale::to_pixels(scale::S6, window) * 2.;
                let border = px(2.);
                let project = self.annotations.project.as_ref().unwrap().read(cx);
                let Some(a) = project.annotations_for_path(&m.path).find(|a| a.id == m.id) else {
                    continue;
                };
                let original = self.annotations.originals.contains(&m.key());
                let mut body = card_body(a, original, window, cx).into_any_element();
                let card_width = (metrics.width - scale::to_pixels(scale::S12, window))
                    .max(px(0.))
                    .min(px(CARD_MAX_WIDTH));
                let inner_width =
                    (card_width - border - scale::to_pixels(scale::S10, window) * 2.).max(px(1.));
                let body_height = body
                    .layout_as_root(
                        size(
                            AvailableSpace::Definite(inner_width),
                            AvailableSpace::MinContent,
                        ),
                        window,
                        cx,
                    )
                    .height;
                let total_height = outer_py
                    + border
                    + inner_py
                    + metrics.header
                    + scale::to_pixels(scale::S4, window)
                    + body_height;
                rows = (total_height / metrics.line).ceil().max(1.) as usize;
            }
            push(cx, m.path, Some(m.id), anchor, rows);
        }
        if let Some(d) = &self.annotations.draft
            && let Some(range) = d.range(&s)
        {
            let input_rows = Draft::input_rows(&d.input, cx);
            let rows = if let Some((window, metrics)) = layout.as_ref() {
                draft_rows(input_rows, metrics.ui_line, metrics.line, window, cx)
            } else {
                input_rows
            };
            push(cx, d.path.clone(), None, after_line(&s, range), rows);
        }
        self.display_map
            .update(cx, |map, cx| map.set_annotation_blocks(blocks, cx));
    }

    fn toggle_marks(&mut self, marks: Vec<Mark>, cx: &mut Context<Self>) {
        let expand = marks.iter().any(|m| !m.expanded);
        for m in marks {
            if expand {
                self.annotations.expanded.insert(m.key());
            } else {
                self.annotations.expanded.remove(&m.key());
            }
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

    fn navigate_annotation(&mut self, forward: bool, cx: &mut Context<Self>) {
        let head = self.resolved_selections(cx).primary().head();
        let marks = self.annotation_marks(cx);
        let target = if forward {
            marks
                .iter()
                .find(|m| m.range.start > head)
                .or(marks.first())
        } else {
            marks
                .iter()
                .rev()
                .find(|m| m.range.start < head)
                .or(marks.last())
        };
        if let Some(m) = target {
            self.annotations.expanded.insert(m.key());
            self.sync_annotations(cx);
            let at = m.range.start.get();
            self.select_byte_range(at..at, cx);
            self.request_autoscroll(cx);
        }
    }

    pub(crate) fn next_annotation(
        &mut self,
        _: &NextAnnotation,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_annotation(true, cx)
    }

    pub(crate) fn prev_annotation(
        &mut self,
        _: &PrevAnnotation,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_annotation(false, cx)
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
                project.update(cx, |p, cx| p.set_annotation_status(path, id, status, cx));
            }
            Operation::Accept => {
                project.update(cx, |p, cx| p.accept_updated_code(path, id, cx));
            }
            Operation::Delete => {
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
