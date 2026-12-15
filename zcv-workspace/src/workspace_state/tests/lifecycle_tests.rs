use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{EventEmitter, TestAppContext, VisualTestContext};
use zcv_language::LanguageRegistry;
use zcv_settings::UserSettings;

use super::*;
use crate::{Item, test_support::QuietWatcher};

struct DirtyItem {
    focus: FocusHandle,
    dirty: Rc<Cell<bool>>,
    fail_save: bool,
}
impl EventEmitter<()> for DirtyItem {}
impl Focusable for DirtyItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for DirtyItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl Item for DirtyItem {
    type Event = ();
    fn tab_content_text(&self, _: &App) -> SharedString {
        "未保存文件".into()
    }
    fn is_dirty(&self, _: &App) -> bool {
        self.dirty.get()
    }
    fn can_save(&self, _: &App) -> bool {
        true
    }
    fn save(
        &mut self,
        _: Entity<Project>,
        _: FileSaveConflictPolicy,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        if self.fail_save {
            Task::ready(Err(anyhow::anyhow!("测试写入失败")))
        } else {
            self.dirty.set(false);
            Task::ready(Ok(()))
        }
    }
}

fn workspace(dir: &Path, window: &mut Window, cx: &mut Context<Workspace>) -> Workspace {
    let project = cx.new(|cx| {
        Project::empty_with_watcher(
            Arc::new(LanguageRegistry::new()),
            Arc::new(QuietWatcher),
            cx,
        )
    });
    crate::test_support::init_test_storage(cx);
    Workspace::build(
        project,
        dir.to_path_buf(),
        dir.join("bounds.json"),
        WindowZoom::default(),
        window,
        cx,
        |_, _, _| {},
    )
}

fn add_dirty(
    owner: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    fail_save: bool,
) -> Rc<Cell<bool>> {
    let dirty = Rc::new(Cell::new(true));
    let content = dirty.clone();
    owner.update_in(cx, |workspace, window, cx| {
        let item = cx.new(|cx| DirtyItem {
            focus: cx.focus_handle(),
            dirty: content,
            fail_save,
        });
        workspace.open_item(Box::new(item), window, cx);
    });
    cx.run_until_parked();
    dirty
}

fn prepare(
    owner: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    intent: CloseIntent,
) -> Rc<Cell<Option<bool>>> {
    let result = Rc::new(Cell::new(None));
    let output = result.clone();
    owner.update_in(cx, |workspace, window, cx| {
        let task = workspace.prepare_to_close(intent, window, cx);
        cx.spawn(async move |_, _| output.set(Some(task.await)))
            .detach();
    });
    cx.run_until_parked();
    result
}

fn click_confirm(visual: &mut VisualTestContext, selector: &'static str) {
    assert!(
        visual.pending_prompt().is_none(),
        "工作区生命周期确认不应弹阻塞式系统框"
    );
    visual.update(|window, _| window.refresh());
    let bounds = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("应显示应用内确认浮层按钮 {selector}"));
    visual.simulate_click(bounds.center(), gpui::Modifiers::none());
}

#[gpui::test]
fn replacing_workspace_with_autosave_off_can_be_cancelled(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: AutosaveSetting::Off,
        ..Default::default()
    }));
    let (owner, visual) = cx.add_window_view(|window, cx| workspace(dir.path(), window, cx));
    let dirty = add_dirty(&owner, visual, false);
    let result = prepare(&owner, visual, CloseIntent::ReplaceWorkspace);
    assert_eq!(result.get(), None);
    click_confirm(visual, "confirm-overlay-cancel");
    visual.run_until_parked();
    assert_eq!(result.get(), Some(false));
    assert!(dirty.get());
    assert!(
        !crate::layout_state::path_in(dir.path(), &[]).exists(),
        "取消不能提交替换布局"
    );
}

#[gpui::test]
fn closing_saves_dirty_items_before_committing_layout(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: AutosaveSetting::Off,
        ..Default::default()
    }));
    let (owner, visual) = cx.add_window_view(|window, cx| workspace(dir.path(), window, cx));
    let dirty = add_dirty(&owner, visual, false);
    let result = prepare(&owner, visual, CloseIntent::CloseWindow);
    click_confirm(visual, "confirm-overlay-confirm");
    visual.run_until_parked();
    assert_eq!(result.get(), Some(true));
    assert!(!dirty.get());
    assert!(crate::layout_state::path_in(dir.path(), &[]).exists());
    assert!(dir.path().join("bounds.json").exists());
}

#[gpui::test]
fn saving_failure_prevents_workspace_destruction(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: AutosaveSetting::Off,
        ..Default::default()
    }));
    let (owner, visual) = cx.add_window_view(|window, cx| workspace(dir.path(), window, cx));
    let dirty = add_dirty(&owner, visual, true);
    let result = prepare(&owner, visual, CloseIntent::ReplaceWorkspace);
    click_confirm(visual, "confirm-overlay-confirm");
    visual.run_until_parked();
    assert_eq!(result.get(), Some(false));
    assert!(dirty.get());
    assert!(!crate::layout_state::path_in(dir.path(), &[]).exists());
}

#[gpui::test]
fn explicit_discard_allows_close_without_saving_content(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: AutosaveSetting::Off,
        ..Default::default()
    }));
    let (owner, visual) = cx.add_window_view(|window, cx| workspace(dir.path(), window, cx));
    let dirty = add_dirty(&owner, visual, false);
    let result = prepare(&owner, visual, CloseIntent::CloseWindow);
    click_confirm(visual, "confirm-overlay-skip");
    visual.run_until_parked();
    assert_eq!(result.get(), Some(true));
    assert!(dirty.get(), "放弃只授权关闭，不伪造文档保存点");
}

#[gpui::test]
fn quitting_checks_other_workspaces_before_allowing_exit(cx: &mut TestAppContext) {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: AutosaveSetting::Off,
        ..Default::default()
    }));
    let (_first, _) = cx.add_window_view(|window, cx| workspace(first.path(), window, cx));
    let (other, visual) = cx.add_window_view(|window, cx| workspace(second.path(), window, cx));
    let dirty = add_dirty(&other, visual, false);
    let result = Rc::new(Cell::new(None));
    let output = result.clone();
    visual.update(|_, cx| {
        let task = Workspace::prepare_to_quit(cx);
        cx.spawn(async move |_| output.set(Some(task.await)))
            .detach();
    });
    visual.run_until_parked();
    assert_eq!(result.get(), None);
    click_confirm(visual, "confirm-overlay-cancel");
    visual.run_until_parked();
    assert_eq!(result.get(), Some(false));
    assert!(dirty.get());
}

#[gpui::test]
fn native_close_can_be_cancelled_and_retried(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: AutosaveSetting::Off,
        ..Default::default()
    }));
    let (owner, visual) = cx.add_window_view(|window, cx| workspace(dir.path(), window, cx));
    let dirty = add_dirty(&owner, visual, false);
    owner.update_in(visual, |workspace, window, cx| {
        workspace.close_window(window, cx);
        workspace.close_window(window, cx);
    });
    visual.run_until_parked();
    click_confirm(visual, "confirm-overlay-cancel");
    visual.run_until_parked();
    assert!(dirty.get());
    owner.update_in(visual, |workspace, window, cx| {
        workspace.close_window(window, cx)
    });
    visual.run_until_parked();
    click_confirm(visual, "confirm-overlay-confirm");
    visual.run_until_parked();
    assert!(!dirty.get());
    assert!(cx.windows().is_empty(), "保存成功后应关闭窗口");
}

#[gpui::test]
fn persistence_failure_prevents_close_and_can_be_retried(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("blocked");
    std::fs::write(&blocked, "不能作为目录").unwrap();
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (owner, visual) = cx.add_window_view(|window, cx| {
        let mut workspace = workspace(dir.path(), window, cx);
        workspace.window_bounds_path = blocked.join("bounds.json");
        workspace
    });
    let result = prepare(&owner, visual, CloseIntent::ReplaceWorkspace);
    assert_eq!(result.get(), Some(false));
    assert!(!crate::layout_state::path_in(dir.path(), &[]).exists());
    owner.update(visual, |workspace, _| {
        workspace.window_bounds_path = dir.path().join("bounds.json")
    });
    let result = prepare(&owner, visual, CloseIntent::ReplaceWorkspace);
    assert_eq!(result.get(), Some(true));
    assert!(crate::layout_state::path_in(dir.path(), &[]).exists());
}
