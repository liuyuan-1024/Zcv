//! 版本控制能力向工作区接入：命令、面板请求、工具栏与操作结果反馈。

use std::{path::Path, time::Duration};

use gpui::{Context, Entity, Task, Window, prelude::*};
use zcv_actions::SelectGitBranch;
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
use zcv_i18n::{fmt, t};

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
                fmt::version_control::commit_failed(cx, path.display(), error)
            }
            GitStoreEvent::UncommitFailed(path, error) => {
                fmt::version_control::uncommit_failed(cx, path.display(), error)
            }
            GitStoreEvent::PathOperationFailed(error) => {
                fmt::version_control::path_operation_failed(cx, error)
            }
            GitStoreEvent::RevisionLoadFailed(error) => {
                fmt::version_control::revision_load_failed(cx, error)
            }
            GitStoreEvent::StatusScanFailed(error) => {
                fmt::version_control::status_scan_failed(cx, error)
            }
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

fn git_operation_label_key(operation: GitOperationKind) -> zcv_i18n::TextKey {
    match operation {
        GitOperationKind::Fetch => zcv_i18n::key::version_control::FETCH,
        GitOperationKind::Pull => zcv_i18n::key::version_control::PULL,
        GitOperationKind::Push => zcv_i18n::key::version_control::PUSH,
    }
}

fn run_git_operation(
    workspace: &mut Workspace,
    operation: GitOperationKind,
    cx: &mut Context<Workspace>,
) {
    let store = workspace.project().read(cx).git_store();
    let task = store.update(cx, |store, cx| store.run_operation(operation, cx));
    complete_operation(
        operation.display_name(),
        git_operation_label_key(operation),
        task,
        Some(operation),
        cx,
    );
}

fn run_branch_operation(
    workspace: &mut Workspace,
    action: GitBranchAction,
    cx: &mut Context<Workspace>,
) {
    let store = workspace.project().read(cx).git_store();
    let (log_name, label_key, task) = store.update(cx, |store, cx| match action {
        GitBranchAction::Checkout(name) => (
            "切换分支",
            zcv_i18n::key::version_control::OP_CHECKOUT_BRANCH,
            store.checkout_branch(name, cx),
        ),
        GitBranchAction::Create(name) => (
            "创建分支",
            zcv_i18n::key::version_control::OP_CREATE_BRANCH,
            store.create_branch(name, cx),
        ),
        GitBranchAction::Delete(name) => (
            "删除分支",
            zcv_i18n::key::version_control::OP_DELETE_BRANCH,
            store.delete_branch(name, cx),
        ),
    });
    complete_operation(log_name, label_key, task, None, cx);
}

fn complete_operation(
    log_name: &'static str,
    label_key: zcv_i18n::TextKey,
    task: Task<anyhow::Result<GitOperationOutcome>>,
    retry: Option<GitOperationKind>,
    cx: &mut Context<Workspace>,
) {
    cx.spawn(async move |workspace, cx| {
        let result = task.await;
        let _ = workspace.update(cx, |workspace, cx| {
            let name = t(cx, label_key);
            let failed = |error: String| {
                log::error!("event=Git操作失败 operation={log_name}");
                let weak = cx.weak_entity();
                let actions = retry
                    .map(|operation| {
                        ToastAction::new(t(cx, zcv_i18n::key::common::RETRY), move |_, cx| {
                            let _ = weak.update(cx, |workspace, cx| {
                                run_git_operation(workspace, operation, cx)
                            });
                        })
                    })
                    .into_iter()
                    .collect();
                (
                    ToastKind::Error,
                    fmt::version_control::op_failed(cx, name, error),
                    actions,
                )
            };
            let (kind, message, actions) = match result {
                Ok(GitOperationOutcome::Completed) => (
                    ToastKind::Success,
                    fmt::version_control::op_completed(cx, name),
                    vec![],
                ),
                Ok(GitOperationOutcome::Cancelled) => (
                    ToastKind::Info,
                    fmt::version_control::op_cancelled(cx, name),
                    vec![],
                ),
                Ok(GitOperationOutcome::CompletedBeforeCancellation) => (
                    ToastKind::Success,
                    fmt::version_control::op_completed_before_cancel(cx, name),
                    vec![],
                ),
                Ok(GitOperationOutcome::CancellationUnconfirmed(detail)) => (
                    ToastKind::Error,
                    fmt::version_control::op_cancel_unconfirmed(cx, name, detail),
                    vec![],
                ),
                Ok(GitOperationOutcome::Failed(error)) => failed(error),
                Err(error) => failed(format!("{error:#}")),
            };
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
    let detail = fmt::version_control::trash_new_files_detail(cx, paths.len(), names);
    let answer = workspace.confirm_action(
        t(cx, zcv_i18n::key::version_control::TRASH_NEW_FILES_TITLE),
        Some(detail),
        t(cx, zcv_i18n::key::version_control::MOVE_TO_TRASH),
        t(cx, zcv_i18n::key::common::CANCEL),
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
            show_error_toast_key(
                &workspace,
                zcv_i18n::key::version_control::OP_CANCELLED_REPO_CHANGED,
                6,
                cx,
            );
            return;
        }
        if !still_untracked {
            show_error_toast_key(
                &workspace,
                zcv_i18n::key::version_control::CONTEXT_TRASH_STATE_CHANGED,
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
                fmt::version_control::trash_new_files_done(cx, count),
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
    let detail = fmt::version_control::discard_unstaged_detail(cx, paths.len(), names);
    let answer = workspace.confirm_action(
        t(cx, zcv_i18n::key::version_control::DISCARD_UNSTAGED_TITLE),
        Some(detail),
        t(cx, zcv_i18n::key::version_control::DISCARD_CHANGES_CONFIRM),
        t(cx, zcv_i18n::key::common::CANCEL),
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
            show_error_toast_key(
                &workspace,
                zcv_i18n::key::version_control::OP_CANCELLED_REPO_CHANGED,
                6,
                cx,
            );
            return;
        }
        let task = project.update(cx, |project, cx| project.discard_unstaged_files(paths, cx));
        if let Err(error) = task.await {
            let error = format!("{error:#}");
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.show_toast(
                    ToastKind::Error,
                    fmt::version_control::discard_unstaged_failed(cx, error),
                    vec![],
                    Some(Duration::from_secs(8)),
                    cx,
                );
            });
        }
    })
    .detach();
}

fn show_error_toast_key(
    workspace: &gpui::WeakEntity<Workspace>,
    key: zcv_i18n::TextKey,
    seconds: u64,
    cx: &mut gpui::AsyncWindowContext,
) {
    let _ = workspace.update(cx, |workspace, cx| {
        workspace.show_toast(
            ToastKind::Error,
            t(cx, key),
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
