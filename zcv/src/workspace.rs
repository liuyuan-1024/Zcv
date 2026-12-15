//! 应用工作区入口：路径打开、窗口创建与项目切换。
//!
//! 界面组合由 assembly 承担；工作区持有恢复与持久化生命周期，功能命令与订阅由各能力的安装入口实现。

use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use anyhow::{Context as _, Result, anyhow};
use futures::{FutureExt as _, future::Shared};
use gpui::{
    App, Context, Global, Task, TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions,
    prelude::*, px, size,
};
use zcv_fs_watch::{FsWatcher, Watcher};
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_ui::ToastKind;
use zcv_workspace::{
    CloseIntent, OnProjectSelected, WindowZoom, Workspace, add_to_recent, load_window_bounds,
};

mod assembly;
mod opening;

#[cfg(test)]
use opening::file_path_from_url;
pub(crate) use opening::{
    handle_open_paths, handle_open_urls, install_open_actions, open_paths_in_workspace,
};

use assembly::assemble_workspace;

type SharedWindowTask = Shared<Task<Result<WindowHandle<Workspace>, Arc<anyhow::Error>>>>;

/// 正在异步创建中的工作区窗口；供同时到达的文件打开请求复用，避免重复建窗。
#[derive(Default)]
struct PendingWorkspaceWindow(Option<SharedWindowTask>);

impl Global for PendingWorkspaceWindow {}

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
                let recent_error = add_to_recent(&recent_paths, cx).err();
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
) -> Task<Result<WindowHandle<Workspace>>> {
    // 逐根规范化；任一根无效则启动失败，不打开半成品工作区。
    let roots = match roots
        .into_iter()
        .map(canonical_project_root)
        .collect::<Result<Vec<_>>>()
    {
        Ok(roots) => roots,
        Err(error) => return Task::ready(Err(error)),
    };
    let recent_paths: Vec<PathBuf> = roots
        .iter()
        .map(|root| root.as_path().to_path_buf())
        .collect();
    let startup_error = add_to_recent(&recent_paths, cx)
        .err()
        .map(|error| format!("更新最近项目列表失败：{error:#}"));
    open_workspace_window(roots, languages, startup_error, watcher_factory, cx)
}

/// 打开不绑定任何目录的空工作区，可携带启动失败提示。
pub(crate) fn open_empty_workspace(
    startup_error: Option<String>,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) -> Task<Result<WindowHandle<Workspace>>> {
    open_workspace_window(Vec::new(), languages, startup_error, watcher_factory, cx)
}

fn pending_workspace_window(cx: &App) -> Option<Task<Result<WindowHandle<Workspace>>>> {
    let pending = cx.try_global::<PendingWorkspaceWindow>()?.0.clone()?;
    Some(cx.spawn(async move |_| pending.await.map_err(|error| anyhow!("{error:#}"))))
}

/// 项目与空工作区共用同一条窗口创建路径；差异只在 Project 是否含 worktree。
fn open_workspace_window(
    roots: Vec<AbsolutePathBuf>,
    languages: Arc<LanguageRegistry>,
    startup_error: Option<String>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) -> Task<Result<WindowHandle<Workspace>>> {
    // 窗口边界恢复：工作区记录 → 全局默认 → 初始居中。
    let identity_paths: Vec<PathBuf> = roots
        .iter()
        .map(|root| root.as_path().to_path_buf())
        .collect();
    let (window_bounds, display_id) =
        load_window_bounds(&identity_paths, cx).unwrap_or_else(|| {
            (
                WindowBounds::centered(None, size(px(1200.0), px(900.0)), cx),
                None,
            )
        });

    let opening = cx.open_window(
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
        move |window, cx| {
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
    );
    if cx.default_global::<PendingWorkspaceWindow>().0.is_some() {
        return opening;
    }
    let shared = cx
        .spawn(async move |cx| {
            let result = opening.await.map_err(Arc::new);
            cx.update(|cx| {
                cx.global_mut::<PendingWorkspaceWindow>().0 = None;
            });
            result
        })
        .shared();
    cx.global_mut::<PendingWorkspaceWindow>().0 = Some(shared.clone());
    cx.spawn(async move |_| shared.await.map_err(|error| anyhow!("{error:#}")))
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
    let workspace = Workspace::new_with_project(
        project,
        window_zoom,
        window,
        cx,
        move |workspace, window, cx| {
            assemble_workspace(workspace, languages, watcher_factory, window, cx)
        },
    );
    // 焦点延后到首帧渲染完成后：track_focus 元素未挂载前 focus 会静默丢失，导致启动后 keymap dispatch 无焦点链，快捷键不生效，直到用户点击界面（焦点链建立）才恢复。
    let focus = workspace.focus_handle().clone();
    window.defer(cx, move |window, cx| {
        window.focus(&focus, cx);
    });
    workspace
}

#[cfg(test)]
#[path = "workspace/tests/workspace_tests.rs"]
mod tests;
