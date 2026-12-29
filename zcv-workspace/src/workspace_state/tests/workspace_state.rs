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
use zcv_actions::{FocusOrHidePanel, Save};
use zcv_language::LanguageRegistry;
use zcv_project::{FileSaveConflictPolicy, Project};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_theme::typography;

use super::super::{DockPosition, LAYOUT_SAVE_THROTTLE, Workspace};
use crate::{
    Item, Panel, WindowZoom, ZoomChange, ZoomTarget,
    dock::{DockEvent, SerializedDockState},
    layout_state,
    panel::PanelEvent,
    test_support::{empty_project, empty_workspace},
};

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

struct ConflictItem {
    focus: FocusHandle,
    path: PathBuf,
    conflicted: Rc<Cell<bool>>,
    saves: Rc<RefCell<Vec<FileSaveConflictPolicy>>>,
    restores: Rc<Cell<usize>>,
}
impl EventEmitter<()> for ConflictItem {}
impl gpui::Focusable for ConflictItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl Render for ConflictItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}
impl Item for ConflictItem {
    type Event = ();
    fn tab_content_text(&self, _: &App) -> gpui::SharedString {
        "冲突文件".into()
    }
    fn item_path(&self, _: &App) -> Option<PathBuf> {
        Some(self.path.clone())
    }
    fn can_save(&self, _: &App) -> bool {
        true
    }
    fn conflicted_file_paths(&self, _: &App) -> Vec<PathBuf> {
        self.conflicted
            .get()
            .then(|| self.path.clone())
            .into_iter()
            .collect()
    }
    fn save(
        &mut self,
        _: Entity<Project>,
        conflict_policy: FileSaveConflictPolicy,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.saves.borrow_mut().push(conflict_policy);
        self.conflicted.set(false);
        Task::ready(Ok(()))
    }
    fn reload_conflicted_files(
        &mut self,
        _: Entity<Project>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.restores.set(self.restores.get() + 1);
        self.conflicted.set(false);
        Task::ready(Ok(()))
    }
}

struct TestPanel {
    maximization: Entity<crate::PanelMaximization>,
    activations: Vec<bool>,
    focus: FocusHandle,
    activation_focus: FocusHandle,
}
impl TestPanel {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            maximization: cx.new(|_| crate::PanelMaximization::default()),
            activations: Vec::new(),
            focus: cx.focus_handle(),
            activation_focus: cx.focus_handle(),
        }
    }
    fn is_maximized(&self, cx: &App) -> bool {
        self.maximization.read(cx).is_maximized()
    }
}
impl EventEmitter<PanelEvent> for TestPanel {}
impl Panel for TestPanel {
    fn default_size(&self, window: &mut Window, _: &mut App) -> gpui::Pixels {
        window.rem_size() * 12.
    }
    fn set_active(&mut self, active: bool, _: &mut Window, _: &mut Context<Self>) {
        self.activations.push(active);
    }
    fn maximization(&self, _: &App) -> Option<Entity<crate::PanelMaximization>> {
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
        self.value.set(
            state
                .as_u64()
                .ok_or_else(|| anyhow::anyhow!("测试面板状态必须是整数"))?,
        );
        Ok(())
    }
}
impl Render for RestoredPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().track_focus(&self.focus)
    }
}

#[gpui::test]
fn saving_a_conflicted_item_shows_one_persistent_choice_toast(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conflict-item.txt");
    let (workspace, cx) = cx.add_window_view(|w, cx| empty_workspace(test_languages(), w, cx));
    cx.update(|_, cx| cx.set_reduce_motion(true));
    cx.run_until_parked();
    let (conflicted, saves, restores) = (
        Rc::new(Cell::new(true)),
        Rc::new(RefCell::new(Vec::new())),
        Rc::new(Cell::new(0)),
    );
    let item = cx.new(|cx| ConflictItem {
        focus: cx.focus_handle(),
        path,
        conflicted: conflicted.clone(),
        saves: saves.clone(),
        restores: restores.clone(),
    });
    workspace.update_in(cx, |ws, w, cx| {
        ws.active_pane
            .update(cx, |p, cx| p.open_item(Box::new(item), false, w, cx));
        ws.handle_save(&Save, w, cx);
        ws.handle_save(&Save, w, cx);
    });
    cx.read_entity(&workspace, |ws, cx| {
        assert_eq!(ws.conflict_toasts.len(), 1);
        assert!(
            ws.toast_layer
                .read(cx)
                .contains(*ws.conflict_toasts.values().next().unwrap())
        );
    });
    assert!(saves.borrow().is_empty());

    let overwrite = cx.debug_bounds("toast-action-0-0").unwrap();
    let restore = cx.debug_bounds("toast-action-0-1").unwrap();
    assert!(overwrite.left() < restore.left());
    cx.simulate_click(overwrite.center(), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(*saves.borrow(), vec![FileSaveConflictPolicy::Overwrite]);
    assert_eq!((restores.get(), conflicted.get()), (0, false));

    conflicted.set(true);
    workspace.update_in(cx, |ws, w, cx| ws.handle_save(&Save, w, cx));
    let restore_center = cx.debug_bounds("toast-action-1-1").unwrap().center();
    cx.simulate_click(restore_center, Modifiers::default());
    cx.run_until_parked();
    assert_eq!((restores.get(), conflicted.get()), (1, false));
    assert_eq!(*saves.borrow(), vec![FileSaveConflictPolicy::Overwrite]);
}

#[gpui::test]
fn window_zoom_isolation_typography_settings_and_bounds(cx: &mut TestAppContext) {
    let settings = UserSettings::default();
    let original = settings.content_font_size;
    cx.set_global(SettingsStore::new(settings));

    // 窗口独立缩放与空工作区无 worktree
    let (first, cx) = cx.add_window_view(|w, cx| empty_workspace(test_languages(), w, cx));
    let project = cx.read_entity(&first, |ws, _| ws.project().clone());
    assert!(!cx.read_entity(&project, |p, _| p.has_worktrees()));
    let baseline = cx.update(|w, cx| crate::typography_for_window(w, cx).content_size());
    let global_before = cx.update(|_, cx| typography::content_size(cx));

    first.update_in(cx, |ws, w, cx| {
        ws.change_zoom(ZoomTarget::Content, ZoomChange::Increase, w, cx);
        assert_eq!(ws.typography().ui_size(), w.rem_size());
        assert_eq!(
            SettingsStore::get(cx).content_font_size,
            f32::from(baseline)
        );
    });
    cx.update(|w, cx| {
        assert_eq!(
            crate::typography_for_window(w, cx).content_size(),
            baseline * 1.1
        );
        assert_eq!(typography::content_size(cx), global_before);
    });

    let (second, cx) = cx.add_window_view(|w, cx| empty_workspace(test_languages(), w, cx));
    cx.read_entity(&first, |ws, _| {
        assert_eq!(ws.typography().content_size(), px(original * 1.1));
        assert_eq!(ws.window_zoom().percent(ZoomTarget::Content), 110);
    });
    cx.read_entity(&second, |ws, _| {
        assert_eq!(ws.typography().content_size(), px(original));
        assert_eq!(ws.window_zoom(), WindowZoom::default());
    });

    // 基础字号变更保留缩放且重置使用最新设置
    second.update_in(cx, |ws, w, cx| {
        ws.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, w, cx);
        ws.change_zoom(ZoomTarget::Content, ZoomChange::Decrease, w, cx);
    });
    cx.update(|_, cx| {
        cx.set_global(SettingsStore::new(UserSettings {
            ui_font_size: 20.,
            content_font_size: 30.,
            ..UserSettings::default()
        }))
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        let t = crate::typography_for_window(w, cx);
        assert_eq!(
            (t.ui_size(), t.content_size(), w.rem_size()),
            (px(22.), px(27.), px(22.))
        );
    });
    second.update_in(cx, |ws, w, cx| {
        ws.change_zoom(ZoomTarget::Ui, ZoomChange::Reset, w, cx);
        assert_eq!(
            (ws.typography().ui_size(), ws.typography().content_size()),
            (px(20.), px(27.))
        );
        ws.change_zoom(ZoomTarget::Content, ZoomChange::Reset, w, cx);
        assert_eq!(
            (ws.typography().content_size(), w.rem_size()),
            (px(30.), px(20.))
        );
    });

    // 上下界与往返无漂移
    second.update_in(cx, |ws, w, cx| {
        let initial = ws.typography().ui_size();
        for _ in 0..5 {
            ws.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, w, cx);
        }
        for _ in 0..5 {
            ws.change_zoom(ZoomTarget::Ui, ZoomChange::Decrease, w, cx);
        }
        assert_eq!(ws.typography().ui_size(), initial);
        for _ in 0..30 {
            ws.change_zoom(ZoomTarget::Ui, ZoomChange::Decrease, w, cx);
        }
        assert_eq!(ws.window_zoom().percent(ZoomTarget::Ui), 50);
        for _ in 0..30 {
            ws.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, w, cx);
        }
        assert_eq!(
            (
                ws.window_zoom().percent(ZoomTarget::Ui),
                ws.window_zoom().percent(ZoomTarget::Content)
            ),
            (200, 100)
        );
    });
}

#[gpui::test]
fn workspace_restores_dock_and_preserves_snapshot_on_panel_error(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 1. 正常恢复可见 Dock 与面板状态
    let dir = tempfile::tempdir().unwrap();
    let path = layout_state::path_in(dir.path(), &[]);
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
    let (workspace, visual) = cx.add_window_view(|w, cx| {
        let project = empty_project(test_languages(), cx);
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project,
            dir.path().to_path_buf(),
            dir.path().join("bounds.json"),
            WindowZoom::default(),
            w,
            cx,
            |ws, w, cx| {
                assert_eq!(restored.get(), 0);
                let panel = cx.new(|cx| RestoredPanel {
                    focus: cx.focus_handle(),
                    value: restored.clone(),
                });
                ws.register_panel(panel, DockPosition::Bottom, w, cx);
            },
        )
    });
    visual.run_until_parked();
    assert_eq!(restored.get(), 42);
    assert!(visual.read_entity(&workspace, |ws, cx| ws.bottom_dock.read(cx).is_open()));
    for height in [900., 160., 900.] {
        visual.simulate_resize(size(px(1200.), px(height)));
        visual.run_until_parked();
        visual.update(|w, cx| w.draw(cx).clear(cx));
        let dock = visual.debug_bounds("workspace-dock-Bottom").unwrap();
        if height < 200. {
            assert!(dock.size.height < px(height));
        } else {
            assert_eq!(dock.size.height, px(200.));
        }
        assert_eq!(
            visual.read_entity(&workspace, |ws, cx| ws
                .bottom_dock
                .read(cx)
                .capture_state()
                .size),
            Some(200.)
        );
    }

    // 2. 面板恢复失败时保留原布局文件不覆盖
    let dir2 = tempfile::tempdir().unwrap();
    let path2 = layout_state::path_in(dir2.path(), &[]);
    let bad = layout_state::WorkspaceLayout {
        version: layout_state::LAYOUT_VERSION,
        panels: vec![layout_state::PanelState {
            name: "restored-panel".into(),
            data: serde_json::json!("无效状态"),
        }],
        ..Default::default()
    };
    layout_state::save(&path2, &bad).unwrap();
    let original = fs::read(&path2).unwrap();
    let value = Rc::new(Cell::new(0));
    let (owner, visual) = cx.add_window_view(|w, cx| {
        let project = empty_project(test_languages(), cx);
        crate::test_support::init_test_storage(cx);
        Workspace::build(
            project,
            dir2.path().to_path_buf(),
            dir2.path().join("bounds.json"),
            WindowZoom::default(),
            w,
            cx,
            |ws, w, cx| {
                let panel = cx.new(|cx| RestoredPanel {
                    focus: cx.focus_handle(),
                    value: value.clone(),
                });
                ws.register_panel(panel, DockPosition::Bottom, w, cx);
            },
        )
    });
    visual.run_until_parked();
    owner.update(visual, |ws, cx| {
        assert_eq!(
            ws.flush_layout(cx).unwrap(),
            super::super::LayoutCommit::Preserved
        )
    });
    assert_eq!((fs::read(path2).unwrap(), value.get()), (original, 0));
}

#[gpui::test]
fn dock_open_resize_reset_and_opposite_coordination(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let layout_path = layout_state::path_in(dir.path(), &[]);
    let (workspace, cx) = cx.add_window_view(|w, cx| {
        let mut ws = empty_workspace(test_languages(), w, cx);
        let panel = cx.new(TestPanel::new);
        ws.register_panel(panel, DockPosition::Bottom, w, cx);
        ws
    });
    workspace.update(cx, |ws, _| {
        ws.layout_directory = layout_path.parent().unwrap().to_path_buf()
    });

    // set_open 路径触发布局保存
    workspace.update_in(cx, |ws, w, cx| {
        ws.bottom_dock.update(cx, |d, cx| d.set_open(true, w, cx))
    });
    cx.executor().advance_clock(LAYOUT_SAVE_THROTTLE);
    cx.run_until_parked();
    assert!(
        layout_state::load(&layout_path)
            .unwrap()
            .unwrap()
            .docks
            .bottom
            .visible
    );

    cx.refresh().unwrap();
    let initial = cx
        .debug_bounds("workspace-dock-Bottom")
        .unwrap()
        .size
        .height;

    // 拖拽调整尺寸落盘且缩放不改写像素高度
    workspace.update_in(cx, |ws, w, cx| {
        let bounds = w.bounds();
        ws.resize_dock_to(
            DockPosition::Bottom,
            point(bounds.size.width / 2.0, bounds.bottom() - px(320.)),
            bounds,
            w,
            cx,
        );
    });
    cx.executor().advance_clock(LAYOUT_SAVE_THROTTLE);
    cx.run_until_parked();
    let dragged = layout_state::load(&layout_path)
        .unwrap()
        .unwrap()
        .docks
        .bottom
        .size
        .unwrap();
    assert_eq!(dragged, 320.);
    workspace.update_in(cx, |ws, w, cx| {
        ws.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, w, cx);
        assert_eq!(ws.bottom_dock.read(cx).capture_state().size, Some(dragged));
    });
    cx.refresh().unwrap();
    assert_eq!(
        cx.debug_bounds("workspace-dock-Bottom")
            .unwrap()
            .size
            .height,
        px(dragged)
    );

    // 双击重置清除固定高度并恢复默认尺寸
    workspace.update_in(cx, |ws, _, cx| {
        ws.bottom_dock
            .update(cx, |_, cx| cx.emit(DockEvent::ResetSizeRequested))
    });
    cx.executor().advance_clock(LAYOUT_SAVE_THROTTLE);
    cx.run_until_parked();
    assert_eq!(
        layout_state::load(&layout_path)
            .unwrap()
            .unwrap()
            .docks
            .bottom
            .size,
        None
    );
    cx.refresh().unwrap();
    let height = cx
        .debug_bounds("workspace-dock-Bottom")
        .unwrap()
        .size
        .height;
    assert!(height > initial);
    cx.update(|w, _| assert!((height - w.rem_size() * 12.).abs() < px(1.)));

    // 左右 Dock 共享空间约束
    workspace.update_in(cx, |ws, w, cx| {
        for pos in [DockPosition::Left, DockPosition::Right] {
            let p = cx.new(TestPanel::new);
            ws.register_panel(p, pos, w, cx);
        }
        let bounds = w.bounds();
        let min = crate::dock::min_size(w);
        for (pos, cursor) in [
            (DockPosition::Left, bounds.bottom_right()),
            (DockPosition::Right, bounds.origin),
        ] {
            ws.resize_dock_to(pos, cursor, bounds, w, cx);
            let [l, r] =
                [&ws.left_dock, &ws.right_dock].map(|d| d.update(cx, |d, cx| d.size(w, cx)));
            assert!(l >= min && r >= min && l + r <= bounds.size.width - min);
        }
    });
}

#[gpui::test]
fn closed_dock_stays_in_action_lifecycle_and_can_reopen(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let layout_path = layout_state::path_in(dir.path(), &[]);
    let (workspace, cx) = cx.add_window_view(|w, cx| {
        let mut ws = empty_workspace_with_layout(layout_path.clone(), w, cx);
        let panel = cx.new(TestPanel::new);
        ws.register_panel(panel, DockPosition::Left, w, cx);
        ws
    });
    let focus = cx.read_entity(&workspace, |ws, _| ws.focus.clone());
    let center_focus = cx.read_entity(&workspace, |ws, cx| ws.active_pane.read(cx).focus_handle());
    cx.update(|w, cx| w.focus(&focus, cx));

    let is_open = |cx: &gpui::VisualTestContext| {
        cx.read_entity(&workspace, |ws, cx| ws.left_dock.read(cx).is_open())
    };

    cx.dispatch_action(FocusOrHidePanel::new("test-panel"));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(is_open(cx));
    cx.update(|w, cx| {
        assert!(
            workspace
                .read(cx)
                .left_dock
                .read(cx)
                .active_panel()
                .unwrap()
                .activation_focus_handle(cx)
                .is_focused(w)
        )
    });

    // 可见未聚焦 → 只聚焦；可见已聚焦 → 隐藏
    cx.update(|w, cx| w.focus(&center_focus, cx));
    cx.dispatch_action(FocusOrHidePanel::new("test-panel"));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(is_open(cx));
    cx.dispatch_action(FocusOrHidePanel::new("test-panel"));
    assert!(!is_open(cx));

    // 鼠标按钮切换可见性并归还焦点
    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_visibility_from_button(DockPosition::Left, 0, w, cx)
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(is_open(cx));
    cx.update(|w, cx| {
        assert!(
            workspace
                .read(cx)
                .left_dock
                .read(cx)
                .active_panel()
                .unwrap()
                .activation_focus_handle(cx)
                .is_focused(w)
        )
    });

    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_visibility_from_button(DockPosition::Left, 0, w, cx)
    });
    assert!(!is_open(cx));
    cx.update(|w, _| assert!(center_focus.is_focused(w)));

    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_visibility_from_button(DockPosition::Left, 0, w, cx)
    });
    cx.update(|w, cx| w.focus(&focus, cx));
    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_visibility_from_button(DockPosition::Left, 0, w, cx)
    });
    cx.update(|w, _| assert!(focus.is_focused(w)));

    cx.dispatch_action(FocusOrHidePanel::new("test-panel"));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(is_open(cx));
    cx.executor().advance_clock(LAYOUT_SAVE_THROTTLE);
    cx.run_until_parked();
    let saved = layout_state::load(&layout_path).unwrap().unwrap();
    assert!(
        saved.docks.left.visible && saved.docks.left.active_panel.as_deref() == Some("test-panel")
    );
}

#[gpui::test]
fn panel_focus_recovery_navigation_and_close_semantics(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 临时焦点宿主卸载后焦点回到活动 Pane
    struct FocusLossHost {
        workspace: Entity<Workspace>,
        temporary: FocusHandle,
        show_temporary: bool,
    }
    impl Render for FocusLossHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(self.workspace.clone())
                .when(self.show_temporary, |r| {
                    r.child(div().track_focus(&self.temporary))
                })
        }
    }
    let (host, cx) = cx.add_window_view(|w, cx| FocusLossHost {
        workspace: cx.new(|cx| empty_workspace(test_languages(), w, cx)),
        temporary: cx.focus_handle(),
        show_temporary: true,
    });
    let (ws, temp) = cx.read_entity(&host, |h, _| (h.workspace.clone(), h.temporary.clone()));
    let pane_focus = cx.read_entity(&ws, |ws, cx| ws.active_pane.read(cx).focus_handle());
    cx.run_until_parked();
    cx.update(|w, cx| w.focus(&temp, cx));
    host.update_in(cx, |h, _, cx| {
        h.show_temporary = false;
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|w, _| assert!(pane_focus.is_focused(w)));

    // 2. 连续导航保留最新焦点 & 关闭聚焦面板焦点回中心 Pane
    let dir = tempfile::tempdir().unwrap();
    let layout_path = layout_state::path_in(dir.path(), &[]);
    let panel = cx.new(TestPanel::new);
    let p_reg = panel.clone();
    let (workspace, cx) = cx.add_window_view(move |w, cx| {
        let mut ws = empty_workspace_with_layout(layout_path, w, cx);
        ws.register_panel(p_reg, DockPosition::Bottom, w, cx);
        ws
    });
    let center_focus = cx.read_entity(&workspace, |ws, cx| ws.active_pane.read(cx).focus_handle());
    workspace.update_in(cx, |ws, w, cx| {
        assert!(ws.open_panel("test-panel", w, cx));
        ws.focus_center_pane(w, cx);
    });
    cx.update(|w, _| assert!(center_focus.is_focused(w)));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, _| assert!(center_focus.is_focused(w)));

    workspace.update_in(cx, |ws, w, cx| assert!(ws.open_panel("test-panel", w, cx)));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    panel.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();
    assert!(!cx.read_entity(&workspace, |ws, cx| ws.bottom_dock.read(cx).is_open()));
    cx.update(|w, _| assert!(center_focus.is_focused(w)));

    // 3. 关闭非活动面板保留活动面板焦点
    let inactive = cx.new(TestPanel::new);
    let active = cx.new(TestPanel::new);
    let active_focus = cx.read_entity(&active, |p, _| p.activation_focus.clone());
    let inact_reg = inactive.clone();
    let (workspace, cx) = cx.add_window_view(move |w, cx| {
        let mut ws = empty_workspace(test_languages(), w, cx);
        ws.register_panel(inact_reg, DockPosition::Bottom, w, cx);
        ws.register_panel(active, DockPosition::Bottom, w, cx);
        ws
    });
    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_visibility_from_button(DockPosition::Bottom, 1, w, cx)
    });
    cx.update(|w, _| assert!(active_focus.is_focused(w)));
    inactive.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();
    assert!(cx.read_entity(&workspace, |ws, cx| {
        ws.bottom_dock.read(cx).is_panel_active(1)
    }));
    cx.update(|w, _| assert!(active_focus.is_focused(w)));
}

#[gpui::test]
fn maximized_panel_geometry_hiding_independence_and_deferred_activation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 最大化底栏保持左右侧栏和还原后的普通高度
    let panels: [Entity<TestPanel>; 3] = std::array::from_fn(|_| cx.new(TestPanel::new));
    let bottom = panels[2].clone();
    let (workspace, cx) = cx.add_window_view(move |w, cx| {
        let mut ws = empty_workspace(test_languages(), w, cx);
        for (p, pos) in panels.into_iter().zip([
            DockPosition::Left,
            DockPosition::Right,
            DockPosition::Bottom,
        ]) {
            ws.register_panel(p, pos, w, cx);
            ws.toggle_panel_visibility_from_button(pos, 0, w, cx);
        }
        ws
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let (left, right, normal) = (
        cx.debug_bounds("workspace-dock-Left").unwrap(),
        cx.debug_bounds("workspace-dock-Right").unwrap(),
        cx.debug_bounds("workspace-dock-Bottom").unwrap(),
    );
    assert!(
        cx.debug_bounds("workspace-center-pane")
            .unwrap()
            .size
            .height
            > px(0.)
    );

    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_maximized(bottom.entity_id(), w, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let expanded = cx.debug_bounds("workspace-maximized-panel").unwrap();
    assert_eq!(
        (
            cx.debug_bounds("workspace-dock-Left").unwrap(),
            cx.debug_bounds("workspace-dock-Right").unwrap()
        ),
        (left, right)
    );
    assert!(expanded.size.width == normal.size.width && expanded.size.height > normal.size.height);
    assert_eq!(
        cx.debug_bounds("workspace-center-pane")
            .unwrap()
            .size
            .height,
        px(0.)
    );
    assert_eq!(
        cx.read_entity(&workspace, |ws, cx| ws
            .bottom_dock
            .read(cx)
            .capture_state()
            .size),
        None
    );

    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_maximized(bottom.entity_id(), w, cx)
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

    // 2. 隐藏、中心聚焦、打开中心 Item 后仍保留最大化偏好及普通高度
    let panel = cx.new(TestPanel::new);
    let p_reg = panel.clone();
    let (workspace, cx) = cx.add_window_view(move |w, cx| {
        let mut ws = empty_workspace(test_languages(), w, cx);
        ws.register_panel(p_reg, DockPosition::Bottom, w, cx);
        ws.open_panel("test-panel", w, cx);
        ws.resize_dock_to(
            DockPosition::Bottom,
            point(px(100.), px(420.)),
            Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.))),
            w,
            cx,
        );
        ws
    });
    cx.update(|w, _| w.activate_window());
    cx.run_until_parked();
    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_maximized(panel.entity_id(), w, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let center_focus = cx.read_entity(&workspace, |ws, cx| ws.active_pane.read(cx).focus_handle());

    panel.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();
    cx.read_entity(&workspace, |ws, cx| {
        let dock = ws.bottom_dock.read(cx);
        assert!(
            !dock.is_open()
                && panel.read(cx).is_maximized(cx)
                && dock.capture_state().size == Some(180.)
        );
    });
    workspace.update_in(cx, |ws, w, cx| ws.open_panel("test-panel", w, cx));
    cx.refresh().unwrap();
    cx.update(|w, cx| w.focus(&center_focus, cx));
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(!cx.read_entity(&workspace, |ws, cx| ws.bottom_dock.read(cx).is_open()));

    workspace.update_in(cx, |ws, w, cx| ws.open_panel("test-panel", w, cx));
    let item = cx.new(|cx| ConflictItem {
        focus: cx.focus_handle(),
        path: PathBuf::from("center.txt"),
        conflicted: Rc::new(Cell::new(false)),
        saves: Rc::new(RefCell::new(Vec::new())),
        restores: Rc::new(Cell::new(0)),
    });
    workspace.update_in(cx, |ws, w, cx| ws.open_item(Box::new(item), w, cx));
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(!cx.read_entity(&workspace, |ws, cx| ws.bottom_dock.read(cx).is_open()));

    workspace.update_in(cx, |ws, w, cx| {
        ws.open_panel("test-panel", w, cx);
        ws.toggle_panel_maximized(panel.entity_id(), w, cx);
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert_eq!(
        cx.debug_bounds("workspace-dock-Bottom")
            .unwrap()
            .size
            .height,
        px(180.)
    );

    // 3. 同 Dock 多面板独立最大化偏好 & 隐藏期间切换延迟激活
    let panels: [Entity<TestPanel>; 2] = std::array::from_fn(|_| cx.new(TestPanel::new));
    let [first, second] = panels.clone();
    let (workspace, cx) = cx.add_window_view(move |w, cx| {
        let mut ws = empty_workspace(test_languages(), w, cx);
        for p in panels {
            ws.register_panel(p, DockPosition::Bottom, w, cx);
        }
        ws
    });
    cx.run_until_parked();
    workspace.update_in(cx, |ws, w, cx| {
        ws.bottom_dock
            .update(cx, |d, cx| d.activate_panel(1, w, cx))
    });
    assert!(cx.read_entity(&first, |p, _| p.activations.is_empty()));
    assert!(cx.read_entity(&second, |p, _| p.activations.is_empty()));

    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_visibility_from_button(DockPosition::Bottom, 1, w, cx)
    });
    second.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&second, |p, _| p.activations.clone()),
        [true, false]
    );

    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_maximized(first.entity_id(), w, cx)
    });
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("workspace-maximized-panel").is_some());
    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_visibility_from_button(DockPosition::Bottom, 1, w, cx)
    });
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("workspace-maximized-panel").is_none());
    assert!(
        cx.read_entity(&first, |p, cx| p.is_maximized(cx))
            && !cx.read_entity(&second, |p, cx| p.is_maximized(cx))
    );

    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_maximized(second.entity_id(), w, cx)
    });
    second.update(cx, |_, cx| cx.emit(PanelEvent::Close));
    cx.run_until_parked();
    workspace.update_in(cx, |ws, w, cx| {
        ws.toggle_panel_visibility_from_button(DockPosition::Bottom, 0, w, cx)
    });
    cx.refresh().unwrap();
    assert_eq!(
        cx.read_entity(&workspace, |ws, cx| ws
            .maximized_panel(cx)
            .unwrap()
            .panel_id()),
        first.entity_id()
    );
    assert!(cx.read_entity(&second, |p, cx| p.is_maximized(cx)));
}
