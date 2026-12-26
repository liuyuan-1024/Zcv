//! 版本控制能力向工作区接入：命令、面板请求、工具栏与操作结果反馈。

use std::{path::Path, time::Duration};

use gpui::{Context, Entity, Task, Window, prelude::*};
use zcv_actions::{GitFetch, GitPull, GitPush, SelectGitBranch};
use zcv_find::FindToolbar;
use zcv_git::FileStatus;
use zcv_path::AbsolutePathBuf;
use zcv_project::{GitOperationKind, GitOperationOutcome, GitStoreEvent};
use zcv_ui::{ConfirmAnswer, ToastAction, ToastKind};
use zcv_workspace::{OpenOptions, Workspace};

use crate::{
    branch_picker::GitBranchAction,
    git_graph::{self, GitGraphView},
    panel::{VersionControlEvent, VersionControlPanel},
    project_diff::{self, DiffView},
};

/// 安装完整的版本控制工作区能力；应用只决定面板的布局位置。
pub fn install(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Entity<VersionControlPanel> {
    let project = workspace.project().clone();
    let panel = cx.new(|cx| VersionControlPanel::new(project.clone(), window, cx));
    let requests = cx.subscribe_in(
        &panel,
        window,
        |workspace, _, event, window, cx| match event {
            VersionControlEvent::OpenDiff(kind, path, focus) => {
                project_diff::deploy_at(workspace, *kind, path.clone(), *focus, window, cx)
            }
            VersionControlEvent::OpenGraph => git_graph::deploy_at(workspace, window, cx),
            VersionControlEvent::Remote(operation) => run_git_operation(workspace, *operation, cx),
            VersionControlEvent::Branch(action) => {
                run_branch_operation(workspace, action.clone(), cx)
            }
            VersionControlEvent::OpenFile(path) => workspace.open_path(
                path.clone(),
                OpenOptions {
                    focus: true,
                    transient: false,
                },
                window,
                cx,
            ),
            VersionControlEvent::TrashFiles { workdir, paths } => {
                if paths.is_empty() {
                    return;
                }
                confirm_trash_files(workspace, workdir, paths, window, cx);
            }
            VersionControlEvent::DiscardFiles { workdir, paths } => {
                confirm_discard_files(workspace, workdir, paths, window, cx);
            }
            VersionControlEvent::Error(message) => {
                workspace.show_toast(
                    ToastKind::Error,
                    message.clone(),
                    vec![],
                    Some(Duration::from_secs(8)),
                    cx,
                );
            }
        },
    );
    workspace.add_subscription(requests);
    let store = project.read(cx).git_store();
    let errors = cx.subscribe(&store, |workspace, _, event, cx| {
        let message = match event {
            GitStoreEvent::CommitFailed(path, error) => {
                format!("提交仓库 {} 失败：{error}", path.display())
            }
            GitStoreEvent::UncommitFailed(path, error) => {
                format!("撤销仓库 {} 的提交失败：{error}", path.display())
            }
            GitStoreEvent::PathOperationFailed(error) => format!("Git 文件操作失败：{error}"),
            GitStoreEvent::RevisionLoadFailed(error) => format!("读取 Git 修订失败：{error}"),
            GitStoreEvent::StatusScanFailed(error) => format!("扫描 Git 状态失败：{error}"),
            _ => return,
        };
        workspace.show_toast(
            ToastKind::Error,
            message,
            vec![],
            Some(Duration::from_secs(5)),
            cx,
        );
    });
    workspace.add_subscription(errors);
    let branch_panel = panel.clone();
    workspace.register_action(move |_, _: &SelectGitBranch, window, cx| {
        branch_panel.update(cx, |panel, cx| panel.toggle_branch_picker(window, cx));
    });
    workspace.register_action(|workspace, _: &GitFetch, _, cx| {
        run_git_operation(workspace, GitOperationKind::Fetch, cx)
    });
    workspace.register_action(|workspace, _: &GitPull, _, cx| {
        run_git_operation(workspace, GitOperationKind::Pull, cx)
    });
    workspace.register_action(|workspace, _: &GitPush, _, cx| {
        run_git_operation(workspace, GitOperationKind::Push, cx)
    });
    workspace.on_pane_added(
        |pane, window, cx| {
            let diff_controls = cx.new(FindToolbar::<DiffView>::new);
            let graph_find_controls = cx.new(FindToolbar::<GitGraphView>::new);
            pane.update(cx, |pane, cx| {
                pane.toolbar().update(cx, |pane_toolbar, cx| {
                    pane_toolbar.add_item(diff_controls, window, cx);
                    pane_toolbar.add_item(graph_find_controls, window, cx);
                });
            });
        },
        window,
        cx,
    );
    panel
}

fn run_git_operation(
    workspace: &mut Workspace,
    operation: GitOperationKind,
    cx: &mut Context<Workspace>,
) {
    let store = workspace.project().read(cx).git_store();
    let task = store.update(cx, |store, cx| store.run_operation(operation, cx));
    complete_operation(operation.display_name(), task, Some(operation), cx);
}

fn run_branch_operation(
    workspace: &mut Workspace,
    action: GitBranchAction,
    cx: &mut Context<Workspace>,
) {
    let store = workspace.project().read(cx).git_store();
    let (name, task) = store.update(cx, |store, cx| match action {
        GitBranchAction::Checkout(name) => ("切换分支", store.checkout_branch(name, cx)),
        GitBranchAction::Create(name) => ("创建分支", store.create_branch(name, cx)),
        GitBranchAction::Delete(name) => ("删除分支", store.delete_branch(name, cx)),
    });
    complete_operation(name, task, None, cx);
}

fn complete_operation(
    name: &'static str,
    task: Task<anyhow::Result<GitOperationOutcome>>,
    retry: Option<GitOperationKind>,
    cx: &mut Context<Workspace>,
) {
    cx.spawn(async move |workspace, cx| {
        let result = task.await;
        let failed = |error: String| {
            log::error!("event=Git操作失败 operation={name}");
            let weak = workspace.clone();
            let actions = retry
                .map(|operation| {
                    ToastAction::new("重试", move |_, cx| {
                        let _ = weak.update(cx, |workspace, cx| {
                            run_git_operation(workspace, operation, cx)
                        });
                    })
                })
                .into_iter()
                .collect();
            (ToastKind::Error, format!("{name}失败：{error}"), actions)
        };
        let (kind, message, actions) = match result {
            Ok(GitOperationOutcome::Completed) => {
                (ToastKind::Success, format!("{name}完成"), vec![])
            }
            Ok(GitOperationOutcome::Cancelled) => {
                (ToastKind::Info, format!("{name}已取消"), vec![])
            }
            Ok(GitOperationOutcome::CompletedBeforeCancellation) => {
                (ToastKind::Success, format!("{name}已在取消前完成"), vec![])
            }
            Ok(GitOperationOutcome::CancellationUnconfirmed(detail)) => (
                ToastKind::Error,
                format!("{name}已停止，但暂时无法确认操作结果：{detail}"),
                vec![],
            ),
            Ok(GitOperationOutcome::Failed(error)) => failed(error),
            Err(error) => failed(format!("{error:#}")),
        };
        let _ = workspace.update(cx, |workspace, cx| {
            workspace.show_toast(kind, message, actions, Some(Duration::from_secs(5)), cx)
        });
    })
    .detach();
}

fn confirm_trash_files(
    workspace: &mut Workspace,
    workdir: &Path,
    paths: &[AbsolutePathBuf],
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let names = format_relative_paths(workdir, paths);
    let detail = format!(
        "将以下 {} 个新增文件移到回收站；可在系统回收站中恢复。\n\n{names}",
        paths.len()
    );
    let answer = workspace.confirm_action(
        "放弃新增文件",
        Some(detail),
        "移到回收站",
        "取消",
        window,
        cx,
    );
    let workdir = workdir.to_path_buf();
    let paths = paths.to_vec();
    let project = workspace.project().clone();
    cx.spawn_in(window, async move |workspace, cx| {
        if answer.await.ok() != Some(ConfirmAnswer::Confirm) {
            return;
        }
        let (valid_repo, still_untracked) = project.read_with(cx, |project, cx| {
            let store = project.git_store();
            let store = store.read(cx);
            let valid_repo = store.active_repository_workdir() == Some(workdir.as_path());
            let still_untracked = paths.iter().all(|path| {
                store
                    .status_for_path(path.as_path())
                    .is_some_and(|entry| entry.status == FileStatus::Untracked)
            });
            (valid_repo, still_untracked)
        });
        if !valid_repo {
            show_error_toast(&workspace, "操作已取消：活动仓库已改变", 6, cx);
            return;
        }
        if !still_untracked {
            show_error_toast(
                &workspace,
                "删除新增文件已取消：文件状态已改变，请刷新后重试",
                6,
                cx,
            );
            return;
        }
        let count = paths.len();
        let _ = workspace.update_in(cx, |workspace, window, cx| {
            for path in &paths {
                workspace.trash_path(path.as_path(), window, cx);
            }
            workspace.show_toast(
                ToastKind::Info,
                format!("已将 {count} 个新增文件移到回收站"),
                vec![],
                Some(Duration::from_secs(4)),
                cx,
            );
        });
    })
    .detach();
}

fn confirm_discard_files(
    workspace: &mut Workspace,
    workdir: &Path,
    paths: &[AbsolutePathBuf],
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let names = format_relative_paths(workdir, paths);
    let detail = format!(
        "将以下 {} 个文件恢复到暂存区版本，覆盖其未保存编辑；保留已暂存内容，不删除未跟踪文件。\n\n{names}",
        paths.len()
    );
    let answer = workspace.confirm_action(
        "放弃未暂存更改",
        Some(detail),
        "放弃更改",
        "取消",
        window,
        cx,
    );
    let workdir = workdir.to_path_buf();
    let paths = paths.to_vec();
    let project = workspace.project().clone();
    cx.spawn_in(window, async move |workspace, cx| {
        if answer.await.ok() != Some(ConfirmAnswer::Confirm) {
            return;
        }
        let valid_repo = project.read_with(cx, |project, cx| {
            project.git_store().read(cx).active_repository_workdir() == Some(workdir.as_path())
        });
        if !valid_repo {
            show_error_toast(&workspace, "操作已取消：活动仓库已改变", 6, cx);
            return;
        }
        let task = project.update(cx, |project, cx| project.discard_unstaged_files(paths, cx));
        if let Err(error) = task.await {
            show_error_toast(&workspace, format!("放弃未暂存更改失败：{error:#}"), 8, cx);
        }
    })
    .detach();
}

fn show_error_toast(
    workspace: &gpui::WeakEntity<Workspace>,
    message: impl Into<gpui::SharedString>,
    seconds: u64,
    cx: &mut gpui::AsyncWindowContext,
) {
    let message = message.into();
    let _ = workspace.update(cx, |workspace, cx| {
        workspace.show_toast(
            ToastKind::Error,
            message,
            vec![],
            Some(Duration::from_secs(seconds)),
            cx,
        );
    });
}

fn format_relative_paths(workdir: &Path, paths: &[AbsolutePathBuf]) -> String {
    paths
        .iter()
        .map(|path| {
            path.as_path()
                .strip_prefix(workdir)
                .expect("路径属于仓库")
                .display()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
#[path = "tests/workspace_integration_tests.rs"]
mod tests;
