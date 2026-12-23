use gpui::{OwnedMenuItem, TestAppContext};

use super::*;

#[gpui::test]
fn application_menus_expose_existing_editor_commands(cx: &mut TestAppContext) {
    cx.update(|cx| {
        install(cx);
        let menus = cx.get_menus().expect("应用菜单应已安装");
        let names = menus
            .iter()
            .map(|menu| menu.name.as_ref())
            .collect::<Vec<_>>();
        #[cfg(target_os = "windows")]
        assert_eq!(names, ["文件", "编辑", "视图", "转到", "Window", "设置"]);
        #[cfg(not(target_os = "windows"))]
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
        #[cfg(target_os = "windows")]
        assert_eq!(
            action_names("设置"),
            [
                "workspace::OpenSettings",
                "workspace::OpenSettingsFile",
                "workspace::OpenLogsDirectory",
                "app::CheckForUpdates",
            ]
        );
        #[cfg(not(target_os = "windows"))]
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
                #[cfg(target_os = "windows")]
                "app::Quit",
            ]
        );
        assert_eq!(
            menu("文件")
                .items
                .iter()
                .filter_map(|item| match item {
                    OwnedMenuItem::Action { name, .. } => Some(name.as_str()),
                    _ => None,
                })
                .take(2)
                .collect::<Vec<_>>(),
            ["打开本地文件…", "打开本地目录…"]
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
    });
}
