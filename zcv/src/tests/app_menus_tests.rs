use gpui::{OwnedMenu, OwnedMenuItem, TestAppContext};

use super::*;

fn assert_native_menus(menus: &[OwnedMenu]) {
    let names = menus
        .iter()
        .map(|menu| menu.name.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(names, ["Zcv", "文件", "编辑", "视图", "转到", "Window"]);

    let menu = |name: &str| {
        menus
            .iter()
            .find(|menu| menu.name.as_ref() == name)
            .unwrap()
    };
    let action_names = |name: &str| {
        menu(name)
            .items
            .iter()
            .filter_map(|item| match item {
                OwnedMenuItem::Action { action, .. } => Some(action.name()),
                OwnedMenuItem::Separator => None,
                _ => panic!("菜单只应包含操作和分隔线"),
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        action_names("Zcv"),
        [
            "app::About",
            "app::CheckForUpdates",
            "workspace::OpenSettings",
            "workspace::OpenSettingsFile",
            "workspace::OpenLogsDirectory",
            "app::Quit"
        ]
    );
    assert_eq!(
        action_names("文件"),
        [
            "workspace::OpenLocalFile",
            "workspace::OpenLocalDirectory",
            "recent_projects::ToggleRecentProjects",
            "workspace::Save",
            "pane::CloseTab",
        ]
    );
    assert_eq!(
        action_names("编辑"),
        [
            "editor::Undo",
            "editor::Redo",
            "editor::Cut",
            "editor::Copy",
            "editor::Paste",
            "editor::SelectAll"
        ]
    );
    assert_eq!(
        action_names("视图"),
        ["dock::ToggleLeftDock", "dock::ToggleBottomDock"]
    );
    assert_eq!(
        action_names("转到"),
        [
            "workspace::FocusQuickAccess",
            "workspace::FocusCommands",
            "workspace::FocusLineColumn",
            "find::DeployDocumentFind",
            "find::DeployDocumentReplace",
            "project_find::DeployProjectFind"
        ]
    );
    assert_eq!(
        action_names("Window"),
        [
            "window_controls::MinimizeWindow",
            "window_controls::ToggleMaximizeWindow"
        ]
    );
}

fn assert_window_menus(items: &[AppMenuItem]) {
    let top_labels = items
        .iter()
        .map(|item| match item {
            AppMenuItem::Submenu { label, .. } => format!("submenu:{label}"),
            AppMenuItem::Item(AppSubmenuItem::Separator) => "separator".to_owned(),
            AppMenuItem::Item(AppSubmenuItem::Info(text)) => format!("info:{text}"),
            AppMenuItem::Item(AppSubmenuItem::Action { label, .. }) => {
                format!("action:{label}")
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        top_labels,
        [
            "submenu:文件",
            "submenu:编辑",
            "submenu:视图",
            "submenu:转到",
            "submenu:窗口",
            "submenu:设置",
            "separator",
            concat!("info:版本 ", env!("CARGO_PKG_VERSION")),
            "action:检查更新",
        ]
    );

    let submenu_actions = |target: &str| {
        items
            .iter()
            .find_map(|item| match item {
                AppMenuItem::Submenu { label, items, .. } if label.as_ref() == target => Some(
                    items
                        .iter()
                        .filter_map(|sub| match sub {
                            AppSubmenuItem::Action { action, .. } => Some(action.name()),
                            AppSubmenuItem::Separator => None,
                            AppSubmenuItem::Info(_) => {
                                panic!("子菜单不应包含意外信息项")
                            }
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .expect("应存在目标子菜单")
    };

    assert_eq!(
        submenu_actions("文件"),
        [
            "workspace::OpenLocalFile",
            "workspace::OpenLocalDirectory",
            "recent_projects::ToggleRecentProjects",
            "workspace::Save",
            "pane::CloseTab",
            "app::Quit",
        ]
    );
    assert_eq!(
        submenu_actions("编辑"),
        [
            "editor::Undo",
            "editor::Redo",
            "editor::Cut",
            "editor::Copy",
            "editor::Paste",
            "editor::SelectAll",
        ]
    );
    assert_eq!(
        submenu_actions("视图"),
        ["dock::ToggleLeftDock", "dock::ToggleBottomDock"]
    );
    assert_eq!(
        submenu_actions("转到"),
        [
            "workspace::FocusQuickAccess",
            "workspace::FocusCommands",
            "workspace::FocusLineColumn",
            "find::DeployDocumentFind",
            "find::DeployDocumentReplace",
            "project_find::DeployProjectFind",
        ]
    );
    assert_eq!(
        submenu_actions("窗口"),
        [
            "window_controls::MinimizeWindow",
            "window_controls::ToggleMaximizeWindow"
        ]
    );
    assert_eq!(
        submenu_actions("设置"),
        [
            "workspace::OpenSettings",
            "workspace::OpenSettingsFile",
            "workspace::OpenLogsDirectory",
        ]
    );
}

#[test]
fn native_and_window_menu_conversions_both_work_on_all_platforms() {
    let native_menus = build_native_menus()
        .into_iter()
        .map(Menu::owned)
        .collect::<Vec<_>>();
    assert_native_menus(&native_menus);

    let window_menus = build_window_menus();
    assert_window_menus(&window_menus);
}

#[gpui::test]
fn application_menus_install_into_current_platform_host(cx: &mut TestAppContext) {
    cx.update(|cx| {
        install(cx);

        if cfg!(target_os = "macos") {
            let menus = cx.get_menus().expect("应用菜单应已安装");
            assert_native_menus(&menus);
        } else {
            let spec = cx
                .try_global::<zcv_workspace::ApplicationMenuSpec>()
                .expect("窗口内应用菜单规格应已安装");
            assert_window_menus(spec.items());
        }
    });
}
