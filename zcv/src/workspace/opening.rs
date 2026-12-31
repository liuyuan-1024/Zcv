//! 应用级文件与项目打开路由；系统事件、选择器和设置文件共用目标工作区选择。

use anyhow::{Context as _, Result, anyhow, ensure};
use gpui::{App, PathPromptOptions, Task, WindowHandle};
use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};
use zcv_actions::{AddDirectoryToProject, OpenLocalDirectory, OpenLocalFile};
use zcv_language::LanguageRegistry;
use zcv_ui::ToastKind;
use zcv_workspace::{CloseIntent, OpenOptions, ProjectOpener, Workspace, add_to_recent};

use super::{
    FileWatcherFactory, active_workspace_window, open_workspace_window, pending_workspace_window,
};
use crate::feedback;
use zcv_i18n::fmt;

#[derive(Clone)]
struct OpenContext {
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
}

#[derive(Clone, Copy)]
enum OpenAction {
    File,
    Directory,
    AddDirectory,
}

impl OpenAction {
    fn prompt(self, cx: &App) -> PathPromptOptions {
        let key = match self {
            Self::File => zcv_i18n::key::open_dialog::CHOOSE_FILE,
            Self::Directory => zcv_i18n::key::open_dialog::CHOOSE_DIRECTORY,
            Self::AddDirectory => zcv_i18n::key::open_dialog::CHOOSE_ADD_DIRECTORY,
        };
        PathPromptOptions {
            files: matches!(self, Self::File),
            directories: !matches!(self, Self::File),
            multiple: matches!(self, Self::AddDirectory),
            prompt: Some(zcv_i18n::t(cx, key).into()),
        }
    }

    fn error_message(self, error: &anyhow::Error, cx: &App) -> String {
        let detail = format_args!("{error:#}");
        match self {
            Self::File => fmt::open_dialog::open_file_failed(cx, detail),
            Self::Directory => fmt::open_dialog::open_directory_failed(cx, detail),
            Self::AddDirectory => fmt::open_dialog::add_directory_failed(cx, detail),
        }
    }
}

pub(crate) fn install_open_actions(
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) {
    let context = OpenContext {
        languages,
        watcher_factory,
    };
    let files = context.clone();
    cx.on_action(move |_: &OpenLocalFile, cx| prompt_paths(OpenAction::File, files.clone(), cx));
    let directories = context.clone();
    cx.on_action(move |_: &OpenLocalDirectory, cx| {
        prompt_paths(OpenAction::Directory, directories.clone(), cx)
    });
    cx.on_action(move |_: &AddDirectoryToProject, cx| {
        prompt_paths(OpenAction::AddDirectory, context.clone(), cx)
    });
}

fn resolve_target(
    target: Option<WindowHandle<Workspace>>,
    context: &OpenContext,
    cx: &mut App,
) -> Task<Result<WindowHandle<Workspace>>> {
    if let Some(window) = target.or_else(|| active_workspace_window(cx)) {
        return Task::ready(Ok(window));
    }
    if let Some(pending) = pending_workspace_window(cx) {
        return pending;
    }
    open_workspace_window(
        Vec::new(),
        context.languages.clone(),
        None,
        context.watcher_factory.clone(),
        cx,
    )
}

fn prompt_paths(action: OpenAction, context: OpenContext, cx: &mut App) {
    // 目标绑定到发起操作时的工作区窗口；取消选择不创建新窗口。
    let target = active_workspace_window(cx);
    let selection = cx.prompt_for_paths(action.prompt(cx));
    cx.spawn(async move |cx| {
        let result = selection.await;
        let task = cx.update(|cx| {
            let paths = match result {
                Ok(Ok(Some(paths))) if !paths.is_empty() => paths,
                Ok(Ok(_)) => return None,
                Ok(Err(error)) => {
                    let message = action.error_message(&error, cx);
                    feedback::report_error(message, cx);
                    return None;
                }
                Err(error) => {
                    let err = anyhow::anyhow!("{error}");
                    let message = action.error_message(&err, cx);
                    feedback::report_error(message, cx);
                    return None;
                }
            };
            Some(apply_open(action, target, paths, &context, cx))
        });
        if let Some(task) = task
            && let Err(error) = task.await
        {
            cx.update(|cx| {
                let message = action.error_message(&error, cx);
                feedback::report_error(message, cx);
            });
        }
    })
    .detach();
}

fn apply_open(
    action: OpenAction,
    target: Option<WindowHandle<Workspace>>,
    paths: Vec<PathBuf>,
    context: &OpenContext,
    cx: &mut App,
) -> Task<Result<()>> {
    match (action, target) {
        (OpenAction::Directory | OpenAction::AddDirectory, None) => {
            let task = super::open_project_window(
                paths,
                context.languages.clone(),
                context.watcher_factory.clone(),
                cx,
            );
            cx.spawn(async move |cx| {
                task.await?;
                cx.update(|cx| cx.activate(true));
                Ok(())
            })
        }
        (OpenAction::Directory, Some(window)) => {
            replace_project(window, paths, context.clone(), cx)
        }
        (OpenAction::AddDirectory, Some(window)) => {
            let result = window
                .update(cx, |workspace, _, cx| {
                    let mut failures = Vec::new();
                    workspace.project().update(cx, |project, cx| {
                        for path in paths {
                            if let Err(error) = project.add_worktree(path.clone(), cx) {
                                failures.push(format!("{}：{error:#}", path.display()));
                            }
                        }
                    });
                    ensure!(failures.is_empty(), "{}", failures.join("；"));
                    Ok(())
                })
                .and_then(|inner| inner);
            Task::ready(result)
        }
        (OpenAction::File, target) => open_files_at(target, paths, Vec::new(), context, cx),
    }
}

/// 界面只提交目标窗口和路径；任务完成前不把打开请求视为完成。
pub(super) fn project_opener(
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
) -> ProjectOpener {
    let context = OpenContext {
        languages,
        watcher_factory,
    };
    Rc::new(move |paths, target, cx| {
        let task = apply_open(OpenAction::Directory, Some(target), paths, &context, cx);
        cx.spawn(async move |cx| {
            if let Err(error) = task.await {
                cx.update(|cx| {
                    feedback::report_error(
                        fmt::workspace::open_project_failed(cx, format!("{error:#}")),
                        cx,
                    )
                });
            }
        })
    })
}

/// 应用拥有替换流程，Workspace 拥有关闭准备和未保存内容的处理。
fn replace_project(
    target: WindowHandle<Workspace>,
    paths: Vec<PathBuf>,
    context: OpenContext,
    cx: &mut App,
) -> Task<Result<()>> {
    cx.spawn(async move |cx| {
        let roots = paths
            .into_iter()
            .map(super::canonical_project_root)
            .collect::<Result<Vec<_>>>()?;
        let (owner, prepare) = target.update(cx, |workspace, window, cx| {
            window.activate_window();
            (
                cx.entity_id(),
                workspace.prepare_to_close(CloseIntent::ReplaceWorkspace, window, cx),
            )
        })?;
        if !prepare.await {
            return Ok(());
        }
        target.update(cx, |workspace, window, cx| {
            // 等待确认期间，窗口可能已由另一个请求替换。
            if cx.entity_id() != owner {
                return;
            }
            let zoom = workspace.window_zoom();
            let recent_paths = roots
                .iter()
                .map(|root| root.as_path().to_path_buf())
                .collect::<Vec<_>>();
            let recent_error = add_to_recent(&recent_paths, cx).err();
            window.replace_root(cx, move |window, cx| {
                let workspace = super::build_workspace(
                    &roots,
                    context.languages,
                    context.watcher_factory,
                    zoom,
                    window,
                    cx,
                );
                if let Some(error) = recent_error {
                    workspace.show_toast(
                        ToastKind::Error,
                        fmt::workspace::update_recent_projects_failed(cx, format!("{error:#}")),
                        vec![],
                        Some(Duration::from_secs(5)),
                        cx,
                    );
                }
                workspace
            });
        })?;
        cx.update(|cx| cx.activate(true));
        Ok(())
    })
}

pub(super) fn file_path_from_url(url: &str) -> Result<PathBuf> {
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
            Err(error) => errors.push(fmt::workspace::open_path_failed(cx, format!("{error:#}"))),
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
    let task = open_paths_in_workspace(paths, errors, languages, watcher_factory, cx);
    cx.spawn(async move |cx| {
        if let Err(error) = task.await {
            log::error!("event=打开文件失败");
            cx.update(|cx| {
                feedback::report_error(
                    fmt::workspace::open_path_failed(cx, format!("{error:#}")),
                    cx,
                );
            });
        }
    })
    .detach();
}

/// 选择可接收文件的工作区。独立工具窗口也可以发起此请求。
pub(crate) fn open_paths_in_workspace(
    paths: Vec<PathBuf>,
    errors: Vec<String>,
    languages: Arc<LanguageRegistry>,
    watcher_factory: FileWatcherFactory,
    cx: &mut App,
) -> Task<Result<()>> {
    if paths.is_empty() && errors.is_empty() {
        return Task::ready(Ok(()));
    }

    let context = OpenContext {
        languages,
        watcher_factory,
    };
    open_files_at(None, paths, errors, &context, cx)
}

fn open_files_at(
    target: Option<WindowHandle<Workspace>>,
    paths: Vec<PathBuf>,
    errors: Vec<String>,
    context: &OpenContext,
    cx: &mut App,
) -> Task<Result<()>> {
    let target = resolve_target(target, context, cx);
    cx.spawn(async move |cx| {
        let window = target.await?;
        cx.update(|cx| {
            window.update(cx, |workspace, window, cx| {
                if !paths.is_empty() {
                    workspace.open_paths(
                        paths,
                        OpenOptions {
                            focus: true,
                            transient: false,
                        },
                        window,
                        cx,
                    );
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
        })
    })
}

#[cfg(test)]
#[path = "tests/opening_tests.rs"]
mod tests;
