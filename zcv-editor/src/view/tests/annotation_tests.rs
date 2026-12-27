use super::*;
use crate::test_support::{TestWatcher, test_registry};
use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, TestAppContext};
use test_support::focus_editor;
use zcv_project::Project;
use zcv_settings::UserSettings;
use zcv_text::{ByteOffset, TextRange};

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
    cx.update(|_, cx| {
        assert!(second.read(cx).display_snapshot(cx).line_count() > 3);
    });
    cx.dispatch_action(zcv_actions::ToggleAnnotationAtCursor);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert!(e.display_snapshot(cx).line_count() > 3)
    });
}
#[gpui::test]
fn gutter_drag_and_dot_toggle(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    let project = p.clone();
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, project, cx));
    focus_editor(&editor, cx);
    cx.run_until_parked();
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
    cx.update(|_, cx| {
        assert_eq!(
            p.read(cx)
                .annotations_for_path(&path)
                .next()
                .unwrap()
                .anchor
                .end_line,
            2
        )
    });
    cx.read_entity(&editor, |e, cx| {
        assert!(e.annotation_draft_lines(cx).is_none());
        let marks = e.annotation_marks(cx);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].line, Line::new(0));
        assert_eq!(marks[0].end_line, Line::new(1));
    });
    let line_height = cx.read_entity(&editor, |e, _| {
        e.input_layout.as_ref().unwrap().line_height()
    });
    // 点击首行收起，再点击第二行（多行胶囊覆盖范围）重新展开。
    cx.simulate_click(point(px(14.), line_height * 0.5), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.display_snapshot(cx).line_count(), 3)
    });
    cx.simulate_click(point(px(14.), line_height * 1.5), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert!(e.display_snapshot(cx).line_count() > 3)
    });
}

#[gpui::test]
fn excerpt_uses_source_coordinates_and_tracks_removal(cx: &mut TestAppContext) {
    use zcv_multi_buffer::ExcerptRange;
    let (_dir, path, p, b) = setup(cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |multi, cx| {
        multi.set_excerpts_for_path(vec![ExcerptRange::line_range(b.clone(), 1..2, cx)], cx)
    });
    let editor = cx.new(|cx| {
        let mut e = Editor::for_multi_buffer(combined, cx);
        e.bind_annotations(p.clone(), cx);
        e
    });
    let id = p.update(cx, |p, cx| {
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(10), ByteOffset::new(16)).unwrap(),
            "范围".into(),
            cx,
        )
        .unwrap()
    });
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
    p.update(cx, |p, cx| assert!(p.delete_annotation(&path, &id, cx)));
    cx.read_entity(&editor, |e, cx| {
        assert!(e.annotation_marks(cx).is_empty());
        assert!(e.display_snapshot(cx).line_count() < rows);
    });
}

#[gpui::test]
fn navigation_expands_last_line_and_toggle_all_preserves_text(cx: &mut TestAppContext) {
    use zcv_actions::{NextAnnotation, PrevAnnotation, ToggleAllAnnotations};
    let (_dir, path, p, b) = setup(cx);
    p.update(cx, |p, cx| {
        for (start, end) in [(2, 7), (17, 22)] {
            let id = p
                .create_annotation(
                    &path,
                    TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap(),
                    "跳转".into(),
                    cx,
                )
                .unwrap();
            p.set_annotation_status(&path, &id, zcv_project::AnnotationStatus::Note, cx);
        }
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.dispatch_action(PrevAnnotation);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.selections(cx).primary().head().get(), 17);
        let card_rows = e.display_snapshot(cx).line_count() - 3;
        assert!((3..=5).contains(&card_rows), "card_rows={card_rows}");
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
}

#[gpui::test]
fn gutter_tooltip_and_draft_follow_text_geometry(cx: &mut TestAppContext) {
    let (_dir, _path, p, b) = setup(cx);
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.run_until_parked();
    let (origin, height) = cx.read_entity(&editor, |e, _| {
        let layout = e.input_layout.as_ref().unwrap();
        (
            layout
                .caret_position_for_offset(MultiBufferOffset::ZERO)
                .unwrap(),
            layout.line_height(),
        )
    });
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
    // GPUI 将元素边界对齐设备像素，字形原点仍可含小数。
    let (width, s12, s2, outer_py, inner_py, gap, ui_line, button_line) =
        cx.update(|window, cx| {
            (
                window.viewport_size().width,
                zcv_theme::scale::to_pixels(zcv_theme::scale::S12, window),
                zcv_theme::scale::to_pixels(zcv_theme::scale::S2, window),
                zcv_theme::scale::to_pixels(zcv_theme::scale::S4, window),
                zcv_theme::scale::to_pixels(zcv_theme::scale::S6, window),
                zcv_theme::scale::to_pixels(zcv_theme::scale::S4, window),
                typography_for_window(window, cx).ui_line(),
                zcv_theme::typography::ui_line_at(window.rem_size(), cx),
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
fn draft_uses_source_lines_and_excludes_the_next_line_start(cx: &mut TestAppContext) {
    use zcv_multi_buffer::ExcerptRange;
    let (_dir, _path, p, b) = setup(cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |multi, cx| {
        multi.set_excerpts_for_path(vec![ExcerptRange::line_range(b.clone(), 1..3, cx)], cx)
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| {
        let mut editor = Editor::for_multi_buffer(combined, cx);
        editor.bind_annotations(p, cx);
        editor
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
    cx.read_entity(&editor, |e, cx| {
        assert!(e.annotation_draft_lines(cx).is_none())
    });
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
    let ui_line = cx.update(|window, cx| typography_for_window(window, cx).ui_line());
    assert!(expanded.size.height > initial.size.height);
    assert!(expanded.size.height <= initial.size.height + ui_line * 2. + px(1.));
    let bottom = cx.read_entity(&input, |e, cx| {
        assert!(e.display_snapshot(cx).line_count() > 4);
        assert!(e.max_scroll_top() > px(0.));
        assert!(
            (e.scroll_top() - e.max_scroll_top()).abs() < px(1.),
            "光标应跟随输入移动"
        );
        e.scroll_top()
    });
    let position = cx.read_entity(&input, |e, _| e.last_bounds.unwrap().center());
    cx.simulate_mouse_move(position, None, Modifiers::default());
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(60.))),
        ..Default::default()
    });
    cx.run_until_parked();
    cx.read_entity(&input, |e, _| {
        assert!(e.scroll_top() < bottom, "输入框应响应滚轮")
    });
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-30.))),
        ..Default::default()
    });
    cx.run_until_parked();
    cx.read_entity(&input, |e, _| {
        assert!((e.scroll_top() - bottom + px(30.)).abs() < px(1.))
    });
    cx.read_entity(&editor, |e, _| {
        assert!(e.max_scroll_top() > px(0.));
        assert_eq!(e.scroll_top(), px(0.));
    });
    // 滚到最底部后再继续向下滚轮，AutoHeight 仍应拦截垂直滚动避免穿透主编辑器。
    input.update(cx, |e, cx| e.scroll_to(e.max_scroll_top(), cx));
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(-80.))),
        ..Default::default()
    });
    cx.run_until_parked();
    cx.read_entity(&editor, |e, _| {
        assert_eq!(e.scroll_top(), px(0.), "边界滚动不应穿透到主编辑器");
    });
    let (input_bounds, before_drag, max_scroll) = cx.read_entity(&input, |e, _| {
        (e.last_bounds.unwrap(), e.scroll_top(), e.max_scroll_top())
    });
    let (width, inset) = cx.update(|window, _| {
        (
            zcv_theme::scale::to_pixels(zcv_theme::scale::S6, window),
            zcv_theme::scale::to_pixels(zcv_theme::scale::S2, window),
        )
    });
    let track_length = input_bounds.size.height - inset * 2.;
    let (thumb_length, thumb_pos, _) =
        zcv_ui::thumb_geometry(track_length, max_scroll, before_drag).unwrap();
    let thumb_center = point(
        input_bounds.right() - inset - width / 2.,
        input_bounds.top() + inset + thumb_pos + thumb_length / 2.,
    );
    cx.simulate_mouse_move(thumb_center, None, Modifiers::default());
    cx.simulate_mouse_down(thumb_center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(thumb_center.x, thumb_center.y - px(30.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(thumb_center.x, thumb_center.y - px(30.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&input, |e, _| {
        assert!(
            e.scroll_top() < before_drag,
            "拖拽统一滚动条滑块应滚动自动高度输入框"
        );
    });
}

#[gpui::test]
fn saved_card_reflows_and_menu_edits_annotation(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    p.update(cx, |p, cx| {
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(2), ByteOffset::new(7)).unwrap(),
            "review this ".repeat(15),
            cx,
        )
        .unwrap();
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.dispatch_action(zcv_actions::NextAnnotation);
    cx.run_until_parked();
    let wide = cx.debug_bounds("annotation-card").unwrap();
    cx.simulate_resize(gpui::size(px(330.), px(700.)));
    cx.run_until_parked();
    let narrow = cx.debug_bounds("annotation-card").unwrap();
    assert!(narrow.size.height > wide.size.height, "{wide:?} {narrow:?}");
    let more = cx.debug_bounds("annotation-more").unwrap().center();
    cx.simulate_mouse_move(more, None, Modifiers::default());
    cx.simulate_click(more, Modifiers::default());
    cx.run_until_parked();
    let edit = cx.debug_bounds("context-menu-item-0").unwrap().center();
    cx.simulate_mouse_move(edit, None, Modifiers::default());
    cx.simulate_click(edit, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, _| assert!(e.annotations.input().is_some()));
}

#[gpui::test]
fn gutter_hover_tracks_single_hovered_line(cx: &mut TestAppContext) {
    let (_dir, _path, p, b) = setup(cx);
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.run_until_parked();
    let height = cx.read_entity(&editor, |e, _| {
        e.input_layout.as_ref().unwrap().line_height()
    });
    cx.simulate_mouse_move(point(px(14.), height * 0.5), None, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, _| {
        assert_eq!(e.gutter_hovered_row, Some(DisplayRow::new(0)));
    });
    cx.simulate_mouse_move(point(px(14.), height * 1.5), None, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, _| {
        assert_eq!(e.gutter_hovered_row, Some(DisplayRow::new(1)));
    });
    cx.simulate_mouse_move(point(px(14.), height * 10.), None, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, _| {
        assert_eq!(e.gutter_hovered_row, None);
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
    let height = cx.read_entity(&editor, |e, _| {
        e.input_layout.as_ref().unwrap().line_height()
    });
    // 打开第 3 行空草稿，再点击第 1 行（未被草稿卡片推移）直接无缝切换。
    cx.simulate_click(point(px(14.), height * 2.5), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.annotation_range_label(cx).as_deref(), Some("第 3 行"));
    });
    cx.simulate_click(point(px(14.), height * 0.5), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.annotation_range_label(cx).as_deref(), Some("第 1 行"));
    });
    assert!(errors.lock().unwrap().is_empty());
    // 输入内容变为脏草稿后，点击第 2 行应保留原草稿、保持焦点并报错提示。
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
    cx.update(|window, cx| {
        let e = editor.read(cx);
        assert_eq!(e.annotation_range_label(cx).as_deref(), Some("第 1 行"));
        assert_eq!(e.annotations.input().unwrap().read(cx).text(cx), "草稿内容");
        assert!(
            e.annotations
                .input()
                .unwrap()
                .read(cx)
                .focus_handle()
                .is_focused(window)
        );
    });
    assert_eq!(
        errors.lock().unwrap().as_slice(),
        ["请先提交或取消当前编辑中的标注"]
    );
}

#[gpui::test]
fn double_clicking_saved_card_body_enters_edit_mode(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    p.update(cx, |p, cx| {
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(2), ByteOffset::new(7)).unwrap(),
            "双击编辑".into(),
            cx,
        )
        .unwrap();
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.dispatch_action(zcv_actions::NextAnnotation);
    cx.run_until_parked();
    let body_center = cx.debug_bounds("annotation-card-body").unwrap().center();
    cx.simulate_mouse_move(body_center, None, Modifiers::default());
    cx.simulate_event(gpui::MouseDownEvent {
        position: body_center,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let input = editor
            .read(cx)
            .annotations
            .input()
            .expect("双击正文应进入编辑态");
        assert_eq!(input.read(cx).text(cx), "双击编辑");
        assert!(input.read(cx).focus_handle().is_focused(window));
    });
}

#[gpui::test]
fn escape_cancels_draft_under_workspace_cancel_binding(cx: &mut TestAppContext) {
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
    let editor_for_host = editor.clone();
    let (_, cx) = cx.add_window_view(move |_, _| WorkspaceHost {
        editor: editor_for_host,
    });
    focus_editor(&editor, cx);
    cx.simulate_keystrokes(ADD);
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(editor.read(cx).has_annotation_draft());
        assert!(!editor.read(cx).focus_handle().is_focused(window));
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(!editor.read(cx).has_annotation_draft());
        assert!(editor.read(cx).focus_handle().is_focused(window));
    });
}

#[gpui::test]
fn cancel_clears_active_annotation_drag(cx: &mut TestAppContext) {
    let (_dir, _path, p, b) = setup(cx);
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    editor.update(cx, |e, _| e.begin_annotation_drag(Line::new(1)));
    assert_eq!(
        editor.read_with(cx, |e, _| e.annotation_drag()),
        Some(Line::new(1))
    );
    cx.dispatch_action(zcv_actions::Cancel);
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |e, _| e.annotation_drag()), None);
}

#[gpui::test]
fn gutter_add_button_hides_during_drag_and_on_draft_lines(cx: &mut TestAppContext) {
    let (_dir, _path, p, b) = setup(cx);
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.run_until_parked();
    let (origin, height) = cx.read_entity(&editor, |e, _| {
        let layout = e.input_layout.as_ref().unwrap();
        (
            layout
                .caret_position_for_offset(MultiBufferOffset::ZERO)
                .unwrap(),
            layout.line_height(),
        )
    });
    let slot_x = px(14.);
    let line0 = point(slot_x, origin.y + height * 0.5);
    let line1 = point(slot_x, origin.y + height * 1.5);

    // 悬停未标注行时应显示“+”按钮。
    cx.simulate_mouse_move(line0, None, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(
        cx.debug_bounds("gutter-add-annotation").is_some(),
        "悬停未标注行时应显示添加标注按钮"
    );

    // 按下开始拖拽至第二行：预览标注条存在期间不得显示“+”按钮。
    cx.simulate_mouse_down(line0, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(line1, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(
        cx.debug_bounds("gutter-add-annotation").is_none(),
        "拖拽预览标注条期间不得叠画添加标注按钮"
    );

    // 释放打开新建标注草稿：悬停草稿覆盖行不得显示“+”按钮，悬停未覆盖行仍正常显示。
    cx.simulate_mouse_up(line1, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(line1, None, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("annotation-draft").is_some());
    assert!(
        cx.debug_bounds("gutter-add-annotation").is_none(),
        "新建草稿覆盖的行不得叠画添加标注按钮"
    );

    // 草稿卡片插在第 2 行下方，用布局读取第 3 行真实屏幕位置。
    let line2_y = cx.read_entity(&editor, |e, cx| {
        let line_start = e.text_snapshot(cx).line_start_byte(Line::new(2)).unwrap();
        let layout = e.input_layout.as_ref().unwrap();
        layout.caret_position_for_offset(line_start).unwrap().y
    });
    let uncovered = point(slot_x, line2_y + height * 0.5);
    cx.simulate_mouse_move(uncovered, None, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(
        cx.debug_bounds("gutter-add-annotation").is_some(),
        "悬停草稿未覆盖的其他行仍应显示添加标注按钮"
    );
}

#[gpui::test]
fn gutter_add_button_follows_wrapped_visual_rows(cx: &mut TestAppContext) {
    let (_dir, _path, p, b) = setup(cx);
    b.update(cx, |buffer, cx| {
        let end = buffer.text_snapshot().len_bytes();
        let long_line = "wrapped_segment ".repeat(40);
        buffer
            .edit(
                [zcv_text::Edit::replace(
                    TextRange::new(ByteOffset::ZERO, end).unwrap(),
                    long_line,
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| {
        let mut editor = bound(b, p, cx);
        editor.soft_wrap_override = Some(SoftWrap::EditorWidth);
        editor
    });
    focus_editor(&editor, cx);
    cx.run_until_parked();
    cx.refresh().unwrap();

    let (origin, height, line_count) = cx.read_entity(&editor, |e, cx| {
        let layout = e.input_layout.as_ref().unwrap();
        (
            layout
                .caret_position_for_offset(MultiBufferOffset::ZERO)
                .unwrap(),
            layout.line_height(),
            e.display_snapshot(cx).line_count(),
        )
    });
    assert!(line_count >= 2, "软换行测试应将单行折成至少两行视觉行");

    let second_visual_row = point(px(14.), origin.y + height * 1.5);
    cx.simulate_mouse_move(second_visual_row, None, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    let add_bounds = cx
        .debug_bounds("gutter-add-annotation")
        .expect("悬停软换行第 2 个视觉行时应显示添加标注按钮");
    let expected_center_y = origin.y + height * 1.5;
    assert!(
        (add_bounds.center().y - expected_center_y).abs() < px(1.),
        "添加标注按钮应垂直对齐第 2 个视觉行，实际 {add_bounds:?}，期望中心 y={expected_center_y:?}"
    );

    cx.simulate_click(second_visual_row, Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(
        cx.debug_bounds("annotation-draft").is_some(),
        "点击软换行第 2 个视觉行的添加标注按钮应打开草稿"
    );
    assert_eq!(
        editor.read_with(cx, |e, cx| e.annotation_draft_lines(cx)),
        Some(Line::new(0)..=Line::new(0))
    );
}

#[gpui::test]
fn pending_annotations_expand_by_default_and_follow_status_changes(cx: &mut TestAppContext) {
    use zcv_project::AnnotationStatus;
    let (_dir, path, p, b) = setup(cx);
    p.update(cx, |p, cx| {
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(2), ByteOffset::new(7)).unwrap(),
            "待处理".into(),
            cx,
        )
        .unwrap();
        let note = p
            .create_annotation(
                &path,
                TextRange::new(ByteOffset::new(10), ByteOffset::new(16)).unwrap(),
                "笔记".into(),
                cx,
            )
            .unwrap();
        let resolved = p
            .create_annotation(
                &path,
                TextRange::new(ByteOffset::new(17), ByteOffset::new(22)).unwrap(),
                "已解决".into(),
                cx,
            )
            .unwrap();
        p.set_annotation_status(&path, &note, AnnotationStatus::Note, cx);
        p.set_annotation_status(&path, &resolved, AnnotationStatus::Resolved, cx);
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.run_until_parked();
    let expanded_on = |editor: &Entity<Editor>, line: usize, cx: &mut gpui::VisualTestContext| {
        editor.read_with(cx, |e, cx| {
            e.annotation_marks(cx)
                .into_iter()
                .find(|m| m.line == Line::new(line))
                .unwrap()
                .expanded
        })
    };
    assert!(expanded_on(&editor, 0, cx), "Pending 标注应默认展开");
    assert!(!expanded_on(&editor, 1, cx), "Note 标注应默认折叠");
    assert!(!expanded_on(&editor, 2, cx), "Resolved 标注应默认折叠");

    // 手动收起 Pending 后，再次同步仍保持收起。
    editor.update(cx, |e, cx| {
        e.toggle_line_annotations(Line::new(0), cx);
        e.sync_annotations(cx);
    });
    cx.run_until_parked();
    assert!(
        !expanded_on(&editor, 0, cx),
        "手动收起的 Pending 应保持收起"
    );

    // 重新显式展开 Pending，然后通过卡片菜单切换为 Note，应清除覆盖并自动折叠。
    editor.update(cx, |e, cx| e.toggle_line_annotations(Line::new(0), cx));
    cx.run_until_parked();
    assert!(expanded_on(&editor, 0, cx));
    let more = cx.debug_bounds("annotation-more").unwrap().center();
    cx.simulate_mouse_move(more, None, Modifiers::default());
    cx.simulate_click(more, Modifiers::default());
    cx.run_until_parked();
    let mark_note = cx.debug_bounds("context-menu-item-1").unwrap().center();
    cx.simulate_mouse_move(mark_note, None, Modifiers::default());
    cx.simulate_click(mark_note, Modifiers::default());
    cx.run_until_parked();
    assert!(
        !expanded_on(&editor, 0, cx),
        "切换为 Note 后应清除覆盖并自动收起"
    );

    // 重新展开该 Note 标注并切换回 Pending，应保持 Pending 默认展开态。
    editor.update(cx, |e, cx| e.toggle_line_annotations(Line::new(0), cx));
    cx.run_until_parked();
    let more = cx.debug_bounds("annotation-more").unwrap().center();
    cx.simulate_mouse_move(more, None, Modifiers::default());
    cx.simulate_click(more, Modifiers::default());
    cx.run_until_parked();
    let mark_pending = cx.debug_bounds("context-menu-item-1").unwrap().center();
    cx.simulate_mouse_move(mark_pending, None, Modifiers::default());
    cx.simulate_click(mark_pending, Modifiers::default());
    cx.run_until_parked();
    assert!(
        expanded_on(&editor, 0, cx),
        "切换回 Pending 后应跟随默认状态保持展开"
    );
}

#[gpui::test]
fn navigation_steps_from_inside_or_indented_line_and_matches_nested_mark(cx: &mut TestAppContext) {
    let (_dir, path, p, b) = setup(cx);
    // "  first  \nsecond\nthird"
    // - 外层标注: 0..22（覆盖全文）
    // - 内层标注: 2..7（"first"，第 0 行有两格前导缩进）
    // - 第三条标注: 10..16（"second"，第 1 行）
    p.update(cx, |p, cx| {
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(0), ByteOffset::new(22)).unwrap(),
            "outer".into(),
            cx,
        )
        .unwrap();
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(2), ByteOffset::new(7)).unwrap(),
            "inner".into(),
            cx,
        )
        .unwrap();
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(10), ByteOffset::new(16)).unwrap(),
            "second".into(),
            cx,
        )
        .unwrap();
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);

    // 跳转到内层起点 2 时，即使被外层包含，也应精确命中内层索引 1。
    editor.update(cx, |e, cx| {
        e.select_byte_range(2..2, cx);
        assert_eq!(
            e.annotation_position_in_scope(AnnotationNavigationScope::All, cx),
            (Some(1), 3)
        );
        // 从内层按下一条直接跳到索引 2（"second" 起点 10）。
        assert!(e.navigate_annotation_in_scope(true, AnnotationNavigationScope::All, cx));
        assert_eq!(e.selections(cx).primary().head().get(), 10);
        assert_eq!(
            e.annotation_position_in_scope(AnnotationNavigationScope::All, cx),
            (Some(2), 3)
        );
    });

    // 光标位于第 1 行 "second" 中间（13）时，按上一条应直接回到索引 1（2），按下一条应回绕到索引 0（0）。
    editor.update(cx, |e, cx| {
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

    // 光标位于第 0 行行首缩进（仅保留 inner 与 second 两条标注场景验证同行缩进覆盖）。
    let (_dir2, path2, p2, b2) = setup(cx);
    p2.update(cx, |p, cx| {
        p.create_annotation(
            &path2,
            TextRange::new(ByteOffset::new(2), ByteOffset::new(7)).unwrap(),
            "first".into(),
            cx,
        )
        .unwrap();
        p.create_annotation(
            &path2,
            TextRange::new(ByteOffset::new(10), ByteOffset::new(16)).unwrap(),
            "second".into(),
            cx,
        )
        .unwrap();
    });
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
    p.update(cx, |p, cx| {
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(2), ByteOffset::new(7)).unwrap(),
            "待核对改动".into(),
            cx,
        )
        .unwrap();
    });
    let buffer = b.clone();
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);
    cx.run_until_parked();

    // 修改标注覆盖范围内的源码，触发 Attachment::NeedsReview。
    buffer.update(cx, |buffer, cx| {
        buffer
            .edit(
                [zcv_text::Edit::insert(ByteOffset::new(3), "x").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    cx.refresh().unwrap();

    let toggle_bounds = cx
        .debug_bounds("annotation-toggle-original")
        .expect("待验收卡片顶栏应直接展示原代码切换按钮");
    let initial_card = cx.debug_bounds("annotation-card").unwrap();
    assert!(
        cx.debug_bounds("annotation-original-quote").is_none(),
        "初始状态下原代码快照应保持收起"
    );

    // 点击「原代码」按钮展开快照。
    cx.simulate_mouse_move(toggle_bounds.center(), None, Modifiers::default());
    cx.simulate_click(toggle_bounds.center(), Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(
        cx.debug_bounds("annotation-original-quote").is_some(),
        "点击原代码按钮后应展示原代码快照"
    );
    let expanded_card = cx.debug_bounds("annotation-card").unwrap();
    assert!(expanded_card.size.height > initial_card.size.height);

    // 再次点击收起原代码快照。
    let toggle_bounds = cx.debug_bounds("annotation-toggle-original").unwrap();
    cx.simulate_click(toggle_bounds.center(), Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(
        cx.debug_bounds("annotation-original-quote").is_none(),
        "再次点击原代码按钮后应隐藏原代码快照"
    );
}

#[gpui::test]
fn next_and_prev_annotation_actions_follow_selected_scope(cx: &mut TestAppContext) {
    use zcv_actions::{NextAnnotation, PrevAnnotation};
    use zcv_project::AnnotationStatus;
    let (_dir, path, p, b) = setup(cx);
    // line 0 ("first", 2..7): Pending
    // line 1 ("second", 10..16): Note
    // line 2 ("third", 17..22): Resolved
    p.update(cx, |p, cx| {
        p.create_annotation(
            &path,
            TextRange::new(ByteOffset::new(2), ByteOffset::new(7)).unwrap(),
            "pending".into(),
            cx,
        )
        .unwrap();
        let note = p
            .create_annotation(
                &path,
                TextRange::new(ByteOffset::new(10), ByteOffset::new(16)).unwrap(),
                "note".into(),
                cx,
            )
            .unwrap();
        let resolved = p
            .create_annotation(
                &path,
                TextRange::new(ByteOffset::new(17), ByteOffset::new(22)).unwrap(),
                "resolved".into(),
                cx,
            )
            .unwrap();
        p.set_annotation_status(&path, &note, AnnotationStatus::Note, cx);
        p.set_annotation_status(&path, &resolved, AnnotationStatus::Resolved, cx);
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| bound(b, p, cx));
    focus_editor(&editor, cx);

    // 切换为 Note 范围后，直接派发快捷键应只在 Note（10）间跳转。
    editor.update(cx, |e, cx| {
        e.set_annotation_navigation_scope(Some(AnnotationNavigationScope::Note), cx);
    });
    cx.dispatch_action(NextAnnotation);
    cx.run_until_parked();
    editor.read_with(cx, |e, cx| {
        assert_eq!(e.selections(cx).primary().head().get(), 10);
    });
    cx.dispatch_action(PrevAnnotation);
    cx.run_until_parked();
    editor.read_with(cx, |e, cx| {
        assert_eq!(e.selections(cx).primary().head().get(), 10);
    });

    // 切换为 Resolved 范围后，快捷键应跳到 17。
    editor.update(cx, |e, cx| {
        e.set_annotation_navigation_scope(Some(AnnotationNavigationScope::Resolved), cx);
    });
    cx.dispatch_action(NextAnnotation);
    cx.run_until_parked();
    editor.read_with(cx, |e, cx| {
        assert_eq!(e.selections(cx).primary().head().get(), 17);
    });
}
