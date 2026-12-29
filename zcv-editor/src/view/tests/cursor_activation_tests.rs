use gpui::{Context, Entity, Render, TestAppContext, Window, div};
use zcv_multi_buffer::ExcerptRange;
use zcv_settings::{SettingsStore, UserSettings};

use super::test_support::{test_buffer, test_file_buffer};
use super::*;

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
fn cursor_blinking_and_active_line_follow_focus_and_window_activation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "第一行\n第二行\n");
    let (view, visual) = cx.add_window_view(move |window, cx| {
        let focused = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
        let unfocused = cx.new(|cx| Editor::for_language_buffer(buffer, cx));
        let focus = focused.read(cx).focus_handle();
        window.focus(&focus, cx);
        TwoEditors { focused, unfocused }
    });
    visual.update(|w, _| w.activate_window());
    visual.run_until_parked();

    let (focused, unfocused) =
        visual.read_entity(&view, |v, _| (v.focused.clone(), v.unfocused.clone()));
    let visible = Some(Line::new(0)..Line::new(2));

    // 窗口激活时：仅聚焦编辑器闪烁光标并高亮当前行。
    visual.update(|window, cx| {
        assert!(window.is_window_active());
        let (f, u) = (focused.read(cx), unfocused.read(cx));
        assert!(f.focus.is_focused(window));
        assert!(f.blink_manager.read(cx).enabled());
        assert!(!u.blink_manager.read(cx).enabled());
        let (fs, us) = (f.snapshot(window, cx), u.snapshot(window, cx));
        assert!(fs.has_cursor());
        assert_eq!(
            fs.active_lines_in_range(&f.selections(cx), visible.as_ref()),
            BTreeSet::from([Line::ZERO])
        );
        assert!(!us.has_cursor());
        assert!(
            us.active_lines_in_range(&u.selections(cx), visible.as_ref())
                .is_empty()
        );
    });

    // 窗口失活时：光标停止闪烁、隐藏光标与当前行背景（焦点句柄本身保留）。
    visual.deactivate_window();
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert!(!window.is_window_active());
        let (f, u) = (focused.read(cx), unfocused.read(cx));
        assert!(f.focus.is_focused(window));
        assert!(!f.blink_manager.read(cx).enabled());
        assert!(!u.blink_manager.read(cx).enabled());
        let fs = f.snapshot(window, cx);
        assert!(!fs.has_cursor());
        assert!(!fs.show_cursor());
        assert!(
            fs.active_lines_in_range(&f.selections(cx), visible.as_ref())
                .is_empty()
        );
    });

    // 窗口重新激活时：只恢复聚焦编辑器的光标闪烁。
    visual.update(|w, _| w.activate_window());
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert!(window.is_window_active());
        assert!(focused.read(cx).blink_manager.read(cx).enabled());
        assert!(!unfocused.read(cx).blink_manager.read(cx).enabled());
    });
}

#[gpui::test]
fn focused_read_only_editor_keeps_selection_and_shows_steady_caret(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_file_buffer(cx, "staged.rs", "已暂存内容\n");
    let combined = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    combined.update(cx, |mb, cx| {
        mb.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx)
    });
    let (editor, visual) = cx.add_window_view(move |window, cx| {
        let editor = Editor::for_multi_buffer(combined, cx);
        let focus = editor.focus_handle();
        window.focus(&focus, cx);
        editor
    });
    visual.update(|w, _| w.activate_window());
    visual.run_until_parked();

    visual.update(|window, cx| {
        let e = editor.read(cx);
        assert!(e.is_read_only(cx));
        assert!(e.focus.is_focused(window));
        assert!(!e.blink_manager.read(cx).enabled());
        let snap = e.snapshot(window, cx);
        assert!(snap.has_cursor());
        assert!(snap.show_cursor());
        assert!(e.resolved_selections(cx).primary().is_caret());
    });
}
