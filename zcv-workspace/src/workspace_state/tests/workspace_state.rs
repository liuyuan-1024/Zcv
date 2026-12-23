use std::{
    cell::{Cell, RefCell},
    fs,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use gpui::{
    App, AppContext, Bounds, Context, Entity, EventEmitter, FocusHandle, Modifiers, Render, Task,
    TestAppContext, Window, div, point, prelude::*, px, size,
};

use super::super::{DockPosition, LAYOUT_SAVE_THROTTLE, Workspace};
use crate::{
    Item, Panel, WindowZoom, ZoomChange, ZoomTarget,
    dock::{DockEvent, SerializedDockState},
    layout_state,
    panel::PanelEvent,
    test_support::{empty_project, empty_workspace},
};
use zcv_actions::{FocusOrHidePanel, Save};
use zcv_language::LanguageRegistry;
use zcv_project::{FileSaveConflictPolicy, Project};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_theme::typography;

struct ConflictItem {
    focus: FocusHandle,
    path: PathBuf,
    conflicted: Rc<Cell<bool>>,
    saves: Rc<RefCell<Vec<FileSaveConflictPolicy>>>,
    restores: Rc<Cell<usize>>,
}

impl EventEmitter<()> for ConflictItem {}

impl gpui::Focusable for ConflictItem {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ConflictItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}

impl Item for ConflictItem {
    type Event = ();

    fn tab_content_text(&self, _cx: &App) -> gpui::SharedString {
        "冲突文件".into()
    }

    fn item_path(&self, _cx: &App) -> Option<PathBuf> {
        Some(self.path.clone())
    }

    fn can_save(&self, _cx: &App) -> bool {
        true
    }

    fn conflicted_file_paths(&self, _cx: &App) -> Vec<PathBuf> {
        self.conflicted
            .get()
            .then(|| self.path.clone())
            .into_iter()
            .collect()
    }

    fn save(
        &mut self,
        _project: Entity<Project>,
        conflict_policy: FileSaveConflictPolicy,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.saves.borrow_mut().push(conflict_policy);
        self.conflicted.set(false);
        Task::ready(Ok(()))
    }

    fn reload_conflicted_files(
        &mut self,
        _project: Entity<Project>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.restores.set(self.restores.get() + 1);
        self.conflicted.set(false);
        Task::ready(Ok(()))
    }
}

#[gpui::test]
fn lost_window_focus_returns_to_the_active_pane(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    struct FocusLossHost {
        workspace: Entity<Workspace>,
        temporary: FocusHandle,
        show_temporary: bool,
    }

    impl Render for FocusLossHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(self.workspace.clone())
                .when(self.show_temporary, |root| {
                    root.child(div().track_focus(&self.temporary))
                })
        }
    }

    let (host, cx) = cx.add_window_view(|window, cx| FocusLossHost {
        workspace: cx.new(|cx| empty_workspace(test_languages(), window, cx)),
        temporary: cx.focus_handle(),
        show_temporary: true,
    });
    let (workspace, temporary) = cx.read_entity(&host, |host, _| {
        (host.workspace.clone(), host.temporary.clone())
    });
    let pane_focus = cx.read_entity(&workspace, |workspace, cx| {
        workspace.active_pane.read(cx).focus_handle()
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.focus(&temporary, cx));
    host.update_in(cx, |host, _, cx| {
        host.show_temporary = false;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, _| assert!(pane_focus.is_focused(window)));
}

#[gpui::test]
fn saving_a_conflicted_item_shows_one_persistent_choice_toast(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let path = directory.path().join("conflict-item.txt");
    let (workspace, cx) =
        cx.add_window_view(|window, cx| empty_workspace(test_languages(), window, cx));
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.run_until_parked();
    let conflicted = Rc::new(Cell::new(true));
    let saves = Rc::new(RefCell::new(Vec::new()));
    let restores = Rc::new(Cell::new(0));
    let item = cx.new(|cx| ConflictItem {
        focus: cx.focus_handle(),
        path,
        conflicted: conflicted.clone(),
        saves: saves.clone(),
        restores: restores.clone(),
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.active_pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(item), false, window, cx);
        });
        workspace.handle_save(&Save, window, cx);
        workspace.handle_save(&Save, window, cx);
    });
    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.conflict_toasts.len(), 1);
        let id = *workspace.conflict_toasts.values().next().unwrap();
        assert!(workspace.toast_layer.read(cx).contains(id));
    });
    assert!(saves.borrow().is_empty());
    let overwrite = cx.debug_bounds("toast-action-0-0").expect("覆盖按钮应显示");
    let restore = cx.debug_bounds("toast-action-0-1").expect("还原按钮应显示");
    assert!(overwrite.left() < restore.left());
    cx.simulate_click(overwrite.center(), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(*saves.borrow(), vec![FileSaveConflictPolicy::Overwrite]);
    assert_eq!(restores.get(), 0);
    assert!(!conflicted.get());

    conflicted.set(true);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.handle_save(&Save, window, cx);
    });
    let restore = cx
        .debug_bounds("toast-action-1-1")
        .expect("还原按钮应再次显示");
    cx.simulate_click(restore.center(), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(restores.get(), 1);
    assert!(!conflicted.get());
    assert_eq!(*saves.borrow(), vec![FileSaveConflictPolicy::Overwrite]);
}

/// 测试用语言注册表；生产装配层创建应用级唯一实例，测试各自提供一份。
fn test_languages() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::new())
}

fn empty_workspace_with_layout(
    layout_path: PathBuf,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Workspace {
    let project = empty_project(test_languages(), cx);
    crate::test_support::init_test_storage(cx);
    Workspace::build(
        project,
        layout_path.parent().unwrap().to_path_buf(),
        layout_path.with_file_name("bounds.json"),
        WindowZoom::default(),
        window,
        cx,
        |_, _, _| {},
    )
}

struct TestPanel {
    maximization: Entity<crate::PanelMaximization>,
    activations: Vec<bool>,
    focus: FocusHandle,
    activation_focus: FocusHandle,
}

impl TestPanel {
    fn is_maximized(&self, cx: &App) -> bool {
        self.maximization.read(cx).is_maximized()
    }
}

impl EventEmitter<PanelEvent> for TestPanel {}

impl Panel for TestPanel {
    fn default_size(&self, window: &mut Window, _: &mut App) -> gpui::Pixels {
        window.rem_size() * 12.
    }

    fn set_active(&mut self, active: bool, _window: &mut Window, _cx: &mut Context<Self>) {
        self.activations.push(active);
    }

    fn maximization(&self, _cx: &App) -> Option<Entity<crate::PanelMaximization>> {
        Some(self.maximization.clone())
    }

    fn icon() -> &'static str {
        "icons/list_tree.svg"
    }

    fn label() -> &'static str {
        "测试面板"
    }

    fn persistent_name() -> &'static str {
        "test-panel"
    }

    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }

    fn activation_focus_handle(&self, _: &App) -> FocusHandle {
        self.activation_focus.clone()
    }
}

impl Render for TestPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .child(div().track_focus(&self.activation_focus))
    }
}

#[gpui::test]
fn empty_workspace_has_a_project_without_a_worktree(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (workspace, cx) =
        cx.add_window_view(|window, cx| empty_workspace(test_languages(), window, cx));
    let project = cx.read_entity(&workspace, |workspace, _| workspace.project().clone());
    assert!(!cx.read_entity(&project, |project, _| project.has_worktrees()));
}

#[gpui::test]
fn window_zoom_is_independent_and_new_windows_start_at_one_hundred_percent(
    cx: &mut TestAppContext,
) {
    let settings = UserSettings::default();
    let original = settings.content_font_size;
    cx.set_global(SettingsStore::new(settings));
    let (first, cx) =
        cx.add_window_view(|window, cx| empty_workspace(test_languages(), window, cx));
    first.update_in(cx, |workspace, window, cx| {
        workspace.change_zoom(ZoomTarget::Content, ZoomChange::Increase, window, cx);
    });
    let (second, cx) =
        cx.add_window_view(|window, cx| empty_workspace(test_languages(), window, cx));
    cx.read_entity(&first, |workspace, _| {
        assert_eq!(workspace.typography().content_size(), px(original * 1.1));
        assert_eq!(workspace.window_zoom().percent(ZoomTarget::Content), 110);
    });
    cx.read_entity(&second, |workspace, _| {
        assert_eq!(workspace.typography().content_size(), px(original));
        assert_eq!(workspace.window_zoom(), WindowZoom::default());
    });
}

#[gpui::test]
fn window_zoom_projects_through_typography_without_changing_settings(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (workspace, cx) =
        cx.add_window_view(|window, cx| empty_workspace(test_languages(), window, cx));
    let baseline = cx.update(|window, cx| crate::typography_for_window(window, cx).content_size());
    let global_before = cx.update(|_, cx| typography::content_size(cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.change_zoom(ZoomTarget::Content, ZoomChange::Increase, window, cx);
        assert_eq!(workspace.typography().ui_size(), window.rem_size());
        assert_eq!(
            SettingsStore::get(cx).content_font_size,
            f32::from(baseline)
        );
    });
    cx.update(|window, cx| {
        assert_eq!(
            crate::typography_for_window(window, cx).content_size(),
            baseline * 1.1
        );
        assert_eq!(typography::content_size(cx), global_before);
    });
}

#[gpui::test]
fn changing_base_sizes_preserves_zoom_and_reset_uses_the_current_settings(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (workspace, cx) =
        cx.add_window_view(|window, cx| empty_workspace(test_languages(), window, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, window, cx);
        workspace.change_zoom(ZoomTarget::Content, ZoomChange::Decrease, window, cx);
    });
    cx.update(|_, cx| {
        cx.set_global(SettingsStore::new(UserSettings {
            ui_font_size: 20.,
            content_font_size: 30.,
            ..UserSettings::default()
        }))
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let typography = crate::typography_for_window(window, cx);
        assert_eq!(typography.ui_size(), px(22.));
        assert_eq!(typography.content_size(), px(27.));
        assert_eq!(window.rem_size(), typography.ui_size());
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Reset, window, cx);
        assert_eq!(workspace.typography().ui_size(), px(20.));
        assert_eq!(workspace.typography().content_size(), px(27.));
        workspace.change_zoom(ZoomTarget::Content, ZoomChange::Reset, window, cx);
        assert_eq!(workspace.typography().content_size(), px(30.));
        assert_eq!(window.rem_size(), px(20.));
    });
}

#[gpui::test]
fn window_zoom_is_bounded_and_round_trips_without_size_drift(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (workspace, cx) =
        cx.add_window_view(|window, cx| empty_workspace(test_languages(), window, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        let initial = workspace.typography().ui_size();
        for _ in 0..5 {
            workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, window, cx);
        }
        for _ in 0..5 {
            workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Decrease, window, cx);
        }
        assert_eq!(workspace.typography().ui_size(), initial);
        for _ in 0..30 {
            workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Decrease, window, cx);
        }
        assert_eq!(workspace.window_zoom().percent(ZoomTarget::Ui), 50);
        for _ in 0..30 {
            workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, window, cx);
        }
        assert_eq!(workspace.window_zoom().percent(ZoomTarget::Ui), 200);
        assert_eq!(workspace.window_zoom().percent(ZoomTarget::Content), 100);
    });
}

/// 面板必须在恢复开始前完成装配，Dock 和面板自持状态一起恢复。
#[gpui::test]
fn workspace_restores_visible_dock(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let path = layout_state::path_in(directory.path(), &[]);
    let layout = layout_state::WorkspaceLayout {
        version: layout_state::LAYOUT_VERSION,
        docks: crate::dock::DockStructure {
            bottom: SerializedDockState {
                visible: true,
                active_panel: Some("restored-panel".into()),
                size: Some(200.0),
            },
            ..Default::default()
        },
        panels: vec![layout_state::PanelState {
            name: "restored-panel".into(),
            data: serde_json::json!(42),
        }],
        ..Default::default()
    };
    layout_state::save(&path, &layout).unwrap();
    let restored = Rc::new(Cell::new(0));
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        let project = empty_project(test_languages(), cx);
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project,
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |workspace, window, cx| {
                assert_eq!(restored.get(), 0, "装配期间不得开始恢复");
                let panel = cx.new(|cx| RestoredPanel {
                    focus: cx.focus_handle(),
                    value: restored.clone(),
                });
                workspace.register_panel(panel, DockPosition::Bottom, window, cx);
            },
        )
    });
    visual.run_until_parked();
    assert_eq!(restored.get(), 42, "装配的面板必须收到其持久化状态");
    visual.read_entity(&workspace, |workspace, cx| {
        assert!(workspace.bottom_dock.read(cx).is_open());
    });
    for height in [900., 160., 900.] {
        visual.simulate_resize(size(px(1200.), px(height)));
        visual.run_until_parked();
        visual.update(|window, cx| window.draw(cx).clear(cx));
        let dock = visual.debug_bounds("workspace-dock-Bottom").unwrap();
        if height < 200. {
            assert!(dock.size.height < px(height));
        } else {
            assert_eq!(dock.size.height, px(200.));
        }
        visual.read_entity(&workspace, |workspace, cx| {
            assert_eq!(
                workspace.bottom_dock.read(cx).capture_state().size,
                Some(200.)
            );
        });
    }
}

struct RestoredPanel {
    focus: FocusHandle,
    value: Rc<Cell<u64>>,
}

impl EventEmitter<PanelEvent> for RestoredPanel {}
impl Panel for RestoredPanel {
    fn icon() -> &'static str {
        "icons/list_tree.svg"
    }
    fn label() -> &'static str {
        "恢复面板"
    }
    fn persistent_name() -> &'static str {
        "restored-panel"
    }
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
    fn restore_state(
        &mut self,
        state: serde_json::Value,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let value = state
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("测试面板状态必须是整数"))?;
        self.value.set(value);
        Ok(())
    }
}
impl Render for RestoredPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}

/// 回归：dock 开合（set_open 直接调用，非 toggle 路径）应经 DockEvent 触发布局保存。
#[gpui::test]
fn dock_open_change_saves_layout(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let layout_path = crate::layout_state::path_in(directory.path(), &[]);
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        let mut workspace = empty_workspace(test_languages(), window, cx);
        let panel = cx.new(|cx| TestPanel {
            maximization: cx.new(|_| crate::PanelMaximization::default()),
            activations: Vec::new(),
            focus: cx.focus_handle(),
            activation_focus: cx.focus_handle(),
        });
        workspace.register_panel(panel, DockPosition::Bottom, window, cx);
        workspace
    });
    workspace.update(cx, |workspace, _| {
        workspace.layout_directory = layout_path.parent().unwrap().to_path_buf();
    });

    // 直接 set_open(true)：cmd-t 打开终端面板等非 toggle 路径。
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.bottom_dock.update(cx, |dock, cx| {
            dock.set_open(true, window, cx);
        });
    });
    cx.executor().advance_clock(LAYOUT_SAVE_THROTTLE);
    cx.run_until_parked();

    let saved = layout_state::load(&layout_path)
        .unwrap()
        .expect("应保存布局快照");
    assert!(saved.docks.bottom.visible, "dock 开合应触发保存");
}

/// 拖拽与双击重置由工作区约束尺寸，并经 Dock 状态变化触发布局保存。
#[gpui::test]
fn dock_resize_and_reset_save_layout(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let layout_path = crate::layout_state::path_in(directory.path(), &[]);
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        let mut workspace = empty_workspace(test_languages(), window, cx);
        let panel = cx.new(|cx| TestPanel {
            maximization: cx.new(|_| crate::PanelMaximization::default()),
            activations: Vec::new(),
            focus: cx.focus_handle(),
            activation_focus: cx.focus_handle(),
        });
        workspace.register_panel(panel, DockPosition::Bottom, window, cx);
        workspace
    });
    workspace.update(cx, |workspace, _| {
        workspace.layout_directory = layout_path.parent().unwrap().to_path_buf();
    });

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_panel("test-panel", window, cx);
    });
    cx.refresh().unwrap();
    let initial = cx
        .debug_bounds("workspace-dock-Bottom")
        .unwrap()
        .size
        .height;

    // 拖拽调整：尺寸应落盘。
    workspace.update_in(cx, |workspace, window, cx| {
        let bounds = window.bounds();
        workspace.resize_dock_to(
            DockPosition::Bottom,
            point(bounds.size.width / 2.0, bounds.bottom() - px(320.)),
            bounds,
            window,
            cx,
        );
    });
    cx.executor().advance_clock(LAYOUT_SAVE_THROTTLE);
    cx.run_until_parked();
    let saved = layout_state::load(&layout_path)
        .unwrap()
        .expect("应保存布局快照");
    let dragged = saved.docks.bottom.size.expect("拖拽尺寸应保存");
    assert_eq!(dragged, 320.);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, window, cx);
        assert_eq!(
            workspace.bottom_dock.read(cx).capture_state().size,
            Some(dragged)
        );
    });

    cx.refresh().unwrap();
    assert_eq!(
        cx.debug_bounds("workspace-dock-Bottom")
            .unwrap()
            .size
            .height,
        px(dragged)
    );

    // 双击重置：恢复默认尺寸并同样落盘。
    workspace.update_in(cx, |workspace, _window, cx| {
        workspace
            .bottom_dock
            .update(cx, |_, cx| cx.emit(DockEvent::ResetSizeRequested));
    });
    cx.executor().advance_clock(LAYOUT_SAVE_THROTTLE);
    cx.run_until_parked();
    let saved = layout_state::load(&layout_path)
        .unwrap()
        .expect("应保存布局快照");
    assert_eq!(saved.docks.bottom.size, None, "双击重置应清除固定高度");
    cx.refresh().unwrap();
    let height = cx
        .debug_bounds("workspace-dock-Bottom")
        .unwrap()
        .size
        .height;
    assert!(height > initial);
    cx.update(|window, _| assert!((height - window.rem_size() * 12.).abs() < px(1.)));
}

#[gpui::test]
fn closed_dock_stays_in_action_lifecycle_and_can_reopen(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let layout_path = crate::layout_state::path_in(directory.path(), &[]);
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        let mut workspace = empty_workspace_with_layout(layout_path.clone(), window, cx);
        let panel = cx.new(|cx| TestPanel {
            maximization: cx.new(|_| crate::PanelMaximization::default()),
            activations: Vec::new(),
            focus: cx.focus_handle(),
            activation_focus: cx.focus_handle(),
        });
        workspace.register_panel(panel, DockPosition::Left, window, cx);
        workspace
    });
    let focus = cx.read_entity(&workspace, |workspace, _| workspace.focus.clone());
    cx.update(|window, cx| window.focus(&focus, cx));

    cx.dispatch_action(FocusOrHidePanel::new("test-panel"));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.read_entity(&workspace, |workspace, cx| {
        workspace.left_dock.read(cx).is_open()
    }));
    cx.update(|window, cx| {
        let activation_focus = workspace
            .read(cx)
            .left_dock
            .read(cx)
            .active_panel()
            .unwrap()
            .activation_focus_handle(cx);
        assert!(activation_focus.is_focused(window));
    });

    // 快捷键：panel 可见但未聚焦时，只聚焦，不隐藏。
    let center_focus = cx.read_entity(&workspace, |workspace, cx| {
        workspace.active_pane.read(cx).focus_handle()
    });
    cx.update(|window, cx| window.focus(&center_focus, cx));
    cx.dispatch_action(FocusOrHidePanel::new("test-panel"));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.read_entity(&workspace, |workspace, cx| {
        workspace.left_dock.read(cx).is_open()
    }));

    // 快捷键：panel 可见且已聚焦时隐藏。
    cx.dispatch_action(FocusOrHidePanel::new("test-panel"));
    assert!(!cx.read_entity(&workspace, |workspace, cx| {
        workspace.left_dock.read(cx).is_open()
    }));

    // 鼠标按钮路径直接切换可见性，不分派键盘 Action。
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_visibility_from_button(DockPosition::Left, 0, window, cx);
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.read_entity(&workspace, |workspace, cx| {
        workspace.left_dock.read(cx).is_open()
    }));
    cx.update(|window, cx| {
        let activation_focus = workspace
            .read(cx)
            .left_dock
            .read(cx)
            .active_panel()
            .unwrap()
            .activation_focus_handle(cx);
        assert!(activation_focus.is_focused(window));
    });

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_visibility_from_button(DockPosition::Left, 0, window, cx);
    });
    assert!(!cx.read_entity(&workspace, |workspace, cx| {
        workspace.left_dock.read(cx).is_open()
    }));
    cx.update(|window, _| assert!(center_focus.is_focused(window)));

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_visibility_from_button(DockPosition::Left, 0, window, cx);
    });
    cx.update(|window, cx| window.focus(&focus, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_visibility_from_button(DockPosition::Left, 0, window, cx);
    });
    cx.update(|window, _| assert!(focus.is_focused(window)));

    cx.dispatch_action(FocusOrHidePanel::new("test-panel"));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.read_entity(&workspace, |workspace, cx| {
        workspace.left_dock.read(cx).is_open()
    }));

    cx.executor().advance_clock(LAYOUT_SAVE_THROTTLE);
    cx.run_until_parked();
    let saved = layout_state::load(&layout_path)
        .unwrap()
        .expect("应保存布局快照");
    assert!(saved.docks.left.visible);
    assert_eq!(saved.docks.left.active_panel.as_deref(), Some("test-panel"));
}

#[gpui::test]
fn later_workspace_navigation_keeps_the_latest_focus(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时布局目录");
    let layout_path = crate::layout_state::path_in(directory.path(), &[]);
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        let mut workspace = empty_workspace_with_layout(layout_path, window, cx);
        let panel = cx.new(|cx| TestPanel {
            maximization: cx.new(|_| crate::PanelMaximization::default()),
            activations: Vec::new(),
            focus: cx.focus_handle(),
            activation_focus: cx.focus_handle(),
        });
        workspace.register_panel(panel, DockPosition::Bottom, window, cx);
        workspace
    });
    let center_focus = cx.read_entity(&workspace, |workspace, cx| {
        workspace.active_pane.read(cx).focus_handle()
    });

    workspace.update_in(cx, |workspace, window, cx| {
        assert!(workspace.open_panel("test-panel", window, cx));
        workspace.focus_center_pane(window, cx);
    });
    cx.update(|window, _| assert!(center_focus.is_focused(window)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, _| assert!(center_focus.is_focused(window)));
}

#[gpui::test]
fn closing_focused_panel_returns_focus_to_the_center_pane(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时布局目录");
    let layout_path = crate::layout_state::path_in(directory.path(), &[]);
    let panel = cx.new(|cx| TestPanel {
        maximization: cx.new(|_| crate::PanelMaximization::default()),
        activations: Vec::new(),
        focus: cx.focus_handle(),
        activation_focus: cx.focus_handle(),
    });
    let panel_for_registration = panel.clone();
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        let mut workspace = empty_workspace_with_layout(layout_path, window, cx);
        workspace.register_panel(panel_for_registration, DockPosition::Bottom, window, cx);
        workspace
    });
    let center_focus = cx.read_entity(&workspace, |workspace, cx| {
        workspace.active_pane.read(cx).focus_handle()
    });
    workspace.update_in(cx, |workspace, window, cx| {
        assert!(workspace.open_panel("test-panel", window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    panel.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();

    assert!(!cx.read_entity(&workspace, |workspace, cx| {
        workspace.bottom_dock.read(cx).is_open()
    }));
    cx.update(|window, _| assert!(center_focus.is_focused(window)));
}

#[gpui::test]
fn closing_inactive_panel_preserves_active_panel_focus(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let inactive = cx.new(|cx| TestPanel {
        maximization: cx.new(|_| crate::PanelMaximization::default()),
        activations: Vec::new(),
        focus: cx.focus_handle(),
        activation_focus: cx.focus_handle(),
    });
    let active = cx.new(|cx| TestPanel {
        maximization: cx.new(|_| crate::PanelMaximization::default()),
        activations: Vec::new(),
        focus: cx.focus_handle(),
        activation_focus: cx.focus_handle(),
    });
    let active_focus = cx.read_entity(&active, |panel, _| panel.activation_focus.clone());
    let inactive_for_registration = inactive.clone();
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        let mut workspace = empty_workspace(test_languages(), window, cx);
        workspace.register_panel(inactive_for_registration, DockPosition::Bottom, window, cx);
        workspace.register_panel(active, DockPosition::Bottom, window, cx);
        workspace
    });

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_visibility_from_button(DockPosition::Bottom, 1, window, cx);
    });
    cx.update(|window, _| assert!(active_focus.is_focused(window)));

    inactive.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();

    assert!(cx.read_entity(&workspace, |workspace, cx| {
        workspace.bottom_dock.read(cx).is_panel_active(1)
    }));
    cx.update(|window, _| assert!(active_focus.is_focused(window)));
}

#[gpui::test]
fn failed_panel_restoration_preserves_layout_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let path = layout_state::path_in(directory.path(), &[]);
    let layout = layout_state::WorkspaceLayout {
        version: layout_state::LAYOUT_VERSION,
        panels: vec![layout_state::PanelState {
            name: "restored-panel".into(),
            data: serde_json::json!("无效状态"),
        }],
        ..Default::default()
    };
    layout_state::save(&path, &layout).unwrap();
    let original = fs::read(&path).unwrap();
    let value = Rc::new(Cell::new(0));
    let (owner, visual) = cx.add_window_view(|window, cx| {
        let project = empty_project(test_languages(), cx);
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project,
            directory.path().to_path_buf(),
            directory.path().join("bounds.json"),
            WindowZoom::default(),
            window,
            cx,
            |workspace, window, cx| {
                let panel = cx.new(|cx| RestoredPanel {
                    focus: cx.focus_handle(),
                    value: value.clone(),
                });
                workspace.register_panel(panel, DockPosition::Bottom, window, cx);
            },
        )
    });
    visual.run_until_parked();
    owner.update(visual, |workspace, cx| {
        assert_eq!(
            workspace.flush_layout(cx).unwrap(),
            super::super::LayoutCommit::Preserved
        )
    });
    assert_eq!(fs::read(path).unwrap(), original);
    assert_eq!(value.get(), 0);
}

/// 最大化只改变主显示区的分配，侧栏和普通高度保持原值。
#[gpui::test]
fn maximized_bottom_panel_preserves_sidebars_and_normal_height(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let panels: [Entity<TestPanel>; 3] = std::array::from_fn(|_| {
        cx.new(|cx| TestPanel {
            maximization: cx.new(|_| crate::PanelMaximization::default()),
            activations: Vec::new(),
            focus: cx.focus_handle(),
            activation_focus: cx.focus_handle(),
        })
    });
    let bottom = panels[2].clone();
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        let mut workspace = empty_workspace(test_languages(), window, cx);
        for (panel, position) in panels.into_iter().zip([
            DockPosition::Left,
            DockPosition::Right,
            DockPosition::Bottom,
        ]) {
            workspace.register_panel(panel, position, window, cx);
            workspace.toggle_panel_visibility_from_button(position, 0, window, cx);
        }
        workspace
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let left = cx.debug_bounds("workspace-dock-Left").unwrap();
    let right = cx.debug_bounds("workspace-dock-Right").unwrap();
    let normal = cx.debug_bounds("workspace-dock-Bottom").unwrap();
    assert!(
        cx.debug_bounds("workspace-center-pane")
            .unwrap()
            .size
            .height
            > px(0.)
    );

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_maximized(bottom.entity_id(), window, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let expanded = cx.debug_bounds("workspace-maximized-panel").unwrap();
    assert_eq!(cx.debug_bounds("workspace-dock-Left").unwrap(), left);
    assert_eq!(cx.debug_bounds("workspace-dock-Right").unwrap(), right);
    assert_eq!(expanded.size.width, normal.size.width);
    assert!(expanded.size.height > normal.size.height);
    assert_eq!(
        cx.debug_bounds("workspace-center-pane")
            .unwrap()
            .size
            .height,
        px(0.)
    );
    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.bottom_dock.read(cx).capture_state().size, None);
    });

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_maximized(bottom.entity_id(), window, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert_eq!(cx.debug_bounds("workspace-dock-Bottom").unwrap(), normal);
    assert!(
        cx.debug_bounds("workspace-center-pane")
            .unwrap()
            .size
            .height
            > px(0.)
    );
}

/// 隐藏、重新打开和中心区域导航都不改写最大化偏好及普通高度。
#[gpui::test]
fn maximized_bottom_panel_survives_hiding_and_center_focus(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let panel = cx.new(|cx| TestPanel {
        maximization: cx.new(|_| crate::PanelMaximization::default()),
        activations: Vec::new(),
        focus: cx.focus_handle(),
        activation_focus: cx.focus_handle(),
    });
    let registered = panel.clone();
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        let mut workspace = empty_workspace(test_languages(), window, cx);
        workspace.register_panel(registered, DockPosition::Bottom, window, cx);
        workspace.open_panel("test-panel", window, cx);
        workspace.resize_dock_to(
            DockPosition::Bottom,
            point(px(100.), px(420.)),
            Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.))),
            window,
            cx,
        );
        workspace
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_maximized(panel.entity_id(), window, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let center_focus = cx.read_entity(&workspace, |workspace, cx| {
        workspace.active_pane.read(cx).focus_handle()
    });
    // 从面板生命周期请求关闭，与底栏按钮使用同一隐藏路径。
    panel.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();
    cx.read_entity(&workspace, |workspace, cx| {
        let dock = workspace.bottom_dock.read(cx);
        assert!(!dock.is_open());
        assert!(panel.read(cx).is_maximized(cx));
        assert_eq!(dock.capture_state().size, Some(180.));
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_panel("test-panel", window, cx);
    });
    cx.refresh().unwrap();
    cx.read_entity(&workspace, |workspace, cx| {
        assert!(workspace.bottom_dock.read(cx).is_open());
        assert!(panel.read(cx).is_maximized(cx));
    });
    // 直接聚焦中心 Pane，覆盖绕过 focus_center_pane 的文档打开与导航入口。
    cx.update(|window, cx| window.focus(&center_focus, cx));
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.read_entity(&workspace, |workspace, cx| {
        let dock = workspace.bottom_dock.read(cx);
        assert!(!dock.is_open());
        assert!(panel.read(cx).is_maximized(cx));
        assert_eq!(dock.capture_state().size, Some(180.));
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_panel("test-panel", window, cx);
    });
    let item = cx.new(|cx| ConflictItem {
        focus: cx.focus_handle(),
        path: PathBuf::from("center.txt"),
        conflicted: Rc::new(Cell::new(false)),
        saves: Rc::new(RefCell::new(Vec::new())),
        restores: Rc::new(Cell::new(0)),
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_item(Box::new(item), window, cx);
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.read_entity(&workspace, |workspace, cx| {
        let dock = workspace.bottom_dock.read(cx);
        assert!(!dock.is_open(), "新打开的中心 Item 必须可见");
        assert!(panel.read(cx).is_maximized(cx));
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_panel("test-panel", window, cx);
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_maximized(panel.entity_id(), window, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.read_entity(&workspace, |workspace, cx| {
        assert!(!panel.read(cx).is_maximized(cx));
        assert_eq!(
            workspace.bottom_dock.read(cx).capture_state().size,
            Some(180.)
        );
    });
    assert_eq!(
        cx.debug_bounds("workspace-dock-Bottom")
            .unwrap()
            .size
            .height,
        px(180.)
    );
}

/// 放大状态跟随面板身份，切换到同一 Dock 中的另一个面板不会继承它。
#[gpui::test]
fn maximized_panels_keep_independent_preferences_in_one_dock(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let panels: [Entity<TestPanel>; 2] = std::array::from_fn(|_| {
        cx.new(|cx| TestPanel {
            maximization: cx.new(|_| crate::PanelMaximization::default()),
            activations: Vec::new(),
            focus: cx.focus_handle(),
            activation_focus: cx.focus_handle(),
        })
    });
    let [first, second] = panels.clone();
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        let mut workspace = empty_workspace(test_languages(), window, cx);
        for panel in panels {
            workspace.register_panel(panel, DockPosition::Bottom, window, cx);
        }
        workspace
    });
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_maximized(first.entity_id(), window, cx);
    });
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("workspace-maximized-panel").is_some());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_visibility_from_button(DockPosition::Bottom, 1, window, cx);
    });
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("workspace-maximized-panel").is_none());
    assert!(
        cx.debug_bounds("workspace-center-pane")
            .unwrap()
            .size
            .height
            > px(0.)
    );
    assert!(cx.read_entity(&first, |panel, cx| panel.is_maximized(cx)));
    assert!(!cx.read_entity(&second, |panel, cx| panel.is_maximized(cx)));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_maximized(second.entity_id(), window, cx);
    });
    second.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_visibility_from_button(DockPosition::Bottom, 0, window, cx);
    });
    cx.refresh().unwrap();
    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(
            workspace.maximized_panel(cx).unwrap().panel_id(),
            first.entity_id()
        );
    });
    assert!(cx.read_entity(&second, |panel, cx| panel.is_maximized(cx)));
}

/// 隐藏期间切换活动面板只改变选择，真正打开后才开始其激活生命周期。
#[gpui::test]
fn switching_hidden_panels_defers_activation_until_opened(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let panels: [Entity<TestPanel>; 2] = std::array::from_fn(|_| {
        cx.new(|cx| TestPanel {
            maximization: cx.new(|_| crate::PanelMaximization::default()),
            activations: Vec::new(),
            focus: cx.focus_handle(),
            activation_focus: cx.focus_handle(),
        })
    });
    let [first, second] = panels.clone();
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        let mut workspace = empty_workspace(test_languages(), window, cx);
        for panel in panels {
            workspace.register_panel(panel, DockPosition::Bottom, window, cx);
        }
        workspace
    });
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.bottom_dock.update(cx, |dock, cx| {
            dock.activate_panel(1, window, cx);
        });
    });
    assert!(cx.read_entity(&first, |panel, _| panel.activations.is_empty()));
    assert!(cx.read_entity(&second, |panel, _| panel.activations.is_empty()));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.toggle_panel_visibility_from_button(DockPosition::Bottom, 1, window, cx);
    });
    second.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();
    cx.read_entity(&second, |panel, _| {
        assert_eq!(panel.activations, [true, false])
    });
    assert!(cx.read_entity(&first, |panel, _| panel.activations.is_empty()));
}

/// 左右区域的共享空间约束由 Workspace 执行，Dock 不再直接修改对方。
#[gpui::test]
fn dock_resize_coordinates_opposite_sizes_in_the_workspace(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (workspace, cx) =
        cx.add_window_view(|window, cx| empty_workspace(test_languages(), window, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        for position in [DockPosition::Left, DockPosition::Right] {
            let panel = cx.new(|cx| TestPanel {
                maximization: cx.new(|_| crate::PanelMaximization::default()),
                activations: Vec::new(),
                focus: cx.focus_handle(),
                activation_focus: cx.focus_handle(),
            });
            workspace.register_panel(panel, position, window, cx);
        }
        let bounds = window.bounds();
        let minimum = crate::dock::min_size(window);
        for (position, cursor) in [
            (DockPosition::Left, bounds.bottom_right()),
            (DockPosition::Right, bounds.origin),
        ] {
            workspace.resize_dock_to(position, cursor, bounds, window, cx);
            let [left, right] = [&workspace.left_dock, &workspace.right_dock]
                .map(|dock| dock.update(cx, |dock, cx| dock.size(window, cx)));
            assert!(left >= minimum && right >= minimum);
            assert!(left + right <= bounds.size.width - minimum);
        }
    });
}
