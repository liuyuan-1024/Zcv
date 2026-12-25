//! 行内标注卡片渲染与高度度量。

use super::*;
use crate::file_blocks::{BlockContent, FileBlock};
use zcv_project::{Annotation, AnnotationStatus, Attachment};
use zcv_theme::{radius, scale};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Surface, Text, TextSize, TextTone};

pub(super) const CARD_MAX_WIDTH: f32 = 720.;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct CardMetrics {
    pub(super) width: Pixels,
    pub(super) line: Pixels,
    pub(super) rem: Pixels,
    pub(super) ui_line: Pixels,
    pub(super) header: Pixels,
}

pub(super) fn annotation_color(a: &Annotation, cx: &App) -> gpui::Rgba {
    let colors = color::current(cx);
    match (a.attachment, a.status) {
        (Attachment::NeedsReview, _) => colors.status_warning,
        (_, AnnotationStatus::Pending) => colors.accent,
        (_, AnnotationStatus::Note) => colors.status_info,
        (_, AnnotationStatus::Resolved) => colors.status_success,
    }
}

pub(super) fn card_body(a: &Annotation, original: bool, window: &Window, cx: &App) -> gpui::Div {
    let base = typography_for_window(window, cx).ui_size();
    let mut body = div()
        .w_full()
        .flex_none()
        .font(typography::ui_font())
        .whitespace_normal()
        .child(Text::at(TextSize::Base, TextTone::Primary, base, cx).child(a.body.clone()));
    if original {
        body = body.child(
            Text::sm_muted(window, cx).child(
                a.anchor
                    .quote
                    .clone()
                    .unwrap_or_else(|| "无原代码快照".into()),
            ),
        );
    }
    body
}

pub(super) fn card_header_height(ui_line: Pixels, window: &Window, cx: &App) -> Pixels {
    ui_line.max(typography::ui_line_at(window.rem_size(), cx))
        + scale::to_pixels(scale::S2, window) * 2.
}

fn annotation_title(a: &Annotation) -> String {
    let state = match (a.attachment, a.status) {
        (Attachment::NeedsReview, _) => "待验收",
        (_, AnnotationStatus::Pending) => "待处理",
        (_, AnnotationStatus::Note) => "说明",
        (_, AnnotationStatus::Resolved) => "已解决",
    };
    match a.author.as_deref() {
        Some(author) => format!("{state} · {author}"),
        None => state.to_owned(),
    }
}

fn card_header_bar(
    accent: gpui::Rgba,
    title: String,
    header_height: Pixels,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_between()
        .gap(scale::S6)
        .h(header_height)
        .child(
            div()
                .flex()
                .items_center()
                .gap(scale::S4)
                .min_w_0()
                .child(
                    div()
                        .flex_none()
                        .size(px(6.))
                        .rounded(radius::FULL)
                        .bg(accent),
                )
                .child(Text::xs_muted(window, cx).truncate().child(title)),
        )
}

impl Editor {
    pub(crate) fn measure_annotation_cards(
        &mut self,
        width: Pixels,
        line: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_annotate() || width <= px(0.) {
            return;
        }
        let ui_line = typography_for_window(window, cx).ui_line();
        let header = card_header_height(ui_line, window, cx);
        let metrics = CardMetrics {
            width,
            line,
            rem: window.rem_size(),
            ui_line,
            header,
        };
        if self.annotations.measured_at != Some(metrics) {
            self.project_annotations(Some((window, metrics)), cx);
            self.annotations.measured_at = Some(metrics);
        }
    }

    pub(crate) fn annotation_card(
        editor: &Entity<Editor>,
        file: &FileBlock,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let view = editor.read(cx);
        let BlockContent::Annotation { id } = &file.properties.content else {
            unreachable!()
        };
        let path = &file.properties.path;
        let wrapper = div().size_full().py(scale::S4).pr(scale::S12);
        let shell = Surface::inline(cx)
            .shell(radius::R6)
            .w_full()
            .max_w(px(CARD_MAX_WIDTH))
            .px(scale::S10)
            .py(scale::S6)
            .flex()
            .flex_col()
            .gap(scale::S4);
        let ui_line = typography_for_window(window, cx).ui_line();
        let header_height = card_header_height(ui_line, window, cx);
        let Some(id) = id else {
            let Some(draft) = view.annotations.draft.as_ref() else {
                return wrapper.child(shell).into_any_element();
            };
            let input = &draft.input;
            let range_label = view.annotation_range_label(cx);
            let existing = draft.id.as_deref().and_then(|draft_id| {
                view.annotations
                    .project
                    .as_ref()?
                    .read(cx)
                    .annotations_for_path(&draft.path)
                    .find(|a| a.id == draft_id)
            });
            let (accent, title) = match existing {
                Some(a) => {
                    let base = annotation_title(a);
                    let title = match range_label {
                        Some(range) => format!("{base} · {range}"),
                        None => base,
                    };
                    (annotation_color(a, cx), title)
                }
                None => {
                    let title = match range_label {
                        Some(range) => format!("新建批注 · {range}"),
                        None => "新建批注".to_owned(),
                    };
                    (color::current(cx).accent, title)
                }
            };
            let owner = editor.clone();
            let save = editor.clone();
            let cancel = editor.clone();
            let header = card_header_bar(accent, title, header_height, window, cx);
            let footer = div()
                .flex_none()
                .flex()
                .items_center()
                .justify_end()
                .gap(scale::S4)
                .child(
                    Button::text("cancel-annotation", "取消")
                        .size(ButtonSize::Compact)
                        .on_click(move |_, w, cx| {
                            cancel.update(cx, |e, cx| e.finish_annotation(false, w, cx))
                        }),
                )
                .child(
                    Button::text("submit-annotation", "提交")
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Solid)
                        .on_click(move |_, w, cx| {
                            save.update(cx, |e, cx| e.finish_annotation(true, w, cx))
                        }),
                );
            let owner_action = editor.clone();
            let card = shell
                .debug_selector(|| "annotation-draft".into())
                .key_context("AnnotationDraft")
                .on_action(move |_: &zcv_actions::Cancel, window, cx| {
                    owner_action.update(cx, |e, cx| e.finish_annotation(false, window, cx));
                })
                .capture_key_down(move |event, window, cx| {
                    let key = &event.keystroke;
                    if key.key == "escape"
                        || (key.key == "enter" && (key.modifiers.platform || key.modifiers.control))
                    {
                        cx.stop_propagation();
                        window.prevent_default();
                        owner.update(cx, |e, cx| {
                            e.finish_annotation(key.key == "enter", window, cx)
                        });
                    }
                })
                .child(header)
                .child(input.clone())
                .child(footer);
            return wrapper.child(card).into_any_element();
        };
        let project = view.annotations.project.as_ref().unwrap();
        let Some(a) = project
            .read(cx)
            .annotations_for_path(path)
            .find(|a| a.id == *id)
        else {
            return wrapper.child(shell).into_any_element();
        };
        let key = (path.clone(), id.clone());
        let original = view.annotations.originals.contains(&key);
        let title = annotation_title(a);
        let accent = annotation_color(a, cx);
        let index = file.id.0 as usize;
        let mut bar = card_header_bar(accent, title, header_height, window, cx);
        let button = |label: &'static str, icon: &'static str, op: Operation| {
            let editor = editor.clone();
            let key = key.clone();
            Button::icon((label, index), icon)
                .size(ButtonSize::Compact)
                .label(label)
                .on_click(move |_, w, cx| {
                    editor.update(cx, |e, cx| e.annotation_operation(key.clone(), op, w, cx))
                })
        };
        let mut menu_items = vec![("编辑", Operation::Edit)];
        if a.status != AnnotationStatus::Note {
            menu_items.push(("标为说明", Operation::Status(AnnotationStatus::Note)));
        }
        let mut actions = div().flex().flex_none().items_center().gap(scale::S2);
        if a.attachment == Attachment::NeedsReview {
            menu_items.push((
                if original {
                    "隐藏原代码"
                } else {
                    "查看原代码"
                },
                Operation::Original,
            ));
            actions = actions.child(button(
                "确认并解决",
                "icons/check_double.svg",
                Operation::Accept,
            ));
        } else if a.status != AnnotationStatus::Resolved {
            actions = actions.child(button(
                "标为已解决",
                "icons/check.svg",
                Operation::Status(AnnotationStatus::Resolved),
            ));
        }
        if a.status != AnnotationStatus::Pending {
            menu_items.push(("标为待处理", Operation::Status(AnnotationStatus::Pending)));
        }
        menu_items.push(("删除", Operation::Delete));
        let weak = editor.downgrade();
        let target = key.clone();
        let focus = view.focus_handle();
        let more = Button::icon(("annotation-more", index), "icons/ellipsis.svg")
            .size(ButtonSize::Compact)
            .label("更多操作")
            .on_click(move |event, window, cx| {
                let menu = ContextMenu::build(window, cx, |menu, _, _| {
                    let mut menu = menu.context(focus.clone());
                    for &(label, op) in &menu_items {
                        let editor = weak.clone();
                        let key = target.clone();
                        if matches!(op, Operation::Delete) {
                            menu = menu.separator();
                        }
                        menu = menu.entry(ContextMenuEntry::new(label).handler(move |_, w, cx| {
                            let _ = editor
                                .update(cx, |e, cx| e.annotation_operation(key.clone(), op, w, cx));
                        }));
                    }
                    menu
                });
                let _ = weak.update(cx, |e, cx| {
                    e.deploy_context_menu(menu, event.position(), window, cx)
                });
            });
        bar = bar.child(
            actions.child(
                div()
                    .debug_selector(|| "annotation-more".into())
                    .child(more),
            ),
        );
        let edit_editor = editor.clone();
        let edit_key = key.clone();
        let card = shell
            .debug_selector(|| "annotation-card".into())
            .child(bar)
            .child(
                card_body(a, original, window, cx)
                    .debug_selector(|| "annotation-card-body".into())
                    .on_mouse_down(gpui::MouseButton::Left, move |event, window, cx| {
                        cx.stop_propagation();
                        if event.click_count == 2 {
                            edit_editor.update(cx, |e, cx| {
                                e.annotation_operation(
                                    edit_key.clone(),
                                    Operation::Edit,
                                    window,
                                    cx,
                                )
                            });
                        }
                    }),
            );
        wrapper.child(card).into_any_element()
    }
}
