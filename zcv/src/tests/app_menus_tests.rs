use gpui::{BorrowAppContext as _, OwnedMenu, OwnedMenuItem, TestAppContext};
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
use zcv_i18n::key;

fn assert_native_menus(menus: &[OwnedMenu], locale: Locale) {
    let expected_names = match locale {
        Locale::ZhCn => ["Zcv", "文件", "编辑", "视图", "转到", "Window"],
        Locale::EnUs => ["Zcv", "File", "Edit", "View", "Go", "Window"],
    };
    let names = menus
        .iter()
        .map(|menu| menu.name.as_ref())
        .collect::<Vec<_>>();
    assert_eq!(names, expected_names);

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
        action_names(t_for(locale, key::menu::FILE)),
        [
            "workspace::OpenLocalFile",
            "workspace::OpenLocalDirectory",
            "recent_projects::ToggleRecentProjects",
            "workspace::Save",
            "pane::CloseTab",
        ]
    );
    assert_eq!(
        action_names(t_for(locale, key::menu::EDIT)),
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
        action_names(t_for(locale, key::menu::VIEW)),
        ["dock::ToggleLeftDock", "dock::ToggleBottomDock"]
    );
    assert_eq!(
        action_names(t_for(locale, key::menu::GO)),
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

fn assert_window_menus(items: &[AppMenuItem], locale: Locale) {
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
    let expected_top = match locale {
        Locale::ZhCn => [
            "submenu:文件",
            "submenu:编辑",
            "submenu:视图",
            "submenu:转到",
            "submenu:窗口",
            "submenu:设置",
            "separator",
            concat!("info:版本 ", env!("CARGO_PKG_VERSION")),
            "action:检查更新",
        ],
        Locale::EnUs => [
            "submenu:File",
            "submenu:Edit",
            "submenu:View",
            "submenu:Go",
            "submenu:Window",
            "submenu:Settings",
            "separator",
            concat!("info:Version ", env!("CARGO_PKG_VERSION")),
            "action:Check for Updates",
        ],
    };
    assert_eq!(top_labels, expected_top);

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
        submenu_actions(t_for(locale, key::menu::FILE)),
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
        submenu_actions(t_for(locale, key::menu::EDIT)),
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
        submenu_actions(t_for(locale, key::menu::VIEW)),
        ["dock::ToggleLeftDock", "dock::ToggleBottomDock"]
    );
    assert_eq!(
        submenu_actions(t_for(locale, key::menu::GO)),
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
        submenu_actions(t_for(locale, key::menu::WINDOW)),
        [
            "window_controls::MinimizeWindow",
            "window_controls::ToggleMaximizeWindow"
        ]
    );
    assert_eq!(
        submenu_actions(t_for(locale, key::menu::SETTINGS)),
        [
            "workspace::OpenSettings",
            "workspace::OpenSettingsFile",
            "workspace::OpenLogsDirectory",
        ]
    );
}

#[test]
fn native_and_window_menu_conversions_both_work_on_all_platforms() {
    for locale in [Locale::ZhCn, Locale::EnUs] {
        let native_menus = build_native_menus(locale)
            .into_iter()
            .map(Menu::owned)
            .collect::<Vec<_>>();
        assert_native_menus(&native_menus, locale);

        let window_menus = build_window_menus(locale);
        assert_window_menus(&window_menus, locale);
    }
}

#[gpui::test]
fn application_menus_install_and_rebuild_on_locale_change(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        crate::locale::init_with_system_locale(Locale::ZhCn, cx);
        install(cx);

        assert_eq!(zcv_i18n::current(cx), Locale::ZhCn);
        if cfg!(target_os = "macos") {
            let menus = cx.get_menus().expect("应用菜单应已安装");
            assert_native_menus(&menus, Locale::ZhCn);
        } else {
            let spec = cx
                .try_global::<zcv_workspace::ApplicationMenuSpec>()
                .expect("窗口内应用菜单规格应已安装");
            assert_window_menus(spec.items(), Locale::ZhCn);
        }
    });

    cx.run_until_parked();

    // 热切换设置为英文后，Global 语言与应用菜单应同步重建。
    cx.update(|cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.set_user_settings(r#"{"locale": "en-US"}"#).unwrap();
        });
    });

    cx.run_until_parked();

    cx.update(|cx| {
        assert_eq!(zcv_i18n::current(cx), Locale::EnUs);
        if cfg!(target_os = "macos") {
            let menus = cx.get_menus().expect("切换语言后应用菜单应已重建");
            assert_native_menus(&menus, Locale::EnUs);
        } else {
            let spec = cx
                .try_global::<zcv_workspace::ApplicationMenuSpec>()
                .expect("切换语言后窗口内菜单规格应已重建");
            assert_window_menus(spec.items(), Locale::EnUs);
        }
    });
}
