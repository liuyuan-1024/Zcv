//! 独立工具窗口发起项目打开时，直接创建目标项目，不经过临时空工作区。

use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::TestAppContext;
use zcv_settings_window::SettingsWindow;

use super::*;
use crate::{
    app_menus,
    test_support::{init_test_settings, quiet_watcher_factory},
};

async fn assert_project_created_once(action: OpenAction, cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let root = zcv_path::AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    let languages = Arc::new(LanguageRegistry::new());
    let creates = Arc::new(AtomicUsize::new(0));
    let count = creates.clone();
    let quiet = quiet_watcher_factory();
    let context = OpenContext {
        languages: languages.clone(),
        watcher_factory: Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            quiet()
        }),
    };
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages);
        app_menus::install(cx);
    });
    let (_, visual) = cx.add_window_view(SettingsWindow::new);
    let task = visual.update(|window, cx| {
        window.activate_window();
        assert!(active_workspace_window(cx).is_none());
        apply_open(action, None, vec![root.clone()], &context, cx)
    });
    visual.run_until_parked();
    task.await.unwrap();
    assert_eq!(creates.load(Ordering::SeqCst), 1);
    visual.update(|_, cx| {
        let window = active_workspace_window(cx).expect("应创建目标项目窗口");
        window
            .update(cx, |workspace, _, cx| {
                assert_eq!(
                    workspace.project().read(cx).main_root(),
                    Some(root.as_path())
                )
            })
            .unwrap();
    });
}

#[gpui::test]
async fn opening_directory_from_tool_window_creates_only_target_project(cx: &mut TestAppContext) {
    assert_project_created_once(OpenAction::Directory, cx).await;
}

#[gpui::test]
async fn adding_directory_without_workspace_creates_only_target_project(cx: &mut TestAppContext) {
    assert_project_created_once(OpenAction::AddDirectory, cx).await;
}

#[gpui::test]
async fn explicit_new_windows_do_not_replace_the_pending_file_target(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("文档.md");
    std::fs::write(&file, "内容").unwrap();
    let languages = Arc::new(LanguageRegistry::new());
    let (first, second, opened) = cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
        let first = crate::workspace::open_empty_workspace(
            None,
            languages.clone(),
            quiet_watcher_factory(),
            cx,
        );
        let second = crate::workspace::open_empty_workspace(
            None,
            languages.clone(),
            quiet_watcher_factory(),
            cx,
        );
        let opened =
            open_paths_in_workspace(vec![file], vec![], languages, quiet_watcher_factory(), cx);
        (first, second, opened)
    });
    let first = first.await.unwrap();
    let second = second.await.unwrap();
    opened.await.unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(cx.windows().len(), 2);
        for (window, expected) in [(first, 1), (second, 0)] {
            window
                .update(cx, |workspace, _, cx| {
                    assert_eq!(workspace.active_pane().read(cx).tabs().len(), expected);
                })
                .unwrap();
        }
    });
}
