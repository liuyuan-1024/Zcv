use gpui::{Context, Entity, Render, TestAppContext, Window, div};
use zcv_multi_buffer::ExcerptRange;

use super::test_support::{test_buffer, test_file};
use super::*;
use zcv_settings::{SettingsStore, UserSettings};

struct TwoEditors {
    focused: Entity<Editor>,
    unfocused: Entity<Editor>,
}

impl Render for TwoEditors {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .child(self.focused.clone())
            .child(self.unfocused.clone())
    }
}

#[gpui::test]
fn focused_editor_stops_blinking_when_window_deactivates(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "光标测试");
    let (editor, cx) = cx.add_window_view(move |window, cx| {
        let editor = Editor::for_language_buffer(buffer, cx);
        let focus = editor.focus_handle();
        window.focus(&focus, cx);
        editor
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    cx.update(|window, cx| {
        assert!(window.is_window_active());
        assert!(editor.read(cx).focus.is_focused(window));
        assert!(editor.read(cx).blink_manager.read(cx).enabled());
    });

    cx.deactivate_window();
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(!window.is_window_active());
        assert!(editor.read(cx).focus.is_focused(window));
        assert!(!editor.read(cx).blink_manager.read(cx).enabled());
        let snapshot = editor.read(cx).snapshot(window, cx);
        assert!(!snapshot.has_cursor());
        assert!(!snapshot.show_cursor());
    });

    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(window.is_window_active());
        assert!(editor.read(cx).blink_manager.read(cx).enabled());
    });
}

#[gpui::test]
fn focused_read_only_editor_keeps_editor_selection_and_shows_a_steady_caret(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "已暂存内容\n");
    cx.update_entity(&source, |buffer, cx| {
        buffer.file_updated(test_file("staged.rs".into()), cx)
    });
    let combined = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx)
    });
    let (editor, cx) = cx.add_window_view(move |window, cx| {
        let editor = Editor::for_multi_buffer(combined, cx);
        let focus = editor.focus_handle();
        window.focus(&focus, cx);
        editor
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    cx.update(|window, cx| {
        let editor = editor.read(cx);
        assert!(editor.is_read_only(cx));
        assert!(editor.focus.is_focused(window));
        assert!(!editor.blink_manager.read(cx).enabled());
        let snapshot = editor.snapshot(window, cx);
        assert!(snapshot.has_cursor());
        assert!(snapshot.show_cursor());
        assert!(editor.resolved_selections(cx).primary().is_caret());
    });
}

#[gpui::test]
fn window_reactivation_only_resumes_the_focused_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "双编辑器光标测试");
    let (view, cx) = cx.add_window_view(move |window, cx| {
        let focused = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
        let unfocused = cx.new(|cx| Editor::for_language_buffer(buffer, cx));
        let focus = focused.read(cx).focus_handle();
        window.focus(&focus, cx);
        TwoEditors { focused, unfocused }
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    let editors = cx.read_entity(&view, |view, _| {
        (view.focused.clone(), view.unfocused.clone())
    });
    cx.update(|_window, cx| {
        assert!(editors.0.read(cx).blink_manager.read(cx).enabled());
        assert!(!editors.1.read(cx).blink_manager.read(cx).enabled());
    });

    cx.deactivate_window();
    cx.run_until_parked();
    cx.update(|_window, cx| {
        assert!(!editors.0.read(cx).blink_manager.read(cx).enabled());
        assert!(!editors.1.read(cx).blink_manager.read(cx).enabled());
    });

    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|_window, cx| {
        assert!(editors.0.read(cx).blink_manager.read(cx).enabled());
        assert!(!editors.1.read(cx).blink_manager.read(cx).enabled());
    });
}

#[gpui::test]
fn active_lines_hide_when_editor_loses_focus_or_window_deactivates(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "第一行\n第二行\n");
    let (view, cx) = cx.add_window_view(move |window, cx| {
        let focused = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
        let unfocused = cx.new(|cx| Editor::for_language_buffer(buffer, cx));
        let focus = focused.read(cx).focus_handle();
        window.focus(&focus, cx);
        TwoEditors { focused, unfocused }
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    let (focused, unfocused) = cx.read_entity(&view, |view, _| {
        (view.focused.clone(), view.unfocused.clone())
    });
    let visible = Some(Line::new(0)..Line::new(2));

    cx.update(|window, cx| {
        let focused_editor = focused.read(cx);
        let unfocused_editor = unfocused.read(cx);
        let focused_snapshot = focused_editor.snapshot(window, cx);
        let unfocused_snapshot = unfocused_editor.snapshot(window, cx);
        assert!(focused_snapshot.has_cursor());
        assert_eq!(
            focused_snapshot
                .active_lines_in_range(&focused_editor.selections(cx), visible.as_ref()),
            BTreeSet::from([Line::ZERO]),
            "聚焦的编辑器应高亮光标所在行"
        );
        assert!(!unfocused_snapshot.has_cursor());
        assert!(
            unfocused_snapshot
                .active_lines_in_range(&unfocused_editor.selections(cx), visible.as_ref())
                .is_empty(),
            "未聚焦的编辑器不应显示当前行背景"
        );
    });

    cx.deactivate_window();
    cx.run_until_parked();
    cx.update(|window, cx| {
        let focused_editor = focused.read(cx);
        let focused_snapshot = focused_editor.snapshot(window, cx);
        assert!(!focused_snapshot.has_cursor());
        assert!(
            focused_snapshot
                .active_lines_in_range(&focused_editor.selections(cx), visible.as_ref())
                .is_empty(),
            "窗口失活导致光标隐藏时，当前行背景也应同步隐藏"
        );
    });
}
