//! 应用菜单的命令定义与平台装配。

use gpui::{Action, App, Menu, MenuItem, OsAction};
use zcv_actions::{
    CheckForUpdates, CloseTab, Copy, Cut, DeployDocumentFind, DeployDocumentReplace,
    DeployProjectFind, FocusCommands, FocusLineColumn, FocusQuickAccess, MinimizeWindow,
    OpenLocalDirectory, OpenLocalFile, OpenLogsDirectory, OpenSettings, OpenSettingsFile, Paste,
    Quit, Redo, Save, SelectAll, ToggleBottomDock, ToggleLeftDock, ToggleMaximizeWindow,
    ToggleRecentProjects, Undo,
};
use zcv_i18n::{Locale, TextKey, fmt, key, t_for};
use zcv_workspace::{AppMenuItem, AppSubmenuItem, set_application_menu};

enum MenuEntrySpec {
    Separator,
    Action {
        label_key: TextKey,
        action: Box<dyn Action>,
        os_action: Option<OsAction>,
    },
}

fn entry(label_key: TextKey, action: impl Action) -> MenuEntrySpec {
    MenuEntrySpec::Action {
        label_key,
        action: Box::new(action),
        os_action: None,
    }
}

fn os_entry(label_key: TextKey, action: impl Action, os_action: OsAction) -> MenuEntrySpec {
    MenuEntrySpec::Action {
        label_key,
        action: Box::new(action),
        os_action: Some(os_action),
    }
}

fn file_entries(include_quit: bool) -> Vec<MenuEntrySpec> {
    let mut items = vec![
        entry(key::menu::OPEN_LOCAL_FILE, OpenLocalFile),
        entry(key::menu::OPEN_LOCAL_DIRECTORY, OpenLocalDirectory),
        entry(key::menu::RECENT_PROJECTS, ToggleRecentProjects),
        MenuEntrySpec::Separator,
        entry(key::menu::SAVE, Save),
        entry(key::menu::CLOSE_TAB, CloseTab),
    ];
    if include_quit {
        items.push(MenuEntrySpec::Separator);
        items.push(entry(key::menu::QUIT_ZCV, Quit));
    }
    items
}

fn edit_entries() -> Vec<MenuEntrySpec> {
    vec![
        os_entry(key::menu::UNDO, Undo, OsAction::Undo),
        os_entry(key::menu::REDO, Redo, OsAction::Redo),
        MenuEntrySpec::Separator,
        os_entry(key::menu::CUT, Cut, OsAction::Cut),
        os_entry(key::menu::COPY, Copy, OsAction::Copy),
        os_entry(key::menu::PASTE, Paste, OsAction::Paste),
        os_entry(key::menu::SELECT_ALL, SelectAll, OsAction::SelectAll),
    ]
}

fn view_entries() -> Vec<MenuEntrySpec> {
    vec![
        entry(key::menu::TOGGLE_LEFT_DOCK, ToggleLeftDock),
        entry(key::menu::TOGGLE_BOTTOM_DOCK, ToggleBottomDock),
    ]
}

fn goto_entries() -> Vec<MenuEntrySpec> {
    vec![
        entry(key::menu::QUICK_ACCESS, FocusQuickAccess),
        entry(key::menu::COMMAND_PALETTE, FocusCommands),
        entry(key::menu::GO_TO_LINE_COLUMN, FocusLineColumn),
        MenuEntrySpec::Separator,
        entry(key::menu::FIND_IN_DOCUMENT, DeployDocumentFind),
        entry(key::menu::REPLACE_IN_DOCUMENT, DeployDocumentReplace),
        entry(key::menu::FIND_IN_PROJECT, DeployProjectFind),
    ]
}

fn window_entries() -> Vec<MenuEntrySpec> {
    vec![
        entry(key::menu::MINIMIZE, MinimizeWindow),
        entry(key::menu::MAXIMIZE_OR_RESTORE, ToggleMaximizeWindow),
    ]
}

fn settings_entries() -> Vec<MenuEntrySpec> {
    vec![
        entry(key::menu::OPEN_SETTINGS, OpenSettings),
        entry(key::menu::OPEN_SETTINGS_FILE, OpenSettingsFile),
        entry(key::menu::OPEN_LOGS_DIRECTORY, OpenLogsDirectory),
    ]
}

fn to_gpui_items(items: Vec<MenuEntrySpec>, locale: Locale) -> Vec<MenuItem> {
    items
        .into_iter()
        .map(|item| match item {
            MenuEntrySpec::Separator => MenuItem::separator(),
            MenuEntrySpec::Action {
                label_key,
                action,
                os_action,
            } => MenuItem::Action {
                name: t_for(locale, label_key).into(),
                action,
                os_action,
                checked: false,
                disabled: false,
            },
        })
        .collect()
}

fn to_app_submenu(label_key: TextKey, items: Vec<MenuEntrySpec>, locale: Locale) -> AppMenuItem {
    let items = items
        .into_iter()
        .map(|item| match item {
            MenuEntrySpec::Separator => AppSubmenuItem::Separator,
            MenuEntrySpec::Action {
                label_key,
                action,
                os_action: _,
            } => AppSubmenuItem::Action {
                label: t_for(locale, label_key).into(),
                action,
                checked: false,
                disabled: false,
            },
        })
        .collect();
    AppMenuItem::submenu(t_for(locale, label_key), items)
}

fn build_native_menus(locale: Locale) -> Vec<Menu> {
    let mut zcv_items = vec![
        entry(key::menu::ABOUT_ZCV, zcv_actions::About),
        entry(key::menu::CHECK_FOR_UPDATES, CheckForUpdates),
        MenuEntrySpec::Separator,
    ];
    zcv_items.extend(settings_entries());
    zcv_items.push(MenuEntrySpec::Separator);
    zcv_items.push(entry(key::menu::QUIT_ZCV, Quit));

    vec![
        Menu::new("Zcv").items(to_gpui_items(zcv_items, locale)),
        Menu::new(t_for(locale, key::menu::FILE)).items(to_gpui_items(file_entries(false), locale)),
        Menu::new(t_for(locale, key::menu::EDIT)).items(to_gpui_items(edit_entries(), locale)),
        Menu::new(t_for(locale, key::menu::VIEW)).items(to_gpui_items(view_entries(), locale)),
        Menu::new(t_for(locale, key::menu::GO)).items(to_gpui_items(goto_entries(), locale)),
        // macOS 依赖 "Window" 名称自动维护程序坞与原生多窗口菜单项，勿改为中文。
        Menu::new("Window").items(to_gpui_items(window_entries(), locale)),
    ]
}

fn build_window_menus(locale: Locale) -> Vec<AppMenuItem> {
    vec![
        to_app_submenu(key::menu::FILE, file_entries(true), locale),
        to_app_submenu(key::menu::EDIT, edit_entries(), locale),
        to_app_submenu(key::menu::VIEW, view_entries(), locale),
        to_app_submenu(key::menu::GO, goto_entries(), locale),
        to_app_submenu(key::menu::WINDOW, window_entries(), locale),
        to_app_submenu(key::menu::SETTINGS, settings_entries(), locale),
        AppMenuItem::separator(),
        AppMenuItem::info(fmt::menu::version(&locale, env!("CARGO_PKG_VERSION"))),
        AppMenuItem::action(t_for(locale, key::menu::CHECK_FOR_UPDATES), CheckForUpdates),
    ]
}

pub(crate) fn install(cx: &mut App) {
    let locale = zcv_i18n::current(cx);
    if cfg!(target_os = "macos") {
        cx.set_menus(build_native_menus(locale));
    } else {
        set_application_menu(build_window_menus(locale), cx);
    }
}

#[cfg(test)]
#[path = "tests/app_menus_tests.rs"]
mod tests;
