//! 行内标注草稿与 gutter 拖拽的生命周期管理。

use super::*;
use crate::file_blocks::BlockContent;
use std::ops::RangeInclusive;
use zcv_project::{AnnotationId, Attachment, ProjectEvent};

pub(super) const MIN_INPUT_ROWS: usize = 2;
pub(super) const MAX_INPUT_ROWS: usize = 4;

pub(super) struct Draft {
    target: Range<MultiBufferAnchor>,
    pub(super) path: PathBuf,
    pub(super) id: Option<AnnotationId>,
    initial_body: String,
    pub(super) input: Entity<Editor>,
    _input_subscription: Subscription,
}

impl Draft {
    pub(super) fn range(&self, s: &MultiBufferSnapshot) -> Option<Range<MultiBufferOffset>> {
        let start = s.projected_anchor_offset(&self.target.start).ok()??;
        let end = s.projected_anchor_offset(&self.target.end).ok()??;
        (start <= end && s.logical_excerpt_at_output_offset(start)?.file_path() == self.path)
            .then_some(start..end)
    }

    pub(super) fn is_dirty(&self, cx: &App) -> bool {
        let text = self.input.read(cx).text(cx);
        if self.id.is_none() {
            !text.trim().is_empty()
        } else {
            text != self.initial_body
        }
    }

    pub(super) fn input_rows(input: &Entity<Editor>, cx: &App) -> usize {
        input
            .read(cx)
            .display_snapshot(cx)
            .line_count()
            .clamp(MIN_INPUT_ROWS, MAX_INPUT_ROWS)
    }
}

pub(super) fn draft_rows(
    input_rows: usize,
    ui_line: Pixels,
    line_height: Pixels,
    window: &Window,
    cx: &App,
) -> usize {
    let outer_py = scale::to_pixels(scale::S4, window) * 2.;
    let inner_py = scale::to_pixels(scale::S6, window) * 2.;
    let border = px(2.);
    let gap = scale::to_pixels(scale::S4, window);
    let bar_height = card_header_height(ui_line, window, cx);
    let total_height =
        outer_py + border + inner_py + bar_height * 2. + gap * 2. + ui_line * input_rows as f32;
    (total_height / line_height).ceil().max(1.) as usize
}

impl Editor {
    pub(crate) fn add_annotation(
        &mut self,
        _: &AddAnnotation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sel = *self.resolved_selections(cx).primary();
        if sel.is_caret() {
            if let Ok(line) = self.text_snapshot(cx).byte_to_line(sel.head()) {
                self.annotate_lines(line, line, window, cx);
            }
        } else {
            self.start_annotation(sel.start()..sel.end(), None, window, cx);
        }
    }

    pub(crate) fn annotation_draft_lines(&self, cx: &App) -> Option<RangeInclusive<Line>> {
        let draft = self.annotations.draft.as_ref()?;
        if let Some(id) = &draft.id
            && !self
                .annotations
                .project
                .as_ref()?
                .read(cx)
                .annotations_for_path(&draft.path)
                .any(|a| a.id == *id && a.attachment != Attachment::Detached)
        {
            return None;
        }
        let snapshot = self.text_snapshot(cx);
        let range = draft.range(&snapshot)?;
        Some(snapshot.byte_to_line(range.start).ok()?..=last_line(&snapshot, &range))
    }

    pub(crate) fn annotation_new_draft_range(
        &self,
        cx: &App,
    ) -> Option<(Range<MultiBufferOffset>, Line, Line)> {
        let draft = self.annotations.draft.as_ref()?;
        if draft.id.is_some() {
            return None;
        }
        let snapshot = self.text_snapshot(cx);
        let range = draft.range(&snapshot)?;
        let start_line = snapshot.byte_to_line(range.start).ok()?;
        let end_line = last_line(&snapshot, &range).max(start_line);
        Some((range, start_line, end_line))
    }

    pub(crate) fn annotation_range_label(&self, cx: &App) -> Option<String> {
        let lines = self.annotation_draft_lines(cx)?;
        let snapshot = self.text_snapshot(cx);
        let source_number = |line: Line| -> Option<usize> {
            let source = snapshot.source_at(snapshot.line_start_byte(line).ok()?)?;
            Some(
                source
                    .text()
                    .byte_to_point(source.source_offset())
                    .ok()?
                    .0
                    .get()
                    + 1,
            )
        };
        let start = source_number(*lines.start())?;
        let end = source_number(*lines.end())?;
        Some(if start == end {
            format!("第 {start} 行")
        } else {
            format!("第 {start}–{end} 行")
        })
    }

    pub(crate) fn annotation_drag(&self) -> Option<Line> {
        self.annotations.drag
    }

    pub(crate) fn cancel_annotation_drag(&mut self, cx: &mut Context<Self>) {
        if self.annotations.drag.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn begin_annotation_drag(&mut self, line: Line) {
        self.annotations.drag = Some(line);
    }

    pub(crate) fn finish_annotation_drag(
        &mut self,
        line: Option<Line>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(start) = self.annotations.drag.take() {
            self.annotate_lines(start, line.unwrap_or(start), window, cx);
        }
    }

    fn annotate_lines(&mut self, a: Line, b: Line, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.text_snapshot(cx);
        let Some(first) = s.line_content_byte_range(a.min(b)) else {
            return;
        };
        let Some(last) = s.line_content_byte_range(a.max(b)) else {
            return;
        };
        let mut range = first.start..last.end;
        if a == b
            && let Some(text) = s.line_text(a)
        {
            let start = if text.trim().is_empty() {
                first.start.get()
            } else {
                first.start.get() + text.len() - text.trim_start().len()
            };
            range =
                MultiBufferOffset::new(start)..MultiBufferOffset::new(start + text.trim().len());
        }
        self.start_annotation(range, None, window, cx);
    }

    pub(super) fn start_annotation(
        &mut self,
        r: Range<MultiBufferOffset>,
        edit: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.annotations.project.clone() else {
            return;
        };
        if let Some(d) = &self.annotations.draft
            && d.is_dirty(cx)
        {
            window.focus(&d.input.read(cx).focus_handle(), cx);
            if let Some(block_id) = self
                .display_map
                .read(cx)
                .annotation_block_id(&d.path, &BlockContent::Annotation { id: None })
            {
                let input_rows = Draft::input_rows(&d.input, cx);
                let rows = if window.line_height() > px(0.) {
                    draft_rows(
                        input_rows,
                        typography_for_window(window, cx).ui_line(),
                        window.line_height(),
                        window,
                        cx,
                    )
                } else {
                    input_rows
                };
                self.scroll_manager.reveal_block(block_id, rows);
            }
            project.update(cx, |_, cx| {
                cx.emit(ProjectEvent::AnnotationError(
                    "请先提交或取消当前编辑中的批注".into(),
                ))
            });
            return;
        }
        let s = self.text_snapshot(cx);
        let Some(excerpt) = s.logical_excerpt_at_output_offset(r.start) else {
            return;
        };
        if r.end > excerpt.output_range().end()
            || (edit.is_none() && s.working_text_range(r.clone()).is_none())
        {
            project.update(cx, |_, cx| {
                cx.emit(ProjectEvent::AnnotationError(
                    "添加标注失败：请选择同一文件的连续代码".into(),
                ))
            });
            return;
        }
        self.annotations.draft = None;
        let path = excerpt.file_path().to_owned();
        let target = s.anchor_at(
            r.start,
            if r.is_empty() {
                Affinity::Before
            } else {
                Affinity::After
            },
        )..s.anchor_at(r.end, Affinity::Before);
        let languages = project.read(cx).language_registry();
        let input = cx.new(|cx| {
            let mut input =
                Editor::auto_height(MIN_INPUT_ROWS, Some(MAX_INPUT_ROWS), languages, cx);
            input.soft_wrap_override = Some(SoftWrap::EditorWidth);
            input
        });
        let (id, initial_body) = match edit {
            Some((id, body)) => {
                input.update(cx, |e, cx| e.set_text(&body, cx));
                (Some(id), body)
            }
            None => (None, String::new()),
        };
        window.focus(&input.read(cx).focus_handle(), cx);
        // 宽度变化和异步折行也会改变显示行数，输入焦点和光标闪烁不触发布局更新。
        let mut rows = Draft::input_rows(&input, cx);
        let subscription = cx.observe(&input, move |editor, input, cx| {
            let next = Draft::input_rows(&input, cx);
            if next != rows {
                rows = next;
                editor.sync_annotations(cx);
            }
        });
        self.annotations.draft = Some(Draft {
            _input_subscription: subscription,
            target,
            path,
            id,
            initial_body,
            input,
        });
        self.sync_annotations(cx);
        if let Some(d) = &self.annotations.draft
            && let Some(id) = self
                .display_map
                .read(cx)
                .annotation_block_id(&d.path, &BlockContent::Annotation { id: None })
        {
            let input_rows = Draft::input_rows(&d.input, cx);
            let rows = if window.line_height() > px(0.) {
                draft_rows(
                    input_rows,
                    typography_for_window(window, cx).ui_line(),
                    window.line_height(),
                    window,
                    cx,
                )
            } else {
                input_rows
            };
            self.scroll_manager.reveal_block(id, rows);
        }
    }

    pub(in crate::view) fn has_annotation_draft(&self) -> bool {
        self.annotations.draft.is_some()
    }

    pub(in crate::view) fn finish_annotation(
        &mut self,
        submit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = &self.annotations.draft else {
            return;
        };
        if submit {
            let body = d.input.read(cx).text(cx);
            let s = self.text_snapshot(cx);
            let project = self.annotations.project.clone().unwrap();
            let id = project.update(cx, |p, cx| {
                if let Some(id) = &d.id {
                    return p
                        .update_annotation_body(&d.path, id, body, cx)
                        .then(|| id.clone());
                }
                let range = d.range(&s).and_then(|range| s.working_text_range(range));
                let Some(range) = range else {
                    cx.emit(ProjectEvent::AnnotationError(
                        "添加标注失败：原选区已不可定位".into(),
                    ));
                    return None;
                };
                p.create_annotation(&d.path, range, body, cx)
            });
            let Some(id) = id else { return };
            self.annotations.expanded.insert((d.path.clone(), id));
        }
        self.annotations.draft = None;
        self.sync_annotations(cx);
        window.focus(&self.focus, cx);
    }
}
