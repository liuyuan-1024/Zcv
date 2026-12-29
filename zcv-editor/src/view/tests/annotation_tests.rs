use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext};
use zcv_actions::{NextAnnotation, PrevAnnotation, ToggleAllAnnotations};
use zcv_multi_buffer::ExcerptRange;
use zcv_project::{AnnotationStatus, Project};
use zcv_settings::UserSettings;
use zcv_text::{ByteOffset, TextRange};

use super::{test_support::focus_editor, *};
use crate::test_support::{TestWatcher, test_registry};

const ADD: &str = if cfg!(target_os = "macos") {
    "cmd-shift-a"
} else {
    "ctrl-shift-a"
};
const SAVE: &str = if cfg!(target_os = "macos") {
    "cmd-enter"
} else {
    "ctrl-enter"
};

fn setup(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    PathBuf,
    Entity<Project>,
    Entity<LanguageBuffer>,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_keymap::init(cx).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let root = zcv_path::AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    let path = root.join("main.rs");
    std::fs::write(&path, "  first  \nsecond\nthird").unwrap();
    let project = cx.new(|cx| {
        Project::new_with_watcher(vec![root], Arc::new(TestWatcher), test_registry(), cx).unwrap()
    });
    let buffer = project.update(cx, |p, cx| p.open_buffer(&path, cx).unwrap());
    (dir, path, project, buffer)
}

fn bound(b: Entity<LanguageBuffer>, p: Entity<Project>, cx: &mut Context<Editor>) -> Editor {
    let mut e = Editor::for_language_buffer(b, cx);
    e.bind_annotations(p, cx);
    e
}

fn window_bound(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    PathBuf,
    Entity<Project>,
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &mut VisualTestContext,
) {
    let (dir, path, p, b) = setup(cx);
    let (p2, b2) = (p.clone(), b.clone());
    let (editor, vcx) = cx.add_window_view(move |_, cx| bound(b2, p2, cx));
    focus_editor(&editor, vcx);
    vcx.run_until_parked();
    (dir, path, p, b, editor, vcx)
}

fn add_annotation(
    p: &Entity<Project>,
    path: &Path,
    start: usize,
    end: usize,
    body: &str,
    status: Option<AnnotationStatus>,
    cx: &mut TestAppContext,
) -> zcv_project::AnnotationId {
    p.update(cx, |p, cx| {
        let id = p
            .create_annotation(
                path,
                TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap(),
                body.into(),
                cx,
            )
            .unwrap();
        if let Some(status) = status {
            p.set_annotation_status(path, &id, status, cx);
        }
        id
    })
}

fn click_debug(cx: &mut VisualTestContext, id: &'static str) {
    let center = cx.debug_bounds(id).unwrap().center();
    cx.simulate_mouse_move(center, None, Modifiers::default());
    cx.simulate_click(center, Modifiers::default());
    cx.run_until_parked();
}

fn layout_origin_height(
    editor: &Entity<Editor>,
    cx: &VisualTestContext,
) -> (gpui::Point<gpui::Pixels>, gpui::Pixels) {
    cx.read_entity(editor, |e, _| {
        let layout = e.input_layout.as_ref().unwrap();
        (
            layout
                .caret_position_for_offset(MultiBufferOffset::ZERO)
                .unwrap(),
            layout.line_height(),
        )
    })
}

#[gpui::test]
fn keyboard_draft_focus_and_shared_projection(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    let second = cx.new(|cx| bound(b.clone(), p.clone(), cx));
    let project = p.clone();
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, project, cx));
    focus_editor(&editor, cx);

    cx.simulate_keystrokes(ADD);
    cx.run_until_parked();
    cx.update(|w, cx| {
        assert!(!editor.read(cx).focus_handle().is_focused(w));
        assert!(editor.read(cx).display_snapshot(cx).line_count() > 3);
    });
    cx.simulate_keystrokes("escape");
    cx.update(|w, cx| assert!(editor.read(cx).focus_handle().is_focused(w)));

    cx.simulate_keystrokes(ADD);
    cx.run_until_parked();
    cx.simulate_input("核对");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("第二行");
    cx.simulate_keystrokes(SAVE);
    cx.run_until_parked();
    cx.update(|w, cx| {
        assert!(editor.read(cx).focus_handle().is_focused(w));
        let a = p.read(cx).annotations_for_path(&path).next().unwrap();
        assert_eq!(a.body, "核对\n第二行");
        assert_eq!(a.anchor.quote.as_deref(), Some("first"));
        assert_eq!(second.read(cx).annotation_marks(cx).len(), 1);
        assert!(second.read(cx).display_snapshot(cx).line_count() > 3);
    });

    let before = cx.read_entity(&editor, |e, cx| {
        (e.selections(cx), e.scroll_anchor(), e.text(cx))
    });
    cx.dispatch_action(zcv_actions::ToggleAnnotationAtCursor);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.display_snapshot(cx).line_count(), 3);
        assert_eq!(before, (e.selections(cx), e.scroll_anchor(), e.text(cx)));
    });
    assert!(cx.update(|_, cx| second.read(cx).display_snapshot(cx).line_count() > 3));

    cx.dispatch_action(zcv_actions::ToggleAnnotationAtCursor);
    cx.run_until_parked();
    assert!(cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).line_count() > 3));
}

#[gpui::test]
fn gutter_drag_and_dot_toggle(cx: &mut TestAppContext) {
    let (_dir, path, p, _b, editor, cx) = window_bound(cx);
    cx.simulate_mouse_down(
        point(px(16.), px(8.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(px(16.), px(32.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.simulate_input("多行");
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.annotation_draft_lines(cx),
            Some(Line::new(0)..=Line::new(1))
        );
        assert_eq!(e.annotation_range_label(cx).as_deref(), Some("第 1–2 行"));
    });
    cx.simulate_keystrokes(SAVE);
    cx.run_until_parked();
    assert_eq!(
        cx.update(|_, cx| p
            .read(cx)
            .annotations_for_path(&path)
            .next()
            .unwrap()
            .anchor
            .end_line),
        2
    );
    cx.read_entity(&editor, |e, cx| {
        assert!(e.annotation_draft_lines(cx).is_none());
        let marks = e.annotation_marks(cx);
        assert_eq!(marks.len(), 1);
        assert_eq!(
            (marks[0].line, marks[0].end_line),
            (Line::new(0), Line::new(1))
        );
    });

    let (_, height) = layout_origin_height(&editor, cx);
    cx.simulate_click(point(px(14.), height * 0.5), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).line_count()),
        3
    );

    cx.simulate_click(point(px(14.), height * 1.5), Modifiers::default());
    cx.run_until_parked();
    assert!(cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).line_count() > 3));
}

#[gpui::test]
fn excerpt_coordinates_removal_and_draft_line_range(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |m, cx| {
        m.set_excerpts_for_path(vec![ExcerptRange::line_range(b.clone(), 1..2, cx)], cx)
    });
    let editor = cx.new(|cx| {
        let mut e = Editor::for_multi_buffer(combined, cx);
        e.bind_annotations(p.clone(), cx);
        e
    });
    let id = add_annotation(&p, &path, 10, 16, "范围", None, cx);
    cx.read_entity(&editor, |e, cx| {
        let marks = e.annotation_marks(cx);
        assert_eq!(marks.len(), 1);
        assert_eq!(
            marks[0].range,
            MultiBufferOffset::ZERO..MultiBufferOffset::new(6)
        );
        assert!(marks[0].expanded);
    });
    let rows = cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).line_count());
    assert!(p.update(cx, |p, cx| p.delete_annotation(&path, &id, cx)));
    cx.read_entity(&editor, |e, cx| {
        assert!(e.annotation_marks(cx).is_empty());
        assert!(e.display_snapshot(cx).line_count() < rows);
    });

    // 草稿行号使用源行坐标且不包含下一行行首
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |m, cx| {
        m.set_excerpts_for_path(vec![ExcerptRange::line_range(b, 1..3, cx)], cx)
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| {
        let mut e = Editor::for_multi_buffer(combined, cx);
        e.bind_annotations(p, cx);
        e
    });
    focus_editor(&editor, cx);
    editor.update(cx, |e, cx| e.select_byte_range(0..7, cx));
    cx.simulate_keystrokes(ADD);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.annotation_range_label(cx).as_deref(), Some("第 2 行"));
        assert_eq!(
            e.annotation_draft_lines(cx),
            Some(Line::new(0)..=Line::new(0))
        );
    });
    cx.simulate_keystrokes("escape");
    assert!(cx.read_entity(&editor, |e, cx| e.annotation_draft_lines(cx).is_none()));
}

#[gpui::test]
fn navigation_toggle_all_and_scope_filtering(cx: &mut TestAppContext) {
    // 上下跳转自动展开并支持一键收起
    let (_dir, path, p, b) = setup(cx);
    add_annotation(&p, &path, 2, 7, "跳转", Some(AnnotationStatus::Note), cx);
    add_annotation(&p, &path, 17, 22, "跳转", Some(AnnotationStatus::Note), cx);
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);

    cx.dispatch_action(PrevAnnotation);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.selections(cx).primary().head().get(), 17);
        assert!((3..=5).contains(&(e.display_snapshot(cx).line_count() - 3)));
    });
    cx.dispatch_action(NextAnnotation);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.selections(cx).primary().head().get(), 2);
        assert!(e.annotation_marks(cx).iter().all(|m| m.expanded));
    });
    cx.dispatch_action(ToggleAllAnnotations);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.display_snapshot(cx).line_count(), 3);
        assert_eq!(e.text(cx), "  first  \nsecond\nthird");
    });

    // 按选定状态范围（Note / Resolved）跳转
    let (_dir, path, p, b) = setup(cx);
    add_annotation(&p, &path, 2, 7, "pending", None, cx);
    add_annotation(&p, &path, 10, 16, "note", Some(AnnotationStatus::Note), cx);
    add_annotation(
        &p,
        &path,
        17,
        22,
        "resolved",
        Some(AnnotationStatus::Resolved),
        cx,
    );
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);

    editor.update(cx, |e, cx| {
        e.set_annotation_navigation_scope(Some(AnnotationNavigationScope::Note), cx)
    });
    cx.dispatch_action(NextAnnotation);
    cx.run_until_parked();
    assert_eq!(
        editor.read_with(cx, |e, cx| e.selections(cx).primary().head().get()),
        10
    );
    cx.dispatch_action(PrevAnnotation);
    cx.run_until_parked();
    assert_eq!(
        editor.read_with(cx, |e, cx| e.selections(cx).primary().head().get()),
        10
    );
    editor.update(cx, |e, cx| {
        e.set_annotation_navigation_scope(Some(AnnotationNavigationScope::Resolved), cx)
    });
    cx.dispatch_action(NextAnnotation);
    cx.run_until_parked();
    assert_eq!(
        editor.read_with(cx, |e, cx| e.selections(cx).primary().head().get()),
        17
    );
}

#[gpui::test]
fn gutter_tooltip_and_draft_follow_text_geometry(cx: &mut TestAppContext) {
    let (_dir, _path, _p, _b, editor, cx) = window_bound(cx);
    let (origin, height) = layout_origin_height(&editor, cx);
    let button = point(px(16.), origin.y + height / 2.);
    cx.simulate_mouse_move(point(px(45.), button.y), None, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(button, None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert!(cx.debug_bounds("tooltip-view").is_some());

    cx.simulate_click(button, Modifiers::default());
    cx.run_until_parked();
    let draft = cx.debug_bounds("annotation-draft").unwrap();
    let (width, s12, s2, outer_py, inner_py, gap, ui_line, button_line) = cx.update(|w, cx| {
        (
            w.viewport_size().width,
            zcv_theme::scale::to_pixels(zcv_theme::scale::S12, w),
            zcv_theme::scale::to_pixels(zcv_theme::scale::S2, w),
            zcv_theme::scale::to_pixels(zcv_theme::scale::S4, w),
            zcv_theme::scale::to_pixels(zcv_theme::scale::S6, w),
            zcv_theme::scale::to_pixels(zcv_theme::scale::S4, w),
            typography_for_window(w, cx).ui_line(),
            zcv_theme::typography::ui_line_at(w.rem_size(), cx),
        )
    });
    let max_card_width = (width - origin.x - crate::scrollbar::SCROLLBAR_WIDTH - s12).min(px(720.));
    let header_height = ui_line.max(button_line) + s2 * 2.;
    let expected_height = px(2.) + inner_py * 2. + header_height * 2. + gap * 2. + ui_line * 2.;
    assert!((draft.left() - origin.x).abs() < px(1.));
    assert!(draft.size.width <= max_card_width + px(1.));
    assert!((draft.top() - origin.y - height - outer_py).abs() < px(1.));
    assert!((draft.size.height - expected_height).abs() < px(1.));

    cx.simulate_keystrokes("enter enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("annotation-draft").unwrap().size.height > draft.size.height);
}

#[gpui::test]
fn long_draft_wraps_grows_and_scrolls_inside_card(cx: &mut TestAppContext) {
    let (_dir, _path, p, b) = setup(cx);
    b.update(cx, |buffer, cx| {
        buffer
            .edit(
                [zcv_text::Edit::insert(buffer.len_bytes(), "\nmore".repeat(200)).unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.simulate_keystrokes(ADD);
    cx.run_until_parked();

    let input = cx.read_entity(&editor, |e, _| e.annotations.input().unwrap().clone());
    let initial = cx.debug_bounds("annotation-draft").unwrap();
    cx.simulate_input(&"这是一段连续的标注内容。".repeat(250));
    cx.run_until_parked();
    let expanded = cx.debug_bounds("annotation-draft").unwrap();
    let ui_line = cx.update(|w, cx| typography_for_window(w, cx).ui_line());
    assert!(expanded.size.height > initial.size.height);
    assert!(expanded.size.height <= initial.size.height + ui_line * 2. + px(1.));

    let bottom = cx.read_entity(&input, |e, cx| {
        assert!(e.display_snapshot(cx).line_count() > 4);
        assert!(e.max_scroll_top() > px(0.));
        assert!((e.scroll_top() - e.max_scroll_top()).abs() < px(1.));
        e.scroll_top()
    });
    let position = cx.read_entity(&input, |e, _| e.last_bounds.unwrap().center());
    cx.simulate_mouse_move(position, None, Modifiers::default());
    for dy in [60., -30.] {
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        });
        cx.run_until_parked();
    }
    cx.read_entity(&input, |e, _| {
        assert!((e.scroll_top() - bottom + px(30.)).abs() < px(1.))
    });
    cx.read_entity(&editor, |e, _| {
        assert!(e.max_scroll_top() > px(0.) && e.scroll_top() == px(0.));
    });

    // 边界滚轮不穿透到主编辑器
    input.update(cx, |e, cx| e.scroll_to(e.max_scroll_top(), cx));
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-80.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(cx.read_entity(&editor, |e, _| e.scroll_top()), px(0.));

    // 拖拽滚动条滑块可滚动自动高度输入框
    let (bounds, before_drag, max_scroll) = cx.read_entity(&input, |e, _| {
        (e.last_bounds.unwrap(), e.scroll_top(), e.max_scroll_top())
    });
    let (width, inset) = cx.update(|w, _| {
        (
            zcv_theme::scale::to_pixels(zcv_theme::scale::S6, w),
            zcv_theme::scale::to_pixels(zcv_theme::scale::S2, w),
        )
    });
    let (thumb_len, thumb_pos, _) =
        zcv_ui::thumb_geometry(bounds.size.height - inset * 2., max_scroll, before_drag).unwrap();
    let thumb = point(
        bounds.right() - inset - width / 2.,
        bounds.top() + inset + thumb_pos + thumb_len / 2.,
    );
    cx.simulate_mouse_move(thumb, None, Modifiers::default());
    cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(thumb.x, thumb.y - px(30.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(thumb.x, thumb.y - px(30.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(cx.read_entity(&input, |e, _| e.scroll_top()) < before_drag);
}

#[gpui::test]
fn saved_card_reflow_menu_edit_and_double_click_edit(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    add_annotation(&p, &path, 2, 7, &"review this ".repeat(15), None, cx);
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.dispatch_action(NextAnnotation);
    cx.run_until_parked();

    let wide = cx.debug_bounds("annotation-card").unwrap();
    cx.simulate_resize(gpui::size(px(330.), px(700.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("annotation-card").unwrap().size.height > wide.size.height);

    click_debug(cx, "annotation-more");
    click_debug(cx, "context-menu-item-0");
    assert!(cx.read_entity(&editor, |e, _| e.annotations.input().is_some()));

    // 双击正文进入编辑态
    let (_dir, path, p, b) = setup(cx);
    add_annotation(&p, &path, 2, 7, "双击编辑", None, cx);
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.dispatch_action(NextAnnotation);
    cx.run_until_parked();
    let body = cx.debug_bounds("annotation-card-body").unwrap().center();
    cx.simulate_mouse_move(body, None, Modifiers::default());
    cx.simulate_event(gpui::MouseDownEvent {
        position: body,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        let input = editor.read(cx).annotations.input().unwrap();
        assert_eq!(input.read(cx).text(cx), "双击编辑");
        assert!(input.read(cx).focus_handle().is_focused(w));
    });
}

#[gpui::test]
fn gutter_hover_cancel_and_workspace_escape_behavior(cx: &mut TestAppContext) {
    // 行号槽悬停追踪单行 & Cancel 取消拖拽
    let (_dir, _path, _p, _b, editor, cx) = window_bound(cx);
    let (_, height) = layout_origin_height(&editor, cx);
    for (factor, expected) in [
        (0.5, Some(DisplayRow::new(0))),
        (1.5, Some(DisplayRow::new(1))),
        (10., None),
    ] {
        cx.simulate_mouse_move(point(px(14.), height * factor), None, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            cx.read_entity(&editor, |e, _| e.gutter_hovered_row),
            expected
        );
    }

    editor.update(cx, |e, _| e.begin_annotation_drag(Line::new(1)));
    assert_eq!(
        editor.read_with(cx, |e, _| e.annotation_drag()),
        Some(Line::new(1))
    );
    cx.dispatch_action(zcv_actions::Cancel);
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |e, _| e.annotation_drag()), None);

    // Workspace 键上下文下 Escape 仍可取消草稿并还原焦点
    struct WorkspaceHost {
        editor: Entity<Editor>,
    }
    impl Render for WorkspaceHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .key_context("Workspace")
                .child(self.editor.clone())
        }
    }
    let (_dir, _path, p, b) = setup(cx);
    let editor = cx.new(|cx| bound(b, p, cx));
    let host_editor = editor.clone();
    let (_, cx) = cx.add_window_view(move |_, _| WorkspaceHost {
        editor: host_editor,
    });
    focus_editor(&editor, cx);
    cx.simulate_keystrokes(ADD);
    cx.run_until_parked();
    cx.update(|w, cx| {
        assert!(editor.read(cx).has_annotation_draft());
        assert!(!editor.read(cx).focus_handle().is_focused(w));
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|w, cx| {
        assert!(!editor.read(cx).has_annotation_draft());
        assert!(editor.read(cx).focus_handle().is_focused(w));
    });
}

#[gpui::test]
fn draft_switches_when_clean_and_warns_when_dirty(cx: &mut TestAppContext) {
    let (_dir, _path, p, b) = setup(cx);
    let errors = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let captured = errors.clone();
    let (editor, cx) = cx.add_window_view(move |_, cx| {
        cx.subscribe(&p, move |_, _, event, _| {
            if let zcv_project::ProjectEvent::AnnotationError(msg) = event {
                captured.lock().unwrap().push(msg.clone());
            }
        })
        .detach();
        bound(b, p, cx)
    });
    focus_editor(&editor, cx);
    cx.run_until_parked();
    let (_, height) = layout_origin_height(&editor, cx);

    cx.simulate_click(point(px(14.), height * 2.5), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.annotation_range_label(cx))
            .as_deref(),
        Some("第 3 行")
    );

    cx.simulate_click(point(px(14.), height * 0.5), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.annotation_range_label(cx))
            .as_deref(),
        Some("第 1 行")
    );
    assert!(errors.lock().unwrap().is_empty());

    cx.simulate_input("草稿内容");
    cx.run_until_parked();
    let second_line_y = cx.read_entity(&editor, |e, _| {
        e.input_layout
            .as_ref()
            .unwrap()
            .caret_position_for_offset(MultiBufferOffset::new(10))
            .unwrap()
            .y
            + height * 0.5
    });
    cx.simulate_click(point(px(14.), second_line_y), Modifiers::default());
    cx.run_until_parked();
    cx.update(|w, cx| {
        let e = editor.read(cx);
        assert_eq!(e.annotation_range_label(cx).as_deref(), Some("第 1 行"));
        let input = e.annotations.input().unwrap();
        assert_eq!(input.read(cx).text(cx), "草稿内容");
        assert!(input.read(cx).focus_handle().is_focused(w));
    });
    assert_eq!(
        errors.lock().unwrap().as_slice(),
        ["请先提交或取消当前编辑中的标注"]
    );
}

#[gpui::test]
fn gutter_add_button_visibility_during_drag_draft_and_soft_wrap(cx: &mut TestAppContext) {
    let (_dir, _path, _p, _b, editor, cx) = window_bound(cx);
    let (origin, height) = layout_origin_height(&editor, cx);
    let slot_x = px(14.);
    let line0 = point(slot_x, origin.y + height * 0.5);
    let line1 = point(slot_x, origin.y + height * 1.5);

    cx.simulate_mouse_move(line0, None, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("gutter-add-annotation").is_some());

    cx.simulate_mouse_down(line0, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(line1, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("gutter-add-annotation").is_none());

    cx.simulate_mouse_up(line1, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(line1, None, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("annotation-draft").is_some());
    assert!(cx.debug_bounds("gutter-add-annotation").is_none());

    let line2_y = cx.read_entity(&editor, |e, cx| {
        let start = e.text_snapshot(cx).line_start_byte(Line::new(2)).unwrap();
        e.input_layout
            .as_ref()
            .unwrap()
            .caret_position_for_offset(start)
            .unwrap()
            .y
    });
    cx.simulate_mouse_move(
        point(slot_x, line2_y + height * 0.5),
        None,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("gutter-add-annotation").is_some());

    // 软换行视觉行跟随
    let (_dir, _path, p, b) = setup(cx);
    b.update(cx, |buffer, cx| {
        let end = buffer.text_snapshot().len_bytes();
        buffer
            .edit(
                [zcv_text::Edit::replace(
                    TextRange::new(ByteOffset::ZERO, end).unwrap(),
                    "wrapped_segment ".repeat(40),
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| {
        let mut e = bound(b, p, cx);
        e.soft_wrap_override = Some(SoftWrap::EditorWidth);
        e
    });
    focus_editor(&editor, cx);
    cx.run_until_parked();
    cx.refresh().unwrap();
    let (origin, height) = layout_origin_height(&editor, cx);
    assert!(cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).line_count()) >= 2);

    let second_row = point(px(14.), origin.y + height * 1.5);
    cx.simulate_mouse_move(second_row, None, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    let add_bounds = cx.debug_bounds("gutter-add-annotation").unwrap();
    assert!((add_bounds.center().y - (origin.y + height * 1.5)).abs() < px(1.));

    cx.simulate_click(second_row, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("annotation-draft").is_some());
    assert_eq!(
        editor.read_with(cx, |e, cx| e.annotation_draft_lines(cx)),
        Some(Line::new(0)..=Line::new(0))
    );
}

#[gpui::test]
fn pending_annotations_expand_by_default_and_follow_status_changes(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    add_annotation(&p, &path, 2, 7, "待处理", None, cx);
    add_annotation(&p, &path, 10, 16, "笔记", Some(AnnotationStatus::Note), cx);
    add_annotation(
        &p,
        &path,
        17,
        22,
        "已解决",
        Some(AnnotationStatus::Resolved),
        cx,
    );
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.run_until_parked();

    let expanded_on = |line: usize, cx: &mut VisualTestContext| {
        editor.read_with(cx, |e, cx| {
            e.annotation_marks(cx)
                .into_iter()
                .find(|m| m.line == Line::new(line))
                .unwrap()
                .expanded
        })
    };
    assert!(expanded_on(0, cx));
    assert!(!expanded_on(1, cx));
    assert!(!expanded_on(2, cx));

    editor.update(cx, |e, cx| {
        e.toggle_line_annotations(Line::new(0), cx);
        e.sync_annotations(cx);
    });
    cx.run_until_parked();
    assert!(!expanded_on(0, cx));

    editor.update(cx, |e, cx| e.toggle_line_annotations(Line::new(0), cx));
    cx.run_until_parked();
    assert!(expanded_on(0, cx));
    click_debug(cx, "annotation-more");
    click_debug(cx, "context-menu-item-1");
    assert!(!expanded_on(0, cx));

    editor.update(cx, |e, cx| e.toggle_line_annotations(Line::new(0), cx));
    cx.run_until_parked();
    click_debug(cx, "annotation-more");
    click_debug(cx, "context-menu-item-1");
    assert!(expanded_on(0, cx));
}

#[gpui::test]
fn navigation_steps_from_inside_or_indented_line_and_matches_nested_mark(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    add_annotation(&p, &path, 0, 22, "outer", None, cx);
    add_annotation(&p, &path, 2, 7, "inner", None, cx);
    add_annotation(&p, &path, 10, 16, "second", None, cx);
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);

    editor.update(cx, |e, cx| {
        e.select_byte_range(2..2, cx);
        assert_eq!(
            e.annotation_position_in_scope(AnnotationNavigationScope::All, cx),
            (Some(1), 3)
        );
        assert!(e.navigate_annotation_in_scope(true, AnnotationNavigationScope::All, cx));
        assert_eq!(e.selections(cx).primary().head().get(), 10);
        assert_eq!(
            e.annotation_position_in_scope(AnnotationNavigationScope::All, cx),
            (Some(2), 3)
        );

        e.select_byte_range(13..13, cx);
        assert_eq!(
            e.annotation_position_in_scope(AnnotationNavigationScope::All, cx),
            (Some(2), 3)
        );
        assert!(e.navigate_annotation_in_scope(false, AnnotationNavigationScope::All, cx));
        assert_eq!(e.selections(cx).primary().head().get(), 2);

        e.select_byte_range(13..13, cx);
        assert!(e.navigate_annotation_in_scope(true, AnnotationNavigationScope::All, cx));
        assert_eq!(e.selections(cx).primary().head().get(), 0);
    });

    let (_dir2, path2, p2, b2) = setup(cx);
    add_annotation(&p2, &path2, 2, 7, "first", None, cx);
    add_annotation(&p2, &path2, 10, 16, "second", None, cx);
    let editor2 = cx.new(|cx| bound(b2, p2, cx));
    editor2.update(cx, |e, cx| {
        e.select_byte_range(0..0, cx);
        assert_eq!(
            e.annotation_position_in_scope(AnnotationNavigationScope::All, cx),
            (Some(0), 2)
        );
        assert!(e.navigate_annotation_in_scope(true, AnnotationNavigationScope::All, cx));
        assert_eq!(e.selections(cx).primary().head().get(), 10);
    });
}

#[gpui::test]
fn needs_review_card_exposes_inline_original_code_toggle(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    add_annotation(&p, &path, 2, 7, "待核对改动", None, cx);
    let buffer = b.clone();
    let (_editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    cx.run_until_parked();

    buffer.update(cx, |b, cx| {
        b.edit(
            [zcv_text::Edit::insert(ByteOffset::new(3), "x").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    cx.refresh().unwrap();

    let initial_card = cx.debug_bounds("annotation-card").unwrap();
    assert!(cx.debug_bounds("annotation-original-quote").is_none());

    click_debug(cx, "annotation-toggle-original");
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("annotation-original-quote").is_some());
    assert!(cx.debug_bounds("annotation-card").unwrap().size.height > initial_card.size.height);

    click_debug(cx, "annotation-toggle-original");
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("annotation-original-quote").is_none());
}
