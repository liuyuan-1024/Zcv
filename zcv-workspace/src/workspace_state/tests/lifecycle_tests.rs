use std::{cell::Cell, rc::Rc};

use gpui::{EventEmitter, TestAppContext, VisualTestContext};
use zcv_settings::UserSettings;

use super::*;
use crate::{
    Item,
    test_support::{empty_project_default, workspace_in_dir},
};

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
    workspace_in_dir(
        empty_project_default(cx),
        dir.to_path_buf(),
        dir.join("bounds.json"),
        window,
        cx,
    )
}

fn set_autosave_off(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: AutosaveSetting::Off,
        ..Default::default()
    }));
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

/// 关闭或替换工作区时，确认浮层的取消、保存、保存失败与显式放弃路径。
#[gpui::test]
fn close_confirm_overlay_paths_with_autosave_off(cx: &mut TestAppContext) {
    set_autosave_off(cx);
    let cases = [
        // (intent, fail_save, button, expected_allowed, expected_dirty, expect_layout, expect_bounds)
        (
            CloseIntent::ReplaceWorkspace,
            false,
            "confirm-overlay-cancel",
            false,
            true,
            false,
            false,
        ),
        (
            CloseIntent::CloseWindow,
            false,
            "confirm-overlay-confirm",
            true,
            false,
            true,
            true,
        ),
        (
            CloseIntent::ReplaceWorkspace,
            true,
            "confirm-overlay-confirm",
            false,
            true,
            false,
            false,
        ),
        (
            CloseIntent::CloseWindow,
            false,
            "confirm-overlay-skip",
            true,
            true,
            true,
            true,
        ),
    ];
    for (
        intent,
        fail_save,
        button,
        expected_allowed,
        expected_dirty,
        expect_layout,
        expect_bounds,
    ) in cases
    {
        let dir = tempfile::tempdir().unwrap();
        let (owner, visual) = cx.add_window_view(|window, cx| workspace(dir.path(), window, cx));
        let dirty = add_dirty(&owner, visual, fail_save);
        let result = prepare(&owner, visual, intent);
        assert_eq!(result.get(), None);
        click_confirm(visual, button);
        visual.run_until_parked();
        assert_eq!(result.get(), Some(expected_allowed));
        assert_eq!(dirty.get(), expected_dirty);
        assert_eq!(
            crate::layout_state::path_in(dir.path(), &[]).exists(),
            expect_layout
        );
        if expect_bounds {
            assert!(dir.path().join("bounds.json").exists());
        }
    }
}

#[gpui::test]
fn quitting_checks_other_workspaces_before_allowing_exit(cx: &mut TestAppContext) {
    set_autosave_off(cx);
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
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
    set_autosave_off(cx);
    let dir = tempfile::tempdir().unwrap();
    let (owner, visual) = cx.add_window_view(|window, cx| workspace(dir.path(), window, cx));
    let dirty = add_dirty(&owner, visual, false);
    owner.update_in(visual, |ws, window, cx| {
        ws.close_window(window, cx);
        ws.close_window(window, cx);
    });
    visual.run_until_parked();
    click_confirm(visual, "confirm-overlay-cancel");
    visual.run_until_parked();
    assert!(dirty.get());
    owner.update_in(visual, |ws, window, cx| ws.close_window(window, cx));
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
        let mut ws = workspace(dir.path(), window, cx);
        ws.window_bounds_path = blocked.join("bounds.json");
        ws
    });
    assert_eq!(
        prepare(&owner, visual, CloseIntent::ReplaceWorkspace).get(),
        Some(false)
    );
    assert!(!crate::layout_state::path_in(dir.path(), &[]).exists());
    owner.update(visual, |ws, _| {
        ws.window_bounds_path = dir.path().join("bounds.json")
    });
    assert_eq!(
        prepare(&owner, visual, CloseIntent::ReplaceWorkspace).get(),
        Some(true)
    );
    assert!(crate::layout_state::path_in(dir.path(), &[]).exists());
}
