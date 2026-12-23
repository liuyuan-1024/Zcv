//! 终端面板行为测试：启动、标签与焦点。

use std::{cell::Cell, path::Path, rc::Rc, sync::Arc};

use gpui::{AppContext as _, Modifiers, TestAppContext};
use zcv_actions::{CloseTab, NewTerminal};
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{DockPosition, WindowZoom, Workspace, WorkspaceStorage};

use super::{TerminalPanel, project_terminal_cwd};
use crate::{TerminalBuilder, TerminalView, tests::support::display_only_terminal};

/// 测试项目不注册真实文件系统监听，避免 OS 监听线程向 GPUI 测试调度器投递事件。
struct PassiveWatcher;

impl PassiveWatcher {
    fn new() -> Self {
        Self
    }
}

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

#[gpui::test]
fn new_terminal_uses_the_project_root_as_working_directory(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let temporary_directory = tempfile::tempdir().expect("应创建临时项目目录");
    let expected_root = AbsolutePathBuf::canonicalize(temporary_directory.path())
        .expect("临时项目根目录应可规范化")
        .into_path_buf();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![temporary_directory.path().to_path_buf()],
            Arc::new(PassiveWatcher::new()),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    let cwd = cx.read_entity(&project, |project, _| project_terminal_cwd(project));
    assert_eq!(
        cwd.as_deref(),
        Some(expected_root.as_path()),
        "新终端的工作目录应为所属项目的根"
    );
}

#[gpui::test]
fn terminal_creation_failure_keeps_panel_empty_and_controls_available(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let temporary_directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![temporary_directory.path().to_path_buf()],
            Arc::new(PassiveWatcher::new()),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    init_test_storage(cx);
    let (workspace, cx) = cx.add_window_view({
        let project = project.clone();
        move |window, cx| {
            Workspace::new_with_project(project, WindowZoom::default(), window, cx, |_, _, _| {})
        }
    });
    let panel =
        cx.new(|cx| TerminalPanel::new(project, workspace.downgrade(), |_, _| gpui::px(200.), cx));
    std::fs::remove_dir(temporary_directory.path()).expect("应移除已创建的项目目录");

    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.register_panel(panel.clone(), DockPosition::Bottom, window, cx);
            workspace.open_panel("terminal", window, cx);
        });
        assert!(panel.read(cx).pane.read(cx).is_empty());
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
    assert!(!cx.read_entity(&panel, |panel, cx| {
        panel.maximization.read(cx).is_maximized()
    }));
}

#[gpui::test]
fn opening_hidden_terminal_panel_focuses_the_active_terminal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let temporary_directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![temporary_directory.path().to_path_buf()],
            Arc::new(PassiveWatcher::new()),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    init_test_storage(cx);
    let (workspace, cx) = cx.add_window_view({
        let project = project.clone();
        move |window, cx| {
            Workspace::new_with_project(project, WindowZoom::default(), window, cx, |_, _, _| {})
        }
    });
    let panel =
        cx.new(|cx| TerminalPanel::new(project, workspace.downgrade(), |_, _| gpui::px(200.), cx));
    let terminal = cx.new(|cx| display_only_terminal(&TerminalBuilder::new(), cx));
    let view = cx.new(|cx| TerminalView::new(terminal.clone(), cx));
    let terminal_focus = cx.update(|_, cx| view.read(cx).focus_handle());

    workspace.update_in(cx, |workspace, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.pane.update(cx, |pane, cx| {
                pane.open_item(Box::new(view), false, window, cx)
            });
        });
        workspace.register_panel(panel.clone(), DockPosition::Bottom, window, cx);
        assert!(workspace.open_panel("terminal", window, cx));
    });

    cx.update(|window, _| assert!(terminal_focus.is_focused(window)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, _| {
        assert!(
            terminal_focus.is_focused(window),
            "隐藏面板重新显示后应聚焦当前终端"
        );
    });
    assert!(cx.read_entity(&terminal, |terminal, _| terminal.term.lock().is_focused));
}

#[gpui::test]
fn closing_terminal_tabs_activates_the_remaining_tab_then_hides_the_panel(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let project = cx.new(|cx| {
        Project::empty_with_watcher(
            Arc::new(LanguageRegistry::new()),
            Arc::new(PassiveWatcher::new()),
            cx,
        )
    });
    init_test_storage(cx);
    let (workspace, cx) = cx.add_window_view({
        let project = project.clone();
        move |window, cx| {
            Workspace::new_with_project(project, WindowZoom::default(), window, cx, |_, _, _| {})
        }
    });
    let panel =
        cx.new(|cx| TerminalPanel::new(project, workspace.downgrade(), |_, _| gpui::px(200.), cx));
    let pane = cx.read_entity(&panel, |panel, _| panel.pane.clone());
    let [first, second] = std::array::from_fn(|_| {
        let terminal = cx.new(|cx| display_only_terminal(&TerminalBuilder::new(), cx));
        cx.new(|cx| TerminalView::new(terminal, cx))
    });
    let first_id = first.entity_id();

    workspace.update_in(cx, |workspace, window, cx| {
        pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(first), false, window, cx);
            pane.open_item(Box::new(second), false, window, cx);
        });
        workspace.register_panel(panel.clone(), DockPosition::Bottom, window, cx);
        assert!(workspace.open_panel("terminal", window, cx));
    });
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

    assert!(cx.read_entity(&pane, |pane, _| pane.is_empty()));
    assert!(cx.read_entity(&workspace, |workspace, cx| {
        let dock = workspace.dock(DockPosition::Bottom).read(cx);
        !dock.is_open() && panel.read(cx).maximization.read(cx).is_maximized()
    }));
}

fn init_test_storage(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建独立的工作区存储目录");
    cx.set_global(WorkspaceStorage::new(directory.path().to_path_buf()));
    cx.on_quit(move || drop(directory));
}

/// 宿主控件切换面板放大状态时复用原终端会话，并显示对应的还原按钮。
#[gpui::test]
fn terminal_maximize_button_preserves_the_session(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_test_storage(cx);
    let project = cx.new(|cx| {
        Project::empty_with_watcher(
            Arc::new(LanguageRegistry::new()),
            Arc::new(PassiveWatcher::new()),
            cx,
        )
    });
    let (workspace, cx) = cx.add_window_view({
        let project = project.clone();
        move |window, cx| {
            Workspace::new_with_project(project, WindowZoom::default(), window, cx, |_, _, _| {})
        }
    });
    let panel =
        cx.new(|cx| TerminalPanel::new(project, workspace.downgrade(), |_, _| gpui::px(200.), cx));
    let pane = cx.read_entity(&panel, |panel, _| panel.pane.clone());
    let terminal = cx.new(|cx| display_only_terminal(&TerminalBuilder::new(), cx));
    let view = cx.new(|cx| TerminalView::new(terminal.clone(), cx));
    let view_id = view.entity_id();
    let new_commands = Rc::new(Cell::new(0));
    let count = new_commands.clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.register_action(move |_, _: &NewTerminal, _, _| count.set(count.get() + 1));
        pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(view), false, window, cx)
        });
        workspace.register_panel(panel.clone(), DockPosition::Bottom, window, cx);
        workspace.open_panel("terminal", window, cx);
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    let normal = cx.debug_bounds("workspace-dock-Bottom").unwrap();
    let maximize = cx
        .debug_bounds("panel-maximize-terminal")
        .expect("新建终端右侧应提供最大化按钮");
    let new_terminal = cx.debug_bounds("terminal-new").unwrap();
    assert!(
        new_terminal.right() <= maximize.left(),
        "最大化按钮应位于新建终端右侧"
    );
    cx.simulate_click(new_terminal.center(), Modifiers::default());
    cx.run_until_parked();
    assert_eq!(new_commands.get(), 1, "新建按钮应复用已注册命令");
    cx.simulate_click(maximize.center(), Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.read_entity(&panel, |panel, cx| {
        panel.maximization.read(cx).is_maximized()
    }));
    let restore = cx
        .debug_bounds("panel-restore-terminal")
        .expect("最大化后应提供还原按钮");
    cx.simulate_click(restore.center(), Modifiers::default());
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert_eq!(cx.debug_bounds("workspace-dock-Bottom").unwrap(), normal);
    assert!(cx.debug_bounds("panel-maximize-terminal").is_some());
    assert!(!cx.read_entity(&panel, |panel, cx| {
        panel.maximization.read(cx).is_maximized()
    }));
    cx.read_entity(&pane, |pane, cx| {
        assert_eq!(pane.tabs().len(), 1);
        let active = pane.active_item().unwrap();
        assert_eq!(active.item_id(), view_id);
        let view = active.act_as::<TerminalView>(cx).unwrap();
        assert_eq!(view.read(cx).terminal, terminal);
    });
}

/// 即使面板提供放大能力，侧边停靠位置也不安装底部区域的放大控件。
#[gpui::test]
fn side_panel_does_not_receive_maximization_controls(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init_test_storage(cx);
    let project = cx.new(|cx| {
        Project::empty_with_watcher(
            Arc::new(LanguageRegistry::new()),
            Arc::new(PassiveWatcher::new()),
            cx,
        )
    });
    let (workspace, cx) = cx.add_window_view({
        let project = project.clone();
        move |window, cx| {
            Workspace::new_with_project(project, WindowZoom::default(), window, cx, |_, _, _| {})
        }
    });
    let panel =
        cx.new(|cx| TerminalPanel::new(project, workspace.downgrade(), |_, _| gpui::px(200.), cx));
    let terminal = cx.new(|cx| display_only_terminal(&TerminalBuilder::new(), cx));
    let view = cx.new(|cx| TerminalView::new(terminal, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        panel.update(cx, |panel, cx| {
            panel.pane.update(cx, |pane, cx| {
                pane.open_item(Box::new(view), false, window, cx)
            });
        });
        workspace.register_panel(panel, DockPosition::Left, window, cx);
        workspace.open_panel("terminal", window, cx);
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert!(cx.debug_bounds("terminal-new").is_some());
    assert!(cx.debug_bounds("panel-maximize-terminal").is_none());
    assert!(cx.debug_bounds("panel-restore-terminal").is_none());
    assert!(cx.debug_bounds("workspace-maximized-panel").is_none());
}
