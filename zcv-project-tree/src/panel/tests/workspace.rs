use std::fs;

use gpui::{AppContext, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};

#[gpui::test]
fn installed_tree_follows_workspace_pane_activation(cx: &mut TestAppContext) {
    use zcv_workspace::WindowZoom;
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, test_languages()));
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("follow.rs");
    fs::write(&file, "fn main() {}\n").unwrap();
    let file = AbsolutePathBuf::canonicalize(&file)
        .unwrap()
        .into_path_buf();
    let project = test_project(directory.path().to_path_buf(), cx);
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        init_test_storage(cx);
        Workspace::new_with_project(
            project,
            WindowZoom::default(),
            window,
            cx,
            |workspace, window, cx| {
                install(workspace, DockPosition::Left, window, cx);
            },
        )
    });
    let tree = visual.read_entity(&workspace, |workspace, cx| {
        workspace.dock(DockPosition::Left).read(cx).panels()[0]
            .to_any()
            .downcast::<ProjectTreePanel>()
            .expect("应安装项目树面板")
    });
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            file.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        )
    });
    visual.run_until_parked();
    visual.read_entity(&tree, |tree, _| {
        assert_eq!(tree.active_path.as_deref(), Some(file.as_path()))
    });
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.active_pane().update(cx, |pane, cx| {
            let id = pane.active_item().unwrap().item_id();
            pane.remove_tab(id, window, cx);
        });
    });
    visual.run_until_parked();
    visual.read_entity(&tree, |tree, _| assert!(tree.active_path.is_none()));
}
