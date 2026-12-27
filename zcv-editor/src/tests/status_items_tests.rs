use super::*;
use gpui::{
    AnyEntity, App, Context, EventEmitter, FocusHandle, Focusable, SharedString, TestAppContext,
    Window,
};
use std::{any::TypeId, sync::Arc, time::Duration};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{Item, PreviewItem, PreviewItemHandle};

struct SourcePreview {
    focus: FocusHandle,
    source: Entity<Editor>,
}

impl Focusable for SourcePreview {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<()> for SourcePreview {}

impl Render for SourcePreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Item for SourcePreview {
    type Event = ();

    fn tab_content_text(&self, _: &App) -> SharedString {
        "预览".into()
    }

    fn can_navigate_to_line_column(&self, cx: &App) -> bool {
        self.source.read(cx).can_navigate_to_line_column(cx)
    }

    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        Some(Box::new(self_handle.clone()))
    }

    fn act_as_type(
        &self,
        type_id: TypeId,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<AnyEntity> {
        if type_id == TypeId::of::<Self>() {
            Some(self_handle.clone().into())
        } else if type_id == TypeId::of::<Editor>() {
            Some(self.source.clone().into())
        } else {
            None
        }
    }
}

impl PreviewItem for SourcePreview {
    fn source_item(&self, _: &App) -> Box<dyn ItemHandle> {
        Box::new(self.source.clone())
    }
}

#[gpui::test]
fn status_items_start_without_projection(cx: &mut TestAppContext) {
    let cursor = cx.new(|_| CursorPosition::default());
    let language = cx.new(|_| ActiveBufferLanguage::default());
    cx.read_entity(&cursor, |item, _| assert!(item.cursor_text.is_empty()));
    cx.read_entity(&language, |item, _| assert!(item.language.is_empty()));
}

#[gpui::test]
fn preview_clears_source_status_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| crate::init(cx, Arc::new(LanguageRegistry::new())));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let preview = cx.new(|cx| SourcePreview {
        focus: cx.focus_handle(),
        source: editor.clone(),
    });
    let settings = cx.new(|cx| BufferSettings::new(None, cx));
    settings.update(cx, |settings, cx| {
        settings.set_active_pane_item(Some(&editor), cx);
        assert!(settings.active_buffer(cx).is_some());
        settings.set_active_pane_item(Some(&preview), cx);
        assert!(settings.active_buffer(cx).is_none());
    });
    let preview: Box<dyn ItemHandle> = Box::new(preview);
    let cursor = cx.new(|_| CursorPosition::default());
    let language = cx.new(|_| ActiveBufferLanguage::default());
    cursor.update(cx, |cursor, cx| {
        cursor.set_active_pane_item(Some(&editor), cx);
        assert!(!cursor.cursor_text.is_empty());
        cursor.set_active_pane_item(Some(preview.as_ref()), cx)
    });
    language.update(cx, |language, cx| {
        language.set_active_pane_item(Some(preview.as_ref()), cx)
    });
    cx.read_entity(&cursor, |cursor, _| {
        assert!(cursor.cursor_text.is_empty());
        assert!(!cursor.can_navigate);
        assert!(cursor._subscription.is_none());
    });
    cx.read_entity(&language, |language, _| {
        assert!(language.language.is_empty());
        assert!(language._subscription.is_none());
    });
    let editor: Box<dyn ItemHandle> = Box::new(editor);
    cursor.update(cx, |cursor, cx| {
        cursor.set_active_pane_item(Some(editor.as_ref()), cx)
    });
    cx.read_entity(&cursor, |cursor, _| {
        assert!(!cursor.cursor_text.is_empty());
        assert!(cursor.can_navigate);
        assert!(cursor._subscription.is_some());
    });
}

struct SettingsTestHost {
    editor: Entity<Editor>,
    settings: Entity<BufferSettings>,
}

impl Render for SettingsTestHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(self.editor.clone())
            .child(self.settings.clone())
    }
}

fn open_indentation_settings(
    cx: &mut TestAppContext,
) -> (
    Entity<Editor>,
    Entity<BufferSettings>,
    &mut gpui::VisualTestContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        crate::init(cx, Arc::new(LanguageRegistry::new()));
        cx.bind_keys([gpui::KeyBinding::new("escape", zcv_actions::Cancel, None)]);
    });
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let settings = cx.new(|cx| BufferSettings::new(None, cx));
    settings.update(cx, |settings, cx| {
        settings.set_active_pane_item(Some(&editor), cx)
    });
    let (_, visual) = cx.add_window_view(|_, _| SettingsTestHost {
        editor: editor.clone(),
        settings: settings.clone(),
    });
    visual.update(|window, cx| {
        window.activate_window();
        window.focus(&editor.read(cx).focus_handle(), cx);
        settings.update(cx, |settings, cx| settings.toggle_indentation(window, cx));
    });
    visual.run_until_parked();
    (editor, settings, visual)
}

fn tab_size(editor: &Entity<Editor>, visual: &gpui::VisualTestContext) -> usize {
    editor.read_with(visual, |editor, cx| {
        editor
            .active_buffer(cx)
            .unwrap()
            .0
            .read(cx)
            .snapshot()
            .settings
            .tab
            .tab_size()
    })
}

fn click_debug(visual: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = visual.debug_bounds(selector).unwrap();
    visual.simulate_click(bounds.center(), gpui::Modifiers::default());
    visual.run_until_parked();
}

#[gpui::test]
fn status_settings_menu_changes_document_and_restores_editor_focus(cx: &mut TestAppContext) {
    let (editor, settings, visual) = open_indentation_settings(cx);
    for _ in 0..2 {
        click_debug(visual, "stepper-decrease");
    }
    settings.update(visual, |settings, cx| {
        settings.set_active_pane_item(Some(&editor), cx)
    });
    assert!(
        settings.read_with(visual, |settings, _| settings.indentation.is_open()),
        "同一活动编辑器的重复通知不能关闭浮层"
    );
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 2);
    visual.update(|window, cx| {
        assert!(editor.read(cx).focus_handle().is_focused(window));
        assert!(!settings.read(cx).indentation.is_open());
        settings.update(cx, |settings, cx| settings.deploy_line_ending(window, cx));
    });
    visual.dispatch_action(zcv_actions::menu::SelectNext);
    visual.dispatch_action(zcv_actions::menu::Confirm);
    visual.run_until_parked();
    editor.read_with(visual, |editor, cx| {
        let (source, _) = editor.active_buffer(cx).unwrap();
        assert_eq!(source.read(cx).line_ending(), LineEnding::Crlf);
        assert!(source.read(cx).is_dirty());
    });
    visual.update(|window, cx| {
        assert!(editor.read(cx).focus_handle().is_focused(window));
        settings.update(cx, |settings, cx| settings.toggle_indentation(window, cx));
    });
    visual.dispatch_action(zcv_actions::Cancel);
    visual.run_until_parked();
    visual.update(|window, cx| assert!(editor.read(cx).focus_handle().is_focused(window)));
}

#[gpui::test]
fn status_settings_release_source_when_active_item_is_cleared(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| crate::init(cx, Arc::new(LanguageRegistry::new())));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let settings = cx.new(|cx| BufferSettings::new(None, cx));
    settings.update(cx, |settings, cx| {
        settings.set_active_pane_item(Some(&editor), cx);
        assert!(settings.active_buffer(cx).is_some());
        settings.set_active_pane_item(None, cx);
        assert!(settings.active_buffer(cx).is_none());
    });
}

#[gpui::test]
fn read_only_source_cannot_deploy_status_settings_menu(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| crate::init(cx, Arc::new(LanguageRegistry::new())));
    let mut config = zcv_text::BufferConfig::default();
    config.large_file.large_file_threshold_bytes = 1;
    config.large_file.auto_read_only_on_large_file = true;
    let source = cx.new(|cx| {
        LanguageBuffer::new(
            zcv_text::Buffer::from_text("只读\n".into(), config).unwrap(),
            None,
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let multi = cx.new(|cx| zcv_multi_buffer::MultiBuffer::singleton(source.clone(), cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi, cx));
    let settings = cx.new(|cx| BufferSettings::new(None, cx));
    settings.update(cx, |settings, cx| {
        settings.set_active_pane_item(Some(&editor), cx)
    });
    let (_, visual) = cx.add_window_view(|_, _| SettingsTestHost {
        editor,
        settings: settings.clone(),
    });
    visual.update(|window, cx| {
        settings.update(cx, |settings, cx| {
            settings.toggle_indentation(window, cx);
            assert!(!settings.indentation.is_open());
            settings.toggle_encoding(window, cx);
            assert!(settings.encoding.is_none());
            settings.deploy_line_ending(window, cx);
            assert!(!settings.menu.is_open());
        })
    });
    assert!(!source.read_with(visual, |source, _| source.is_dirty()));
}

#[gpui::test]
fn read_only_file_buffer_allows_reopen_encoding_but_disables_save(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| crate::init(cx, Arc::new(LanguageRegistry::new())));
    let dir = tempfile::tempdir().unwrap();
    let root = zcv_path::AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    let path = root.join("readonly.txt");
    std::fs::write(&path, "hello world").unwrap();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root],
            Arc::new(crate::test_support::TestWatcher),
            crate::test_support::test_registry(),
            cx,
        )
        .unwrap()
    });
    let mut config = zcv_text::BufferConfig::default();
    config.large_file.large_file_threshold_bytes = 1;
    config.large_file.auto_read_only_on_large_file = true;
    let source = cx.new(|cx| {
        LanguageBuffer::new(
            zcv_text::Buffer::from_text("hello world".into(), config).unwrap(),
            Some(zcv_language::FileHandle::new(
                path,
                zcv_language::FileDiskState::Historic,
            )),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let multi = cx.new(|cx| zcv_multi_buffer::MultiBuffer::singleton(source.clone(), cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi, cx));
    let settings = cx.new(|cx| BufferSettings::new(Some(project.downgrade()), cx));
    settings.update(cx, |settings, cx| {
        settings.set_active_pane_item(Some(&editor), cx)
    });
    let (_, visual) = cx.add_window_view(|_, _| SettingsTestHost {
        editor,
        settings: settings.clone(),
    });
    visual.update(|window, cx| {
        let delegate = EncodingPickerDelegate::new(source, Some(project.downgrade()), cx);
        assert!(!delegate.can_save(cx), "只读文件不得通过编码保存");
        assert!(delegate.can_reopen(cx), "只读文件应允许按编码重新打开");
        settings.update(cx, |settings, cx| {
            settings.toggle_encoding(window, cx);
            assert!(
                settings.encoding.is_some(),
                "只读文件关联磁盘文件时应允许打开编码选择器"
            );
        });
    });
}

#[gpui::test]
fn indentation_popover_supports_direct_input_validation_and_cancel(cx: &mut TestAppContext) {
    let (editor, settings, visual) = open_indentation_settings(cx);
    click_debug(visual, "stepper-value");
    assert!(
        visual.debug_bounds("stepper-input").is_some(),
        "点击数值应进入编辑状态"
    );
    visual.simulate_input("6");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 6);
    assert!(
        settings.read_with(visual, |settings, _| settings.indentation.is_open()),
        "提交宽度后浮层保持打开"
    );
    click_debug(visual, "stepper-value");
    visual.simulate_input("5");
    click_debug(visual, "stepper-increase");
    assert_eq!(
        tab_size(&editor, visual),
        6,
        "加号应作用于草稿 5，而不是旧值 6"
    );
    click_debug(visual, "stepper-value");
    visual.simulate_input("0");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 6);
    assert!(
        visual.debug_bounds("stepper-error").is_some(),
        "越界输入应明确提示"
    );
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(
        settings.read_with(visual, |settings, _| settings.indentation.is_open()),
        "首次 Esc 仅取消输入草稿"
    );
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!settings.read_with(visual, |settings, _| settings.indentation.is_open()));
}

#[gpui::test]
fn indentation_input_commits_on_blur_and_does_not_rewrite_source_text(cx: &mut TestAppContext) {
    let (editor, settings, visual) = open_indentation_settings(cx);
    click_debug(visual, "stepper-value");
    visual.simulate_input("3");
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("stepper-input").is_some(),
        "失焦前输入草稿仍然存在"
    );
    visual.update(|window, cx| {
        assert!(
            !editor.read(cx).focus_handle().is_focused(window),
            "输入焦点应在步进器内"
        );
        window.focus(&editor.read(cx).focus_handle(), cx);
        let _ = window.draw(cx);
    });
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 3);
    editor.read_with(visual, |editor, cx| {
        let source = editor.active_buffer(cx).unwrap().0;
        assert!(!source.read(cx).is_dirty());
        assert!(editor.text(cx).is_empty());
    });
    assert!(!settings.read_with(visual, |settings, _| settings.indentation.is_open()));
}

#[gpui::test]
fn indentation_popover_traps_tab_and_shift_tab_focus(cx: &mut TestAppContext) {
    let (_editor, settings, visual) = open_indentation_settings(cx);
    let panel_focus = settings.read_with(visual, |settings, cx| {
        settings
            .indentation_panel
            .as_ref()
            .expect("缩进浮层应已打开")
            .0
            .read(cx)
            .focus
            .clone()
    });

    for _ in 0..12 {
        visual.simulate_keystrokes("tab");
        visual.update(|window, cx| {
            assert!(
                panel_focus.contains_focused(window, cx),
                "Tab 焦点不应逃逸到缩进浮层之外（如状态栏缩进按钮）"
            );
        });
    }
    for _ in 0..12 {
        visual.simulate_keystrokes("shift-tab");
        visual.update(|window, cx| {
            assert!(
                panel_focus.contains_focused(window, cx),
                "Shift+Tab 焦点不应逃逸到缩进浮层之外"
            );
        });
    }
}

#[gpui::test]
fn indentation_popover_closes_on_workspace_cancel_escape_binding(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.bind_keys([gpui::KeyBinding::new(
            "escape",
            zcv_actions::Cancel,
            Some("Workspace"),
        )]);
    });
    let (_editor, settings, visual) = open_indentation_settings(cx);
    assert!(settings.read_with(visual, |settings, _| settings.indentation.is_open()));
    visual.simulate_keystrokes("tab");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(
        !settings.read_with(visual, |settings, _| settings.indentation.is_open()),
        "在加载 Workspace Cancel 快捷键时，按 Escape 必须关闭缩进浮层"
    );
}

#[gpui::test]
fn indentation_input_commits_on_outside_click_and_closes_popover(cx: &mut TestAppContext) {
    let (editor, settings, visual) = open_indentation_settings(cx);
    click_debug(visual, "stepper-value");
    visual.simulate_input("3");
    visual.run_until_parked();
    let panel = visual.debug_bounds("indentation-settings").unwrap();
    let outside = gpui::point(
        panel.right() + gpui::px(24.0),
        panel.bottom() + gpui::px(24.0),
    );
    visual.simulate_click(outside, gpui::Modifiers::default());
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 3);
    editor.read_with(visual, |editor, cx| {
        let source = editor.active_buffer(cx).unwrap().0;
        assert!(!source.read(cx).is_dirty());
        assert!(editor.text(cx).is_empty());
    });
    assert!(!settings.read_with(visual, |settings, _| settings.indentation.is_open()));
    visual.update(|window, cx| assert!(editor.read(cx).focus_handle().is_focused(window)));
}

#[gpui::test]
fn indentation_popover_closes_when_active_editor_changes(cx: &mut TestAppContext) {
    let (first, settings, visual) = open_indentation_settings(cx);
    let second = visual
        .update(|_, cx| cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx)));
    assert!(settings.read_with(visual, |settings, _| settings.indentation.is_open()));
    // 同一编辑器重复通知保持打开。
    settings.update(visual, |settings, cx| {
        settings.set_active_pane_item(Some(&first), cx)
    });
    assert!(settings.read_with(visual, |settings, _| settings.indentation.is_open()));
    // 切换到另一个编辑器时关闭并释放旧浮层。
    settings.update(visual, |settings, cx| {
        settings.set_active_pane_item(Some(&second), cx)
    });
    assert!(!settings.read_with(visual, |settings, _| settings.indentation.is_open()));
    assert!(settings.read_with(visual, |settings, _| settings.indentation_panel.is_none()));
}

#[gpui::test]
fn indentation_inherit_checkbox_toggles_override(cx: &mut TestAppContext) {
    let (editor, _, visual) = open_indentation_settings(cx);
    let is_inherited = |visual: &gpui::VisualTestContext| {
        editor.read_with(visual, |editor, cx| {
            editor
                .active_buffer(cx)
                .unwrap()
                .0
                .read(cx)
                .tab_override()
                .is_none()
        })
    };
    assert!(is_inherited(visual));
    // 主动取消勾选，固化为文档覆盖。
    click_debug(visual, "indent-inherit");
    assert!(!is_inherited(visual));
    // 调整宽度后再次勾选，清除覆盖并恢复默认宽度。
    click_debug(visual, "stepper-decrease");
    assert_eq!(tab_size(&editor, visual), 3);
    click_debug(visual, "indent-inherit");
    assert!(is_inherited(visual));
    assert_eq!(tab_size(&editor, visual), 4);
}

struct TestWatcher;

impl zcv_fs_watch::Watcher for TestWatcher {
    fn add(&self, _path: &std::path::Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _path: &std::path::Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, _latency: Duration) -> zcv_fs_watch::FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

#[gpui::test]
fn encoding_picker_searches_and_supports_save_and_reopen_in_footer(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| crate::init(cx, Arc::new(LanguageRegistry::new())));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.txt");
    std::fs::write(&path, "你好\n").unwrap();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![dir.path().to_path_buf()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .unwrap()
    });
    let source = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .unwrap();
    let multi = cx.new(|cx| zcv_multi_buffer::MultiBuffer::singleton(source.clone(), cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi, cx));
    let settings = cx.new(|cx| BufferSettings::new(Some(project.downgrade()), cx));
    settings.update(cx, |settings, cx| {
        settings.set_active_pane_item(Some(&editor), cx)
    });
    let (_, visual) = cx.add_window_view(|_, _| SettingsTestHost {
        editor: editor.clone(),
        settings: settings.clone(),
    });
    visual.update(|window, cx| {
        window.activate_window();
        window.focus(&editor.read(cx).focus_handle(), cx);
        settings.update(cx, |settings, cx| settings.toggle_encoding(window, cx));
    });
    visual.run_until_parked();
    assert!(settings.read_with(visual, |settings, _| {
        settings
            .encoding
            .as_ref()
            .is_some_and(PickerPopover::is_open)
    }));
    assert!(visual.debug_bounds("picker-footer").is_some());

    // 搜索 gbk 命中 GB18030，点击 footer 的「通过编码保存」。
    visual.simulate_input("gbk");
    visual.run_until_parked();
    click_debug(visual, "encoding-save");
    assert!(settings.read_with(visual, |settings, _| settings.encoding.is_none()));
    source.read_with(visual, |source, _| {
        assert_eq!(source.encoding(), TextEncoding::Gb18030);
        assert!(source.is_dirty());
    });
    visual.update(|window, cx| assert!(editor.read(cx).focus_handle().is_focused(window)));

    // 落盘后再次打开编码选择器，搜索 latin1 并用 Shift+Enter（picker::SecondaryConfirm）重新打开。
    project
        .update(visual, |project, cx| {
            project.save_file_buffers(
                vec![(source.clone(), path.clone())],
                zcv_project::FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .unwrap();
    visual.update(|window, cx| {
        settings.update(cx, |settings, cx| settings.toggle_encoding(window, cx));
    });
    visual.run_until_parked();
    visual.simulate_input("latin1");
    visual.run_until_parked();
    visual.dispatch_action(zcv_actions::picker::SecondaryConfirm);
    visual.run_until_parked();
    assert!(settings.read_with(visual, |settings, _| settings.encoding.is_none()));
    source.read_with(visual, |source, _| {
        assert_eq!(source.encoding(), TextEncoding::Windows1252);
        assert!(!source.is_dirty());
    });
}
