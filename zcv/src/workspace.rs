//! 装配层 —— 创建 Workspace，注入顶栏/面板/状态项，接线项目与设置订阅。
//!
//! 工作区（Pane/Dock/命令分发）在 zcv-workspace；
//! 本模块负责应用窗口、项目切换和界面装配；功能命令与订阅由各能力的安装入口持有。

use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, anyhow, ensure};
use futures::channel::oneshot;
use gpui::{
    App, Context, PathPromptOptions, PromptLevel, TitlebarOptions, WeakEntity, Window,
    WindowBounds, WindowHandle, WindowOptions, prelude::*, px, size,
};
use zcv_actions::{
    About, AddDirectoryToProject, FocusLineColumn, FocusQuickAccess, OpenLocalDirectory,
    OpenLocalFile, ToggleHarnessMode, ToggleRecentProjects,
};
use zcv_activity::ActivitySource;
use zcv_fs_watch::{FsWatcher, Watcher};
use zcv_language::LanguageRegistry;
use zcv_outline::OutlinePanel;
use zcv_path::AbsolutePathBuf;
use zcv_project::{GitStore, Project, ProjectEvent};
use zcv_settings::GlobalSettingsErrorReporter;
use zcv_ui::ToastKind;
use zcv_workspace::{
    ActivityIndicator, Breadcrumbs, CloseIntent, DockPosition, OnProjectSelected, PanelButtons,
    PreviewButton, TopBar, WindowZoom, Workspace, add_to_recent, load_window_bounds,
    remove_from_recent,
};

use crate::{auto_update::UpdateButton, harness::HarnessButton};

/// 新建工作区所需的文件监听后端工厂。
///
/// 应用装配层决定平台后端：生产构建为每个工作区创建真实的 OS 监听器；测试注入静默后端，
/// 避免真实监听线程把事件调度进确定性的 gpui 测试执行器。
pub(crate) type FileWatcherFactory = Arc<dyn Fn() -> Arc<dyn Watcher> + Send + Sync>;

/// 生产环境的文件监听后端工厂：每个工作区一份独立的 `FsWatcher`。
pub(crate) fn default_file_watcher_factory() -> FileWatcherFactory {
    Arc::new(|| Arc::new(FsWatcher::new()) as Arc<dyn Watcher>)
}

/// 「切换项目」回调：在同一窗口内替换工作区根集合，窗口本体（尺寸/位置）保持不变。
///
/// 替换后的工作区必须继续使用应用级语言注册表，因此回调捕获同一份 Arc。
fn switch_project_callback(
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
) -> OnProjectSelected {
    Rc::new(move |paths, window, app| {
        let roots = match paths
            .into_iter()
            .map(canonical_project_root)
            .collect::<Result<Vec<_>>>()
        {
            Ok(roots) => roots,
            Err(error) => {
                if let Some(workspace) = window.root::<Workspace>().flatten() {
                    workspace.update(app, |workspace, cx| {
                        workspace.show_toast(
                            ToastKind::Error,
                            format!("打开项目失败：{error:#}"),
                            vec![],
                            Some(Duration::from_secs(5)),
                            cx,
                        )
                    });
                }
                return;
            }
        };
        let workspace = window
            .root::<Workspace>()
            .flatten()
            .expect("项目切换必须有工作区");
        let owner = workspace.entity_id();
        let prepare = workspace.update(app, |workspace, cx| {
            workspace.prepare_to_close(CloseIntent::ReplaceWorkspace, window, cx)
        });
        let window = window.window_handle();
        let languages = languages.clone();
        let watcher_factory = watcher_factory.clone();
        app.spawn(async move |cx| {
            if !prepare.await {
                return;
            }
            let _ = window.update(cx, |_, window, cx| {
                let Some(previous) = window
                    .root::<Workspace>()
                    .flatten()
                    .filter(|workspace| workspace.entity_id() == owner)
                else {
                    return;
                };
                let zoom = previous.read(cx).window_zoom();
                let recent_paths = roots
                    .iter()
                    .map(|root| root.as_path().to_path_buf())
                    .collect::<Vec<_>>();
                let recent_error = add_to_recent(&recent_paths).err();
                window.replace_root(cx, move |window, cx| {
                    let workspace =
                        build_workspace(&roots, languages, watcher_factory, zoom, window, cx);
                    if let Some(error) = recent_error {
                        workspace.show_toast(
                            ToastKind::Error,
                            format!("更新最近项目列表失败：{error:#}"),
                            vec![],
                            Some(Duration::from_secs(5)),
                            cx,
                        );
                    }
                    workspace
                });
            });
        })
        .detach();
    })
}

/// 全局打开本地目录命令：由应用处理目录选择，再交给当前窗口的项目切换流程。
pub(crate) fn install_open_local_directory_action(
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) {
    let switch_project = switch_project_callback(languages, watcher_factory);
    cx.on_action(move |_: &OpenLocalDirectory, cx| {
        let Some(window) = cx.active_window() else {
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择本地目录".into()),
        });
        let switch_project = switch_project.clone();
        cx.spawn(async move |cx| match paths.await {
            Ok(Ok(Some(paths))) => {
                if paths.is_empty() {
                    return;
                }
                let _ = window.update(cx, |_, window, cx| {
                    switch_project(paths, window, cx);
                });
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(error)) => {
                let _ = window.update(cx, |_, window, cx| {
                    if let Some(workspace) = window.root::<Workspace>().flatten() {
                        workspace.update(cx, |workspace, cx| {
                            workspace.show_toast(
                                ToastKind::Error,
                                format!("选择本地目录失败：{error:#}"),
                                vec![],
                                Some(Duration::from_secs(5)),
                                cx,
                            );
                        });
                    }
                });
            }
        })
        .detach();
    });
}

/// 把用户选择的目录作为新的工作区根加入当前项目（可多选，不替换现有工作区）。
/// 最近项目条目由工作区的项目事件订阅随根集合同步更新。
pub(crate) fn install_add_directory_to_project_action(cx: &mut App) {
    cx.on_action(|_: &AddDirectoryToProject, cx| {
        let Some(window) = cx.active_window() else {
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("选择要添加的目录".into()),
        });
        cx.spawn(async move |cx| match paths.await {
            Ok(Ok(Some(paths))) => {
                if paths.is_empty() {
                    return;
                }
                let _ = window.update(cx, |_, window, cx| {
                    let Some(workspace) = window.root::<Workspace>().flatten() else {
                        return;
                    };
                    let project = workspace.read(cx).project().clone();
                    let mut failures = Vec::new();
                    project.update(cx, |project, cx| {
                        for path in &paths {
                            if let Err(error) = project.add_worktree(path.clone(), cx) {
                                failures.push(format!("{}：{error:#}", path.display()));
                            }
                        }
                    });
                    if !failures.is_empty() {
                        workspace.update(cx, |workspace, cx| {
                            workspace.show_toast(
                                ToastKind::Error,
                                format!("添加目录到项目失败：{}", failures.join("；")),
                                vec![],
                                Some(Duration::from_secs(5)),
                                cx,
                            );
                        });
                    }
                });
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(error)) => {
                let _ = window.update(cx, |_, window, cx| {
                    if let Some(workspace) = window.root::<Workspace>().flatten() {
                        workspace.update(cx, |workspace, cx| {
                            workspace.show_toast(
                                ToastKind::Error,
                                format!("选择目录失败：{error:#}"),
                                vec![],
                                Some(Duration::from_secs(5)),
                                cx,
                            );
                        });
                    }
                });
            }
        })
        .detach();
    });
}

/// 在当前工作区打开用户选择的本地文件。
pub(crate) fn install_open_local_file_action(cx: &mut App) {
    cx.on_action(|_: &OpenLocalFile, cx| {
        let Some(window) = cx.active_window() else {
            return;
        };
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择本地文件".into()),
        });
        cx.spawn(async move |cx| match paths.await {
            Ok(Ok(Some(paths))) => {
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let _ = window.update(cx, |_, window, cx| {
                    if let Some(workspace) = window.root::<Workspace>().flatten() {
                        workspace.update(cx, |workspace, cx| {
                            workspace.open_path(path, true, window, cx);
                        });
                    }
                });
            }
            Ok(Ok(None)) | Err(_) => {}
            Ok(Err(error)) => {
                let _ = window.update(cx, |_, window, cx| {
                    if let Some(workspace) = window.root::<Workspace>().flatten() {
                        workspace.update(cx, |workspace, cx| {
                            workspace.show_toast(
                                ToastKind::Error,
                                format!("选择本地文件失败：{error:#}"),
                                vec![],
                                Some(Duration::from_secs(5)),
                                cx,
                            );
                        });
                    }
                });
            }
        })
        .detach();
    });
}

fn file_path_from_url(url: &str) -> Result<PathBuf> {
    let url = url::Url::parse(url).with_context(|| format!("无效的文件地址：{url}"))?;
    ensure!(url.scheme() == "file", "不是本地文件地址：{url}");
    url.to_file_path()
        .map_err(|_| anyhow!("无法转换本地文件地址：{url}"))
}

/// 将系统的打开文档事件交给当前工作区，沿用应用内打开文件的 Item 管线。
pub(crate) fn handle_open_urls(
    urls: Vec<String>,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) {
    let mut paths = Vec::new();
    let mut errors = Vec::new();
    for url in urls {
        match file_path_from_url(&url) {
            Ok(path) => paths.push(path),
            Err(error) => errors.push(format!("打开文件失败：{error:#}")),
        }
    }
    handle_open_paths(paths, errors, languages, watcher_factory, cx);
}

/// 系统文件事件和命令行文件入口共用同一条工作区打开管线。
pub(crate) fn handle_open_paths(
    paths: Vec<PathBuf>,
    errors: Vec<String>,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) {
    if let Err(error) = open_paths_in_workspace(paths, errors, languages, watcher_factory, cx) {
        log::error!("event=打开文件失败");
        crate::settings_window::report_open_error(format!("打开文件失败：{error:#}"), cx);
    }
}

/// 选择可接收文件的工作区。独立工具窗口也可以发起此请求。
pub(crate) fn open_paths_in_workspace(
    paths: Vec<PathBuf>,
    errors: Vec<String>,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) -> Result<()> {
    if paths.is_empty() && errors.is_empty() {
        return Ok(());
    }

    let window = match active_workspace_window(cx) {
        Some(window) => window,
        None => open_workspace_window(Vec::new(), languages, None, watcher_factory, cx)?,
    };
    window.update(cx, |workspace, window, cx| {
        if !paths.is_empty() {
            workspace.open_paths(paths, window, cx);
        }
        for error in errors {
            workspace.show_toast(
                ToastKind::Error,
                error,
                vec![],
                Some(Duration::from_secs(5)),
                cx,
            );
        }
        window.activate_window();
    })?;
    cx.activate(true);
    Ok(())
}

pub(crate) fn active_workspace_window(cx: &App) -> Option<WindowHandle<Workspace>> {
    cx.active_window()
        .into_iter()
        .chain(cx.window_stack().into_iter().flatten())
        .chain(cx.windows())
        .find_map(|window| window.downcast::<Workspace>())
}

/// 规范化项目路径：相对路径（如 `zcv .`）归一为绝对路径，无效路径返回错误。
fn canonical_project_root(root: PathBuf) -> Result<AbsolutePathBuf> {
    let root = AbsolutePathBuf::canonicalize(&root)
        .with_context(|| format!("无法规范化项目路径：{}", root.display()))?;
    if root.is_dir() && root.file_name().is_some() {
        Ok(root)
    } else {
        Err(anyhow!("项目路径不是有效目录：{}", root.display()))
    }
}

/// 打开一个项目窗口（CLI 启动入口）；多个目录参数组成多根工作区。
pub(crate) fn open_project_window(
    roots: Vec<PathBuf>,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) -> Result<()> {
    // 逐根规范化；任一根无效则启动失败，不打开半成品工作区。
    let roots = roots
        .into_iter()
        .map(canonical_project_root)
        .collect::<Result<Vec<_>>>()?;
    let recent_paths: Vec<PathBuf> = roots
        .iter()
        .map(|root| root.as_path().to_path_buf())
        .collect();
    let startup_error = add_to_recent(&recent_paths)
        .err()
        .map(|error| format!("更新最近项目列表失败：{error:#}"));
    open_workspace_window(roots, languages, startup_error, watcher_factory, cx).map(|_| ())
}

/// 打开不绑定任何目录的空工作区。
pub(crate) fn open_empty_workspace(
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) -> Result<()> {
    open_workspace_window(Vec::new(), languages, None, watcher_factory, cx).map(|_| ())
}

pub(crate) fn open_empty_workspace_with_error(
    message: String,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) -> Result<()> {
    open_workspace_window(Vec::new(), languages, Some(message), watcher_factory, cx).map(|_| ())
}

/// 项目与空工作区共用同一条窗口创建路径；差异只在 Project 是否含 worktree。
fn open_workspace_window(
    roots: Vec<AbsolutePathBuf>,
    languages: Arc<LanguageRegistry>,
    startup_error: Option<String>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) -> Result<WindowHandle<Workspace>> {
    // 窗口边界恢复：工作区记录 → 全局默认 → 初始居中。
    let identity_paths: Vec<PathBuf> = roots
        .iter()
        .map(|root| root.as_path().to_path_buf())
        .collect();
    let (window_bounds, display_id) =
        load_window_bounds(&identity_paths, cx).unwrap_or_else(|| {
            (
                WindowBounds::centered(size(px(1200.0), px(900.0)), cx),
                None,
            )
        });

    cx.open_window(
        WindowOptions {
            window_bounds: Some(window_bounds),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some("Zcv".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            ..Default::default()
        },
        |window, cx| {
            crate::appearance::observe_window(window);
            let workspace = cx.new(|cx| {
                let workspace = build_workspace(
                    &roots,
                    languages,
                    watcher_factory,
                    WindowZoom::default(),
                    window,
                    cx,
                );
                if let Some(message) = startup_error {
                    workspace.show_toast(
                        ToastKind::Error,
                        message,
                        vec![],
                        Some(Duration::from_secs(8)),
                        cx,
                    );
                }
                workspace
            });
            window.on_window_should_close(cx, |window, cx| {
                if let Some(workspace) = window.root::<Workspace>().flatten() {
                    workspace.update(cx, |workspace, cx| workspace.close_window(window, cx));
                    false
                } else {
                    true
                }
            });
            workspace
        },
    )
}

/// 在给定窗口内创建并装配工作区；窗口创建与「切换项目」的根替换共用（须在 cx.new 闭包内调用）。
fn build_workspace(
    roots: &[AbsolutePathBuf],
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    window_zoom: WindowZoom,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Workspace {
    let watcher = watcher_factory();
    let project = if roots.is_empty() {
        let watcher = Arc::clone(&watcher);
        let languages = Arc::clone(&languages);
        cx.new(move |cx| Project::empty_with_watcher(languages, watcher, cx))
    } else {
        let roots: Vec<PathBuf> = roots
            .iter()
            .map(|root| root.as_path().to_path_buf())
            .collect();
        let watcher = Arc::clone(&watcher);
        let languages = Arc::clone(&languages);
        cx.new(move |cx| {
            Project::new_with_watcher(roots, watcher, languages, cx).expect("项目根目录应可规范化")
        })
    };
    let mut workspace = Workspace::new_with_project(project, window_zoom, window, cx);
    // 装配不区分空/项目工作区：面板无条件注册，空态由各面板自行渲染。
    assemble_workspace(&mut workspace, languages, watcher_factory, window, cx);
    // 焦点延后到首帧渲染完成后：track_focus 元素未挂载前 focus 会静默丢失，导致启动后 keymap dispatch 无焦点链，快捷键不生效，直到用户点击界面（焦点链建立）才恢复。
    let focus = workspace.focus_handle().clone();
    window.defer(cx, move |window, cx| {
        window.focus(&focus, cx);
    });
    workspace
}

pub(crate) fn retain_prompt_until_answer(prompt: oneshot::Receiver<usize>, cx: &App) {
    // Windows 原生对话框在接收端被丢弃时取消。
    cx.spawn(async move |_| {
        let _ = prompt.await;
    })
    .detach();
}

/// 所有工作区共享的面板、状态栏和编辑器内容装配。
///
/// 这些 UI 不以 worktree 是否存在为条件；各状态项在没有活动编辑器时自行显示空态。
fn install_workspace_ui(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    workspace.register_action(|_, _: &About, window, cx| {
        let prompt = window.prompt(
            PromptLevel::Info,
            "关于 Zcv",
            Some(&format!("当前版本：{}", env!("CARGO_PKG_VERSION"))),
            &["知道了"],
            cx,
        );
        retain_prompt_until_answer(prompt, cx);
    });
    crate::auto_update::install_workspace(workspace);

    let outline = cx.new(|cx| {
        OutlinePanel::new(
            workspace.pane().clone(),
            workspace.project().read(cx).language_registry(),
            cx,
        )
    });
    workspace.register_panel(outline, DockPosition::Left, window, cx);
    zcv_terminal::install(workspace, DockPosition::Bottom, window, cx);

    let status_bar = workspace.status_bar().clone();
    let left_dock = workspace.dock(DockPosition::Left).clone();
    let bottom_dock = workspace.dock(DockPosition::Bottom).clone();
    let workspace_entity = cx.weak_entity();
    zcv_editor::install_status_items(workspace, cx);
    status_bar.update(cx, |bar, cx| {
        bar.add_left_item(
            cx.new(|cx| PanelButtons::new(left_dock.clone(), workspace_entity.clone(), cx)),
            cx,
        );
        bar.add_right_item(
            cx.new(|cx| PanelButtons::new(bottom_dock.clone(), workspace_entity.clone(), cx)),
            cx,
        );
        let harness_button = cx.new(|_| HarnessButton::new());
        bar.add_right_item(harness_button.clone(), cx);
        workspace.register_action(move |_workspace, _: &ToggleHarnessMode, _window, cx| {
            harness_button.update(cx, |button, cx| button.toggle(cx));
        });
    });

    let pane = workspace.pane();
    let toolbar = pane.read(cx).toolbar().clone();
    let breadcrumbs = cx.new(|cx| Breadcrumbs::new(workspace.project().clone(), cx));
    let preview_button = cx.new(|_| PreviewButton::new(pane.downgrade()));
    toolbar.update(cx, |toolbar, cx| {
        toolbar.add_item(breadcrumbs, window, cx);
        toolbar.add_item(preview_button, window, cx);
    });
    // 预览类工具项排在文件搜索按钮之前。
    zcv_search::install(workspace, window, cx);
}

/// 根集合变化后，把最近项目条目从旧根集合换成新根集合。
/// 工作区身份即有序根集合：旧集合条目移除、新集合条目写入；空集合不产生条目。
fn swap_recent_project_entry(
    workspace: &mut Workspace,
    old_roots: &[PathBuf],
    new_roots: &[PathBuf],
    cx: &mut Context<Workspace>,
) {
    if old_roots == new_roots {
        return;
    }
    if !old_roots.is_empty() {
        let old_paths: Vec<String> = old_roots
            .iter()
            .map(|root| root.to_string_lossy().into_owned())
            .collect();
        if let Err(error) = remove_from_recent(&old_paths) {
            workspace.show_toast(
                ToastKind::Error,
                format!("更新最近项目失败：{error:#}"),
                vec![],
                Some(Duration::from_secs(5)),
                cx,
            );
            return;
        }
    }
    if !new_roots.is_empty()
        && let Err(error) = add_to_recent(new_roots)
    {
        workspace.show_toast(
            ToastKind::Error,
            format!("更新最近项目失败：{error:#}"),
            vec![],
            Some(Duration::from_secs(5)),
            cx,
        );
    }
}

fn assemble_workspace(
    workspace: &mut Workspace,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    // ═══ 顶栏注入 ═══════════════════════════════════════════════════

    let weak_self: WeakEntity<Workspace> = cx.weak_entity();
    let top_bar = cx.new(|cx| {
        TopBar::new(
            switch_project_callback(languages, watcher_factory),
            weak_self.clone(),
            workspace.project().clone(),
            window,
            cx,
        )
    });
    let update_workspace = weak_self.clone();
    let update_button = cx.new(|cx| UpdateButton::new(update_workspace, cx));
    top_bar.update(cx, |bar, cx| {
        bar.set_update_control(update_button.into(), cx);
    });
    workspace.set_top_bar(top_bar.clone().into(), cx);
    // TopBar 组件不在主焦点链上：把搜索框与选择器的命令 handler 注册到 Workspace 根节点。
    let quick_access_bar = top_bar.clone();
    workspace.register_action(move |_workspace, _: &FocusQuickAccess, window, cx| {
        quick_access_bar.update(cx, |bar, cx| bar.focus_quick_access(window, cx));
    });
    let line_column_bar = top_bar.clone();
    workspace.register_action(move |workspace, _: &FocusLineColumn, window, cx| {
        let Some(target) = workspace
            .pane()
            .read(cx)
            .active_item()
            .map(|item| item.boxed_clone())
        else {
            return;
        };
        line_column_bar.update(cx, |bar, cx| bar.focus_line_column(target, window, cx));
    });
    let recent_projects = top_bar.read(cx).recent_projects.clone();
    workspace.register_action(move |_workspace, _: &ToggleRecentProjects, window, cx| {
        recent_projects.update(cx, |recent_projects, cx| recent_projects.toggle(window, cx));
    });

    // ═══ 面板创建与注册 ═══════════════════════════════════════════

    let project = workspace.project().clone();

    zcv_project_tree::install(workspace, DockPosition::Left, window, cx);
    install_workspace_ui(workspace, window, cx);
    let version_control = zcv_version_control::install(workspace, window, cx);
    workspace.register_panel(version_control, DockPosition::Left, window, cx);

    // ═══ 状态栏注册 ═══════════════════════════════════════════════

    let git_store = project.read(cx).git_store();
    let mut sources: Vec<Box<dyn ActivitySource>> =
        vec![Box::new(GitStore::activity_source(git_store.clone()))];
    sources.extend(zcv_preview_latex::activity_source(
        cx.entity().entity_id(),
        cx,
    ));
    let status_bar = workspace.status_bar().clone();
    status_bar.update(cx, |bar, cx| {
        bar.add_left_item(cx.new(|cx| ActivityIndicator::new(sources, cx)), cx);
    });

    // ═══ 订阅接线 ═════════════════════════════════════════════════

    // 最近项目记录按根集合迁移；项目树自行订阅项目事件。
    let mut recent_roots = project
        .read(cx)
        .roots()
        .map(|root| root.to_path_buf())
        .collect::<Vec<_>>();
    let project_subscription = cx.subscribe(&project, move |workspace, project, event, cx| {
        if matches!(
            event,
            ProjectEvent::WorktreeAdded { .. }
                | ProjectEvent::WorktreeRemoved { .. }
                | ProjectEvent::WorktreeRootChanged { .. }
        ) {
            let new_roots = project
                .read(cx)
                .roots()
                .map(|root| root.to_path_buf())
                .collect::<Vec<_>>();
            let old_roots = std::mem::replace(&mut recent_roots, new_roots.clone());
            swap_recent_project_entry(workspace, &old_roots, &new_roots, cx);
        }
    });

    let error_reporter = cx.global::<GlobalSettingsErrorReporter>().0.clone();
    let error_subscription = cx.subscribe(&error_reporter, |workspace, _, event, cx| {
        workspace.show_toast(
            ToastKind::Error,
            event.0.clone(),
            vec![],
            Some(Duration::from_secs(8)),
            cx,
        );
    });
    if let Some(error) = error_reporter.update(cx, |reporter, _| reporter.take_pending()) {
        workspace.show_toast(
            ToastKind::Error,
            error,
            vec![],
            Some(Duration::from_secs(8)),
            cx,
        );
    }

    workspace.add_subscription(project_subscription);
    workspace.add_subscription(error_subscription);
}

#[cfg(test)]
#[path = "test/workspace_tests.rs"]
mod tests;
