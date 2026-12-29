//! 终端面板行为测试：启动、标签与焦点。

use std::{path::Path, sync::Arc};

use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use zcv_actions::{CloseTab, SplitDown, SplitRight};
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{
    DockPosition, PaneEvent, PaneSplitState, Panel as _, SplitDirection, WindowZoom, Workspace,
    WorkspaceStorage,
};

use super::{TerminalPanel, project_terminal_cwd};
use crate::{Terminal, TerminalBuilder, TerminalView, tests::support::display_only_terminal};

struct PassiveWatcher;

impl Watcher for PassiveWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }
    fn watch(&self, _latency: std::time::Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

fn new_project(cx: &mut TestAppContext, root: Option<&Path>) -> Entity<Project> {
    cx.new(|cx| match root {
        Some(dir) => Project::new_with_watcher(
            vec![dir.to_path_buf()],
            Arc::new(PassiveWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目根目录应可规范化"),
        None => Project::empty_with_watcher(
            Arc::new(LanguageRegistry::new()),
            Arc::new(PassiveWatcher),
            cx,
        ),
    })
}

fn setup_workspace_panel<'a>(
    cx: &'a mut TestAppContext,
    root: Option<&Path>,
) -> (
    Entity<Workspace>,
    Entity<TerminalPanel>,
    &'a mut VisualTestContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let storage = tempfile::tempdir().expect("应创建独立的工作区存储目录");
    cx.set_global(WorkspaceStorage::new(storage.path().to_path_buf()));
    cx.on_quit(move || drop(storage));

    let project = new_project(cx, root);
    let (workspace, cx) = cx.add_window_view({
        let project = project.clone();
        move |window, cx| {
            Workspace::new_with_project(project, WindowZoom::default(), window, cx, |_, _, _| {})
        }
    });
    let panel = cx.update(|window, cx| {
        let project = project.clone();
        let ws = workspace.downgrade();
        cx.new(|cx| TerminalPanel::new(project, ws, |_, _| gpui::px(200.), window, cx))
    });
    (workspace, panel, cx)
}

fn new_terminal_view(cx: &mut VisualTestContext) -> (Entity<Terminal>, Entity<TerminalView>) {
    let terminal = cx.new(|cx| display_only_terminal(&TerminalBuilder::new(), cx));
    let view = cx.new(|cx| TerminalView::new(terminal.clone(), cx));
    (terminal, view)
}

fn open_panel_with_views(
    cx: &mut VisualTestContext,
    workspace: &Entity<Workspace>,
    panel: &Entity<TerminalPanel>,
    dock: DockPosition,
    views: Vec<Entity<TerminalView>>,
) -> bool {
    workspace.update_in(cx, |workspace, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.active_pane.update(cx, |pane, cx| {
                for view in views {
                    pane.open_item(Box::new(view), false, window, cx);
                }
            });
        });
        workspace.register_panel(panel.clone(), dock, window, cx);
        workspace.open_panel("terminal", window, cx)
    })
}

#[gpui::test]
fn new_terminal_uses_the_project_root_as_working_directory(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let temp = tempfile::tempdir().expect("应创建临时项目目录");
    let expected_root = AbsolutePathBuf::canonicalize(temp.path())
        .expect("临时项目根目录应可规范化")
        .into_path_buf();
    let project = new_project(cx, Some(temp.path()));
    assert_eq!(
        cx.read_entity(&project, |p, _| project_terminal_cwd(p))
            .as_deref(),
        Some(expected_root.as_path()),
        "新终端的工作目录应为所属项目的根"
    );
}

#[gpui::test]
fn terminal_creation_failure_keeps_panel_empty_and_controls_available(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().expect("应创建临时项目目录");
    let (workspace, panel, cx) = setup_workspace_panel(cx, Some(temp.path()));
    std::fs::remove_dir(temp.path()).expect("应移除已创建的项目目录");

    cx.update(|window, cx| {
        workspace.update(cx, |w, cx| {
            w.register_panel(panel.clone(), DockPosition::Bottom, window, cx);
            w.open_panel("terminal", window, cx);
        });
        assert!(panel.read(cx).active_pane.read(cx).is_empty());
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(
        cx.debug_bounds("toast-0").is_some(),
        "创建失败应展示一条错误 Toast"
    );
    assert!(
        cx.debug_bounds("toast-1").is_none(),
        "单次打开失败不得重复弹出错误 Toast"
    );

    let maximize = cx
        .debug_bounds("panel-maximize-terminal")
        .expect("空面板仍应提供布局控件");
    cx.simulate_click(maximize.center(), Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    let restore = cx
        .debug_bounds("panel-restore-terminal")
        .expect("创建失败的放大面板仍应可以还原");
    cx.simulate_click(restore.center(), Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(!cx.read_entity(&workspace, |w, cx| {
        w.dock(DockPosition::Bottom).read(cx).is_maximized()
    }));
}

#[gpui::test]
fn opening_hidden_terminal_panel_focuses_the_active_terminal(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().expect("应创建临时项目目录");
    let (workspace, panel, cx) = setup_workspace_panel(cx, Some(temp.path()));
    let (terminal, view) = new_terminal_view(cx);
    let terminal_focus = cx.update(|_, cx| view.read(cx).focus_handle());

    assert!(open_panel_with_views(
        cx,
        &workspace,
        &panel,
        DockPosition::Bottom,
        vec![view],
    ));
    cx.update(|window, _| assert!(terminal_focus.is_focused(window)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, _| {
        assert!(
            terminal_focus.is_focused(window),
            "隐藏面板重新显示后应聚焦当前终端"
        );
    });
    assert!(cx.read_entity(&terminal, |t, _| t.term.lock().is_focused));
}

#[gpui::test]
fn closing_terminal_tabs_activates_the_remaining_tab_then_hides_the_panel(cx: &mut TestAppContext) {
    let (workspace, panel, cx) = setup_workspace_panel(cx, None);
    let pane = cx.read_entity(&panel, |p, _| p.active_pane.clone());
    let (_, first) = new_terminal_view(cx);
    let (_, second) = new_terminal_view(cx);
    let first_id = first.entity_id();

    assert!(open_panel_with_views(
        cx,
        &workspace,
        &panel,
        DockPosition::Bottom,
        vec![first, second],
    ));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let maximize = cx.debug_bounds("panel-maximize-terminal").unwrap();
    cx.simulate_click(maximize.center(), Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();

    cx.dispatch_action(CloseTab);
    cx.run_until_parked();
    cx.update(|window, cx| {
        let pane = pane.read(cx);
        assert_eq!(pane.tabs().len(), 1);
        let active = pane.active_item().expect("应激活剩余终端");
        assert_eq!(active.item_id(), first_id);
        assert!(active.item_focus_handle(cx).is_focused(window));
        assert!(
            workspace
                .read(cx)
                .dock(DockPosition::Bottom)
                .read(cx)
                .is_open()
        );
    });

    cx.dispatch_action(CloseTab);
    cx.run_until_parked();
    assert!(cx.read_entity(&pane, |p, _| p.is_empty()));
    assert!(cx.read_entity(&workspace, |w, cx| {
        let dock = w.dock(DockPosition::Bottom).read(cx);
        !dock.is_open() && dock.is_maximized()
    }));
}

/// 宿主控件切换面板放大状态时复用原终端会话，并显示对应的还原按钮；侧边停靠不安装放大控件。
#[gpui::test]
fn terminal_maximize_button_preserves_session_and_side_dock_omits_it(cx: &mut TestAppContext) {
    let (workspace, panel, vcx) = setup_workspace_panel(cx, None);
    let pane = vcx.read_entity(&panel, |p, _| p.active_pane.clone());
    let pane_id = pane.entity_id();
    let (terminal, view) = new_terminal_view(vcx);
    let view_id = view.entity_id();
    open_panel_with_views(vcx, &workspace, &panel, DockPosition::Bottom, vec![view]);
    vcx.run_until_parked();
    vcx.refresh().unwrap();

    let normal = vcx.debug_bounds("workspace-dock-Bottom").unwrap();
    let maximize = vcx
        .debug_bounds("panel-maximize-terminal")
        .expect("新建终端右侧应提供最大化按钮");
    let new_selector = format!("terminal-new-{pane_id}").leak();
    let new_terminal = vcx.debug_bounds(new_selector).unwrap();
    assert!(new_terminal.right() <= maximize.left());

    vcx.simulate_click(maximize.center(), Modifiers::default());
    vcx.run_until_parked();
    vcx.refresh().unwrap();
    assert!(vcx.read_entity(&workspace, |w, cx| {
        w.dock(DockPosition::Bottom).read(cx).is_maximized()
    }));

    let restore = vcx
        .debug_bounds("panel-restore-terminal")
        .expect("最大化后应提供还原按钮");
    vcx.simulate_click(restore.center(), Modifiers::default());
    vcx.run_until_parked();
    vcx.refresh().unwrap();
    assert_eq!(vcx.debug_bounds("workspace-dock-Bottom").unwrap(), normal);
    assert!(vcx.debug_bounds("panel-maximize-terminal").is_some());
    assert!(!vcx.read_entity(&workspace, |w, cx| {
        w.dock(DockPosition::Bottom).read(cx).is_maximized()
    }));
    vcx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs().len(), 1);
        let active = pane.active_item().unwrap();
        assert_eq!(active.item_id(), view_id);
        assert_eq!(
            active.act_as::<TerminalView>(cx).unwrap().read(cx).terminal,
            terminal
        );
    });

    // 侧边停靠位置不安装底部区域的放大控件。
    let (workspace, panel, vcx) = setup_workspace_panel(cx, None);
    let side_pane_id = vcx.read_entity(&panel, |p, _| p.active_pane.entity_id());
    let (_, view) = new_terminal_view(vcx);
    open_panel_with_views(vcx, &workspace, &panel, DockPosition::Left, vec![view]);
    vcx.run_until_parked();
    vcx.refresh().unwrap();
    let side_selector = format!("terminal-new-{side_pane_id}").leak();
    assert!(vcx.debug_bounds(side_selector).is_some());
    assert!(vcx.debug_bounds("panel-maximize-terminal").is_none());
    assert!(vcx.debug_bounds("panel-restore-terminal").is_none());
    assert!(vcx.debug_bounds("workspace-maximized-panel").is_none());
}

#[gpui::test]
fn terminal_split_anchors_panel_controls_to_active_pane_and_auto_recycles_empty_pane(
    cx: &mut TestAppContext,
) {
    let (workspace, panel, vcx) = setup_workspace_panel(cx, None);
    let first_pane = vcx.read_entity(&panel, |p, _| p.active_pane.clone());
    let (_, view1) = new_terminal_view(vcx);
    let (_, view2) = new_terminal_view(vcx);
    let (_, view3) = new_terminal_view(vcx);
    let view2_id = view2.entity_id();
    let view3_id = view3.entity_id();

    open_panel_with_views(
        vcx,
        &workspace,
        &panel,
        DockPosition::Bottom,
        vec![view1, view2, view3],
    );
    vcx.run_until_parked();
    vcx.refresh().unwrap();
    assert_eq!(
        vcx.read_entity(&first_pane, |p, _| p.split_state()),
        PaneSplitState::Single
    );
    assert_eq!(
        vcx.read_entity(&panel, |p, _| p.controls_pane),
        Some(first_pane.entity_id())
    );

    // 向右拆分 view2 到新分屏：右侧成为最右上角，面板级最大化按钮随之迁移。
    let right_pane = panel
        .update_in(vcx, |panel, window, cx| {
            panel.split_pane(
                first_pane.clone(),
                Some(view2_id),
                SplitDirection::Right,
                window,
                cx,
            )
        })
        .expect("应成功向右拆出分屏");
    vcx.run_until_parked();
    vcx.refresh().unwrap();

    assert_eq!(vcx.read_entity(&panel, |p, _| p.pane_group.pane_count()), 2);
    assert_eq!(
        vcx.read_entity(&first_pane, |p, _| p.split_state()),
        PaneSplitState::Inactive
    );
    assert_eq!(
        vcx.read_entity(&right_pane, |p, _| p.split_state()),
        PaneSplitState::Active
    );
    assert_eq!(
        vcx.read_entity(&panel, |p, _| p.controls_pane),
        Some(right_pane.entity_id())
    );

    // 对右侧分屏继续向下拆分：新建的下方分屏成为当前活跃分屏，面板级按钮随之迁移。
    let bottom_right_pane = panel.update_in(vcx, |panel, window, cx| {
        panel.drop_item_to_split(
            first_pane.clone(),
            view3_id,
            right_pane.clone(),
            SplitDirection::Down,
            window,
            cx,
        );
        panel.active_pane.clone()
    });
    assert_ne!(bottom_right_pane, right_pane);
    assert_eq!(vcx.read_entity(&panel, |p, _| p.pane_group.pane_count()), 3);
    assert_eq!(
        vcx.read_entity(&panel, |p, _| p.controls_pane),
        Some(bottom_right_pane.entity_id()),
        "面板级按钮应始终锚定在当前活跃分屏"
    );

    // 序列化分屏树后结构应保持非扁平的 Axis 树。
    let serialized = vcx.read_entity(&panel, |p, cx| p.serialized_state(cx).unwrap());
    assert!(
        serialized.get("Axis").is_some(),
        "分屏状态应序列化为树形结构"
    );

    // 关闭当前活跃分屏的唯一终端：空分屏自动销毁，面板级按钮迁移到新的活跃分屏。
    bottom_right_pane.update_in(vcx, |pane, window, cx| {
        pane.remove_tab(view3_id, window, cx);
    });
    vcx.run_until_parked();
    assert_eq!(vcx.read_entity(&panel, |p, _| p.pane_group.pane_count()), 2);
    let next_active = vcx.read_entity(&panel, |p, _| p.active_pane.entity_id());
    assert_eq!(
        vcx.read_entity(&panel, |p, _| p.controls_pane),
        Some(next_active),
        "当前活跃分屏回收后，面板级按钮应迁移到新的活跃分屏"
    );
}

#[gpui::test]
fn terminal_split_actions_stay_in_terminal_panel_and_do_not_split_center(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().expect("应创建临时目录");
    let (workspace, panel, vcx) = setup_workspace_panel(cx, Some(temp.path()));
    let (_, view) = new_terminal_view(vcx);
    open_panel_with_views(vcx, &workspace, &panel, DockPosition::Bottom, vec![view]);
    vcx.run_until_parked();
    vcx.refresh().unwrap();

    vcx.dispatch_action(SplitRight);
    vcx.run_until_parked();
    assert_eq!(vcx.read_entity(&panel, |p, _| p.pane_group.pane_count()), 2);
    assert_eq!(
        vcx.read_entity(&workspace, |w, _| w.pane_count()),
        1,
        "焦点在终端内触发 SplitRight 不应分屏中心编辑区"
    );

    vcx.dispatch_action(SplitDown);
    vcx.run_until_parked();
    assert_eq!(vcx.read_entity(&panel, |p, _| p.pane_group.pane_count()), 3);
    assert_eq!(vcx.read_entity(&workspace, |w, _| w.pane_count()), 1);
}

#[gpui::test]
fn clicking_plus_on_inactive_terminal_pane_creates_tab_in_that_pane(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().expect("应创建临时目录");
    let (workspace, panel, vcx) = setup_workspace_panel(cx, Some(temp.path()));
    let left_pane = vcx.read_entity(&panel, |p, _| p.active_pane.clone());
    let (_, view1) = new_terminal_view(vcx);
    let (_, view2) = new_terminal_view(vcx);
    let view2_id = view2.entity_id();

    open_panel_with_views(
        vcx,
        &workspace,
        &panel,
        DockPosition::Bottom,
        vec![view1, view2],
    );
    let right_pane = panel
        .update_in(vcx, |panel, window, cx| {
            panel.split_pane(
                left_pane.clone(),
                Some(view2_id),
                SplitDirection::Right,
                window,
                cx,
            )
        })
        .expect("应创建右侧分屏");
    vcx.run_until_parked();
    vcx.refresh().unwrap();

    // 当前活跃分屏在右侧；点击左侧非活跃分屏的 `+`，新终端应落在左侧而非右侧。
    assert_eq!(
        vcx.read_entity(&panel, |p, _| p.active_pane.clone()),
        right_pane
    );
    let left_selector = format!("terminal-new-{}", left_pane.entity_id()).leak();
    let left_plus = vcx
        .debug_bounds(left_selector)
        .expect("左侧分屏应保留独立的 + 按钮占位");
    vcx.simulate_click(left_plus.center(), Modifiers::default());
    vcx.run_until_parked();

    assert_eq!(vcx.read_entity(&left_pane, |p, _| p.tabs().count()), 2);
    assert_eq!(vcx.read_entity(&right_pane, |p, _| p.tabs().count()), 1);
    assert_eq!(
        vcx.read_entity(&panel, |p, _| p.active_pane.clone()),
        left_pane
    );
}

#[gpui::test]
fn terminal_tab_can_move_between_bottom_panel_and_center_pane(cx: &mut TestAppContext) {
    let (workspace, panel, vcx) = setup_workspace_panel(cx, None);
    let bottom_pane = vcx.read_entity(&panel, |p, _| p.active_pane.clone());
    let center_pane = vcx.read_entity(&workspace, |w, _| w.active_pane().clone());
    let (_, view) = new_terminal_view(vcx);
    let view_id = view.entity_id();

    open_panel_with_views(vcx, &workspace, &panel, DockPosition::Bottom, vec![view]);
    vcx.run_until_parked();

    // 从底部终端 Pane 跨区拖入中心编辑区 Pane。
    center_pane.update(vcx, |_, cx| {
        cx.emit(PaneEvent::MoveItemToPane {
            from_pane: bottom_pane.clone(),
            item_id: view_id,
            target_index: None,
        });
    });
    vcx.run_until_parked();

    assert_eq!(vcx.read_entity(&center_pane, |p, _| p.tabs().count()), 1);
    assert!(vcx.read_entity(&bottom_pane, |p, _| p.is_empty()));
    assert!(
        !vcx.read_entity(&workspace, |w, cx| {
            w.dock(DockPosition::Bottom).read(cx).is_open()
        }),
        "底部唯一终端被拖走后应自动收起底栏"
    );

    // 再从中心区拖回底部终端 Pane。
    bottom_pane.update(vcx, |_, cx| {
        cx.emit(PaneEvent::MoveItemToPane {
            from_pane: center_pane.clone(),
            item_id: view_id,
            target_index: None,
        });
    });
    vcx.run_until_parked();

    assert!(vcx.read_entity(&center_pane, |p, _| p.is_empty()));
    assert_eq!(vcx.read_entity(&bottom_pane, |p, _| p.tabs().count()), 1);
}
