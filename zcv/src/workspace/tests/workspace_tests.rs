use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use futures::channel::oneshot;
use gpui::{AppContext, BorrowAppContext as _, Entity, TestAppContext, VisualTestContext};
use url::Url;

use zcv_actions::{About, AddDirectoryToProject, OpenLocalFile, OpenSettings};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{AutosaveSetting, SettingsStore, UserSettings};
use zcv_workspace::{DockPosition, OpenOptions, WindowZoom};

use super::{Workspace, build_workspace, file_path_from_url, handle_open_urls};
use crate::{
    app_menus,
    feedback::retain_prompt_until_answer,
    test_support::{init_test_settings, quiet_watcher_factory},
};

fn test_languages() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::new())
}

fn init_workspace_app(cx: &mut TestAppContext, with_open_actions: bool) -> Arc<LanguageRegistry> {
    let languages = test_languages();
    cx.update(|cx| {
        init_test_settings(cx);
        zcv_editor::init(cx, languages.clone());
        app_menus::install(cx);
        if with_open_actions {
            super::install_open_actions(languages.clone(), quiet_watcher_factory(), cx);
        }
    });
    languages
}

fn open_workspace(
    roots: Vec<AbsolutePathBuf>,
    languages: Arc<LanguageRegistry>,
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.add_window_view(move |window, cx| {
        build_workspace(
            &roots,
            languages,
            quiet_watcher_factory(),
            WindowZoom::default(),
            window,
            cx,
        )
    })
}

fn open_file(workspace: &Entity<Workspace>, path: PathBuf, visual: &mut VisualTestContext) {
    workspace.update_in(visual, |ws, window, cx| {
        ws.open_path(
            path,
            OpenOptions {
                focus: true,
                transient: false,
            },
            window,
            cx,
        );
    });
    visual.run_until_parked();
}

fn active_item_path(workspace: &Entity<Workspace>, cx: &mut TestAppContext) -> Option<PathBuf> {
    cx.read_entity(workspace, |ws, cx| {
        ws.active_pane()
            .read(cx)
            .active_item()
            .and_then(|item| item.item_path(cx))
    })
}

#[test]
fn finder_file_url_decodes_local_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("love 页面.html");
    let url = Url::from_file_path(&path).unwrap();
    assert_eq!(file_path_from_url(url.as_str()).unwrap(), path);
    assert!(file_path_from_url("https://example.com/love.html").is_err());
}

#[gpui::test]
fn prompt_retention_empty_workspace_panels_about_and_settings_typography(cx: &mut TestAppContext) {
    let (answer, prompt) = oneshot::channel();
    cx.update(|cx| retain_prompt_until_answer(prompt, cx));
    cx.run_until_parked();
    assert!(answer.send(0).is_ok());

    let languages = init_workspace_app(cx, false);
    let (workspace, visual) = open_workspace(vec![], languages, cx);
    visual.read_entity(&workspace, |ws, cx| {
        assert_eq!(ws.dock(DockPosition::Left).read(cx).panel_count(), 3);
        assert_eq!(ws.dock(DockPosition::Bottom).read(cx).panel_count(), 1);
        assert_eq!(ws.dock(DockPosition::Right).read(cx).panel_count(), 0);
    });

    // About 动作以非阻塞 Toast 显示版本号并支持一键复制
    let focus = visual.read_entity(&workspace, |ws, _| ws.focus_handle().clone());
    visual.update(|w, cx| w.focus(&focus, cx));
    visual.dispatch_action(About);
    visual.run_until_parked();
    assert!(visual.pending_prompt().is_none());
    visual.update(|w, _| w.refresh());
    let copy_btn = visual.debug_bounds("toast-action-0-0").unwrap();
    visual.simulate_click(copy_btn.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard().and_then(|i| i.text()).as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );

    // 设置窗口跟随应用字体大小
    let (_, settings_visual) = cx.add_window_view(crate::settings_window::SettingsWindow::new);
    settings_visual.update(|_, cx| {
        cx.update_global::<SettingsStore, _>(|store, _| {
            store.set_user_settings(r#"{"ui_font_size": 19}"#).unwrap();
        });
    });
    settings_visual.run_until_parked();
    settings_visual.update(|window, cx| {
        assert_eq!(zcv_theme::typography::ui_size(cx), gpui::px(19.0));
        assert_eq!(window.rem_size(), gpui::px(19.0));
    });
}

#[gpui::test]
async fn open_settings_centers_on_active_display_and_reuses_window(cx: &mut TestAppContext) {
    use crate::settings_window::SettingsWindow;
    use gpui::{Bounds, WindowBounds, WindowOptions, point, px, size};

    let languages = init_workspace_app(cx, false);
    cx.update(|cx| crate::settings_window::install(cx, languages.clone(), quiet_watcher_factory()));
    let main_bounds = Bounds::new(point(px(200.0), px(90.0)), size(px(1200.0), px(900.0)));
    let owner = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(main_bounds)),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        build_workspace(
                            &[],
                            languages,
                            quiet_watcher_factory(),
                            WindowZoom::default(),
                            window,
                            cx,
                        )
                    })
                },
            )
        })
        .await
        .unwrap();
    let mut visual = VisualTestContext::from_window(owner.into(), cx);
    let display_center = visual.update(|window, cx| {
        window.activate_window();
        window.display(cx).unwrap().visible_bounds().center()
    });
    assert_ne!(display_center, main_bounds.center());

    visual.dispatch_action(OpenSettings);
    visual.run_until_parked();
    let settings = cx
        .windows()
        .into_iter()
        .find_map(|w| w.downcast::<SettingsWindow>())
        .unwrap();
    let bounds = settings.update(cx, |_, w, _| w.bounds()).unwrap();
    assert_eq!(
        (bounds.size, bounds.center()),
        (size(px(900.0), px(680.0)), display_center)
    );

    let resized = size(px(760.0), px(570.0));
    visual.simulate_window_resize(settings.into(), resized);
    visual.dispatch_action(OpenSettings);
    visual.run_until_parked();
    let count = visual.update(|_, cx| {
        cx.windows()
            .into_iter()
            .filter(|w| w.downcast::<SettingsWindow>().is_some())
            .count()
    });
    assert_eq!(count, 1);
    assert_eq!(
        settings.update(cx, |_, w, _| w.bounds()).unwrap().size,
        resized
    );
}

#[gpui::test]
fn settings_window_routes_opened_files_and_local_file_action_to_workspace(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let p1 = dir.path().join("settings.jsonc");
    let p2 = dir.path().join("other.jsonc");
    fs::write(&p1, "{}").unwrap();
    fs::write(&p2, "{}").unwrap();
    let p1 = AbsolutePathBuf::canonicalize(&p1).unwrap().into_path_buf();
    let p2 = AbsolutePathBuf::canonicalize(&p2).unwrap().into_path_buf();

    let languages = init_workspace_app(cx, true);
    let (workspace, _) = open_workspace(vec![], languages.clone(), cx);
    let (_, settings_visual) = cx.add_window_view(crate::settings_window::SettingsWindow::new);
    settings_visual.update(|window, cx| {
        window.activate_window();
        cx.defer({
            let path = p1.clone();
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
                    task.await.unwrap();
                })
                .detach();
            }
        });
    });
    settings_visual.run_until_parked();
    assert_eq!(active_item_path(&workspace, settings_visual), Some(p1));

    settings_visual.update(|w, _| w.activate_window());
    settings_visual.dispatch_action(OpenLocalFile);
    settings_visual.simulate_path_prompt_response(|_| Some(vec![p2.clone()]));
    cx.run_until_parked();
    assert_eq!(active_item_path(&workspace, cx), Some(p2));
}

#[gpui::test]
fn unsupported_files_latex_toolbar_and_quick_access_confirm(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path()).unwrap();
    let binary = root.as_path().join("binary.bin");
    let invalid = root.as_path().join("invalid.txt");
    let latex = root.as_path().join("paper.tex");
    let text = root.as_path().join("notes.txt");
    let main_rs = root.as_path().join("main.rs");
    fs::write(&binary, b"binary\0data").unwrap();
    fs::write(&invalid, [0xff]).unwrap();
    fs::write(&latex, r"\documentclass{article}").unwrap();
    fs::write(&text, "笔记").unwrap();
    fs::write(&main_rs, "fn main() {}\n").unwrap();

    let languages = init_workspace_app(cx, false);
    cx.update(zcv_preview::init_latex);
    let (workspace, visual) = open_workspace(vec![root], languages, cx);

    // 不支持文件作为普通 tab 打开，无 toast，复用已有 tab
    for path in [&binary, &invalid, &binary] {
        open_file(&workspace, path.clone(), visual);
        visual.read_entity(&workspace, |ws, cx| {
            let active = ws.active_pane().read(cx).active_item().unwrap();
            assert_eq!(active.item_path(cx).as_deref(), Some(path.as_path()));
            assert!(active.multi_buffer(cx).is_none() && !active.can_save(cx));
        });
        assert!(visual.debug_bounds("breadcrumbs-button").is_some());
        assert!(visual.debug_bounds("unsupported-file-content").is_some());
        assert!(visual.debug_bounds("toast-0").is_none());
    }
    assert_eq!(
        visual.read_entity(&workspace, |ws, cx| ws.active_pane().read(cx).tabs().len()),
        2
    );

    // LaTeX 预览按钮位于标注控件与文档搜索按钮之间，普通文本不显示
    open_file(&workspace, latex.clone(), visual);
    workspace.update(visual, |ws, cx| {
        use zcv_text::{ByteOffset, TextRange};
        ws.project().update(cx, |p, cx| {
            p.create_annotation(
                &latex,
                TextRange::new(ByteOffset::new(0), ByteOffset::new(14)).unwrap(),
                "检查文档类".into(),
                cx,
            );
        });
    });
    visual.run_until_parked();
    let breadcrumbs = visual.debug_bounds("breadcrumbs-button").unwrap();
    let annotations = visual.debug_bounds("editor-annotation-controls").unwrap();
    let preview = visual.debug_bounds("document-preview").unwrap();
    let search = visual.debug_bounds("toolbar-document-find").unwrap();
    assert_eq!(annotations.center().y, preview.center().y);
    assert_eq!(preview.center().y, search.center().y);
    assert!(preview.contains(&gpui::point(preview.center().x, breadcrumbs.center().y)));
    assert!(annotations.right() <= preview.origin.x && preview.right() <= search.origin.x);

    open_file(&workspace, text, visual);
    assert!(visual.debug_bounds("document-preview").is_none());
    assert!(visual.debug_bounds("toolbar-document-find").is_some());

    // QuickAccess 确认文件候选打开编辑器标签
    visual.dispatch_action(zcv_actions::FocusQuickAccess);
    visual.simulate_input("main.rs");
    visual.run_until_parked();
    assert!(visual.debug_bounds("picker-match-0").is_some());
    visual.dispatch_action(zcv_actions::picker::Confirm);
    visual.run_until_parked();
    visual.read_entity(&workspace, |ws, cx| {
        let active = ws.active_pane().read(cx).active_item().unwrap();
        assert_eq!(active.item_path(cx), Some(main_rs));
        assert!(active.act_as::<zcv_editor::Editor>(cx).is_some());
    });
}

#[gpui::test]
fn background_activity_stays_visible_until_all_tasks_finish(cx: &mut TestAppContext) {
    use gpui::{App, Subscription};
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
                    .map(|n| BackgroundActivity::new(n, ActivityPhase::Running)),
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
    first.update(visual, |a, cx| {
        a.clear();
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("workspace-background-task").is_some());
    last.update(visual, |a, cx| {
        a.clear();
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("workspace-background-task").is_none());
}

#[gpui::test]
fn open_actions_add_directory_open_local_file_and_finder_urls(cx: &mut TestAppContext) {
    let project_dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(project_dir.path()).unwrap();
    let external_dir = tempfile::tempdir().unwrap();
    let ext_file = external_dir.path().join("outside.txt");
    let html_file = external_dir.path().join("love 页面.html");
    fs::write(&ext_file, "项目外文件").unwrap();
    fs::write(&html_file, "<h1>你好</h1>").unwrap();
    let canonical_ext = AbsolutePathBuf::canonicalize(&ext_file)
        .unwrap()
        .into_path_buf();
    let canonical_html = AbsolutePathBuf::canonicalize(&html_file)
        .unwrap()
        .into_path_buf();

    // 1. 无窗口时 Finder URL 创建新工作区并打开文件
    let languages = init_workspace_app(cx, true);
    let url = Url::from_file_path(&html_file).unwrap();
    cx.update(|cx| {
        handle_open_urls(
            vec![url.to_string()],
            languages.clone(),
            quiet_watcher_factory(),
            cx,
        )
    });
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(cx.windows().len(), 1);
        cx.windows()[0]
            .update(cx, |_, window, cx| {
                let ws = window.root::<Workspace>().flatten().unwrap();
                assert_eq!(
                    ws.read(cx)
                        .active_pane()
                        .read(cx)
                        .active_item()
                        .and_then(|i| i.item_path(cx)),
                    Some(canonical_html.clone())
                );
            })
            .unwrap();
    });

    // 2. AddDirectoryToProject 空选择与不存在路径均不改变根集合
    let (workspace, visual) = open_workspace(vec![root], languages.clone(), cx);
    let focus = visual.read_entity(&workspace, |ws, _| ws.focus_handle().clone());
    visual.update(|w, cx| {
        w.activate_window();
        w.focus(&focus, cx);
    });
    for response in [
        Vec::new(),
        vec![PathBuf::from("/definitely/missing/zcv-add-dir")],
    ] {
        visual.dispatch_action(AddDirectoryToProject);
        assert!(visual.did_prompt_for_paths());
        visual.simulate_path_prompt_response(|opts| {
            assert!(!opts.files && opts.directories && opts.multiple);
            Some(response.clone())
        });
        visual.run_until_parked();
        assert_eq!(
            visual.read_entity(&workspace, |ws, cx| ws.project().read(cx).roots().count()),
            1
        );
    }

    // 3. OpenLocalFile 打开项目外文件 + Finder URL 在活动工作区打开文件
    let (empty_ws, visual) = open_workspace(vec![], languages.clone(), cx);
    let focus = visual.read_entity(&empty_ws, |ws, _| ws.focus_handle().clone());
    visual.update(|w, cx| {
        w.activate_window();
        w.focus(&focus, cx);
    });
    visual.dispatch_action(OpenLocalFile);
    assert!(visual.did_prompt_for_paths());
    visual.simulate_path_prompt_response(|opts| {
        assert!(opts.files && !opts.directories && !opts.multiple);
        Some(vec![ext_file.clone()])
    });
    visual.run_until_parked();
    visual.read_entity(&empty_ws, |ws, cx| {
        assert_eq!(ws.project().read(cx).main_root(), None);
        assert_eq!(
            ws.active_pane()
                .read(cx)
                .active_item()
                .and_then(|i| i.item_path(cx)),
            Some(canonical_ext)
        );
    });

    visual.update(|w, _| w.activate_window());
    cx.update(|cx| {
        handle_open_urls(
            vec![url.to_string()],
            languages,
            quiet_watcher_factory(),
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(active_item_path(&empty_ws, cx), Some(canonical_html));
}

fn assert_switch_project_unsaved(save_failure: bool, cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("unsaved.txt");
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
    open_file(&workspace, file.clone(), visual);
    let editor = visual.read_entity(&workspace, |ws, cx| {
        ws.active_pane()
            .read(cx)
            .active_item()
            .unwrap()
            .act_as::<zcv_editor::Editor>(cx)
            .unwrap()
    });
    editor.update(visual, |e, cx| e.set_text("未保存编辑", cx));
    if save_failure {
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
    }
    visual.dispatch_action(zcv_actions::OpenLocalDirectory);
    visual.simulate_path_prompt_response(|_| Some(vec![dir.path().to_path_buf()]));
    visual.run_until_parked();
    assert!(visual.pending_prompt().is_none());
    visual.update(|w, _| w.refresh());
    let btn = visual
        .debug_bounds(if save_failure {
            "confirm-overlay-confirm"
        } else {
            "confirm-overlay-cancel"
        })
        .unwrap();
    visual.simulate_click(btn.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    visual.update(|window, cx| {
        assert_eq!(
            window.root::<Workspace>().flatten().unwrap().entity_id(),
            workspace.entity_id()
        );
        assert!(editor.read(cx).is_dirty(cx));
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    if save_failure {
        assert!(file.is_dir());
    } else {
        assert_eq!(fs::read_to_string(&file).unwrap(), "磁盘内容");
    }
}

#[gpui::test]
fn switching_projects_cancels_when_unsaved(cx: &mut TestAppContext) {
    assert_switch_project_unsaved(false, cx);
}

#[gpui::test]
fn switching_projects_aborts_on_save_failure(cx: &mut TestAppContext) {
    assert_switch_project_unsaved(true, cx);
}

#[gpui::test]
fn autosave_modes_and_conflict_close_behavior(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path()).unwrap();
    let first = root.as_path().join("first.txt");
    let second = root.as_path().join("second.txt");
    let conflict = root.as_path().join("conflict.txt");
    fs::write(&first, "一\n").unwrap();
    fs::write(&second, "二\n").unwrap();
    fs::write(&conflict, "原文\n").unwrap();

    let mut settings = UserSettings {
        autosave: AutosaveSetting::OnWindowChange,
        ..UserSettings::default()
    };
    let languages = init_workspace_app(cx, false);
    cx.update(|cx| cx.set_global(SettingsStore::new(settings.clone())));
    let (workspace, visual) = open_workspace(vec![root], languages, cx);
    visual.update(|w, _| w.activate_window());

    // OnWindowChange：切标签不保存，失活窗口才保存
    open_file(&workspace, first.clone(), visual);
    visual.simulate_input("新");
    visual.run_until_parked();
    open_file(&workspace, second.clone(), visual);
    assert_eq!(fs::read_to_string(&first).unwrap(), "一\n");
    visual.deactivate_window();
    visual.run_until_parked();
    assert_eq!(fs::read_to_string(&first).unwrap(), "新一\n");

    // OnFocusChange：切标签即保存
    settings.autosave = AutosaveSetting::OnFocusChange;
    visual.update(|w, cx| {
        cx.set_global(SettingsStore::new(settings));
        w.activate_window();
    });
    open_file(&workspace, first.clone(), visual);
    visual.simulate_input("新");
    visual.run_until_parked();
    open_file(&workspace, second.clone(), visual);
    assert_eq!(fs::read_to_string(&first).unwrap(), "新新一\n");

    // AfterDelay：关闭标签时立即保存
    visual.update(|_, cx| {
        cx.set_global(SettingsStore::new(UserSettings {
            autosave: AutosaveSetting::AfterDelay {
                milliseconds: 1000.try_into().unwrap(),
            },
            ..UserSettings::default()
        }));
    });
    visual.simulate_input("新");
    visual.run_until_parked();
    assert_eq!(fs::read_to_string(&second).unwrap(), "二\n");
    visual.dispatch_action(zcv_actions::CloseTab);
    visual.run_until_parked();
    assert_eq!(fs::read_to_string(&second).unwrap(), "新二\n");

    // 自动保存冲突关闭：弹出单一确认浮层，点击「还原并关闭」保留外部修改
    visual.update(|_, cx| {
        cx.set_global(SettingsStore::new(UserSettings {
            autosave: AutosaveSetting::OnWindowChange,
            ..UserSettings::default()
        }));
    });
    open_file(&workspace, conflict.clone(), visual);
    visual.simulate_input("编辑");
    visual.run_until_parked();
    fs::write(&conflict, "外部修改\n").unwrap();
    visual.dispatch_action(zcv_actions::CloseTab);
    visual.run_until_parked();
    assert!(visual.pending_prompt().is_none());
    assert!(visual.read_entity(&workspace, |ws, cx| {
        ws.active_pane()
            .read(cx)
            .active_item()
            .unwrap()
            .is_dirty(cx)
    }));
    visual.update(|w, cx| {
        cx.set_reduce_motion(true);
        w.refresh();
    });
    assert!(visual.debug_bounds("toast-action-1-0").is_none());
    let restore = visual.debug_bounds("confirm-overlay-skip").unwrap();
    visual.simulate_click(restore.center(), gpui::Modifiers::none());
    visual.run_until_parked();
    assert_eq!(fs::read_to_string(&conflict).unwrap(), "外部修改\n");
}

#[gpui::test]
fn terminal_card_top_aligns_with_commit_section_across_ui_zoom(cx: &mut TestAppContext) {
    use gpui::{
        App, Context, EventEmitter, FocusHandle, IntoElement, Pixels, Render, Window, px, size,
    };
    use zcv_workspace::{Panel, PanelEvent, PanelHandle, ZoomChange, ZoomTarget};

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
        fn label(_cx: &App) -> &'static str {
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
    let languages = init_workspace_app(cx, false);
    let (workspace, visual) = open_workspace(vec![root], languages, cx);
    visual.simulate_resize(size(px(1200.), px(900.)));
    visual.run_until_parked();
    workspace.update_in(visual, |ws, window, cx| {
        assert!(ws.open_panel("version-control", window, cx));
        let terminal = ws
            .dock(DockPosition::Bottom)
            .read(cx)
            .panels()
            .iter()
            .find(|p| p.persistent_name() == "terminal")
            .unwrap()
            .clone();
        let layout = cx.new(|_| TerminalLayout(terminal));
        ws.register_panel(layout, DockPosition::Bottom, window, cx);
        assert!(ws.open_panel(TerminalLayout::persistent_name(), window, cx));
    });
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        visual.simulate_scale_factor_change(scale);
        for change in [ZoomChange::Reset]
            .into_iter()
            .chain([ZoomChange::Decrease; 5])
            .chain([ZoomChange::Increase; 15])
        {
            let zoom = workspace.update_in(visual, |ws, window, cx| {
                ws.change_zoom(ZoomTarget::Ui, change, window, cx);
                ws.window_zoom().percent(ZoomTarget::Ui)
            });
            visual.run_until_parked();
            visual.update(|w, cx| w.draw(cx).clear(cx));
            let dock = visual.debug_bounds("workspace-dock-Bottom").unwrap();
            let tabs = visual.debug_bounds("tab-bar-area").unwrap();
            let section = visual
                .debug_bounds("version-control-commit-section")
                .unwrap();
            let gap = visual
                .update(|w, _| w.pixel_snap(zcv_theme::scale::to_pixels(zcv_ui::OUTER_INSET, w)));
            assert_eq!(
                (f32::from(dock.top() + gap) * scale).round(),
                (f32::from(section.top()) * scale).round(),
                "显示缩放 {scale}，界面缩放 {zoom}%"
            );
            assert!(tabs.top() >= dock.top() + gap);
        }
    }
}

#[gpui::test]
fn change_tree_context_menu_opens_working_file_and_zoom_survives_root_replacement(
    cx: &mut TestAppContext,
) {
    use gpui::{Modifiers, MouseButton, px, size};
    use zcv_actions::{DecreaseContentZoom, IncreaseUiZoom, ResetContentZoom, ResetUiZoom};
    use zcv_workspace::{ZoomTarget, typography_for_window};

    // 1. 变更树右键菜单打开工作区文件无重入问题
    let temp = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(temp.path()).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(root.as_path())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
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

    let languages = init_workspace_app(cx, false);
    let (workspace, visual) = open_workspace(vec![root], languages.clone(), cx);
    visual.simulate_resize(size(px(1200.), px(900.)));
    visual.run_until_parked();
    visual.update(|w, cx| {
        workspace.update(cx, |ws, cx| {
            assert!(ws.open_panel("version-control", w, cx))
        })
    });
    visual.run_until_parked();
    let bounds = visual.debug_bounds("version-control-file-row").unwrap();
    visual.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::default());
    visual.run_until_parked();
    visual.dispatch_action(zcv_actions::menu::SelectFirst);
    visual.dispatch_action(zcv_actions::menu::Confirm);
    visual.run_until_parked();
    visual.read_entity(&workspace, |ws, cx| {
        assert_eq!(
            ws.active_pane()
                .read(cx)
                .active_item()
                .and_then(|i| i.item_path(cx)),
            Some(file)
        );
    });

    // 2. 缩放动作跟随设置并在替换项目根后保留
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
    let zoom = visual.read_entity(&workspace, |ws, _| ws.window_zoom());
    assert_eq!(
        (
            zoom.percent(ZoomTarget::Ui),
            zoom.percent(ZoomTarget::Content)
        ),
        (110, 90)
    );
    visual.update(|w, cx| {
        assert_eq!(
            (
                typography_for_window(w, cx).ui_size(),
                typography_for_window(w, cx).content_size(),
                w.rem_size()
            ),
            (px(22.), px(27.), px(22.))
        );
    });

    let dir2 = tempfile::tempdir().unwrap();
    let root2 = AbsolutePathBuf::canonicalize(dir2.path()).unwrap();
    let root2_path = root2.as_path().to_path_buf();
    let replacement = visual.update(|window, cx| {
        window.replace_root(cx, |window, cx| {
            build_workspace(
                &[root2],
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
    visual.read_entity(&replacement, |ws, cx| {
        assert_eq!(
            (ws.project().read(cx).main_root(), ws.window_zoom()),
            (Some(root2_path.as_path()), zoom)
        );
    });
    visual.dispatch_action(ResetUiZoom);
    visual.update(|w, cx| {
        assert_eq!(
            (w.rem_size(), typography_for_window(w, cx).content_size()),
            (px(20.), px(27.))
        )
    });
    visual.dispatch_action(ResetContentZoom);
    visual.update(|w, cx| {
        assert_eq!(typography_for_window(w, cx).content_size(), px(30.));
        assert_eq!(
            (
                SettingsStore::get(cx).ui_font_size,
                SettingsStore::get(cx).content_font_size
            ),
            (20., 30.)
        );
    });
}
