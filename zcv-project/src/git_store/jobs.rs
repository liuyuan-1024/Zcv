//! 任务队列：job 类型族与排队/合并/阶段状态机。
//!
//! GitJob 一律入队，按 key 合并：worker 弹出任务时若同 key 更新任务仍在队列中，则跳过这个过时任务、改运行最新任务；任务执行期间到达的请求因此总能得到补跑。
//! 阶段状态（Queued/Running/Cancelling/Reconciling）与在途标记在此维护。

use std::{ops::Range, sync::Arc};

use gpui::{App, Context, Entity, Subscription};
use zcv_activity::{ActivityChanged, ActivityPhase, ActivitySource, BackgroundActivity};
use zcv_buffer_diff::BufferDiff;
use zcv_git::{GitCancellation, GitHunkOperation, HunkEdit, WorkingCopySnapshot};
use zcv_path::AbsolutePathBuf;

use super::{GitOperationOutcome, GitStore, GitStoreEvent};

/// job 标识。
pub(super) type GitJobId = u64;

#[derive(Clone)]
pub struct GitJobStatus {
    pub name: Arc<str>,
    pub operation: Option<GitOperationKind>,
    pub phase: ActivityPhase,
    pub cancellable: bool,
    progress_source: Option<GitCancellation>,
}

impl GitJobStatus {
    pub(crate) fn progress(&self) -> Option<String> {
        self.progress_source
            .as_ref()
            .and_then(GitCancellation::progress)
    }
}

/// 用户触发的 git 操作（fetch/pull/push，由 UI 发起，后台执行）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GitOperationKind {
    Fetch,
    Pull,
    Push,
}

impl GitOperationKind {
    /// 用户可见的远程操作名；
    /// 任务进度与完成提示共用，避免同一操作在不同界面产生歧义。
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Fetch => "获取远程更新",
            Self::Pull => "合并拉取",
            Self::Push => "推送",
        }
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(super) enum GitJobKey {
    ReloadGitState,
    RefreshStatuses,
    GitOperation(GitOperationKind),
    GitInit,
    /// 暂存/取消暂存（路径集合参与 key：不同路径集互不合并，同路径重复点击在队列中自动去重，避免一次操作被意外丢弃）。
    StageFiles {
        stage: bool,
        paths: Vec<AbsolutePathBuf>,
    },
    DiscardFiles {
        paths: Vec<AbsolutePathBuf>,
    },
    /// 清除已解决文件的冲突 stage，以当前分支内容作为未暂存基线。
    ResolveConflicts {
        paths: Vec<AbsolutePathBuf>,
    },
    /// 应用 DiffOperations 已经确定的 hunk 编辑（编辑范围参与 key：不同变更块互不合并）。
    ApplyHunkEdits {
        operation: GitHunkOperation,
        path: AbsolutePathBuf,
        ranges: Vec<Range<usize>>,
    },
    /// 按仓库和消息去重提交任务；不同仓库的同名提交互不覆盖。
    Commit {
        workdir: AbsolutePathBuf,
        message: String,
    },
    /// 各仓库的撤销提交任务分别去重。
    Uncommit {
        workdir: AbsolutePathBuf,
    },
    /// 切换分支（名字参与 key：同名双击去重，改目标不被去重跳过）。
    CheckoutBranch {
        name: String,
    },
    /// 创建并切换分支（同上）。
    CreateBranch {
        name: String,
    },
    DeleteBranch {
        name: String,
    },
}

#[derive(Clone, Debug)]
pub(super) enum GitJob {
    ReloadGitState,
    RefreshStatuses,
    GitOperation {
        operation: GitOperationKind,
        /// 操作结果回传通道（发起方 await 后弹提示）；内部调度时为 None。
        on_done: Option<async_channel::Sender<GitOperationOutcome>>,
    },
    GitInit,
    StageFiles {
        stage: bool,
        paths: Vec<AbsolutePathBuf>,
    },
    DiscardFiles {
        paths: Vec<AbsolutePathBuf>,
        on_done: Option<async_channel::Sender<GitOperationOutcome>>,
    },
    ResolveConflicts {
        paths: Vec<AbsolutePathBuf>,
    },
    ApplyHunkEdits {
        operation: GitHunkOperation,
        path: AbsolutePathBuf,
        edits: Vec<HunkEdit>,
        /// Stage/Unstage：按乐观批次派生出的完整 index 文本，后台只写此文本。
        /// Restore 为 None。
        next_index_text: Option<Arc<str>>,
        /// Restore：捕获的工作区文本快照；Stage/Unstage 为 None。
        working_snapshot: Option<WorkingCopySnapshot>,
        /// 发起操作的权威 diff 实体；完成后清除其 pending 状态。
        diff: Entity<BufferDiff>,
    },
    Commit {
        workdir: AbsolutePathBuf,
        message: String,
    },
    Uncommit {
        workdir: AbsolutePathBuf,
    },
    CheckoutBranch {
        name: String,
        on_done: async_channel::Sender<GitOperationOutcome>,
    },
    CreateBranch {
        name: String,
        on_done: async_channel::Sender<GitOperationOutcome>,
    },
    DeleteBranch {
        name: String,
        on_done: async_channel::Sender<GitOperationOutcome>,
    },
}

#[derive(Clone)]
pub(super) struct ScheduledGitJob {
    pub(super) id: GitJobId,
    pub(super) job: GitJob,
    pub(super) cancellation: Option<GitCancellation>,
}

pub(super) struct GitJobRecord {
    pub(super) id: GitJobId,
    pub(super) key: GitJobKey,
    pub(super) name: Arc<str>,
    pub(super) operation: Option<GitOperationKind>,
    pub(super) phase: ActivityPhase,
    pub(super) cancellation: Option<GitCancellation>,
}

impl GitJob {
    fn key(&self) -> GitJobKey {
        match self {
            GitJob::ReloadGitState => GitJobKey::ReloadGitState,
            GitJob::RefreshStatuses => GitJobKey::RefreshStatuses,
            GitJob::GitOperation { operation, .. } => GitJobKey::GitOperation(*operation),
            GitJob::GitInit => GitJobKey::GitInit,
            GitJob::StageFiles { stage, paths } => GitJobKey::StageFiles {
                stage: *stage,
                paths: paths.clone(),
            },
            GitJob::DiscardFiles { paths, .. } => GitJobKey::DiscardFiles {
                paths: paths.clone(),
            },
            GitJob::ResolveConflicts { paths } => GitJobKey::ResolveConflicts {
                paths: paths.clone(),
            },
            GitJob::ApplyHunkEdits {
                operation,
                path,
                edits,
                ..
            } => GitJobKey::ApplyHunkEdits {
                operation: *operation,
                path: path.clone(),
                ranges: edits.iter().map(|edit| edit.range.clone()).collect(),
            },
            GitJob::Commit { workdir, message } => GitJobKey::Commit {
                workdir: workdir.clone(),
                message: message.clone(),
            },
            GitJob::Uncommit { workdir } => GitJobKey::Uncommit {
                workdir: workdir.clone(),
            },
            GitJob::CheckoutBranch { name, .. } => GitJobKey::CheckoutBranch { name: name.clone() },
            GitJob::CreateBranch { name, .. } => GitJobKey::CreateBranch { name: name.clone() },
            GitJob::DeleteBranch { name, .. } => GitJobKey::DeleteBranch { name: name.clone() },
        }
    }

    /// 状态栏展示用的任务名。
    fn task_name(&self) -> Arc<str> {
        match self {
            GitJob::ReloadGitState => "扫描仓库状态".into(),
            GitJob::RefreshStatuses => "刷新仓库状态".into(),
            GitJob::GitOperation { operation, .. } => operation.display_name().into(),
            GitJob::GitInit => "初始化仓库".into(),
            GitJob::StageFiles { stage: true, .. } => "暂存".into(),
            GitJob::StageFiles { stage: false, .. } => "取消暂存".into(),
            GitJob::DiscardFiles { .. } => "放弃未暂存更改".into(),
            GitJob::ResolveConflicts { .. } => "完成冲突解决".into(),
            GitJob::ApplyHunkEdits {
                operation: GitHunkOperation::Stage,
                ..
            } => "暂存变更块".into(),
            GitJob::ApplyHunkEdits {
                operation: GitHunkOperation::Unstage,
                ..
            } => "取消暂存变更块".into(),
            GitJob::ApplyHunkEdits {
                operation: GitHunkOperation::Restore,
                ..
            } => "重做变更块".into(),
            GitJob::Commit { .. } => "提交".into(),
            GitJob::Uncommit { .. } => "撤销提交".into(),
            GitJob::CheckoutBranch { .. } => "切换分支".into(),
            GitJob::CreateBranch { .. } => "创建分支".into(),
            GitJob::DeleteBranch { .. } => "删除分支".into(),
        }
    }
}

impl GitStore {
    /// 调度一个 job：永远入队，不因同 key 任务在队列或执行中而丢弃请求。
    ///
    /// 同 key 合并发生在 worker 弹出任务时：
    /// 被更新请求取代的过时任务跳过执行，最新请求总是补跑，任务执行期间到达的扫描/刷新请求不会丢失。
    pub(super) fn schedule_job(&mut self, job: GitJob, cx: &mut Context<Self>) -> Option<GitJobId> {
        let key = job.key();
        let id = self.next_job_id;
        self.next_job_id = self.next_job_id.wrapping_add(1).max(1);
        let operation = match &job {
            GitJob::GitOperation { operation, .. } => Some(*operation),
            _ => None,
        };
        let cancellation = operation.map(|_| GitCancellation::new());
        let name = job.task_name();
        // key 登记同 key 的最新编号：既供弹出时的取代判定，也让旧任务完成时不会误删新任务的登记（finish_job 按编号比对）。
        self.pending_jobs.insert(key.clone(), id);
        self.jobs.insert(
            id,
            GitJobRecord {
                id,
                key: key.clone(),
                name,
                operation,
                phase: ActivityPhase::Queued,
                cancellation: cancellation.clone(),
            },
        );
        if self
            .job_sender
            .try_send(ScheduledGitJob {
                id,
                job,
                cancellation,
            })
            .is_err()
        {
            self.finish_job(id, cx);
            return None;
        }
        cx.emit(GitStoreEvent::JobsUpdated);
        Some(id)
    }

    /// worker 弹出任务时的合并判定：
    /// 同 key 存在更新编号的任务（仍在队列中）时，当前任务已被取代，应跳过执行、直接完成。
    pub(super) fn is_superseded_job(&self, id: GitJobId, job: &GitJob) -> bool {
        self.pending_jobs
            .get(&job.key())
            .is_some_and(|latest| *latest > id)
    }

    /// 当前可见任务。远程操作（含排队、取消、确认阶段）优先，确保用户点击后立即获得反馈；
    /// 后台自动扫描/刷新静默执行（指示器只展示用户可见操作）。
    pub(crate) fn current_job(&self) -> Option<GitJobStatus> {
        let record = self
            .jobs
            .values()
            .filter(|job| job.operation.is_some())
            .min_by_key(|job| job.id)
            .or_else(|| {
                self.in_flight
                    .and_then(|id| self.jobs.get(&id))
                    .filter(|job| {
                        !matches!(
                            job.key,
                            GitJobKey::ReloadGitState | GitJobKey::RefreshStatuses
                        )
                    })
            })?;
        Some(GitJobStatus {
            name: record.name.clone(),
            operation: record.operation,
            phase: record.phase,
            cancellable: record.operation.is_some()
                && matches!(record.phase, ActivityPhase::Queued | ActivityPhase::Running),
            progress_source: record.cancellation.clone(),
        })
    }

    /// 提供 GitStore 持有的可见活动。
    pub fn activity_source(store: Entity<Self>) -> impl ActivitySource {
        GitActivitySource(store)
    }

    /// 取消当前远程任务。状态保持为取消中，直到进程退出并完成远端确认。
    pub(crate) fn cancel_current_job(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self
            .jobs
            .values()
            .filter(|job| {
                job.operation.is_some()
                    && matches!(job.phase, ActivityPhase::Queued | ActivityPhase::Running)
            })
            .map(|job| job.id)
            .min()
        else {
            return;
        };
        let Some(record) = self.jobs.get_mut(&id) else {
            return;
        };
        record.phase = ActivityPhase::Cancelling;
        if let Some(cancellation) = &record.cancellation {
            cancellation.cancel();
        }
        cx.emit(GitStoreEvent::JobsUpdated);
    }

    /// worker 开始执行 job 前标记在途任务（状态栏显示入口）。
    pub(super) fn set_in_flight(&mut self, id: GitJobId, cx: &mut Context<Self>) {
        self.in_flight = Some(id);
        if let Some(record) = self.jobs.get_mut(&id) {
            record.phase = if record
                .cancellation
                .as_ref()
                .is_some_and(GitCancellation::is_cancelled)
            {
                ActivityPhase::Cancelling
            } else {
                ActivityPhase::Running
            };
        }
        cx.emit(GitStoreEvent::JobsUpdated);
    }

    pub(super) fn set_job_phase(
        &mut self,
        id: GitJobId,
        phase: ActivityPhase,
        cx: &mut Context<Self>,
    ) {
        if let Some(record) = self.jobs.get_mut(&id) {
            record.phase = phase;
            cx.emit(GitStoreEvent::JobsUpdated);
        }
    }

    /// 后台执行器结束任务后清空在途标记；旧任务编号不能清掉后来任务的状态。
    pub(super) fn clear_in_flight(&mut self, id: GitJobId, cx: &mut Context<Self>) {
        if self.in_flight == Some(id) {
            self.in_flight = None;
        }
        cx.emit(GitStoreEvent::JobsUpdated);
    }

    pub(super) fn finish_job(&mut self, id: GitJobId, cx: &mut Context<Self>) {
        let Some(record) = self.jobs.remove(&id) else {
            return;
        };
        if self.pending_jobs.get(&record.key) == Some(&id) {
            self.pending_jobs.remove(&record.key);
        }
        if self.in_flight == Some(id) {
            self.in_flight = None;
        }
        if matches!(
            record.key,
            GitJobKey::ReloadGitState | GitJobKey::RefreshStatuses
        ) && !self.status_refresh_pending()
        {
            cx.emit(GitStoreEvent::StatusRefreshFinished);
        }
        cx.emit(GitStoreEvent::JobsUpdated);
    }
}

#[cfg(test)]
#[path = "tests/jobs_tests.rs"]
mod tests;

struct GitActivitySource(Entity<GitStore>);

impl GitActivitySource {
    fn git_activity(&self, cx: &App) -> Option<BackgroundActivity> {
        let task = self.0.read(cx).current_job()?;
        let mut activity = BackgroundActivity::new(task.name.as_ref(), task.phase);
        if task.phase == ActivityPhase::Confirming {
            activity = activity.with_detail("检查远端是否已更新");
        }
        if task.cancellable {
            let git_store = self.0.downgrade();
            activity = activity.on_cancel(move |cx| {
                let _ = git_store.update(cx, |store, cx| store.cancel_current_job(cx));
            });
        }
        if task.phase == ActivityPhase::Running {
            activity = activity.with_progress(move || task.progress());
        }
        Some(activity)
    }
}

impl ActivitySource for GitActivitySource {
    fn observe(&self, changed: ActivityChanged, cx: &mut App) -> Subscription {
        cx.subscribe(&self.0, move |_, event, cx| {
            if matches!(event, GitStoreEvent::JobsUpdated) {
                changed(cx);
            }
        })
    }

    fn collect(&self, activities: &mut Vec<BackgroundActivity>, cx: &App) {
        activities.extend(self.git_activity(cx));
    }
}
