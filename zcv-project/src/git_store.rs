//! git 状态编排：仓库发现、status 扫描与增量刷新、事件分发。
//!
//! Git 层的命令全部同步阻塞，这里负责把它们调度到后台线程，并维护每个仓库的状态快照。
//! 后台执行与扫描/合并纯函数在 [`background`] 子模块（可脱离 gpui 单测）。
//!
//! 刷新策略：
//! - 全量（`ReloadGitState`）：仓库发现 + 每个仓库 head/status/双 diff_stat 全扫；
//! - 增量（`RefreshStatuses`）：只对变更路径重查，合并进旧快照；仅当批次含 `.git` 路径时才顺带重读head/branch（外部 checkout 只触发 fs 事件走增量路径，不重读会滞后；纯文件变化走快路径不重读）。
//!
//! 变更块操作：界面线程在当前 working 快照上解析 Anchor，把编辑合并进该路径的乐观 index 批次，由批次基准派生完整 index 文本交后台写入；
//! 权威 index 文本安装新值时清除批次，不需要在途互斥，也不存在让用户刷新的"基准过期"错误。
//!
//! 同 key 的 job 保留最新请求：入队不丢弃，worker 弹出时跳过被更新取代的过时任务。

use zcv_language::{LanguageBuffer, LanguageRegistry};
mod background;
mod conflict_set;
mod diff;
mod diff_file_list;
pub use diff_file_list::{DiffFileList, GitChangeFile, ProjectDiffKind, diff_file_list};
mod jobs;
mod project_diff_source;
pub use project_diff_source::{
    LoadedProjectDiff, ProjectDiffContent, ProjectDiffSource, ProjectDiffSourceChanged,
};
mod revisions;
mod snapshots;

pub use conflict_set::{ConflictSet, ConflictSetChanged, ConflictSetSnapshot};
#[cfg(test)]
use diff::snapshot_text;
use diff::{PendingIndex, SharedDiff, SharedDiffKey};
pub use revisions::RevisionLoadResult;
use revisions::{RevisionKey, RevisionState};
pub use snapshots::GitStatusSnapshot;
use snapshots::{GitRepositoryStatusSnapshot, directory_statuses};

use jobs::{GitJob, GitJobId, GitJobKey, GitJobRecord, ScheduledGitJob};
pub use jobs::{GitJobStatus, GitOperationKind};
use zcv_activity::ActivityPhase;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    mem,
    path::{Path, PathBuf},
    sync::Arc,
};

use background::{JobResult, execute_job};
#[cfg(test)]
use futures::FutureExt as _;
use gpui::{
    AppContext as _, AsyncApp, BackgroundExecutor, Context, Entity, EntityId, EventEmitter, Task,
    WeakEntity,
};
#[cfg(test)]
use zcv_git::GitRevision;
use zcv_git::{Branch, DiffStat, FileStatus, GitCancellation, GitRepository, GraphCommit};
use zcv_path::{AbsolutePathBuf, RelativePathBuf, normalize_for_comparison};
#[cfg(test)]
use zcv_text::{Buffer, BufferConfig};

#[cfg(test)]
use crate::text_file::UnsupportedTextReason;

const UNCOMMITTED_DIFF_KEY: u64 = u64::MAX;

/// 一次增量刷新最多累积的路径数，超过则升级为全量扫描。
const MAX_INCREMENTAL_PATHS: usize = 500;

fn coalesce_refresh_paths(mut paths: Vec<RelativePathBuf>) -> Vec<RelativePathBuf> {
    paths.sort_by(|left, right| {
        left.as_path()
            .components()
            .cmp(right.as_path().components())
    });
    let mut coalesced = Vec::with_capacity(paths.len());
    for path in paths {
        if coalesced.last().is_some_and(|ancestor: &RelativePathBuf| {
            path.as_path().starts_with(ancestor.as_path())
        }) {
            continue;
        }
        coalesced.push(path);
    }
    coalesced
}

/// GitStore 通知事件。
///
/// 状态变化事件由订阅方重读 GitStore；提交结果携带工作目录以定位对应草稿。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitStoreEvent {
    /// 仓库集合发生变化（发现或移除）。
    Repositories,
    /// 当前项目根的仓库发现进度发生变化。
    RepositoryDiscoveryChanged,
    /// 仓库状态加载进度、文件状态或 diff 统计发生变化。
    Statuses,
    /// 当前分支、HEAD 或分支列表发生变化。
    Head,
    /// 活动仓库变化（由仓库选择器设置或仓库消失后回退；订阅方重读 GitStore，无需 payload）。
    ActiveRepositoryChanged,
    /// 后台 job 集合变化（开始/完成/取消）；订阅方重读 `current_job()`。
    JobsUpdated,
    /// 指定仓库提交成功，面板清除该仓库已提交的草稿。
    Committed(AbsolutePathBuf),
    /// 指定仓库提交失败。
    CommitFailed(AbsolutePathBuf, String),
    /// 撤销提交成功：携带仓库与被撤销的完整消息。
    Uncommitted(AbsolutePathBuf, String),
    /// 撤销提交失败：携带完整错误信息，由工作区向用户提示。
    UncommitFailed(AbsolutePathBuf, String),
    /// 变更块操作失败：携带错误信息（面板提示错误并恢复被 optimistic 抑制的 hunk）。
    HunkOperationFailed(String),
    /// 文件级暂存操作失败，由工作区统一反馈。
    PathOperationFailed(String),
    /// 修订读取失败；缓存保持原内容，由工作区统一提示。
    RevisionLoadFailed(String),
    /// Git 状态扫描失败；重复错误在恢复前只通知一次。
    StatusScanFailed(String),
    /// 已加载修订在可组合文本与不支持的内容之间切换。
    RevisionSupportChanged,
    /// 工作树文件输入失效；状态未变时消费方仍可定向核对内容。
    WorktreeChanged(Vec<PathBuf>),
    /// 仓库状态刷新队列已排空，消费者可以按已发布状态协调工作区内容。
    StatusRefreshFinished,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOperationOutcome {
    Completed,
    Cancelled,
    CompletedBeforeCancellation,
    CancellationUnconfirmed(String),
    Failed(String),
}

fn operation_result_sender(job: &GitJob) -> Option<async_channel::Sender<GitOperationOutcome>> {
    match job {
        GitJob::DiscardFiles { on_done, .. } | GitJob::GitOperation { on_done, .. } => {
            on_done.clone()
        }
        GitJob::CheckoutBranch { on_done, .. }
        | GitJob::CreateBranch { on_done, .. }
        | GitJob::DeleteBranch { on_done, .. } => Some(on_done.clone()),
        _ => None,
    }
}

/// 单个文件在某个仓库中的状态快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusEntry {
    pub status: FileStatus,
    /// 暂存 + 未暂存之和（面板展示改动计数用）。
    pub diff_stat: DiffStat,
    pub staged_diff_stat: DiffStat,
    pub unstaged_diff_stat: DiffStat,
}

/// 活动仓库的远程操作状态（remote 配置与 upstream 领先/落后计数）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RemoteOperationState {
    /// 是否配置了 remote（无 remote 时 fetch/pull/push 均不可用）。
    pub has_remote: bool,
    /// 本地领先 upstream 的提交数（可推送数）。
    pub ahead: usize,
    /// 本地落后 upstream 的提交数（可拉取数）。
    pub behind: usize,
    /// 当前远程操作及其阶段；存在时获取远程更新、拉取、推送入口全部禁用。
    pub operation: Option<GitOperationKind>,
    pub phase: Option<ActivityPhase>,
}

/// 仓库发现与仓库状态读取各自的进度。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitScanState<T = ()> {
    Pending,
    Ready(T),
    Failed(String),
}

impl<T> GitScanState<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Pending | Self::Failed(_) => None,
        }
    }
}

/// 单个仓库的状态快照。
#[derive(Clone, Debug)]
pub struct RepositorySnapshot {
    pub branch: Option<String>,
    pub head: Option<String>,
    /// 最近一次提交的 subject（首行；无提交时为 None）。
    /// 仓库提交区显示用，status 扫描时读取 `%(contents:subject)`。
    pub last_commit_message: Option<String>,
    /// 是否配置了 remote。
    pub has_remote: bool,
    /// 当前分支相对 upstream 的领先/落后计数（无 upstream 时为 0）。
    pub ahead: usize,
    pub behind: usize,
    /// 本地分支列表（分支选择器数据源；空仓库为空列表）。
    pub branch_list: Vec<Branch>,
    /// 相对仓库根的路径 → 状态。
    pub statuses_by_path: BTreeMap<RelativePathBuf, StatusEntry>,
}

pub(super) struct Repository {
    pub(super) repository: Arc<dyn GitRepository>,
    pub(super) status: GitScanState<RepositorySnapshot>,
}

/// 读取已由仓库发现阶段确认的工作目录路径。
///
/// 仓库身份不应在快照合并或状态索引重建时重新访问文件系统；
/// 仓库目录可能正在被删除，但此前已经确认的绝对路径仍然是这条仓库记录的有效身份。
pub(super) fn repository_working_directory(repository: &dyn GitRepository) -> AbsolutePathBuf {
    AbsolutePathBuf::new(repository.working_directory().to_path_buf())
        .expect("Git 仓库工作目录必须是绝对路径")
}

pub struct GitStore {
    /// 扫描基准根集合；空集合表示空工作区，此时所有 job 与仓库查询为空操作。
    /// 根集合的权威所有者是 Project，本字段只经 `set_roots` 更新。
    roots: Vec<AbsolutePathBuf>,
    repositories: Vec<Repository>,
    repository_discovery: GitScanState,
    last_scan_error: Option<String>,
    /// 当前仓库状态的不可变派生索引；
    /// 项目树只克隆 Arc，不在 UI 线程复制状态表。
    status_index: Arc<GitStatusSnapshot>,
    /// 活动仓库（按 working_directory 标识）：分支显示与 fetch/pull/push 等 git 操作的目标。
    /// 用 working_directory 而非索引：全量扫描重建 Vec，索引不稳定。
    active_repo_workdir: Option<AbsolutePathBuf>,
    /// HEAD/index 修订状态缓存；按 (revision, path) 唯一，内容变化时就地刷新，实体身份保持稳定。
    /// Missing 保留修订缺失事实，并按需持有 diff 新侧所需的空文档。
    /// 修订文档是 HEAD/index 的唯一权威实例，工作区视图与 diff 都从这里取用。
    revision_documents: HashMap<RevisionKey, RevisionState>,
    /// 每个路径的乐观 index 编辑批次：所有编辑相对同一稳定基准文本，用于派生写盘文本。
    ///
    /// 批次在权威 index 修订文档安装新文本时清除；
    /// 期间后续 hunk 操作继续合并进同一批次，因此不需要在途互斥，也不存在"基准分叉就报错"的路径。
    pending_index: HashMap<AbsolutePathBuf, PendingIndex>,
    /// 按 (路径, working 实体, 调用方键) 共享的 diff 实体；
    /// 同一份 diff 跨编辑器 / 面板视图复用，修订文本变化时就地增量安装，不替换实体。
    shared_diffs: HashMap<SharedDiffKey, SharedDiff>,
    conflict_sets: HashMap<EntityId, WeakEntity<ConflictSet>>,
    /// 项目唯一的语言注册表；修订文档与工作区文档共用。
    language_registry: Arc<LanguageRegistry>,
    background: BackgroundExecutor,
    /// 自身弱句柄：后台任务完成后回填缓存等状态用（构造时注入）。
    self_handle: WeakEntity<Self>,
    job_sender: async_channel::Sender<ScheduledGitJob>,
    next_job_id: GitJobId,
    pending_jobs: HashMap<GitJobKey, GitJobId>,
    jobs: HashMap<GitJobId, GitJobRecord>,
    in_flight: Option<GitJobId>,
    paths_needing_status_update: BTreeSet<AbsolutePathBuf>,
    _job_task: Task<()>,
}

impl GitStore {
    pub fn new(
        roots: Vec<PathBuf>,
        language_registry: Arc<LanguageRegistry>,
        cx: &mut Context<Self>,
    ) -> Self {
        // 仓库的 working_directory 来自 canonicalize，roots 同样归一化，保证路径前缀匹配一致。
        let roots = roots
            .into_iter()
            .map(|root| normalize_for_comparison(&root))
            .collect::<Result<Vec<_>, _>>()
            .expect("项目根路径必须可归一化");
        let background = cx.background_executor().clone();
        let (job_sender, job_receiver) = async_channel::unbounded::<ScheduledGitJob>();
        // 单 worker 循环（照 fs_task 先例）：顺序处理 job，每个 job 在后台线程执行 git 命令，结果提交回 UI 线程。
        let job_task = cx.spawn(|this: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                while let Ok(scheduled) = job_receiver.recv().await {
                    let Some(this) = this.upgrade() else {
                        break;
                    };
                    let job = scheduled.job.clone();
                    // 同 key 合并：更新的同 key 任务仍在队列时，跳过这个过时任务。
                    // 结果通道回发 Cancelled：等待方（如分支切换）静默收场，不误报错误。
                    let superseded = this.update(&mut cx, |store, _| {
                        store.is_superseded_job(scheduled.id, &job)
                    });
                    // 被替代或在排队期间取消的任务均未启动进程。
                    if superseded
                        || scheduled
                            .cancellation
                            .as_ref()
                            .is_some_and(GitCancellation::is_cancelled)
                    {
                        if let Some(tx) = operation_result_sender(&job) {
                            let _ = tx.send(GitOperationOutcome::Cancelled).await;
                        }
                        this.update(&mut cx, |store, cx| store.finish_job(scheduled.id, cx));
                        continue;
                    }
                    let Some(mut prepared) =
                        this.update(&mut cx, |store, _| store.prepare_job(&job))
                    else {
                        this.update(&mut cx, |store, cx| {
                            match &job {
                                GitJob::Commit { workdir, .. } => {
                                    cx.emit(GitStoreEvent::CommitFailed(
                                        workdir.clone(),
                                        "目标仓库已不可用".into(),
                                    ))
                                }
                                GitJob::Uncommit { workdir } => {
                                    cx.emit(GitStoreEvent::UncommitFailed(
                                        workdir.clone(),
                                        "目标仓库已不可用".into(),
                                    ))
                                }
                                _ => {}
                            }
                            store.finish_job(scheduled.id, cx);
                        });
                        continue;
                    };
                    // 标记在途任务（状态栏开始显示）。
                    this.update(&mut cx, |store, cx| store.set_in_flight(scheduled.id, cx));
                    let discovery_roots = if matches!(job, GitJob::ReloadGitState) {
                        let roots = prepared.roots.clone();
                        let discovered = cx
                            .background_executor()
                            .spawn(async move { background::discover_repositories(&roots) })
                            .await;
                        let discovered = this.update(&mut cx, |store, cx| {
                            if store.roots != prepared.roots {
                                return None;
                            }
                            store.apply_repository_discovery(discovered, cx)
                        });
                        let Some(repositories) = discovered else {
                            this.update(&mut cx, |store, cx| store.finish_job(scheduled.id, cx));
                            continue;
                        };
                        prepared.repositories = repositories;
                        Some(prepared.roots.clone())
                    } else {
                        None
                    };
                    let repositories_for_reconciliation = prepared.repositories.clone();
                    let result = cx
                        .background_executor()
                        .spawn(execute_job(
                            prepared.roots,
                            job.clone(),
                            prepared.repositories,
                            prepared.grouped_paths,
                            scheduled.cancellation.clone(),
                        ))
                        .await;

                    let cancelled = scheduled
                        .cancellation
                        .as_ref()
                        .is_some_and(GitCancellation::is_cancelled);
                    let mut cancelled_outcome = None;
                    if cancelled && let GitJob::GitOperation { operation, .. } = &job {
                        this.update(&mut cx, |store, cx| {
                            store.set_job_phase(scheduled.id, ActivityPhase::Confirming, cx)
                        });
                        let repository = repositories_for_reconciliation.first().cloned();
                        let operation = *operation;
                        cancelled_outcome = Some(
                            cx.background_executor()
                                .spawn(async move {
                                    background::reconcile_cancelled_operation(operation, repository)
                                })
                                .await,
                        );
                    }
                    this.update(&mut cx, |store, cx| store.clear_in_flight(scheduled.id, cx));
                    // 操作结果回传发起方（Workspace await 后直接弹提示）。
                    if let Some(tx) = operation_result_sender(&job) {
                        let outcome = if let Some(outcome) = cancelled_outcome {
                            outcome
                        } else {
                            match &result {
                                JobResult::GitOperation(op_result) => match op_result {
                                    Ok(()) => GitOperationOutcome::Completed,
                                    Err(error) => GitOperationOutcome::Failed(format!("{error:#}")),
                                },
                                _ => GitOperationOutcome::Completed,
                            }
                        };
                        let _ = tx.send(outcome).await;
                    }
                    this.update(&mut cx, |store, cx| {
                        // 不合并已取消命令的部分结果，后续确认与全量扫描才是状态真值来源。
                        if cancelled {
                            store.schedule_scan(cx);
                        } else if discovery_roots
                            .as_ref()
                            .is_none_or(|roots| *roots == store.roots)
                        {
                            store.commit_job(&job, result, cx);
                        }
                        store.finish_job(scheduled.id, cx);
                    });
                }
            }
        });

        let self_handle = cx.weak_entity();
        let repository_discovery = if roots.is_empty() {
            GitScanState::Ready(())
        } else {
            GitScanState::Pending
        };
        Self {
            roots,
            repositories: Vec::new(),
            repository_discovery,
            last_scan_error: None,
            status_index: Arc::new(GitStatusSnapshot::default()),
            active_repo_workdir: None,
            revision_documents: HashMap::new(),
            pending_index: HashMap::new(),
            shared_diffs: HashMap::new(),
            conflict_sets: HashMap::new(),
            language_registry,
            background,
            self_handle,
            job_sender,
            next_job_id: 1,
            pending_jobs: HashMap::new(),
            jobs: HashMap::new(),
            in_flight: None,
            paths_needing_status_update: BTreeSet::new(),
            _job_task: job_task,
        }
    }

    /// 全量扫描：重新发现仓库并重扫所有状态（初始扫描与结构性变化时调用）。
    ///
    /// 已累积的增量路径不在调度时清除：清除发生在扫描开始时，扫描执行期间到达的路径必须留给排在扫描之后的刷新任务消费。
    pub(super) fn schedule_scan(&mut self, cx: &mut Context<Self>) {
        self.schedule_job(GitJob::ReloadGitState, cx);
    }

    /// 更新扫描基准根集合（worktree 增删/重命名时由 Project 调用）并重新发现仓库。
    ///
    /// 根集合的权威所有者是 Project；本字段是扫描任务的基准快照，只经此入口更新。
    pub fn set_roots(&mut self, roots: Vec<AbsolutePathBuf>, cx: &mut Context<Self>) {
        self.roots = roots;
        if self.repository_discovery != GitScanState::Pending {
            self.repository_discovery = GitScanState::Pending;
            cx.emit(GitStoreEvent::RepositoryDiscoveryChanged);
        }
        self.schedule_scan(cx);
    }

    /// 后台执行用户触发的 git 操作（fetch/pull/push），完成后重新扫描。
    ///
    /// 返回的结果由发起方 await 后自行提示（操作发起方持有结果）。
    /// 仓库尚未扫描完成（首次打开项目）时只触发扫描，任务立即以错误结束。
    pub fn run_operation(
        &mut self,
        operation: GitOperationKind,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<GitOperationOutcome>> {
        if self.repositories.is_empty() {
            self.schedule_scan(cx);
            return Task::ready(Err(anyhow::anyhow!("git 仓库尚未就绪")));
        }
        // 所有远程操作共享一个闸门，避免凭据弹窗、ref 更新与重试互相竞争。
        if self.jobs.values().any(|job| job.operation.is_some()) {
            return Task::ready(Err(anyhow::anyhow!("已有远程操作正在进行")));
        }
        let (result_tx, result_rx) = async_channel::unbounded::<GitOperationOutcome>();
        self.schedule_job(
            GitJob::GitOperation {
                operation,
                on_done: Some(result_tx),
            },
            cx,
        );
        cx.spawn(|_this: WeakEntity<Self>, _cx: &mut AsyncApp| async move {
            result_rx
                .recv()
                .await
                .map_err(|_| anyhow::anyhow!("远程操作结果通道已关闭"))
        })
    }

    /// 在项目根初始化 git 仓库（空态面板按钮触发），完成后重新扫描以发现新仓库。
    pub fn git_init(&mut self, cx: &mut Context<Self>) {
        self.schedule_job(GitJob::GitInit, cx);
    }

    /// 暂存路径（面板复选框勾选触发；`git update-index`），完成后自动重新扫描。
    pub fn stage_paths(&mut self, paths: Vec<AbsolutePathBuf>, cx: &mut Context<Self>) {
        self.schedule_job(GitJob::StageFiles { stage: true, paths }, cx);
    }

    /// 取消暂存路径（面板复选框取消勾选触发；`git reset`），完成后自动重新扫描。
    pub fn unstage_paths(&mut self, paths: Vec<AbsolutePathBuf>, cx: &mut Context<Self>) {
        self.schedule_job(
            GitJob::StageFiles {
                stage: false,
                paths,
            },
            cx,
        );
    }

    /// 文件级放弃操作与其他 Git 写入共享单 worker；结果由发起方反馈。
    pub fn discard_paths(
        &mut self,
        paths: Vec<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let (tx, rx) = async_channel::unbounded();
        self.schedule_job(
            GitJob::DiscardFiles {
                paths,
                on_done: Some(tx),
            },
            cx,
        );
        cx.spawn(async move |_, _| match rx.recv().await? {
            GitOperationOutcome::Completed => Ok(()),
            GitOperationOutcome::Failed(error) => Err(anyhow::anyhow!(error)),
            _ => anyhow::bail!("放弃更改操作已取消"),
        })
    }

    /// 清除已解决文件的冲突 stage，并以当前分支内容作为未暂存基线。
    pub(crate) fn resolve_conflicts(
        &mut self,
        paths: Vec<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.schedule_job(GitJob::ResolveConflicts { paths }, cx);
    }

    /// 按工作区文档实体共享冲突范围，随最后一个消费者释放。
    pub fn conflict_set(
        &mut self,
        source: Entity<LanguageBuffer>,
        cx: &mut Context<Self>,
    ) -> Entity<ConflictSet> {
        let key = source.entity_id();
        if let Some(set) = self.conflict_sets.get(&key).and_then(WeakEntity::upgrade) {
            return set;
        }
        self.conflict_sets.retain(|_, set| set.upgrade().is_some());
        let set = cx.new(|cx| ConflictSet::new(source, cx));
        set.update(cx, |set, cx| set.reparse(cx));
        self.conflict_sets.insert(key, set.downgrade());
        set
    }

    /// 提交指定仓库的暂存内容（消息来自该仓库的提交信息编辑器）。
    ///
    /// 成功后发送带仓库身份的完成事件并重扫；快照刷新上次提交信息。
    pub fn commit(&mut self, workdir: AbsolutePathBuf, message: String, cx: &mut Context<Self>) {
        if !self.has_staged_changes(workdir.as_path()) {
            cx.emit(GitStoreEvent::CommitFailed(
                workdir,
                "目标仓库没有已暂存改动".into(),
            ));
            return;
        }
        if self
            .schedule_job(
                GitJob::Commit {
                    workdir: workdir.clone(),
                    message,
                },
                cx,
            )
            .is_none()
        {
            cx.emit(GitStoreEvent::CommitFailed(
                workdir,
                "提交任务未能启动".into(),
            ));
        }
    }

    /// 撤销最近一次提交；
    /// 根提交删除当前本地分支引用，普通提交回退到第一个父提交。
    /// 被撤销消息填回该仓库提交信息编辑器，失败由订阅方提示用户。
    pub fn uncommit(&mut self, workdir: AbsolutePathBuf, cx: &mut Context<Self>) {
        if self
            .schedule_job(
                GitJob::Uncommit {
                    workdir: workdir.clone(),
                },
                cx,
            )
            .is_none()
        {
            cx.emit(GitStoreEvent::UncommitFailed(
                workdir,
                "撤销提交任务未能启动".into(),
            ));
        }
    }

    pub fn checkout_branch(
        &mut self,
        name: String,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<GitOperationOutcome>> {
        self.run_branch_job(|on_done| GitJob::CheckoutBranch { name, on_done }, cx)
    }

    /// 创建并切换分支；调用方消费完成结果并负责反馈。
    pub fn create_branch(
        &mut self,
        name: String,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<GitOperationOutcome>> {
        self.run_branch_job(|on_done| GitJob::CreateBranch { name, on_done }, cx)
    }

    pub fn delete_branch(
        &mut self,
        name: String,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<GitOperationOutcome>> {
        if self.current_branch().is_some_and(|current| current == name) {
            return Task::ready(Err(anyhow::anyhow!("不允许删除当前分支")));
        }
        self.run_branch_job(|on_done| GitJob::DeleteBranch { name, on_done }, cx)
    }

    fn run_branch_job(
        &mut self,
        job: impl FnOnce(async_channel::Sender<GitOperationOutcome>) -> GitJob,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<GitOperationOutcome>> {
        if self.repositories.is_empty() {
            self.schedule_scan(cx);
            return Task::ready(Err(anyhow::anyhow!("Git 仓库尚未就绪")));
        }
        let (sender, receiver) = async_channel::unbounded();
        self.schedule_job(job(sender), cx);
        cx.spawn(async move |_, _| {
            receiver
                .recv()
                .await
                .map_err(|_| anyhow::anyhow!("分支操作结果通道已关闭"))
        })
    }

    /// 枚举所有仓库（工作目录 → 状态加载结果），顺序 = 发现顺序（祖先前置）。
    ///
    /// 返回借用，调用方按需读取字段；面板行模型构建的直接数据源。
    pub fn repositories(&self) -> impl Iterator<Item = (&Path, &GitScanState<RepositorySnapshot>)> {
        self.repositories.iter().map(|repository| {
            (
                repository.repository.working_directory(),
                &repository.status,
            )
        })
    }

    /// 捕获当前 Git 状态快照，供后台消费者按自己的可见行集合派生状态。
    pub fn status_snapshot(&self) -> Arc<GitStatusSnapshot> {
        Arc::clone(&self.status_index)
    }

    /// 是否还有尚未发布结果的仓库状态刷新。
    pub(super) fn status_refresh_pending(&self) -> bool {
        !self.paths_needing_status_update.is_empty()
            || self.jobs.values().any(|job| {
                matches!(
                    job.key,
                    GitJobKey::ReloadGitState | GitJobKey::RefreshStatuses
                )
            })
    }

    pub(super) fn rebuild_status_index(&mut self) {
        self.status_index = Arc::new(GitStatusSnapshot {
            repositories: self
                .repositories
                .iter()
                .map(|repository| {
                    let statuses_by_path = repository
                        .status
                        .ready()
                        .map(|snapshot| snapshot.statuses_by_path.clone())
                        .unwrap_or_default();
                    GitRepositoryStatusSnapshot {
                        working_directory: repository_working_directory(
                            repository.repository.as_ref(),
                        ),
                        directory_statuses: directory_statuses(&statuses_by_path),
                        statuses_by_path,
                    }
                })
                .collect(),
        });
    }

    /// 路径是否位于任一扫描基准根下（含根自身）。
    fn is_workspace_path(&self, path: &Path) -> bool {
        self.roots
            .iter()
            .any(|root| path.starts_with(root.as_path()))
    }

    /// 增量刷新：对变更路径重查状态（fs 事件、保存操作后调用）。
    pub fn refresh_statuses_for_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        // 所有消费者使用同一份规范化后的文件身份，包括删除与符号链接路径。
        let paths = paths
            .iter()
            .filter_map(|path| normalize_for_comparison(path).ok())
            .filter(|path| self.is_workspace_path(path.as_path()))
            .collect::<Vec<_>>();
        let changed = paths
            .iter()
            .filter(|path| {
                !path
                    .as_path()
                    .components()
                    .any(|component| component.as_os_str() == ".git")
            })
            .map(|path| path.as_path().to_path_buf())
            .collect::<Vec<_>>();
        if !changed.is_empty() {
            cx.emit(GitStoreEvent::WorktreeChanged(changed));
        }
        let paths: BTreeSet<AbsolutePathBuf> = paths
            .into_iter()
            .map(|path| {
                // `.git` 元数据的变化会影响整个仓库的状态；
                // 将其归一化为仓库根，让后台以空 pathspec 查询完整工作树，而不是查询 `.git/index` 本身。
                let Some(repository) = self.repo_for_path(path.as_path()) else {
                    return path;
                };
                let relative = repository_working_directory(repository.repository.as_ref())
                    .relative_path(path.as_path());
                if relative.is_some_and(|relative| {
                    relative
                        .as_path()
                        .components()
                        .next()
                        .is_some_and(|component| component.as_os_str() == ".git")
                }) {
                    repository_working_directory(repository.repository.as_ref())
                } else {
                    path
                }
            })
            .collect();
        if paths.is_empty() {
            return;
        }
        let needs_full_scan = paths.iter().any(|path| {
            self.repo_for_path(path.as_path())
                .is_some_and(|repository| matches!(repository.status, GitScanState::Failed(_)))
        });
        self.paths_needing_status_update.extend(paths);
        // 首次读取失败的仓库需要重新建立完整快照，增量只能合并到已有基线。
        if needs_full_scan || self.paths_needing_status_update.len() >= MAX_INCREMENTAL_PATHS {
            self.schedule_scan(cx);
        } else {
            self.schedule_job(GitJob::RefreshStatuses, cx);
        }
    }

    /// 查询路径的当前 Git 状态；状态表是 GitStore 的不可变权威快照。
    ///
    /// 状态索引内部按仓库工作目录（canonicalize 后）比较，调用方传入的路径可能未归一化。
    pub fn status_for_path(&self, path: &Path) -> Option<&StatusEntry> {
        let path = normalize_for_comparison(path).ok()?;
        self.status_index.status_for_path(path.as_path())
    }

    /// 路径当前是否处于未合并（冲突）状态。
    pub fn is_path_unmerged(&self, path: &Path) -> bool {
        self.status_for_path(path)
            .is_some_and(|entry| entry.status == FileStatus::Unmerged)
    }

    /// 文件是否属于已发现的仓库且未被忽略。
    /// 干净文件没有 status 条目，因此不能用变更状态决定是否建立修订差异。
    pub fn has_diff_context_for_path(&self, path: &Path) -> bool {
        let Ok(path) = normalize_for_comparison(path) else {
            return false;
        };
        self.status_index
            .repository_for_path(path.as_path())
            .is_some()
            && !self
                .status_index
                .status_for_path(path.as_path())
                .is_some_and(|entry| entry.status.is_ignored())
    }

    /// 查找最近一个被忽略的祖先目录条目；自身无条目时用于继承忽略状态。
    ///
    /// 只认 Ignored 条目：祖先链上命中的首个目录条目若不是忽略（例如子树内被负向规则放行的路径，git 会为相关路径生成条目），不向下继承。
    fn ignored_ancestor_entry<'a>(
        statuses: &'a BTreeMap<RelativePathBuf, StatusEntry>,
        relative: &RelativePathBuf,
    ) -> Option<&'a StatusEntry> {
        let mut ancestor = relative
            .as_path()
            .parent()
            .map(|parent| RelativePathBuf::from_path(parent).expect("Git 相对路径必须有效"));
        while let Some(dir) = ancestor {
            if let Some(entry) = statuses.get(&dir)
                && entry.status.is_ignored()
            {
                return Some(entry);
            }
            ancestor = dir
                .as_path()
                .parent()
                .map(|parent| RelativePathBuf::from_path(parent).expect("Git 相对路径必须有效"));
        }
        None
    }

    /// 当前活动仓库的分支名（无仓库、active 未建立或活动仓库为空仓库时为 None）。
    pub fn current_branch(&self) -> Option<&str> {
        self.active_repository()
            .and_then(|repository| repository.status.ready())
            .and_then(|snapshot| snapshot.branch.as_deref())
    }

    /// 当前活动仓库 HEAD 提交的完整 oid（detached HEAD 时存在；空仓库无提交时为 None）。
    pub fn current_head_commit(&self) -> Option<&str> {
        self.active_repository()
            .and_then(|repository| repository.status.ready())
            .and_then(|snapshot| snapshot.head.as_deref())
    }

    /// 指定仓库自身（排除嵌套仓库）的状态条目；调用方决定分组与忽略过滤。
    pub fn statuses_for_repository<'a>(
        &'a self,
        workdir: &'a Path,
    ) -> impl Iterator<Item = (&'a RelativePathBuf, &'a StatusEntry)> + 'a {
        self.repo_by_workdir(workdir)
            .into_iter()
            .flat_map(move |repository| {
                let workdir = repository.repository.working_directory();
                repository
                    .status
                    .ready()
                    .into_iter()
                    .flat_map(|snapshot| &snapshot.statuses_by_path)
                    .filter(move |(relative, _)| {
                        self.status_belongs_to_repository(workdir, relative)
                    })
            })
    }

    /// 指定仓库的变更行数（staged 与 unstaged 合并计数）。
    pub fn diff_stat_for_repository(&self, workdir: &Path) -> DiffStat {
        let mut total = DiffStat::default();
        for (_, entry) in self.statuses_for_repository(workdir) {
            if entry.status.is_ignored() {
                continue;
            }
            total.added += entry.staged_diff_stat.added + entry.unstaged_diff_stat.added;
            total.deleted += entry.staged_diff_stat.deleted + entry.unstaged_diff_stat.deleted;
        }
        total
    }

    /// 活动仓库的本地分支列表（无仓库、active 未建立时为 None；空仓库为空列表）。
    pub fn active_branch_list(&self) -> Option<&[Branch]> {
        self.active_repository()
            .and_then(|repository| repository.status.ready())
            .map(|snapshot| snapshot.branch_list.as_slice())
    }

    /// 指定仓库是否存在已暂存改动。
    pub fn has_staged_changes(&self, workdir: &Path) -> bool {
        self.statuses_for_repository(workdir)
            .any(|(_, entry)| entry.status.has_staged())
    }

    /// 状态条目是否归指定仓库自身所有；嵌套仓库的条目不能计入外层仓库。
    fn status_belongs_to_repository(&self, workdir: &Path, relative: &RelativePathBuf) -> bool {
        self.repo_for_path(&workdir.join(relative.as_path()))
            .is_some_and(|owner| owner.repository.working_directory() == workdir)
    }

    /// 按 working_directory 查找仓库。
    fn repo_by_workdir(&self, workdir: &Path) -> Option<&Repository> {
        self.repositories
            .iter()
            .find(|repository| repository.repository.working_directory() == workdir)
    }

    /// 当前活动仓库；活动仓库身份由仓库选择器显式设置，并在仓库消失后按扫描生命周期回退。
    fn active_repository(&self) -> Option<&Repository> {
        self.active_repo_workdir
            .as_ref()
            .and_then(|workdir| self.repo_by_workdir(workdir))
    }

    /// 活动仓库的远程操作状态（可推送/可拉取判定依据）。
    pub fn remote_operation_state(&self) -> RemoteOperationState {
        let active_operation = self
            .jobs
            .values()
            .filter_map(|job| {
                job.operation
                    .map(|operation| (job.id, operation, job.phase))
            })
            .min_by_key(|(id, _, _)| *id);
        let mut state = self
            .active_repository()
            .and_then(|repository| repository.status.ready())
            .map(|snapshot| RemoteOperationState {
                has_remote: snapshot.has_remote,
                ahead: snapshot.ahead,
                behind: snapshot.behind,
                operation: None,
                phase: None,
            })
            .unwrap_or_default();
        if let Some((_, operation, phase)) = active_operation {
            state.operation = Some(operation);
            state.phase = Some(phase);
        }
        state
    }

    /// 当前活动仓库的工作目录；提交、分支、远程操作与提交图共用这一选择。
    pub fn active_repository_workdir(&self) -> Option<&Path> {
        self.active_repo_workdir.as_deref()
    }

    /// 当前活动仓库的显示名；无活动仓库时为 None。
    pub fn active_repository_name(&self) -> Option<String> {
        let workdir = self.active_repository_workdir()?;
        Some(
            workdir
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| workdir.to_string_lossy().into_owned()),
        )
    }

    /// 当前活动仓库的状态加载结果。
    pub fn active_repository_status(&self) -> Option<&GitScanState<RepositorySnapshot>> {
        self.active_repository()
            .map(|repository| &repository.status)
    }

    /// 显式选择活动仓库；仓库必须仍在当前发现集合中。
    ///
    /// 选择是活动仓库的唯一用户入口，焦点编辑器切换不得改变它。
    pub fn set_active_repository(&mut self, workdir: AbsolutePathBuf, cx: &mut Context<Self>) {
        if self.repo_by_workdir(workdir.as_path()).is_none() {
            return;
        }
        if self.active_repo_workdir.as_ref() != Some(&workdir) {
            self.active_repo_workdir = Some(workdir);
            cx.emit(GitStoreEvent::ActiveRepositoryChanged);
        }
    }

    /// 是否已发现至少一个 git 仓库（决定 git 相关 UI 是否可见）。
    pub fn has_repositories(&self) -> bool {
        !self.repositories.is_empty()
    }

    pub fn repository_discovery(&self) -> &GitScanState {
        &self.repository_discovery
    }

    /// 后台加载当前活动仓库的提交图数据（一次性读，不进 job 队列、不维护快照状态）。
    ///
    /// `offset` 为已跳过的提交数量：`None` 从历史开头开始，`Some(offset)` 从该位置继续；
    /// `limit` 为单批提交数上限。lane 布局由版本控制视图计算。
    /// 仿 `load_revision_document` 的 `background.spawn` 一次性后台读模式。
    pub fn load_commit_graph(
        &self,
        offset: Option<usize>,
        limit: usize,
    ) -> Task<anyhow::Result<Vec<GraphCommit>>> {
        let background = self.background.clone();
        let Some(repository) = self.active_repository() else {
            return background.spawn(async move { anyhow::bail!("当前没有活动仓库") });
        };
        let repository = repository.repository.clone();
        background.spawn(async move { repository.commit_graph(offset, limit) })
    }

    /// 创建 diff 语言缓冲时复用的语言注册表。
    pub fn language_registry(&self) -> Arc<LanguageRegistry> {
        Arc::clone(&self.language_registry)
    }

    /// UI 线程：取出 job 需要的共享数据（后台线程不能访问 Entity 状态）。
    ///
    /// 无工作区根时仅应用仓库发现结果，释放旧仓库。
    fn prepare_job(&mut self, job: &GitJob) -> Option<JobPreparation> {
        if self.roots.is_empty() && !matches!(job, GitJob::ReloadGitState) {
            return None;
        }
        let roots = self.roots.clone();
        match job {
            GitJob::ReloadGitState => {
                // 全量扫描覆盖此刻已累积的增量路径；
                // 扫描开始后到达的路径在清除之后累积，由排在扫描之后的刷新任务消费。
                self.paths_needing_status_update.clear();
                Some(JobPreparation {
                    roots,
                    repositories: Vec::new(),
                    grouped_paths: Vec::new(),
                })
            }
            GitJob::RefreshStatuses => {
                let paths: Vec<AbsolutePathBuf> = mem::take(&mut self.paths_needing_status_update)
                    .into_iter()
                    .collect();
                let (repositories, grouped_paths) = self.group_paths_by_repo(&paths);
                let grouped_paths = grouped_paths
                    .into_iter()
                    .zip(&self.repositories)
                    .map(|(paths, repository)| {
                        if repository.status.ready().is_some() {
                            coalesce_refresh_paths(paths)
                        } else {
                            Vec::new()
                        }
                    })
                    .collect();
                Some(JobPreparation {
                    roots,
                    repositories,
                    grouped_paths,
                })
            }
            GitJob::GitOperation { .. }
            | GitJob::CheckoutBranch { .. }
            | GitJob::CreateBranch { .. }
            | GitJob::DeleteBranch { .. } => {
                // 作用于活动仓库（fetch/pull/push 以 active 仓库为目标，空仓库也执行；
                // 分支操作与 top_bar 显示的分支同仓库）。
                let repository = self.active_repository()?.repository.clone();
                Some(JobPreparation {
                    roots,
                    repositories: vec![repository],
                    grouped_paths: Vec::new(),
                })
            }
            // init 作用于主根（首个工作区根），不依赖既有仓库集合。
            GitJob::GitInit => Some(JobPreparation {
                roots,
                repositories: Vec::new(),
                grouped_paths: Vec::new(),
            }),
            GitJob::StageFiles { stage, paths } => {
                let (repositories, grouped_paths) = self.group_paths_by_repo(paths);
                // 目录路径展开为该仓库快照内状态匹配的文件（git update-index 不递归目录，直接传目录会失败；
                // 目录勾选收集其下文件路径逐个暂存）。
                // 只保留与操作方向一致的文件：reset 命中未跟踪路径会报错，且避免误暂存无关文件。
                let grouped_paths = grouped_paths
                    .into_iter()
                    .enumerate()
                    .map(|(index, rel_paths)| {
                        let Some(snapshot) = self.repositories[index].status.ready() else {
                            return Vec::new();
                        };
                        let statuses = &snapshot.statuses_by_path;
                        let mut expanded = Vec::new();
                        for rel in rel_paths {
                            let matches = |entry: &StatusEntry| {
                                if *stage {
                                    entry.status.has_unstaged()
                                } else {
                                    entry.status.has_staged()
                                }
                            };
                            match statuses.get(&rel) {
                                Some(entry) if matches(entry) => expanded.push(rel),
                                Some(_) => {}
                                None => expanded.extend(
                                    statuses
                                        .iter()
                                        .filter(|(path, entry)| {
                                            path.as_path().starts_with(rel.as_path())
                                                && matches(entry)
                                        })
                                        .map(|(path, _)| path.clone()),
                                ),
                            }
                        }
                        expanded
                    })
                    .collect();
                Some(JobPreparation {
                    roots,
                    repositories,
                    grouped_paths,
                })
            }
            GitJob::DiscardFiles { paths, .. } => {
                let mut repositories: Vec<Arc<dyn GitRepository>> = Vec::new();
                let mut grouped_paths: Vec<Vec<RelativePathBuf>> = Vec::new();
                for path in paths {
                    let owner = self.repo_for_path(path.as_path())?;
                    let relative = repository_working_directory(owner.repository.as_ref())
                        .relative_path(path.as_path())?;
                    let index = repositories
                        .iter()
                        .position(|repository| Arc::ptr_eq(repository, &owner.repository));
                    let index = match index {
                        Some(index) => index,
                        None => {
                            repositories.push(owner.repository.clone());
                            grouped_paths.push(Vec::new());
                            repositories.len() - 1
                        }
                    };
                    grouped_paths[index].push(relative);
                }
                Some(JobPreparation {
                    roots,
                    repositories,
                    grouped_paths,
                })
            }
            GitJob::ResolveConflicts { paths } => {
                let (repositories, grouped_paths) = self.group_paths_by_repo(paths);
                Some(JobPreparation {
                    roots,
                    repositories,
                    grouped_paths,
                })
            }
            GitJob::ApplyHunkEdits { path, .. } => {
                let (repositories, grouped_paths) =
                    self.group_paths_by_repo(std::slice::from_ref(path));
                Some(JobPreparation {
                    roots,
                    repositories,
                    grouped_paths,
                })
            }
            // 提交和撤销提交的仓库身份由任务固定，不受焦点切换影响。
            GitJob::Commit { workdir, .. } | GitJob::Uncommit { workdir } => {
                let repository = self.repo_by_workdir(workdir.as_path())?;
                Some(JobPreparation {
                    roots,
                    repositories: vec![repository.repository.clone()],
                    grouped_paths: Vec::new(),
                })
            }
        }
    }

    /// UI 线程：提交 job 结果，比对旧快照后发出对应事件。
    /// 最长前缀匹配仓库（调用方保证路径已 canonicalize）。
    fn repo_for_path(&self, path: &Path) -> Option<&Repository> {
        self.repositories
            .iter()
            .filter(|repository| path.starts_with(repository.repository.working_directory()))
            .max_by_key(|repository| repository.repository.working_directory().as_os_str().len())
    }

    /// 按仓库分组路径（最长前缀匹配），返回 (仓库列表, 每仓库的相对路径组)。
    ///
    /// 路径与仓库根都先归一化，保证前缀比较一致；不在任何仓库内的路径丢弃。
    fn group_paths_by_repo(
        &self,
        paths: &[AbsolutePathBuf],
    ) -> (Vec<Arc<dyn GitRepository>>, Vec<Vec<RelativePathBuf>>) {
        let mut repositories = Vec::with_capacity(self.repositories.len());
        let mut grouped_paths = vec![Vec::new(); self.repositories.len()];
        for (index, repository) in self.repositories.iter().enumerate() {
            repositories.push(repository.repository.clone());
            let workdir = repository_working_directory(repository.repository.as_ref());
            grouped_paths[index].extend(paths.iter().filter_map(|path| {
                // fs 事件路径可能未 canonicalize（如 macOS 的 /var → /private/var）。
                path.starts_with(&workdir)
                    .then(|| workdir.relative_path(path.as_path()))
                    .flatten()
            }));
        }
        (repositories, grouped_paths)
    }
}

impl EventEmitter<GitStoreEvent> for GitStore {}

struct JobPreparation {
    roots: Vec<AbsolutePathBuf>,
    repositories: Vec<Arc<dyn GitRepository>>,
    grouped_paths: Vec<Vec<RelativePathBuf>>,
}

#[cfg(test)]
#[path = "git_store/tests/store/mod.rs"]
mod tests;
