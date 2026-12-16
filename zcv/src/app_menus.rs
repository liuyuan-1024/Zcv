//! 应用菜单的唯一内容定义；平台只决定呈现方式。

use gpui::{App, Menu, MenuItem, OsAction};
use zcv_actions::{
    About, CheckForUpdates, CloseTab, Copy, Cut, DeployDocumentFind, DeployDocumentReplace,
    DeployProjectFind, FocusCommands, FocusLineColumn, FocusQuickAccess, MinimizeWindow,
    OpenLocalDirectory, OpenLocalFile, OpenLogsDirectory, OpenSettings, OpenSettingsFile, Paste,
    Quit, Redo, Save, SelectAll, ToggleBottomDock, ToggleLeftDock, ToggleMaximizeWindow, Undo,
};

pub(crate) fn install(cx: &App) {
    cx.set_menus([
        Menu::new("Zcv").items([
            MenuItem::action("关于 Zcv", About),
            MenuItem::action("检查更新", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("打开设置", OpenSettings),
            MenuItem::action("打开设置文件", OpenSettingsFile),
            MenuItem::action("打开日志文件夹", OpenLogsDirectory),
            MenuItem::separator(),
            MenuItem::action("退出 Zcv", Quit),
        ]),
        Menu::new("文件").items([
            MenuItem::action("打开本地文件…", OpenLocalFile),
            MenuItem::action("打开本地目录…", OpenLocalDirectory),
            MenuItem::action("最近项目…", zcv_actions::ToggleRecentProjects),
            MenuItem::separator(),
            MenuItem::action("保存", Save),
            MenuItem::action("关闭标签页", CloseTab),
        ]),
        Menu::new("编辑").items([
            MenuItem::os_action("撤销", Undo, OsAction::Undo),
            MenuItem::os_action("重做", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("剪切", Cut, OsAction::Cut),
            MenuItem::os_action("复制", Copy, OsAction::Copy),
            MenuItem::os_action("粘贴", Paste, OsAction::Paste),
            MenuItem::os_action("全选", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("视图").items([
            MenuItem::action("切换左侧面板", ToggleLeftDock),
            MenuItem::action("切换底部面板", ToggleBottomDock),
        ]),
        Menu::new("转到").items([
            MenuItem::action("快速打开…", FocusQuickAccess),
            MenuItem::action("命令面板…", FocusCommands),
            MenuItem::action("跳转到行列…", FocusLineColumn),
            MenuItem::separator(),
            MenuItem::action("在文档中查找", DeployDocumentFind),
            MenuItem::action("在文档中替换", DeployDocumentReplace),
            MenuItem::action("在项目中查找…", DeployProjectFind),
        ]),
        Menu::new("Window").items([
            MenuItem::action("最小化", MinimizeWindow),
            MenuItem::action("最大化或恢复", ToggleMaximizeWindow),
        ]),
    ]);
}

#[cfg(test)]
#[path = "tests/app_menus_tests.rs"]
mod tests;
