//! 应用菜单的命令定义与平台装配。

use gpui::{Action, App, Menu, MenuItem, OsAction};
use zcv_actions::{
    CheckForUpdates, CloseTab, Copy, Cut, DeployDocumentFind, DeployDocumentReplace,
    DeployProjectFind, FocusCommands, FocusLineColumn, FocusQuickAccess, MinimizeWindow,
    OpenLocalDirectory, OpenLocalFile, OpenLogsDirectory, OpenSettings, OpenSettingsFile, Paste,
    Quit, Redo, Save, SelectAll, ToggleBottomDock, ToggleLeftDock, ToggleMaximizeWindow,
    ToggleRecentProjects, Undo,
};
use zcv_workspace::{AppMenuItem, AppSubmenuItem, set_application_menu};

enum MenuEntrySpec {
    Separator,
    Action {
        label: &'static str,
        action: Box<dyn Action>,
        os_action: Option<OsAction>,
    },
}

fn entry(label: &'static str, action: impl Action) -> MenuEntrySpec {
    MenuEntrySpec::Action {
        label,
        action: Box::new(action),
        os_action: None,
    }
}

fn os_entry(label: &'static str, action: impl Action, os_action: OsAction) -> MenuEntrySpec {
    MenuEntrySpec::Action {
        label,
        action: Box::new(action),
        os_action: Some(os_action),
    }
}

fn file_entries(include_quit: bool) -> Vec<MenuEntrySpec> {
    let mut items = vec![
        entry("打开本地文件…", OpenLocalFile),
        entry("打开本地目录…", OpenLocalDirectory),
        entry("最近项目…", ToggleRecentProjects),
        MenuEntrySpec::Separator,
        entry("保存", Save),
        entry("关闭标签页", CloseTab),
    ];
    if include_quit {
        items.push(MenuEntrySpec::Separator);
        items.push(entry("退出 Zcv", Quit));
    }
    items
}

fn edit_entries() -> Vec<MenuEntrySpec> {
    vec![
        os_entry("撤销", Undo, OsAction::Undo),
        os_entry("重做", Redo, OsAction::Redo),
        MenuEntrySpec::Separator,
        os_entry("剪切", Cut, OsAction::Cut),
        os_entry("复制", Copy, OsAction::Copy),
        os_entry("粘贴", Paste, OsAction::Paste),
        os_entry("全选", SelectAll, OsAction::SelectAll),
    ]
}

fn view_entries() -> Vec<MenuEntrySpec> {
    vec![
        entry("切换左侧面板", ToggleLeftDock),
        entry("切换底部面板", ToggleBottomDock),
    ]
}

fn goto_entries() -> Vec<MenuEntrySpec> {
    vec![
        entry("快速访问…", FocusQuickAccess),
        entry("命令面板…", FocusCommands),
        entry("跳转到行列…", FocusLineColumn),
        MenuEntrySpec::Separator,
        entry("在文档中查找", DeployDocumentFind),
        entry("在文档中替换", DeployDocumentReplace),
        entry("在项目中查找…", DeployProjectFind),
    ]
}

fn window_entries() -> Vec<MenuEntrySpec> {
    vec![
        entry("最小化", MinimizeWindow),
        entry("最大化或恢复", ToggleMaximizeWindow),
    ]
}

fn settings_entries() -> Vec<MenuEntrySpec> {
    vec![
        entry("打开设置", OpenSettings),
        entry("打开设置文件", OpenSettingsFile),
        entry("打开日志文件夹", OpenLogsDirectory),
    ]
}

fn to_gpui_items(items: Vec<MenuEntrySpec>) -> Vec<MenuItem> {
    items
        .into_iter()
        .map(|item| match item {
            MenuEntrySpec::Separator => MenuItem::separator(),
            MenuEntrySpec::Action {
                label,
                action,
                os_action,
            } => MenuItem::Action {
                name: label.into(),
                action,
                os_action,
                checked: false,
                disabled: false,
            },
        })
        .collect()
}

fn to_app_submenu(label: &'static str, items: Vec<MenuEntrySpec>) -> AppMenuItem {
    let items = items
        .into_iter()
        .map(|item| match item {
            MenuEntrySpec::Separator => AppSubmenuItem::Separator,
            MenuEntrySpec::Action {
                label,
                action,
                os_action: _,
            } => AppSubmenuItem::Action {
                label: label.into(),
                action,
                checked: false,
                disabled: false,
            },
        })
        .collect();
    AppMenuItem::submenu(label, items)
}

fn build_native_menus() -> Vec<Menu> {
    let mut zcv_items = vec![
        entry("关于 Zcv", zcv_actions::About),
        entry("检查更新", CheckForUpdates),
        MenuEntrySpec::Separator,
    ];
    zcv_items.extend(settings_entries());
    zcv_items.push(MenuEntrySpec::Separator);
    zcv_items.push(entry("退出 Zcv", Quit));

    vec![
        Menu::new("Zcv").items(to_gpui_items(zcv_items)),
        Menu::new("文件").items(to_gpui_items(file_entries(false))),
        Menu::new("编辑").items(to_gpui_items(edit_entries())),
        Menu::new("视图").items(to_gpui_items(view_entries())),
        Menu::new("转到").items(to_gpui_items(goto_entries())),
        // macOS 依赖 "Window" 名称自动维护程序坞与原生多窗口菜单项，勿改为中文。
        Menu::new("Window").items(to_gpui_items(window_entries())),
    ]
}

fn build_window_menus() -> Vec<AppMenuItem> {
    vec![
        to_app_submenu("文件", file_entries(true)),
        to_app_submenu("编辑", edit_entries()),
        to_app_submenu("视图", view_entries()),
        to_app_submenu("转到", goto_entries()),
        to_app_submenu("窗口", window_entries()),
        to_app_submenu("设置", settings_entries()),
        AppMenuItem::separator(),
        AppMenuItem::info(concat!("版本 ", env!("CARGO_PKG_VERSION"))),
        AppMenuItem::action("检查更新", CheckForUpdates),
    ]
}

pub(crate) fn install(cx: &mut App) {
    if cfg!(target_os = "macos") {
        cx.set_menus(build_native_menus());
    } else {
        set_application_menu(build_window_menus(), cx);
    }
}

#[cfg(test)]
#[path = "tests/app_menus_tests.rs"]
mod tests;
