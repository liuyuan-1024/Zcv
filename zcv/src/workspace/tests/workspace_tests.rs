use std::{fs, sync::Arc};

use futures::channel::oneshot;
use gpui::{AppContext, BorrowAppContext as _, TestAppContext};
use url::Url;

use crate::{app_menus, feedback::retain_prompt_until_answer};
use zcv_actions::{About, AddDirectoryToProject, OpenLocalFile, OpenSettings};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_settings::SettingsStore;

use zcv_workspace::{DockPosition, OpenOptions, WindowZoom};

use super::{Workspace, build_workspace, file_path_from_url, handle_open_urls};
use crate::test_support::{init_test_settings, quiet_watcher_factory};

#[gpui::test]
fn prompt_remains_answerable_until_dismissed(cx: &mut TestAppContext) {
    let (answer, prompt) = oneshot::channel();
    cx.update(|cx| retain_prompt_until_answer(prompt, cx));
    cx.run_until_parked();
    assert!(answer.send(0).is_ok());
}

#[gpui::test]
async fn open_settings_centers_on_active_display_and_reuses_window(cx: &mut TestAppContext) {
    use crate::settings_window::SettingsWindow;
    use gpui::{Bounds, WindowBounds, WindowOptions, point, px, size};

    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, test_languages());
        app_menus::install(cx);
        crate::settings_window::install(cx, test_languages(), quiet_watcher_factory());
    });
    let main_bounds = Bounds::new(point(px(200.0), px(90.0)), size(px(1200.0), px(900.0)));
    let owner_task = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(main_bounds)),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    build_workspace(
                        &[],
                        test_languages(),
                        quiet_watcher_factory(),
                        WindowZoom::default(),
                        window,
                        cx,
                    )
                })
            },
        )
    });
    let owner = owner_task.await.expect("应创建工作区窗口");
    let mut visual = gpui::VisualTestContext::from_window(owner.into(), cx);
    let display_center = visual.update(|window, cx| {
        window.activate_window();
        window
            .display(cx)
            .expect("活动窗口应有显示器")
            .visible_bounds()
            .center()
    });
    assert_ne!(display_center, main_bounds.center());

    visual.dispatch_action(OpenSettings);
    visual.run_until_parked();

    let settings = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<SettingsWindow>())
        .expect("应创建独立设置窗口");
    let bounds = settings.update(cx, |_, window, _| window.bounds()).unwrap();
    assert_eq!(bounds.size, size(px(900.0), px(680.0)));
    assert_eq!(bounds.center(), display_center, "应在活动显示器居中");

    let resized = size(px(760.0), px(570.0));
    visual.simulate_window_resize(settings.into(), resized);
    visual.dispatch_action(OpenSettings);
    visual.run_until_parked();
    let count = visual.update(|_, cx| {
        cx.windows()
            .into_iter()
            .filter(|window| window.downcast::<SettingsWindow>().is_some())
            .count()
    });
    assert_eq!(count, 1, "重复打开设置应复用已有窗口");
    let bounds = settings.update(cx, |_, window, _| window.bounds()).unwrap();
    assert_eq!(bounds.size, resized, "应保留用户调整后的尺寸");
}

#[gpui::test]
fn opening_files_from_settings_window_uses_the_workspaces_pane(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let path = directory.path().join("settings.jsonc");
    fs::write(&path, "{}").expect("应写入临时设置文件");
    let path = zcv_path::AbsolutePathBuf::canonicalize(&path)
        .expect("应解析设置文件路径")
        .into_path_buf();
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
    });
    let (workspace, _) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            languages.clone(),
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let (_, settings_visual) = cx.add_window_view(crate::settings_window::SettingsWindow::new);
    settings_visual.update(|window, cx| {
        window.activate_window();
        cx.defer({
            let path = path.clone();
            let languages = languages.clone();
            move |cx| {
                let task = super::open_paths_in_workspace(
                    vec![path],
                    vec![],
                    languages,
                    quiet_watcher_factory(),
                    cx,
                );
                cx.spawn(async move |_| {
                    task.await.expect("应从独立窗口委托工作区打开文件");
                })
                .detach();
            }
        });
    });
    cx.run_until_parked();
    cx.read_entity(&workspace, |workspace, cx| {
        let pane = workspace.active_pane().read(cx);
        assert_eq!(
            pane.active_item().and_then(|item| item.item_path(cx)),
            Some(path)
        );
    });
}

#[gpui::test]
fn unsupported_files_open_as_tabs_without_a_toast(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = zcv_path::AbsolutePathBuf::canonicalize(directory.path()).expect("项目根应可规范化");
    let binary = root.as_path().join("binary.bin");
    let invalid_utf8 = root.as_path().join("invalid.txt");
    fs::write(&binary, b"binary\0data").expect("应写入二进制文件");
    fs::write(&invalid_utf8, [0xff]).expect("应写入无效 UTF-8 文件");
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[root],
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });

    for path in [&binary, &invalid_utf8, &binary] {
        workspace.update_in(visual, |workspace, window, cx| {
            workspace.open_path(
                path.clone(),
                OpenOptions {
                    focus: true,
                    transient: false,
                },
                window,
                cx,
            );
        });
        visual.run_until_parked();
        visual.read_entity(&workspace, |workspace, cx| {
            let pane = workspace.active_pane().read(cx);
            let active = pane.active_item().expect("应打开文件标签");
            assert_eq!(active.item_path(cx).as_deref(), Some(path.as_path()));
            assert!(active.multi_buffer(cx).is_none());
            assert!(!active.can_save(cx));
        });
        assert!(visual.debug_bounds("breadcrumbs-button").is_some());
        assert!(
            visual.debug_bounds("unsupported-file-content").is_some(),
            "不支持文件 tab 使用共享默认正文"
        );
        assert!(visual.debug_bounds("toast-0").is_none());
    }
    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.active_pane().read(cx).tabs().len(), 2);
    });
}

#[gpui::test]
fn background_activity_stays_visible_until_all_tasks_finish(cx: &mut TestAppContext) {
    use gpui::{App, Entity, Subscription};
    use zcv_activity::{ActivityChanged, ActivityPhase, ActivitySource, BackgroundActivity};
    use zcv_workspace::ActivityIndicator;

    struct TestSource(Entity<Vec<&'static str>>);

    impl ActivitySource for TestSource {
        fn observe(&self, changed: ActivityChanged, cx: &mut App) -> Subscription {
            cx.observe(&self.0, move |_, cx| changed(cx))
        }

        fn collect(&self, activities: &mut Vec<BackgroundActivity>, cx: &App) {
            activities.extend(
                self.0
                    .read(cx)
                    .iter()
                    .copied()
                    .map(|name| BackgroundActivity::new(name, ActivityPhase::Running)),
            );
        }
    }

    cx.update(init_test_settings);
    let first = cx.new(|_| vec!["执行 Git 操作"]);
    let last = cx.new(|_| vec!["编译 LaTeX"]);
    let (_, visual) = cx.add_window_view(|_, cx| {
        ActivityIndicator::new(
            vec![
                Box::new(TestSource(first.clone())),
                Box::new(TestSource(last.clone())),
            ],
            cx,
        )
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("workspace-background-task").is_some());

    first.update(visual, |activities, cx| {
        activities.clear();
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("workspace-background-task").is_some());

    last.update(visual, |activities, cx| {
        activities.clear();
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("workspace-background-task").is_none());
}

#[gpui::test]
fn latex_preview_precedes_search_on_the_document_toolbar(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("应获得临时目录路径");
    let latex = root.as_path().join("paper.tex");
    let text = root.as_path().join("notes.txt");
    fs::write(&latex, r"\documentclass{article}").expect("应写入 LaTeX 文件");
    fs::write(&text, "笔记").expect("应写入文本文件");
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        zcv_preview_latex::init(cx);
        app_menus::install(cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            std::slice::from_ref(&root),
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });

    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            latex.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    visual.run_until_parked();
    workspace.update(visual, |workspace, cx| {
        use zcv_text::{ByteOffset, TextRange};
        workspace.project().update(cx, |project, cx| {
            project.create_annotation(
                &latex,
                TextRange::new(ByteOffset::new(0), ByteOffset::new(14))
                    .expect("应构造有效标注范围"),
                "检查文档类".into(),
                cx,
            );
        });
    });
    visual.run_until_parked();
    let breadcrumbs = visual
        .debug_bounds("breadcrumbs-button")
        .expect("应显示面包屑");
    let annotations = visual
        .debug_bounds("editor-annotation-controls")
        .expect("应显示标注导航控件");
    let preview = visual
        .debug_bounds("document-preview")
        .expect("应显示编译按钮");
    let search = visual
        .debug_bounds("toolbar-document-find")
        .expect("应显示搜索按钮");
    assert_eq!(annotations.center().y, preview.center().y);
    assert_eq!(preview.center().y, search.center().y);
    assert!(preview.contains(&gpui::point(preview.center().x, breadcrumbs.center().y)));
    assert!(annotations.right() <= preview.origin.x);
    assert!(preview.right() <= search.origin.x);

    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            text,
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("document-preview").is_none());
    assert!(visual.debug_bounds("toolbar-document-find").is_some());
}

#[gpui::test]
fn settings_window_tracks_application_typography(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test_settings(cx);
    });
    let (_, visual) = cx.add_window_view(crate::settings_window::SettingsWindow::new);
    visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.set_user_settings(r#"{"ui_font_size": 19}"#).unwrap();
        });
    });
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert_eq!(zcv_theme::typography::ui_size(cx), gpui::px(19.0));
        assert_eq!(window.rem_size(), gpui::px(19.0));
    });
}

#[gpui::test]
fn about_action_displays_current_version(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, test_languages());
        crate::app_menus::install(cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            test_languages(),
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let focus = visual.read_entity(&workspace, |workspace, _| workspace.focus_handle().clone());
    visual.update(|window, cx| window.focus(&focus, cx));
    visual.dispatch_action(About);
    visual.run_until_parked();

    assert!(visual.pending_prompt().is_none(), "关于信息不应阻塞式弹窗");
    visual.update(|window, _| window.refresh());
    let copy_button = visual
        .debug_bounds("toast-action-0-0")
        .expect("关于提示应带复制版本号按钮");
    visual.simulate_click(copy_button.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
}

fn test_languages() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::new())
}

#[gpui::test]
fn add_directory_action_prompts_for_directories_and_ignores_empty_selection(
    cx: &mut TestAppContext,
) {
    let project_dir = tempfile::tempdir().expect("应创建项目目录");
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
        super::install_open_actions(languages.clone(), quiet_watcher_factory(), cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[zcv_path::AbsolutePathBuf::canonicalize(project_dir.path())
                .expect("项目根应可规范化")],
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let focus = visual.read_entity(&workspace, |workspace, _| workspace.focus_handle().clone());
    visual.update(|window, cx| {
        window.activate_window();
        window.focus(&focus, cx);
    });

    visual.dispatch_action(AddDirectoryToProject);
    assert!(visual.did_prompt_for_paths());
    // 目录选择允许多选：一次可加入多个工作区根。
    visual.simulate_path_prompt_response(|options| {
        assert!(!options.files);
        assert!(options.directories);
        assert!(options.multiple);
        Some(Vec::new())
    });
    visual.run_until_parked();

    // 空选择不改变根集合。
    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.project().read(cx).roots().count(), 1);
    });
}

#[gpui::test]
fn add_directory_action_skips_unaddable_paths_without_changing_roots(cx: &mut TestAppContext) {
    let project_dir = tempfile::tempdir().expect("应创建项目目录");
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
        super::install_open_actions(languages.clone(), quiet_watcher_factory(), cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[zcv_path::AbsolutePathBuf::canonicalize(project_dir.path())
                .expect("项目根应可规范化")],
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let focus = visual.read_entity(&workspace, |workspace, _| workspace.focus_handle().clone());
    visual.update(|window, cx| {
        window.activate_window();
        window.focus(&focus, cx);
    });

    // 不存在的目录无法规范化：整条拒绝，不产生部分添加。
    visual.dispatch_action(AddDirectoryToProject);
    assert!(visual.did_prompt_for_paths());
    visual.simulate_path_prompt_response(|_options| {
        Some(vec!["/definitely/missing/zcv-add-dir".into()])
    });
    visual.run_until_parked();

    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.project().read(cx).roots().count(), 1);
    });
}

#[gpui::test]
fn open_local_file_action_opens_file_outside_current_project(cx: &mut TestAppContext) {
    let external_dir = tempfile::tempdir().expect("应创建项目外目录");
    let file = external_dir.path().join("outside.txt");
    fs::write(&file, "项目外文件").expect("应创建项目外文件");
    let canonical_file = zcv_path::AbsolutePathBuf::canonicalize(&file)
        .expect("项目外文件应可规范化")
        .as_path()
        .to_path_buf();
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
        super::install_open_actions(languages.clone(), quiet_watcher_factory(), cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let focus = visual.read_entity(&workspace, |workspace, _| workspace.focus_handle().clone());
    visual.update(|window, cx| {
        window.activate_window();
        window.focus(&focus, cx);
    });

    visual.dispatch_action(OpenLocalFile);
    assert!(visual.did_prompt_for_paths());
    visual.simulate_path_prompt_response(|options| {
        assert!(options.files);
        assert!(!options.directories);
        assert!(!options.multiple);
        Some(vec![file.clone()])
    });
    visual.run_until_parked();

    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.project().read(cx).main_root(), None);
        assert_eq!(
            workspace
                .active_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.item_path(cx)),
            Some(canonical_file)
        );
    });
}

#[test]
fn finder_file_url_decodes_local_path() {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let path = directory.path().join("love 页面.html");
    let url = Url::from_file_path(&path).expect("本地路径应能编码为文件地址");
    assert_eq!(file_path_from_url(url.as_str()).unwrap(), path);
    assert!(file_path_from_url("https://example.com/love.html").is_err());
}

#[gpui::test]
fn finder_open_event_opens_html_in_active_workspace(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let file = directory.path().join("love 页面.html");
    fs::write(&file, "<h1>你好</h1>").expect("应创建 HTML 文件");
    let canonical_file = zcv_path::AbsolutePathBuf::canonicalize(&file)
        .expect("HTML 文件应可规范化")
        .as_path()
        .to_path_buf();
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
    });
    let workspace = {
        let (workspace, visual) = cx.add_window_view(|window, cx| {
            build_workspace(
                &[],
                languages.clone(),
                quiet_watcher_factory(),
                WindowZoom::default(),
                window,
                cx,
            )
        });
        visual.update(|window, _| window.activate_window());
        workspace
    };

    let url = Url::from_file_path(&file).expect("HTML 路径应能编码为文件地址");
    cx.update(|cx| {
        handle_open_urls(
            vec![url.to_string()],
            languages,
            quiet_watcher_factory(),
            cx,
        )
    });
    cx.run_until_parked();

    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(
            workspace
                .active_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.item_path(cx)),
            Some(canonical_file)
        );
    });
}

#[gpui::test]
fn finder_open_event_creates_workspace_when_no_window_exists(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let file = directory.path().join("love.html");
    fs::write(&file, "<h1>你好</h1>").expect("应创建 HTML 文件");
    let canonical_file = zcv_path::AbsolutePathBuf::canonicalize(&file)
        .expect("HTML 文件应可规范化")
        .as_path()
        .to_path_buf();
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
    });

    let url = Url::from_file_path(&file).expect("HTML 路径应能编码为文件地址");
    cx.update(|cx| {
        handle_open_urls(
            vec![url.to_string()],
            languages,
            quiet_watcher_factory(),
            cx,
        )
    });
    cx.run_until_parked();

    cx.update(|cx| {
        let windows = cx.windows();
        assert_eq!(windows.len(), 1);
        windows[0]
            .update(cx, |_, window, cx| {
                let workspace = window
                    .root::<Workspace>()
                    .flatten()
                    .expect("窗口应持有工作区");
                let workspace = workspace.read(cx);
                assert_eq!(
                    workspace
                        .active_pane()
                        .read(cx)
                        .active_item()
                        .and_then(|item| item.item_path(cx)),
                    Some(canonical_file)
                );
            })
            .expect("工作区窗口应有效");
    });
}

/// 空工作区与项目工作区走同一条装配路径：全部面板无条件注册，空态由面板自行渲染。
#[gpui::test]
fn empty_workspace_installs_all_panels(cx: &mut TestAppContext) {
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, test_languages());
        app_menus::install(cx);
    });
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            test_languages(),
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });

    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.dock(DockPosition::Left).read(cx).panel_count(), 3);
        assert_eq!(
            workspace.dock(DockPosition::Bottom).read(cx).panel_count(),
            1
        );
        // 右 dock 当前无面板：原快捷键面板已由 harness 状态标记按钮取代。
        assert_eq!(
            workspace.dock(DockPosition::Right).read(cx).panel_count(),
            0
        );
    });
}

/// 真实目录打开命令必须先处理未保存内容，取消时保留根实体与监听器。
#[gpui::test]
fn switching_projects_can_be_cancelled_before_creating_a_new_watcher(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zcv_settings::{AutosaveSetting, UserSettings};
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("unsaved.txt");
    fs::write(&file, "磁盘内容").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let quiet = quiet_watcher_factory();
    let factory: super::FileWatcherFactory = Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        quiet()
    });
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        cx.set_global(SettingsStore::new(UserSettings {
            autosave: AutosaveSetting::Off,
            ..Default::default()
        }));
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
        super::install_open_actions(languages.clone(), factory.clone(), cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            languages.clone(),
            factory.clone(),
            WindowZoom::default(),
            window,
            cx,
        )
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
    let editor = visual.read_entity(&workspace, |workspace, cx| {
        workspace
            .active_pane()
            .read(cx)
            .active_item()
            .unwrap()
            .act_as::<zcv_editor::Editor>(cx)
            .unwrap()
    });
    editor.update(visual, |editor, cx| editor.set_text("未保存编辑", cx));
    visual.dispatch_action(zcv_actions::OpenLocalDirectory);
    visual.simulate_path_prompt_response(|_| Some(vec![directory.path().to_path_buf()]));
    visual.run_until_parked();
    assert!(
        visual.pending_prompt().is_none(),
        "切换项目未保存确认不应弹阻塞式系统框"
    );
    visual.update(|window, _| window.refresh());
    let cancel = visual
        .debug_bounds("confirm-overlay-cancel")
        .expect("应显示应用内确认浮层的取消按钮");
    visual.simulate_click(cancel.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert_eq!(
            window.root::<Workspace>().flatten().unwrap().entity_id(),
            workspace.entity_id()
        );
        assert!(editor.read(cx).is_dirty(cx));
    });
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "取消切换不能重新创建监听器"
    );
    assert_eq!(fs::read_to_string(file).unwrap(), "磁盘内容");
}

/// 保存目标无法写入时，目录打开流程不能销毁原工作区。
#[gpui::test]
fn switching_projects_preserves_workspace_when_saving_fails(cx: &mut TestAppContext) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zcv_settings::{AutosaveSetting, UserSettings};
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("unsaved.txt");
    fs::write(&file, "磁盘内容").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let quiet = quiet_watcher_factory();
    let factory: super::FileWatcherFactory = Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        quiet()
    });
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        cx.set_global(SettingsStore::new(UserSettings {
            autosave: AutosaveSetting::Off,
            ..Default::default()
        }));
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
        super::install_open_actions(languages.clone(), factory.clone(), cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            languages.clone(),
            factory.clone(),
            WindowZoom::default(),
            window,
            cx,
        )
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
    let editor = visual.read_entity(&workspace, |workspace, cx| {
        workspace
            .active_pane()
            .read(cx)
            .active_item()
            .unwrap()
            .act_as::<zcv_editor::Editor>(cx)
            .unwrap()
    });
    editor.update(visual, |editor, cx| editor.set_text("未保存编辑", cx));
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    visual.dispatch_action(zcv_actions::OpenLocalDirectory);
    visual.simulate_path_prompt_response(|_| Some(vec![directory.path().to_path_buf()]));
    visual.run_until_parked();
    assert!(
        visual.pending_prompt().is_none(),
        "切换项目未保存确认不应弹阻塞式系统框"
    );
    visual.update(|window, _| window.refresh());
    let save = visual
        .debug_bounds("confirm-overlay-confirm")
        .expect("应显示应用内确认浮层的保存按钮");
    visual.simulate_click(save.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert_eq!(
            window.root::<Workspace>().flatten().unwrap().entity_id(),
            workspace.entity_id()
        );
        assert!(editor.read(cx).is_dirty(cx));
    });
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "保存失败不能重新创建监听器"
    );
    assert!(file.is_dir());
}

#[gpui::test]
fn autosave_distinguishes_document_focus_from_window_deactivation(cx: &mut TestAppContext) {
    use zcv_settings::{AutosaveSetting, UserSettings};

    let mut settings = UserSettings {
        autosave: AutosaveSetting::OnWindowChange,
        ..UserSettings::default()
    };
    cx.update(|cx| {
        init_test_settings(cx);
        cx.set_global(SettingsStore::new(settings.clone()));
        app_menus::install(cx);
    });
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.txt");
    let second = directory.path().join("second.txt");
    fs::write(&first, "一\n").unwrap();
    fs::write(&second, "二\n").unwrap();
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(|cx| zcv_editor::init(cx, languages.clone()));
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    cx.update(|window, _| window.activate_window());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(
            first.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    cx.run_until_parked();

    cx.simulate_input("新");
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(
            second.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&first).unwrap(), "一\n");

    cx.deactivate_window();
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&first).unwrap(), "新一\n");

    settings.autosave = AutosaveSetting::OnFocusChange;
    cx.update(|window, cx| {
        cx.set_global(SettingsStore::new(settings));
        window.activate_window();
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(
            first.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    cx.run_until_parked();
    cx.simulate_input("新");
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_path(
            second.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&first).unwrap(), "新新一\n");

    cx.update(|_, cx| {
        cx.set_global(SettingsStore::new(UserSettings {
            autosave: AutosaveSetting::AfterDelay {
                milliseconds: 1000.try_into().unwrap(),
            },
            ..UserSettings::default()
        }));
    });
    cx.simulate_input("新");
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&second).unwrap(), "二\n");
    cx.dispatch_action(zcv_actions::CloseTab);
    cx.run_until_parked();
    assert_eq!(fs::read_to_string(&second).unwrap(), "新二\n");
}

#[gpui::test]
fn closing_file_with_autosave_conflict_waits_for_discard(cx: &mut TestAppContext) {
    use zcv_actions::CloseTab;
    use zcv_settings::{AutosaveSetting, UserSettings};

    let directory = tempfile::tempdir().unwrap();
    let root = zcv_path::AbsolutePathBuf::canonicalize(directory.path()).expect("项目根应可规范化");
    let path = root.as_path().join("conflict.txt");
    fs::write(&path, "原文\n").unwrap();
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        cx.set_global(SettingsStore::new(UserSettings {
            autosave: AutosaveSetting::OnWindowChange,
            ..UserSettings::default()
        }));
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[root],
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    workspace.update_in(visual, |workspace, window, cx| {
        workspace.open_path(
            path.clone(),
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    visual.run_until_parked();
    visual.simulate_input("编辑");
    visual.run_until_parked();
    fs::write(&path, "外部修改\n").unwrap();

    visual.dispatch_action(CloseTab);
    visual.run_until_parked();
    assert!(
        visual.pending_prompt().is_none(),
        "关闭保存失败不应弹阻塞式系统框"
    );
    assert!(visual.read_entity(&workspace, |workspace, cx| {
        workspace
            .active_pane()
            .read(cx)
            .active_item()
            .unwrap()
            .is_dirty(cx)
    }));

    visual.update(|window, cx| {
        cx.set_reduce_motion(true);
        window.refresh();
    });
    assert!(
        visual.debug_bounds("toast-action-1-0").is_none(),
        "关闭自动保存冲突标签不应再叠加第二条 Toast"
    );
    let restore_and_close = visual
        .debug_bounds("confirm-overlay-skip")
        .expect("应显示单一确认浮层的「还原并关闭」按钮");
    visual.simulate_click(restore_and_close.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert!(visual.read_entity(&workspace, |workspace, cx| {
        workspace.active_pane().read(cx).is_empty()
    }));
    assert_eq!(fs::read_to_string(&path).unwrap(), "外部修改\n");
}

#[gpui::test]
fn terminal_card_top_aligns_with_commit_section_across_ui_zoom(cx: &mut TestAppContext) {
    use gpui::{
        App, Context, EventEmitter, FocusHandle, IntoElement, Pixels, Render, Window, px, size,
    };
    use zcv_workspace::{Panel, PanelEvent, PanelHandle, ZoomChange, ZoomTarget};

    // 复用实际终端视图与尺寸策略，跳过会启动 PTY 线程的激活回调。
    struct TerminalLayout(Arc<dyn PanelHandle>);
    impl EventEmitter<PanelEvent> for TerminalLayout {}
    impl Render for TerminalLayout {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.to_any()
        }
    }
    impl Panel for TerminalLayout {
        fn icon() -> &'static str {
            "icons/terminal.svg"
        }
        fn label() -> &'static str {
            "终端布局"
        }
        fn persistent_name() -> &'static str {
            "terminal-layout"
        }
        fn focus_handle(&self, cx: &App) -> FocusHandle {
            self.0.focus_handle(cx)
        }
        fn default_size(&self, window: &mut Window, cx: &mut App) -> Pixels {
            self.0.default_size(window, cx)
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(temp.path()).unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(root.as_path())
            .status()
            .unwrap()
            .success()
    );
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, test_languages());
        app_menus::install(cx);
    });
    let (workspace, visual) = cx.add_window_view(move |window, cx| {
        build_workspace(
            &[root],
            test_languages(),
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    visual.simulate_resize(size(px(1200.), px(900.)));
    visual.run_until_parked();
    workspace.update_in(visual, |workspace, window, cx| {
        assert!(workspace.open_panel("version-control", window, cx));
        let terminal = workspace
            .dock(DockPosition::Bottom)
            .read(cx)
            .panels()
            .iter()
            .find(|panel| panel.persistent_name() == "terminal")
            .unwrap()
            .clone();
        let layout = cx.new(|_| TerminalLayout(terminal));
        workspace.register_panel(layout, DockPosition::Bottom, window, cx);
        assert!(workspace.open_panel(TerminalLayout::persistent_name(), window, cx));
    });
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        visual.simulate_scale_factor_change(scale);
        for change in [ZoomChange::Reset]
            .into_iter()
            .chain([ZoomChange::Decrease; 5])
            .chain([ZoomChange::Increase; 15])
        {
            let zoom = workspace.update_in(visual, |workspace, window, cx| {
                workspace.change_zoom(ZoomTarget::Ui, change, window, cx);
                workspace.window_zoom().percent(ZoomTarget::Ui)
            });
            visual.run_until_parked();
            visual.update(|window, cx| window.draw(cx).clear(cx));
            let dock = visual
                .debug_bounds("workspace-dock-Bottom")
                .expect("底部停靠区");
            let tabs = visual.debug_bounds("tab-bar-area").expect("终端标签栏");
            let section = visual
                .debug_bounds("version-control-commit-section")
                .expect("提交区");
            let gap = visual.update(|window, _| {
                window.pixel_snap(zcv_theme::scale::to_pixels(zcv_ui::OUTER_INSET, window))
            });
            let card_top = (f32::from(dock.top() + gap) * scale).round();
            let section_top = (f32::from(section.top()) * scale).round();
            assert_eq!(
                card_top, section_top,
                "显示缩放 {scale}，界面缩放 {zoom}% dock={dock:?} tabs={tabs:?} section={section:?}"
            );
            assert!(
                tabs.top() >= dock.top() + gap,
                "终端标签栏应位于底部卡片内：{tabs:?} {dock:?}"
            );
        }
    }
}

#[gpui::test]
fn change_tree_context_menu_opens_working_file_without_reentrant_panel_updates(
    cx: &mut TestAppContext,
) {
    use gpui::{Modifiers, MouseButton, px, size};
    let temp = tempfile::tempdir().unwrap();
    let root = zcv_path::AbsolutePathBuf::canonicalize(temp.path()).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(root.as_path())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "测试"]);
    let file = root.join("tracked.txt");
    fs::write(&file, "原版\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&["commit", "-qm", "初始提交"]);
    fs::write(&file, "修改\n").unwrap();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, test_languages());
        app_menus::install(cx);
    });
    let (workspace, visual) = cx.add_window_view(move |window, cx| {
        build_workspace(
            &[root],
            test_languages(),
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    visual.simulate_resize(size(px(1200.), px(900.)));
    visual.run_until_parked();
    visual.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            assert!(workspace.open_panel("version-control", window, cx));
        })
    });
    visual.run_until_parked();
    let bounds = visual
        .debug_bounds("version-control-file-row")
        .expect("应显示已修改文件");
    visual.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::default());
    visual.run_until_parked();
    visual.dispatch_action(zcv_actions::menu::SelectFirst);
    visual.dispatch_action(zcv_actions::menu::Confirm);
    visual.run_until_parked();
    visual.read_entity(&workspace, |workspace, cx| {
        assert_eq!(
            workspace
                .active_pane()
                .read(cx)
                .active_item()
                .and_then(|item| item.item_path(cx)),
            Some(file)
        )
    });
}

#[gpui::test]
fn confirming_a_file_result_opens_the_workspace_document(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建项目目录");
    let root = zcv_path::AbsolutePathBuf::canonicalize(directory.path()).expect("项目根应可规范化");
    let file = root.as_path().join("main.rs");
    fs::write(&file, "fn main() {}\n").expect("应创建源文件");
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[root],
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    visual.dispatch_action(zcv_actions::FocusQuickAccess);
    visual.simulate_input("main.rs");
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("picker-match-0").is_some(),
        "真实文件扫描应产生候选项"
    );
    visual.dispatch_action(zcv_actions::picker::Confirm);
    visual.run_until_parked();
    visual.read_entity(&workspace, |workspace, cx| {
        let pane = workspace.active_pane().read(cx);
        let active = pane.active_item().expect("确认文件后应打开标签");
        assert_eq!(active.item_path(cx), Some(file));
        assert!(active.act_as::<zcv_editor::Editor>(cx).is_some());
    });
}

#[gpui::test]
fn zoom_actions_follow_settings_and_survive_project_root_replacement(cx: &mut TestAppContext) {
    use zcv_actions::{DecreaseContentZoom, IncreaseUiZoom, ResetContentZoom, ResetUiZoom};
    use zcv_settings::UserSettings;
    use zcv_workspace::{ZoomTarget, typography_for_window};

    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
    });
    let (workspace, visual) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            languages.clone(),
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    visual.dispatch_action(IncreaseUiZoom);
    visual.dispatch_action(DecreaseContentZoom);
    visual.update(|_, cx| {
        cx.set_global(SettingsStore::new(UserSettings {
            ui_font_size: 20.,
            content_font_size: 30.,
            ..UserSettings::default()
        }))
    });
    visual.run_until_parked();
    let original_id = workspace.entity_id();
    let zoom = visual.read_entity(&workspace, |workspace, _| workspace.window_zoom());
    assert_eq!(zoom.percent(ZoomTarget::Ui), 110);
    assert_eq!(zoom.percent(ZoomTarget::Content), 90);
    visual.update(|window, cx| {
        assert_eq!(typography_for_window(window, cx).ui_size(), gpui::px(22.));
        assert_eq!(
            typography_for_window(window, cx).content_size(),
            gpui::px(27.)
        );
        assert_eq!(window.rem_size(), gpui::px(22.));
    });

    let directory = tempfile::tempdir().unwrap();
    let root = zcv_path::AbsolutePathBuf::canonicalize(directory.path()).unwrap();
    let root_path = root.as_path().to_path_buf();
    let replacement = visual.update(|window, cx| {
        window.replace_root(cx, |window, cx| {
            build_workspace(
                &[root],
                languages,
                quiet_watcher_factory(),
                zoom,
                window,
                cx,
            )
        })
    });
    drop(workspace);
    visual.run_until_parked();
    assert_ne!(replacement.entity_id(), original_id);
    visual.read_entity(&replacement, |workspace, cx| {
        assert_eq!(
            workspace.project().read(cx).main_root(),
            Some(root_path.as_path())
        );
        assert_eq!(workspace.window_zoom(), zoom);
    });
    visual.dispatch_action(ResetUiZoom);
    visual.update(|window, cx| {
        assert_eq!(window.rem_size(), gpui::px(20.));
        assert_eq!(
            typography_for_window(window, cx).content_size(),
            gpui::px(27.)
        );
    });
    visual.dispatch_action(ResetContentZoom);
    visual.update(|window, cx| {
        assert_eq!(
            typography_for_window(window, cx).content_size(),
            gpui::px(30.)
        );
        assert_eq!(SettingsStore::get(cx).ui_font_size, 20.);
        assert_eq!(SettingsStore::get(cx).content_font_size, 30.);
    });
}

#[gpui::test]
fn local_file_action_from_settings_window_routes_to_workspace(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let path = directory.path().join("settings.jsonc");
    fs::write(&path, "{}").expect("应写入临时设置文件");
    let path = zcv_path::AbsolutePathBuf::canonicalize(&path)
        .expect("应解析设置文件路径")
        .into_path_buf();
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
        super::install_open_actions(languages.clone(), quiet_watcher_factory(), cx);
    });
    let (workspace, _) = cx.add_window_view(|window, cx| {
        build_workspace(
            &[],
            languages.clone(),
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    });
    let (_, settings_visual) = cx.add_window_view(crate::settings_window::SettingsWindow::new);
    settings_visual.update(|window, _| window.activate_window());
    settings_visual.dispatch_action(OpenLocalFile);
    settings_visual.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    cx.run_until_parked();
    cx.read_entity(&workspace, |workspace, cx| {
        let pane = workspace.active_pane().read(cx);
        assert_eq!(
            pane.active_item().and_then(|item| item.item_path(cx)),
            Some(path)
        );
    });
}
