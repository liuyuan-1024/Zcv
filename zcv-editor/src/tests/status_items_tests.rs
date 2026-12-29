use super::*;
use gpui::{
    AnyEntity, App, Context, EventEmitter, FocusHandle, Focusable, SharedString, TestAppContext,
    Window,
};
use std::{any::TypeId, sync::Arc};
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

fn init_editor_env(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| crate::init(cx, Arc::new(LanguageRegistry::new())));
}

fn open_indentation_settings(
    cx: &mut TestAppContext,
) -> (
    Entity<Editor>,
    Entity<BufferSettings>,
    &mut gpui::VisualTestContext,
) {
    init_editor_env(cx);
    cx.update(|cx| cx.bind_keys([gpui::KeyBinding::new("escape", zcv_actions::Cancel, None)]));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let settings = cx.new(|cx| BufferSettings::new(None, cx));
    settings.update(cx, |s, cx| s.set_active_pane_item(Some(&editor), cx));
    let (_, visual) = cx.add_window_view(|_, _| SettingsTestHost {
        editor: editor.clone(),
        settings: settings.clone(),
    });
    visual.update(|window, cx| {
        window.activate_window();
        window.focus(&editor.read(cx).focus_handle(), cx);
        settings.update(cx, |s, cx| s.toggle_indentation(window, cx));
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

fn is_indent_open(settings: &Entity<BufferSettings>, visual: &gpui::VisualTestContext) -> bool {
    settings.read_with(visual, |s, _| s.indentation.is_open())
}

fn click_debug(visual: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = visual.debug_bounds(selector).unwrap();
    visual.simulate_click(bounds.center(), gpui::Modifiers::default());
    visual.run_until_parked();
}

fn readonly_buffer(
    text: &str,
    path: Option<std::path::PathBuf>,
    cx: &mut TestAppContext,
) -> Entity<LanguageBuffer> {
    let mut config = zcv_text::BufferConfig::default();
    config.large_file.large_file_threshold_bytes = 1;
    config.large_file.auto_read_only_on_large_file = true;
    cx.new(|cx| {
        LanguageBuffer::new(
            zcv_text::Buffer::from_text(text.into(), config).unwrap(),
            path.map(|p| zcv_language::FileHandle::new(p, zcv_language::FileDiskState::Historic)),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    })
}

#[gpui::test]
fn status_items_projection_lifecycle(cx: &mut TestAppContext) {
    // 1. 初始无投影。
    let cursor = cx.new(|_| CursorPosition::default());
    let language = cx.new(|_| ActiveBufferLanguage::default());
    cx.read_entity(&cursor, |item, _| assert!(item.cursor_text.is_empty()));
    cx.read_entity(&language, |item, _| assert!(item.language.is_empty()));

    // 2. 预览项清空源状态项，切回编辑器后恢复。
    init_editor_env(cx);
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let preview = cx.new(|cx| SourcePreview {
        focus: cx.focus_handle(),
        source: editor.clone(),
    });
    let settings = cx.new(|cx| BufferSettings::new(None, cx));
    settings.update(cx, |s, cx| {
        s.set_active_pane_item(Some(&editor), cx);
        assert!(s.active_buffer(cx).is_some());
        s.set_active_pane_item(Some(&preview), cx);
        assert!(s.active_buffer(cx).is_none());
        s.set_active_pane_item(Some(&editor), cx);
        assert!(s.active_buffer(cx).is_some());
        s.set_active_pane_item(None, cx);
        assert!(s.active_buffer(cx).is_none());
    });

    let preview_handle: Box<dyn ItemHandle> = Box::new(preview);
    cursor.update(cx, |c, cx| {
        c.set_active_pane_item(Some(&editor), cx);
        assert!(!c.cursor_text.is_empty());
        c.set_active_pane_item(Some(preview_handle.as_ref()), cx);
    });
    language.update(cx, |l, cx| {
        l.set_active_pane_item(Some(preview_handle.as_ref()), cx)
    });
    cx.read_entity(&cursor, |c, _| {
        assert!(c.cursor_text.is_empty());
        assert!(!c.can_navigate);
        assert!(c._subscription.is_none());
    });
    cx.read_entity(&language, |l, _| {
        assert!(l.language.is_empty());
        assert!(l._subscription.is_none());
    });

    let editor_handle: Box<dyn ItemHandle> = Box::new(editor);
    cursor.update(cx, |c, cx| {
        c.set_active_pane_item(Some(editor_handle.as_ref()), cx)
    });
    cx.read_entity(&cursor, |c, _| {
        assert!(!c.cursor_text.is_empty());
        assert!(c.can_navigate);
        assert!(c._subscription.is_some());
    });
}

#[gpui::test]
fn status_settings_menu_changes_document_and_restores_editor_focus(cx: &mut TestAppContext) {
    let (editor, settings, visual) = open_indentation_settings(cx);
    for _ in 0..2 {
        click_debug(visual, "stepper-decrease");
    }
    settings.update(visual, |s, cx| s.set_active_pane_item(Some(&editor), cx));
    assert!(
        is_indent_open(&settings, visual),
        "同一活动编辑器的重复通知不能关闭浮层"
    );
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 2);
    visual.update(|window, cx| {
        assert!(editor.read(cx).focus_handle().is_focused(window));
        assert!(!settings.read(cx).indentation.is_open());
        settings.update(cx, |s, cx| s.deploy_line_ending(window, cx));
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
        settings.update(cx, |s, cx| s.toggle_indentation(window, cx));
    });
    visual.dispatch_action(zcv_actions::Cancel);
    visual.run_until_parked();
    visual.update(|window, cx| assert!(editor.read(cx).focus_handle().is_focused(window)));
}

#[gpui::test]
fn read_only_source_menu_and_encoding_permissions(cx: &mut TestAppContext) {
    init_editor_env(cx);

    // 1. 无磁盘文件的只读源：所有状态栏设置浮层均不可展开。
    let source = readonly_buffer("只读\n", None, cx);
    let multi = cx.new(|cx| zcv_multi_buffer::MultiBuffer::singleton(source.clone(), cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi, cx));
    let settings = cx.new(|cx| BufferSettings::new(None, cx));
    settings.update(cx, |s, cx| s.set_active_pane_item(Some(&editor), cx));
    let (_, visual) = cx.add_window_view(|_, _| SettingsTestHost {
        editor,
        settings: settings.clone(),
    });
    visual.update(|window, cx| {
        settings.update(cx, |s, cx| {
            s.toggle_indentation(window, cx);
            assert!(!s.indentation.is_open());
            s.toggle_encoding(window, cx);
            assert!(s.encoding.is_none());
            s.deploy_line_ending(window, cx);
            assert!(!s.menu.is_open());
        })
    });
    assert!(!source.read_with(visual, |s, _| s.is_dirty()));

    // 2. 关联磁盘文件的只读源：禁止通过编码保存，允许按编码重新打开。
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
    let source = readonly_buffer("hello world", Some(path), cx);
    let multi = cx.new(|cx| zcv_multi_buffer::MultiBuffer::singleton(source.clone(), cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi, cx));
    let settings = cx.new(|cx| BufferSettings::new(Some(project.downgrade()), cx));
    settings.update(cx, |s, cx| s.set_active_pane_item(Some(&editor), cx));
    let (_, visual) = cx.add_window_view(|_, _| SettingsTestHost {
        editor,
        settings: settings.clone(),
    });
    visual.update(|window, cx| {
        let delegate = EncodingPickerDelegate::new(source, Some(project.downgrade()), cx);
        assert!(!delegate.can_save(cx), "只读文件不得通过编码保存");
        assert!(delegate.can_reopen(cx), "只读文件应允许按编码重新打开");
        settings.update(cx, |s, cx| {
            s.toggle_encoding(window, cx);
            assert!(s.encoding.is_some());
        });
    });
}

#[gpui::test]
fn indentation_popover_direct_input_validation_and_inherit_toggle(cx: &mut TestAppContext) {
    let (editor, settings, visual) = open_indentation_settings(cx);

    // 继承勾选切换与恢复默认宽度。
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
    click_debug(visual, "indent-inherit");
    assert!(!is_inherited(visual));
    click_debug(visual, "stepper-decrease");
    assert_eq!(tab_size(&editor, visual), 3);
    click_debug(visual, "indent-inherit");
    assert!(is_inherited(visual));
    assert_eq!(tab_size(&editor, visual), 4);

    // 直接输入、草稿步进、越界校验、两次 Esc 分别取消草稿与浮层。
    click_debug(visual, "stepper-value");
    assert!(visual.debug_bounds("stepper-input").is_some());
    visual.simulate_input("6");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 6);
    assert!(is_indent_open(&settings, visual));

    click_debug(visual, "stepper-value");
    visual.simulate_input("5");
    click_debug(visual, "stepper-increase");
    assert_eq!(tab_size(&editor, visual), 6, "加号应作用于草稿 5");

    click_debug(visual, "stepper-value");
    visual.simulate_input("0");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 6);
    assert!(visual.debug_bounds("stepper-error").is_some());

    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(is_indent_open(&settings, visual), "首次 Esc 仅取消输入草稿");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!is_indent_open(&settings, visual));
}

#[gpui::test]
fn indentation_input_commits_on_blur_and_outside_click(cx: &mut TestAppContext) {
    // 1. 失焦到编辑器时提交草稿且不改写正文。
    let (editor, settings, visual) = open_indentation_settings(cx);
    click_debug(visual, "stepper-value");
    visual.simulate_input("3");
    visual.run_until_parked();
    assert!(visual.debug_bounds("stepper-input").is_some());
    visual.update(|window, cx| {
        assert!(!editor.read(cx).focus_handle().is_focused(window));
        window.focus(&editor.read(cx).focus_handle(), cx);
        let _ = window.draw(cx);
    });
    visual.run_until_parked();
    assert_eq!(tab_size(&editor, visual), 3);
    editor.read_with(visual, |editor, cx| {
        assert!(!editor.active_buffer(cx).unwrap().0.read(cx).is_dirty());
        assert!(editor.text(cx).is_empty());
    });
    assert!(!is_indent_open(&settings, visual));

    // 2. 点击浮层外部同样提交草稿、关闭浮层并归还焦点。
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
        assert!(!editor.active_buffer(cx).unwrap().0.read(cx).is_dirty());
        assert!(editor.text(cx).is_empty());
    });
    assert!(!is_indent_open(&settings, visual));
    visual.update(|window, cx| assert!(editor.read(cx).focus_handle().is_focused(window)));
}

#[gpui::test]
fn indentation_popover_focus_trap_and_editor_switch(cx: &mut TestAppContext) {
    let (first, settings, visual) = open_indentation_settings(cx);
    let panel_focus = settings.read_with(visual, |s, cx| {
        s.indentation_panel
            .as_ref()
            .expect("缩进浮层应已打开")
            .0
            .read(cx)
            .focus
            .clone()
    });
    for key in ["tab", "shift-tab"] {
        for _ in 0..12 {
            visual.simulate_keystrokes(key);
            visual.update(|window, cx| {
                assert!(
                    panel_focus.contains_focused(window, cx),
                    "{key} 焦点不应逃逸到缩进浮层之外"
                );
            });
        }
    }

    // 同一编辑器重复通知保持打开；切换编辑器关闭并释放旧浮层。
    let second = visual
        .update(|_, cx| cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx)));
    settings.update(visual, |s, cx| s.set_active_pane_item(Some(&first), cx));
    assert!(is_indent_open(&settings, visual));
    settings.update(visual, |s, cx| s.set_active_pane_item(Some(&second), cx));
    assert!(!is_indent_open(&settings, visual));
    assert!(settings.read_with(visual, |s, _| s.indentation_panel.is_none()));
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
    assert!(is_indent_open(&settings, visual));
    visual.simulate_keystrokes("tab");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!is_indent_open(&settings, visual));
}

#[gpui::test]
fn encoding_picker_searches_and_supports_save_and_reopen_in_footer(cx: &mut TestAppContext) {
    init_editor_env(cx);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.txt");
    std::fs::write(&path, "你好\n").unwrap();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![dir.path().to_path_buf()],
            Arc::new(crate::test_support::TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .unwrap()
    });
    let source = project
        .update(cx, |p, cx| p.open_buffer(&path, cx))
        .unwrap();
    let multi = cx.new(|cx| zcv_multi_buffer::MultiBuffer::singleton(source.clone(), cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi, cx));
    let settings = cx.new(|cx| BufferSettings::new(Some(project.downgrade()), cx));
    settings.update(cx, |s, cx| s.set_active_pane_item(Some(&editor), cx));
    let (_, visual) = cx.add_window_view(|_, _| SettingsTestHost {
        editor: editor.clone(),
        settings: settings.clone(),
    });
    visual.update(|window, cx| {
        window.activate_window();
        window.focus(&editor.read(cx).focus_handle(), cx);
        settings.update(cx, |s, cx| s.toggle_encoding(window, cx));
    });
    visual.run_until_parked();
    assert!(settings.read_with(visual, |s, _| {
        s.encoding.as_ref().is_some_and(PickerPopover::is_open)
    }));
    assert!(visual.debug_bounds("picker-footer").is_some());

    // 搜索 gbk 命中 GB18030，点击 footer 的「通过编码保存」。
    visual.simulate_input("gbk");
    visual.run_until_parked();
    click_debug(visual, "encoding-save");
    assert!(settings.read_with(visual, |s, _| s.encoding.is_none()));
    source.read_with(visual, |s, _| {
        assert_eq!(s.encoding(), TextEncoding::Gb18030);
        assert!(s.is_dirty());
    });
    visual.update(|window, cx| assert!(editor.read(cx).focus_handle().is_focused(window)));

    // 落盘后再次打开编码选择器，搜索 latin1 并用 Shift+Enter 重新打开。
    project
        .update(visual, |p, cx| {
            p.save_file_buffers(
                vec![(source.clone(), path.clone())],
                zcv_project::FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .unwrap();
    visual.update(|window, cx| settings.update(cx, |s, cx| s.toggle_encoding(window, cx)));
    visual.run_until_parked();
    visual.simulate_input("latin1");
    visual.run_until_parked();
    visual.dispatch_action(zcv_actions::picker::SecondaryConfirm);
    visual.run_until_parked();
    assert!(settings.read_with(visual, |s, _| s.encoding.is_none()));
    source.read_with(visual, |s, _| {
        assert_eq!(s.encoding(), TextEncoding::Windows1252);
        assert!(!s.is_dirty());
    });
}
