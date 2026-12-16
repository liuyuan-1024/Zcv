//! 应用级打开路由：窗口选择、项目替换与请求完成。

use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::TestAppContext;
use zcv_settings_window::SettingsWindow;
use zcv_workspace::WindowZoom;

use super::*;
use crate::{
    app_menus,
    test_support::{init_test_settings, quiet_watcher_factory},
    workspace::{build_workspace, canonical_project_root},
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

#[gpui::test]
async fn opening_directory_replaces_existing_workspace_after_preparation(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let root = canonical_project_root(directory.path().to_path_buf()).unwrap();
    let languages = Arc::new(LanguageRegistry::new());
    let context = OpenContext {
        languages: languages.clone(),
        watcher_factory: quiet_watcher_factory(),
    };
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages);
        app_menus::install(cx);
    });
    let (original, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            context.languages.clone(),
            context.watcher_factory.clone(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let (target, task) = visual.update(|window, cx| {
        let target = window.window_handle().downcast::<Workspace>().unwrap();
        let task = apply_open(
            OpenAction::Directory,
            Some(target),
            vec![root.as_path().to_path_buf()],
            &context,
            cx,
        );
        (target, task)
    });
    task.await.unwrap();
    target
        .update(cx, |workspace, _, cx| {
            assert_ne!(cx.entity_id(), original.entity_id());
            assert_eq!(
                workspace.project().read(cx).main_root(),
                Some(root.as_path())
            );
        })
        .unwrap();
    assert_eq!(cx.windows().len(), 1);
}

#[gpui::test]
async fn invalid_project_path_keeps_existing_workspace(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let languages = Arc::new(LanguageRegistry::new());
    let context = OpenContext {
        languages: languages.clone(),
        watcher_factory: quiet_watcher_factory(),
    };
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages);
        app_menus::install(cx);
    });
    let (original, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            context.languages.clone(),
            context.watcher_factory.clone(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let (target, task) = visual.update(|window, cx| {
        let target = window.window_handle().downcast::<Workspace>().unwrap();
        let task = apply_open(
            OpenAction::Directory,
            Some(target),
            vec![directory.path().join("missing")],
            &context,
            cx,
        );
        (target, task)
    });
    assert!(task.await.is_err());
    target
        .update(cx, |_, _, cx| {
            assert_eq!(cx.entity_id(), original.entity_id())
        })
        .unwrap();
}

#[gpui::test]
async fn project_opener_can_be_submitted_while_workspace_is_being_updated(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let root = canonical_project_root(directory.path().to_path_buf()).unwrap();
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
    });
    let (original, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let (target, task) = original.update_in(visual, |workspace, window, cx| {
        let target = window.window_handle().downcast::<Workspace>().unwrap();
        // 与首页、最近项目相同的应用注入入口；宿主工作区此时已经被借用。
        let opener = project_opener(
            workspace.project().read(cx).language_registry(),
            quiet_watcher_factory(),
        );
        (
            target,
            opener(vec![root.as_path().to_path_buf()], target, cx),
        )
    });
    task.await;
    target
        .update(cx, |workspace, _, cx| {
            assert_ne!(cx.entity_id(), original.entity_id());
            assert_eq!(
                workspace.project().read(cx).main_root(),
                Some(root.as_path())
            );
        })
        .unwrap();
}
