//! 行内标注卡片渲染（高度由 CustomBlock 通过 GPUI 实测并自动回写）。

use super::*;
use zcv_project::{Annotation, AnnotationStatus, Attachment};
use zcv_theme::{radius, scale};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Surface, Text, TextSize, TextTone};

const CARD_MAX_WIDTH: f32 = 720.;

pub(super) fn annotation_color(a: &Annotation, cx: &App) -> gpui::Rgba {
    let colors = color::current(cx);
    match (a.attachment, a.status) {
        (Attachment::NeedsReview, _) => colors.status_warning,
        (_, AnnotationStatus::Pending) => colors.icon_accent,
        (_, AnnotationStatus::Note) => colors.status_info,
        (_, AnnotationStatus::Resolved) => colors.status_success,
    }
}

fn card_body(a: &Annotation, original: bool, window: &Window, cx: &App) -> gpui::Div {
    let base = typography_for_window(window, cx).ui_size();
    let mut body = div()
        .w_full()
        .flex_none()
        .font(typography::ui_font())
        .whitespace_normal()
        .child(Text::at(TextSize::Base, TextTone::Primary, base, cx).child(a.body.clone()));
    if original {
        let colors = color::current(cx);
        body = body.child(
            div()
                .debug_selector(|| "annotation-original-quote".into())
                .mt(scale::S4)
                .pl(scale::S6)
                .border_l_2()
                .border_color(colors.status_warning)
                .flex()
                .flex_col()
                .gap(scale::S2)
                .child(
                    Text::xs_muted(window, cx)
                        .child(zcv_i18n::t(cx, zcv_i18n::key::editor::ORIGINAL_CODE)),
                )
                .child(
                    Text::sm_muted(window, cx).child(a.anchor.quote.clone().unwrap_or_else(|| {
                        zcv_i18n::t(cx, zcv_i18n::key::editor::NO_ORIGINAL_SNAPSHOT).into()
                    })),
                ),
        );
    }
    body
}

fn card_header_height(ui_line: Pixels, window: &Window, cx: &App) -> Pixels {
    ui_line.max(typography::ui_line_at(window.rem_size(), cx))
        + scale::to_pixels(scale::S2, window) * 2.
}

fn annotation_title(a: &Annotation, cx: &App) -> String {
    use zcv_i18n::key::editor as k;
    let key = match (a.attachment, a.status) {
        (Attachment::NeedsReview, _) => k::ANNOTATION_NEEDS_REVIEW,
        (_, AnnotationStatus::Pending) => k::ANNOTATION_SCOPE_PENDING,
        (_, AnnotationStatus::Note) => k::ANNOTATION_SCOPE_NOTE,
        (_, AnnotationStatus::Resolved) => k::ANNOTATION_SCOPE_RESOLVED,
    };
    let state = zcv_i18n::t(cx, key);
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
    pub(super) fn annotation_card(
        editor: &Entity<Editor>,
        block_id: CustomBlockId,
        path: &Path,
        id: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let view = editor.read(cx);
        let wrapper = div().w_full().py(scale::S4).pr(scale::S12);
        let shell = Surface::inline(cx)
            .control_shell()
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
                    let base = annotation_title(a, cx);
                    let title = match range_label {
                        Some(range) => format!("{base} · {range}"),
                        None => base,
                    };
                    (annotation_color(a, cx), title)
                }
                None => {
                    let title = match range_label {
                        Some(range) => zcv_i18n::fmt::editor::annotation_new_range(cx, range),
                        None => zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_NEW).to_owned(),
                    };
                    (color::current(cx).icon_accent, title)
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
                .gap(scale::S6)
                .child(
                    Button::text(
                        "cancel-annotation",
                        zcv_i18n::t(cx, zcv_i18n::key::common::CANCEL),
                        ButtonSize::Compact,
                    )
                    .label(zcv_i18n::t(cx, zcv_i18n::key::common::CANCEL))
                    .on_action_click(zcv_actions::Cancel, move |_, w, cx| {
                        cancel.update(cx, |e, cx| e.finish_annotation(false, w, cx))
                    }),
                )
                .child(
                    Button::text(
                        "submit-annotation",
                        zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_SUBMIT),
                        ButtonSize::Compact,
                    )
                    .style(ButtonStyle::Solid)
                    .label(zcv_i18n::t(
                        cx,
                        zcv_i18n::key::editor::ANNOTATION_SUBMIT_TOOLTIP,
                    ))
                    .on_action_click(zcv_actions::SubmitAnnotation, move |_, w, cx| {
                        save.update(cx, |e, cx| e.finish_annotation(true, w, cx))
                    }),
                );
            let owner_cancel = editor.clone();
            let card = shell
                .debug_selector(|| "annotation-draft".into())
                .key_context("AnnotationDraft")
                .on_action(move |_: &zcv_actions::Cancel, window, cx| {
                    owner_cancel.update(cx, |e, cx| e.finish_annotation(false, window, cx));
                })
                .on_action(move |_: &zcv_actions::SubmitAnnotation, window, cx| {
                    owner.update(cx, |e, cx| e.finish_annotation(true, window, cx));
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
            .find(|a| a.id == id)
        else {
            return wrapper.child(shell).into_any_element();
        };
        let key = (path.to_path_buf(), id.to_owned());
        let original = view.annotations.originals.contains(&key);
        let title = annotation_title(a, cx);
        let accent = annotation_color(a, cx);
        let index = block_id.0 as usize;
        let mut bar = card_header_bar(accent, title, header_height, window, cx);
        let button = |label: &'static str, icon: &'static str, op: Operation| {
            let editor = editor.clone();
            let key = key.clone();
            Button::icon((label, index), icon, ButtonSize::Compact)
                .label(label)
                .on_click(move |_, w, cx| {
                    editor.update(cx, |e, cx| e.annotation_operation(key.clone(), op, w, cx))
                })
        };
        let mut menu_items = vec![(
            zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_EDIT),
            Operation::Edit,
        )];
        if a.status != AnnotationStatus::Note {
            menu_items.push((
                zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_MARK_NOTE),
                Operation::Status(AnnotationStatus::Note),
            ));
        }
        let mut actions = div().flex().flex_none().items_center().gap(scale::S2);
        if a.attachment == Attachment::NeedsReview {
            let original_editor = editor.clone();
            let original_key = key.clone();
            actions = actions
                .child(
                    div()
                        .debug_selector(|| "annotation-toggle-original".into())
                        .child(
                            Button::text(
                                ("annotation-original", index),
                                zcv_i18n::t(cx, zcv_i18n::key::editor::ORIGINAL_CODE),
                                ButtonSize::Compact,
                            )
                            .style(ButtonStyle::Ghost)
                            .selected(original)
                            .label(if original {
                                zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_HIDE_ORIGINAL)
                            } else {
                                zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_COMPARE_ORIGINAL)
                            })
                            .on_click(move |_, w, cx| {
                                original_editor.update(cx, |e, cx| {
                                    e.annotation_operation(
                                        original_key.clone(),
                                        Operation::Original,
                                        w,
                                        cx,
                                    )
                                })
                            }),
                        ),
                )
                .child(button(
                    zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_ACCEPT_RESOLVE),
                    "icons/check_double.svg",
                    Operation::Accept,
                ));
        } else if a.status != AnnotationStatus::Resolved {
            actions = actions.child(button(
                zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_MARK_RESOLVED),
                "icons/check.svg",
                Operation::Status(AnnotationStatus::Resolved),
            ));
        }
        if a.status != AnnotationStatus::Pending {
            menu_items.push((
                zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_MARK_PENDING),
                Operation::Status(AnnotationStatus::Pending),
            ));
        }
        menu_items.push((
            zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_DELETE),
            Operation::Delete,
        ));
        let weak = editor.downgrade();
        let target = key.clone();
        let focus = view.focus_handle();
        let more = Button::icon(
            ("annotation-more", index),
            "icons/ellipsis.svg",
            ButtonSize::Compact,
        )
        .label(zcv_i18n::t(cx, zcv_i18n::key::editor::ANNOTATION_MORE))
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
