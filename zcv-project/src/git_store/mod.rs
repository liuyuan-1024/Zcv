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

use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
mod background;
mod conflict_set;
mod diff_file_list;
pub use diff_file_list::{DiffFileList, GitChangeFile, ProjectDiffKind, diff_file_list};
mod jobs;
mod snapshots;

pub use conflict_set::{ConflictSet, ConflictSetChanged, ConflictSetSnapshot};

use jobs::{GitJob, GitJobId, GitJobKey, GitJobRecord, ScheduledGitJob};
pub use jobs::{GitJobStatus, GitOperationKind};
use zcv_activity::ActivityPhase;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    mem,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use background::{JobResult, execute_job};
use futures::{FutureExt as _, future::Shared};
use gpui::{
    App, AppContext as _, AsyncApp, BackgroundExecutor, Context, Entity, EntityId, EventEmitter,
    Task, WeakEntity,
};
use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkStaging, DiffOperations, PendingHunk};
use zcv_git::{
    Branch, DiffStat, FileStatus, GitCancellation, GitHunkOperation, GitRepository, GitRevision,
    GraphCommit, HunkEdit, WorkingCopySnapshot, apply_hunk_edits_to_text,
};
use zcv_path::{AbsolutePathBuf, RelativePathBuf, normalize_for_comparison};
use zcv_text::{Anchor, Buffer, BufferConfig, ByteOffset, Snapshot, TextRange};

use crate::text_file::{UnsupportedTextReason, decode_to_string};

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
    /// 当前远程操作及其阶段；存在时同步、拉取、推送入口全部禁用。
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

/// 可脱离 GPUI 的 Git 状态只读快照，供项目树后台计算可见行状态。
///
/// GitStore 仍是唯一状态所有者；该类型只是一次不可变的派生视图，不参与写回。
#[derive(Clone, Default)]
pub(crate) struct GitStatusSnapshot {
    repositories: Vec<GitRepositoryStatusSnapshot>,
}

#[derive(Clone)]
struct GitRepositoryStatusSnapshot {
    working_directory: AbsolutePathBuf,
    statuses_by_path: BTreeMap<RelativePathBuf, StatusEntry>,
    directory_statuses: BTreeMap<RelativePathBuf, FileStatus>,
}

fn directory_statuses(
    statuses: &BTreeMap<RelativePathBuf, StatusEntry>,
) -> BTreeMap<RelativePathBuf, FileStatus> {
    let mut directories = BTreeMap::new();
    for (path, entry) in statuses {
        if entry.status.is_ignored() {
            continue;
        }
        let mut parent = path
            .as_path()
            .parent()
            .map(|parent| RelativePathBuf::from_path(parent).expect("Git 相对路径必须有效"));
        while let Some(directory) = parent.as_ref().filter(|directory| !directory.is_empty()) {
            let directory = directory.clone();
            directories
                .entry(directory.clone())
                .and_modify(|current: &mut FileStatus| {
                    if entry.status.priority() > current.priority() {
                        *current = entry.status;
                    }
                })
                .or_insert(entry.status);
            parent = directory
                .as_path()
                .parent()
                .map(|parent| RelativePathBuf::from_path(parent).expect("Git 相对路径必须有效"));
        }
    }
    directories
}

impl GitStatusSnapshot {
    pub(crate) fn statuses_for_rows(
        &self,
        rows: &[(AbsolutePathBuf, bool)],
    ) -> HashMap<AbsolutePathBuf, FileStatus> {
        rows.iter()
            .filter_map(|(path, is_dir)| {
                // 项目树传入的路径已经由 Worktree 统一规范化；这里直接以语义路径查询快照。
                let canonical_path = path;
                let status = if *is_dir {
                    self.status_for_directory(canonical_path.as_path())
                } else {
                    self.status_for_path(canonical_path.as_path())
                        .map(|entry| entry.status)
                };
                status.map(|status| (path.clone(), status))
            })
            .collect()
    }

    fn repository_for_path(&self, path: &Path) -> Option<&GitRepositoryStatusSnapshot> {
        self.repositories
            .iter()
            .filter(|repository| path.starts_with(&repository.working_directory))
            .max_by_key(|repository| repository.working_directory.components().count())
    }

    fn status_for_path(&self, path: &Path) -> Option<&StatusEntry> {
        let repository = self.repository_for_path(path)?;
        let relative = repository.working_directory.relative_path(path)?;
        repository
            .statuses_by_path
            .get(&relative)
            .or_else(|| GitStore::ignored_ancestor_entry(&repository.statuses_by_path, &relative))
    }

    fn status_for_directory(&self, path: &Path) -> Option<FileStatus> {
        let repository = self.repository_for_path(path)?;
        let relative = repository.working_directory.relative_path(path)?;
        let statuses = &repository.statuses_by_path;
        if let Some(entry) = statuses.get(&relative)
            && entry.status.is_ignored()
        {
            return Some(FileStatus::Ignored);
        }
        repository
            .directory_statuses
            .get(&relative)
            .copied()
            .or_else(|| {
                GitStore::ignored_ancestor_entry(statuses, &relative).map(|entry| entry.status)
            })
    }
}

pub(super) struct Repository {
    repository: Arc<dyn GitRepository>,
    status: GitScanState<RepositorySnapshot>,
}

/// 读取已由仓库发现阶段确认的工作目录路径。
///
/// 仓库身份不应在快照合并或状态索引重建时重新访问文件系统；
/// 仓库目录可能正在被删除，但此前已经确认的绝对路径仍然是这条仓库记录的有效身份。
fn repository_working_directory(repository: &dyn GitRepository) -> AbsolutePathBuf {
    AbsolutePathBuf::new(repository.working_directory().to_path_buf())
        .expect("Git 仓库工作目录必须是绝对路径")
}

/// 共享 diff 缓存的键：路径、working 实体、调用方给出的差异视图身份。
type SharedDiffKey = (AbsolutePathBuf, EntityId, u64);

/// 一个共享 diff 实体及其 base 修订；index 参照固定来自 Git index。
///
/// 修订文本变化时，GitStore 按这里记录的角色把新文本经 set_revisions 整体提交进同一个 BufferDiff，不丢弃实体；
/// 弱引用保证没有视图持有时缓存随之释放。
struct SharedDiff {
    entity: WeakEntity<BufferDiff>,
    base_revision: GitRevision,
}

/// 一个路径尚未被权威 index 文本确认的乐观编辑批次。
///
/// `base` 是批次内全部编辑共同参照的 index 文本（权威 index 修订文档的当前文本）；
/// 权威文本刷新前它保持不变，因此同路径的后续 hunk 操作可以直接合并，不需要在途互斥。
struct PendingIndex {
    base: Arc<str>,
    edits: Vec<HunkEdit>,
}

impl PendingIndex {
    /// 派生批次目标文本：基准文本 + 全部不重叠编辑。
    fn target_text(&self) -> Arc<str> {
        Arc::from(apply_hunk_edits_to_text(&self.base, &self.edits))
    }
}

#[derive(Clone)]
enum RevisionDocument {
    Present(Entity<LanguageBuffer>),
    Unsupported(UnsupportedTextReason),
    Missing {
        /// 缺失修订在 diff 新侧需要一个稳定的空文档实体；普通修订读取仍保持缺失语义。
        empty_diff_source: Option<Entity<LanguageBuffer>>,
    },
}

impl RevisionDocument {
    fn present(&self) -> Option<Entity<LanguageBuffer>> {
        match self {
            Self::Present(document) => Some(document.clone()),
            Self::Missing { .. } | Self::Unsupported(_) => None,
        }
    }

    fn source(&self) -> Option<Entity<LanguageBuffer>> {
        match self {
            Self::Present(document) => Some(document.clone()),
            Self::Missing { empty_diff_source } => empty_diff_source.clone(),
            Self::Unsupported(_) => None,
        }
    }
}

enum LoadedRevision {
    Text {
        text: String,
        text_arc: Arc<str>,
        buffer: Option<Box<Buffer>>,
    },
    Missing,
    Unsupported(UnsupportedTextReason),
}

type RevisionKey = (GitRevision, AbsolutePathBuf);
pub type RevisionLoadResult = Result<Option<Entity<LanguageBuffer>>, Arc<anyhow::Error>>;
type RevisionLoad = Shared<Task<RevisionLoadResult>>;

#[derive(Default)]
enum RevisionLoading {
    #[default]
    Idle,
    Loading(RevisionLoad),
    Failed(Arc<anyhow::Error>),
}

impl RevisionLoading {
    fn active(&self) -> Option<RevisionLoad> {
        match self {
            Self::Loading(load) => Some(load.clone()),
            Self::Idle | Self::Failed(_) => None,
        }
    }
}

/// 同一路径／修订的文档、加载代次与在途任务由 GitStore 一起管理。
#[derive(Default)]
struct RevisionState {
    document: Option<RevisionDocument>,
    generation: u64,
    loading: RevisionLoading,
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

    /// 构造变更块操作实现（宿主注入 `BufferDiff` 时使用）。
    ///
    /// `base` 决定该 diff 支持的操作方向：index 为基（未暂存差异）可暂存/还原，HEAD 为基（已暂存差异）可取消暂存。
    pub fn diff_operations(&self, base: GitRevision) -> Arc<dyn DiffOperations> {
        Arc::new(GitDiffOperations {
            store: self.self_handle.clone(),
            base,
        })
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

    /// 为项目文件的工作区文档打开完整 HEAD 差异。
    ///
    /// HEAD 和 index 都必须完成读取。确认缺失可以参与差异计算；
    /// 不支持文本或不属于差异范围时返回 None，读取失败则保留错误。
    pub fn open_uncommitted_diff(
        &mut self,
        working: Entity<LanguageBuffer>,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<Option<Entity<BufferDiff>>>> {
        let Some(path) = working.read(cx).file_path() else {
            return Task::ready(Ok(None));
        };
        if !self.has_diff_context_for_path(&path) {
            return Task::ready(Ok(None));
        }
        let head = self.load_diff_revision(GitRevision::Head, &path, cx);
        let index = self.load_diff_revision(GitRevision::Index, &path, cx);
        cx.spawn(async move |this, cx| {
            let (head, index) = futures::join!(head, index);
            head.map_err(|error| anyhow::anyhow!("{error:#}"))?;
            index.map_err(|error| anyhow::anyhow!("{error:#}"))?;
            this.update(cx, |store, cx| {
                if working.read(cx).file_path().as_deref() != Some(path.as_path())
                    || !store.has_diff_context_for_path(&path)
                    || [GitRevision::Head, GitRevision::Index]
                        .into_iter()
                        .any(|revision| {
                            store.revision_unsupported_reason(revision, &path).is_some()
                        })
                {
                    return None;
                }
                let canonical_path = normalize_for_comparison(&path).ok()?;
                if let Some(diff) = store.uncommitted_diff_for(&canonical_path, working.entity_id())
                {
                    return Some(diff);
                }
                let input = BufferDiffInput {
                    working,
                    base_text: store
                        .revision_text(GitRevision::Head, &path, cx)
                        .map(Arc::from),
                    index_text: store.index_reference_text(&path, cx),
                    path,
                    language_registry: Arc::clone(&store.language_registry),
                    key: UNCOMMITTED_DIFF_KEY,
                    operations: None,
                };
                Some(store.file_diff(&input, GitRevision::Head, cx))
            })
        })
    }

    fn load_diff_revision(
        &mut self,
        revision: GitRevision,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Task<RevisionLoadResult> {
        let path_key = normalize_for_comparison(path).expect("已确认 Git 仓库归属的路径应可规范化");
        if let Some(state) = self.revision_documents.get(&(revision, path_key)) {
            if let Some(load) = state.loading.active() {
                return cx.spawn(async move |_, _| load.await);
            }
            if matches!(state.loading, RevisionLoading::Idle) && state.document.is_some() {
                return Task::ready(Ok(None));
            }
        }
        self.load_revision_document(revision, path, cx)
    }

    /// 按 (路径, working 实体, 调用方键) 共享单个文件的 diff 实体。
    ///
    /// 同一份 diff 跨编辑器与面板视图复用；
    /// base/index 文本变化由 GitStore 经 set_revisions 整体提交，缓存按弱引用在无视图持有时释放。
    pub fn file_diff(
        &mut self,
        input: &BufferDiffInput,
        base_revision: GitRevision,
        cx: &mut Context<Self>,
    ) -> Entity<BufferDiff> {
        let path = normalize_for_comparison(&input.path).expect("diff 输入路径必须可归一化");
        let key = (path, input.working.entity_id(), input.key);
        if let Some(diff) = self.shared_diffs.get(&key)
            && let Some(entity) = diff.entity.upgrade()
        {
            return entity;
        }
        let entity = cx.new(|cx| BufferDiff::new(input.clone(), cx));
        self.shared_diffs.insert(
            key,
            SharedDiff {
                entity: entity.downgrade(),
                base_revision,
            },
        );
        entity
    }

    /// 把某个修订的新文本增量安装到引用它的共享 diff。
    ///
    /// 读取同一批已安装修订并提交完整 base/index 输入；文本未变时 BufferDiff 保持当前任务与结果。
    fn push_revision_text_to_diffs(
        &mut self,
        revision: GitRevision,
        path: &AbsolutePathBuf,
        text: Option<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        let keys: Vec<SharedDiffKey> = self
            .shared_diffs
            .iter()
            .filter(|(key, diff)| {
                &key.0 == path && (diff.base_revision == revision || revision == GitRevision::Index)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            let Some(diff) = self.shared_diffs.get(&key) else {
                continue;
            };
            let Some(entity) = diff.entity.upgrade() else {
                self.shared_diffs.remove(&key);
                continue;
            };
            let base_text = if diff.base_revision == revision {
                text.clone()
            } else {
                self.revision_text(diff.base_revision, path.as_path(), cx)
                    .map(Arc::from)
            };
            let index_text = self.index_reference_text(path.as_path(), cx);
            entity.update(cx, |diff, cx| diff.set_revisions(base_text, index_text, cx));
        }
    }

    /// 查找同一工作区文档的完整 HEAD→working diff，用于跨视图发布暂存中的状态。
    fn uncommitted_diff_for(
        &self,
        path: &AbsolutePathBuf,
        working_id: EntityId,
    ) -> Option<Entity<BufferDiff>> {
        self.shared_diffs
            .get(&(path.clone(), working_id, UNCOMMITTED_DIFF_KEY))
            .and_then(|diff| diff.entity.upgrade())
    }

    /// 按当前 diff 快照中精确匹配的 hunk 源范围生成确定编辑并交后台执行。
    ///
    /// 操作范围是 `Anchor`：落后于最新工作区版本的锚点在当前快照上重新定位，不因版本不相等而丢弃。
    /// 操作视图立即抑制目标 hunk；Stage 另向已打开的完整差异发布暂存中状态。
    /// Stage/Unstage 编辑合并进该路径的乐观 index 批次，再派生完整 index 文本写盘；Restore 把编辑应用到捕获的工作区文本。
    /// 这里没有"基准分叉就报错让用户刷新"的路径：对当前快照已无匹配 hunk 时是静默空操作，由权威刷新收敛投影。
    fn apply_hunk_edits(
        &mut self,
        operation: GitHunkOperation,
        diff: Entity<BufferDiff>,
        ranges: Vec<Range<Anchor>>,
        cx: &mut Context<Self>,
    ) {
        let (path, index_base, edits, pending, working_snapshot, working_id, affected_ranges) = {
            let diff_ref = diff.read(cx);
            let working = diff_ref.working().clone();
            let working_text = working.read(cx).text_snapshot();
            let base_text = diff_ref
                .base_source()
                .map(|base| Arc::<str>::from(snapshot_text(&base.read(cx).text_snapshot())));
            // 按完整源范围精确匹配 hunk，避免闭区间相交把终点上的删除块一并操作；
            // 使用未过滤 pending 的原始 hunk，重复暂存同一块仍能找到它。
            let mut hunks = Vec::new();
            for range in &ranges {
                let (Ok(start), Ok(end)) = (
                    range.start.resolve_in(&working_text),
                    range.end.resolve_in(&working_text),
                ) else {
                    continue;
                };
                for hunk in diff_ref
                    .snapshot()
                    .hunks_matching_working_range(start..end, &working_text)
                {
                    hunks.push(hunk.clone());
                }
            }
            hunks.sort_by_key(|hunk| {
                (
                    hunk.buffer_range.start.offset(),
                    hunk.buffer_range.end.offset(),
                    hunk.diff_base_byte_range.start,
                    hunk.diff_base_byte_range.end,
                )
            });
            hunks.dedup_by(|a, b| {
                a.buffer_range.start.offset() == b.buffer_range.start.offset()
                    && a.buffer_range.end.offset() == b.buffer_range.end.offset()
                    && a.diff_base_byte_range == b.diff_base_byte_range
            });

            let mut edits = Vec::new();
            let mut pending = Vec::new();
            let mut affected_ranges = Vec::with_capacity(hunks.len());
            for hunk in &hunks {
                let start = hunk
                    .buffer_range
                    .start
                    .resolve_in(&working_text)
                    .expect("hunk 起点必须能在当前快照解析");
                let end = hunk
                    .buffer_range
                    .end
                    .resolve_in(&working_text)
                    .expect("hunk 终点必须能在当前快照解析");
                let working_range = start.get()..end.get();
                let working_slice = working_text
                    .slice_text(TextRange::new(start, end).expect("hunk 新侧范围必须有序"))
                    .expect("hunk 新侧范围必须有效")
                    .as_str()
                    .to_owned();
                let base_slice = base_text
                    .as_deref()
                    .and_then(|base| base.get(hunk.diff_base_byte_range.clone()))
                    .unwrap_or_default()
                    .to_owned();
                let (range, replacement) = match operation {
                    GitHunkOperation::Stage => (hunk.diff_base_byte_range.clone(), working_slice),
                    GitHunkOperation::Unstage | GitHunkOperation::Restore => {
                        (working_range, base_slice)
                    }
                };
                edits.push(HunkEdit::new(range, Arc::from(replacement)));
                pending.push(PendingHunk::suppress(hunk, working_text.version()));
                affected_ranges.push(hunk.buffer_range.clone());
            }
            let index_base = match operation {
                GitHunkOperation::Stage => Some(base_text.clone().unwrap_or_else(|| Arc::from(""))),
                GitHunkOperation::Unstage => Some(Arc::from(snapshot_text(&working_text).as_str())),
                GitHunkOperation::Restore => None,
            };
            // 只有还原需要捕获工作区全文；Stage/Unstage 写的是派生 index 文本。
            let working_snapshot = match operation {
                GitHunkOperation::Restore => Some(
                    working_text
                        .slice_text(
                            TextRange::new(ByteOffset::ZERO, working_text.len_bytes())
                                .expect("工作区全文范围必须有序"),
                        )
                        .expect("工作区全文范围必须有效")
                        .as_str()
                        .to_owned()
                        .into_bytes(),
                ),
                GitHunkOperation::Stage | GitHunkOperation::Unstage => None,
            };
            let path = normalize_for_comparison(diff_ref.path()).expect("diff 路径必须可归一化");
            (
                path,
                index_base,
                edits,
                pending,
                working_snapshot,
                diff_ref.working().entity_id(),
                affected_ranges,
            )
        };
        if edits.is_empty() {
            return;
        }
        let next_index_text = match index_base {
            Some(base) => {
                self.merge_pending_index(&path, base, &edits);
                Some(
                    self.pending_index
                        .get(&path)
                        .expect("刚合并的乐观批次必须存在")
                        .target_text(),
                )
            }
            None => None,
        };
        let working_snapshot = working_snapshot.map(WorkingCopySnapshot::from_editor_text);
        if operation == GitHunkOperation::Stage
            && let Some(uncommitted_diff) = self.uncommitted_diff_for(&path, working_id)
        {
            let pending_staging = {
                let uncommitted = uncommitted_diff.read(cx);
                let working = uncommitted.working().read(cx).text_snapshot();
                let mut hunks = Vec::new();
                for range in &affected_ranges {
                    let start = range
                        .start
                        .resolve_in(&working)
                        .expect("暂存范围必须能映射到完整差异的工作区快照");
                    let end = range
                        .end
                        .resolve_in(&working)
                        .expect("暂存范围必须能映射到完整差异的工作区快照");
                    hunks.extend(
                        uncommitted
                            .snapshot()
                            .hunks_overlapping_working_range(start..end, &working)
                            .filter(|hunk| hunk.staging != DiffHunkStaging::Staged)
                            .cloned(),
                    );
                }
                hunks.sort_by_key(|hunk| {
                    (
                        hunk.buffer_range.start.offset(),
                        hunk.buffer_range.end.offset(),
                        hunk.diff_base_byte_range.start,
                        hunk.diff_base_byte_range.end,
                    )
                });
                hunks.dedup_by(|left, right| {
                    left.buffer_range.start.offset() == right.buffer_range.start.offset()
                        && left.buffer_range.end.offset() == right.buffer_range.end.offset()
                        && left.diff_base_byte_range == right.diff_base_byte_range
                });
                hunks
                    .iter()
                    .map(|hunk| PendingHunk::set_staging(hunk, working.version(), true))
                    .collect::<Vec<_>>()
            };
            uncommitted_diff.update(cx, |diff, cx| diff.set_pending_hunks(pending_staging, cx));
        }
        diff.update(cx, |diff, cx| diff.set_pending_hunks(pending, cx));
        self.schedule_job(
            GitJob::ApplyHunkEdits {
                operation,
                path,
                edits,
                next_index_text,
                working_snapshot,
                diff,
            },
            cx,
        );
    }

    /// 把一次操作的 index 编辑合并进该路径的乐观批次。
    ///
    /// 同批次共享同一基准文本；新编辑按范围驱逐与之重叠的旧编辑，保证批次内编辑始终不重叠。
    /// 基准变化（权威 index 文本已前进）时以新基准重建批次，旧批次已被权威文本取代。
    fn merge_pending_index(&mut self, path: &AbsolutePathBuf, base: Arc<str>, edits: &[HunkEdit]) {
        let batch = self
            .pending_index
            .entry(path.clone())
            .or_insert_with(|| PendingIndex {
                base: Arc::clone(&base),
                edits: Vec::new(),
            });
        if batch.base != base {
            batch.base = base;
            batch.edits.clear();
        }
        for edit in edits {
            batch.edits.retain(|existing| {
                existing.range.end <= edit.range.start || edit.range.end <= existing.range.start
            });
            let position = batch
                .edits
                .partition_point(|existing| existing.range.start < edit.range.start);
            batch.edits.insert(position, edit.clone());
        }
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
    pub(crate) fn status_snapshot(&self) -> Arc<GitStatusSnapshot> {
        Arc::clone(&self.status_index)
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

    /// 读取 HEAD 或 index 文本；同一路径的调用共享在途加载。
    ///
    /// 刷新替换该路径的加载代次。旧调用等待新任务，只有最新代次可以安装文档与 diff 输入。
    pub fn load_revision_document(
        &mut self,
        revision: GitRevision,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Task<RevisionLoadResult> {
        let path = match normalize_for_comparison(path) {
            Ok(path) => path,
            Err(error) => return Task::ready(Err(Arc::new(error.into()))),
        };
        let key = (revision, path);
        let load = self
            .revision_documents
            .get(&key)
            .and_then(|state| state.loading.active())
            .or_else(|| self.start_revision_load(key, cx));
        match load {
            Some(load) => cx.spawn(async move |_, _| load.await),
            None => Task::ready(Err(Arc::new(anyhow::anyhow!(
                "文件不属于已加载的 Git 仓库"
            )))),
        }
    }

    fn start_revision_load(
        &mut self,
        key: RevisionKey,
        cx: &mut Context<Self>,
    ) -> Option<RevisionLoad> {
        let (revision, path) = key.clone();
        let repository = self.repo_for_path(path.as_path())?.repository.clone();
        let relative =
            repository_working_directory(repository.as_ref()).relative_path(path.as_path())?;
        let revision_spec = match revision {
            GitRevision::Head => format!("HEAD:{relative}"),
            GitRevision::Index => format!(":{relative}"),
        };
        let state = self.revision_documents.entry(key.clone()).or_default();
        let needs_buffer = state
            .document
            .as_ref()
            .and_then(RevisionDocument::source)
            .is_none();
        state.generation = state.generation.wrapping_add(1).max(1);
        let generation = state.generation;
        let loaded = self.background.spawn(async move {
            let contents = repository.load_revisions(&[&revision_spec])?;
            let Some(content) = contents.into_iter().next().flatten() else {
                return Ok::<_, anyhow::Error>(LoadedRevision::Missing);
            };
            let text = match decode_to_string(content.as_slice()) {
                Ok(text) => text,
                Err(error) => match error.unsupported_reason() {
                    Some(reason) => return Ok(LoadedRevision::Unsupported(reason)),
                    None => return Err(error.into()),
                },
            };
            let text_arc = Arc::from(text.as_str());
            let buffer = needs_buffer
                .then(|| Buffer::from_text(text.clone(), BufferConfig::default()).map(Box::new))
                .transpose()?;
            Ok(LoadedRevision::Text {
                text,
                text_arc,
                buffer,
            })
        });
        let task_key = key.clone();
        let task = cx
            .spawn(async move |this, cx| {
                let mut loaded = loaded.await.map_err(Arc::new);
                let edit_text = match loaded.as_mut().ok() {
                    Some(LoadedRevision::Text { text, .. }) => Some(mem::take(text)),
                    Some(LoadedRevision::Missing) => Some(String::new()),
                    Some(LoadedRevision::Unsupported(_)) | None => None,
                };
                let source = this
                    .update(cx, |store, _| {
                        let state = store.revision_documents.get(&key)?;
                        (state.generation == generation && edit_text.is_some())
                            .then(|| state.document.as_ref().and_then(RevisionDocument::source))
                            .flatten()
                    })
                    .ok()
                    .flatten();
                let edited = if let (Some(source), Some(edit_text)) = (&source, edit_text) {
                    match source
                        .update(cx, |source, cx| source.snapshot_with_text(edit_text, cx))
                        .await
                    {
                        Ok(edited) => Some(edited),
                        Err(error) => {
                            loaded = Err(Arc::new(error.into()));
                            None
                        }
                    }
                } else {
                    None
                };
                let installed = this.update(cx, |store, cx| {
                    let state = store
                        .revision_documents
                        .get(&key)
                        .expect("加载任务必须有修订状态");
                    if state.generation != generation {
                        return match &state.loading {
                            RevisionLoading::Loading(current) => Err(current.clone()),
                            RevisionLoading::Failed(error) => Ok(Err(error.clone())),
                            RevisionLoading::Idle => Ok(Ok(state
                                .document
                                .as_ref()
                                .and_then(RevisionDocument::present))),
                        };
                    }
                    if let Err(error) = loaded {
                        store.revision_documents.get_mut(&key).unwrap().loading =
                            RevisionLoading::Failed(error.clone());
                        cx.emit(GitStoreEvent::RevisionLoadFailed(format!(
                            "读取 Git 修订失败（{}，{revision:?}）：{error:#}",
                            path.display()
                        )));
                        return Ok(Err(error));
                    }
                    let loaded = loaded.expect("读取失败已提前返回");
                    // 版本检查覆盖读取、文本差异计算和语法解析，安装与 diff 推送在同一轮更新中完成。
                    if let (Some(source), Some(edited)) = (&source, edited) {
                        let saved_version = edited.base_version();
                        let result = source.update(cx, |source, cx| {
                            source.fast_forward(edited, cx)?;
                            source.did_save(saved_version, cx);
                            Ok::<_, zcv_text::TextError>(())
                        });
                        if let Err(error) = result {
                            let error = Arc::new(anyhow::Error::from(error));
                            store.revision_documents.get_mut(&key).unwrap().loading =
                                RevisionLoading::Failed(error.clone());
                            cx.emit(GitStoreEvent::RevisionLoadFailed(format!(
                                "安装 Git 修订失败（{}，{revision:?}）：{error:#}",
                                path.display()
                            )));
                            return Ok(Err(error));
                        }
                    }
                    let document =
                        store.store_revision_document(revision, path, loaded, source, cx);
                    store.revision_documents.get_mut(&key).unwrap().loading = RevisionLoading::Idle;
                    Ok(Ok(document))
                });
                match installed {
                    Ok(Ok(document)) => document,
                    Ok(Err(current)) => current.await,
                    Err(error) => Err(Arc::new(error)),
                }
            })
            .shared();
        self.revision_documents.get_mut(&task_key).unwrap().loading =
            RevisionLoading::Loading(task.clone());
        Some(task)
    }

    /// 安装修订存在性与文本。文件删除／恢复时仍保留被 diff 引用的同一个源实体。
    fn store_revision_document(
        &mut self,
        revision: GitRevision,
        path: AbsolutePathBuf,
        loaded: LoadedRevision,
        source: Option<Entity<LanguageBuffer>>,
        cx: &mut Context<Self>,
    ) -> Option<Entity<LanguageBuffer>> {
        let key = (revision, path.clone());
        let (document, diff_text_update) = match loaded {
            LoadedRevision::Missing => (
                RevisionDocument::Missing {
                    empty_diff_source: source,
                },
                Some(None),
            ),
            LoadedRevision::Unsupported(reason) => (RevisionDocument::Unsupported(reason), None),
            LoadedRevision::Text {
                text_arc, buffer, ..
            } => (
                RevisionDocument::Present(source.unwrap_or_else(|| {
                    let buffer = *buffer.expect("新修订文档必须由后台准备文本 Buffer");
                    let registry = Arc::clone(&self.language_registry);
                    cx.new(|cx| {
                        LanguageBuffer::new(
                            buffer,
                            Some(FileHandle::new(
                                path.as_path().to_path_buf(),
                                FileDiskState::Historic,
                            )),
                            registry,
                            cx,
                        )
                    })
                })),
                Some(Some(text_arc)),
            ),
        };
        let present = document.present();
        let state = self.revision_documents.get_mut(&key).unwrap();
        let was_unsupported = state
            .document
            .as_ref()
            .map(|document| matches!(document, RevisionDocument::Unsupported(_)));
        let is_unsupported = matches!(document, RevisionDocument::Unsupported(_));
        state.document = Some(document);
        if revision == GitRevision::Index
            && self.pending_index.get(&path).is_some_and(|pending| {
                Some(pending.base.as_ref())
                    != diff_text_update.as_ref().and_then(|text| text.as_deref())
            })
        {
            self.pending_index.remove(&path);
        }
        if let Some(text) = diff_text_update {
            self.push_revision_text_to_diffs(revision, &path, text, cx);
        }
        if was_unsupported.is_some_and(|previous| previous != is_unsupported) {
            cx.emit(GitStoreEvent::RevisionSupportChanged);
        }
        present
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

    /// 读取缓存中的实际修订文档；`None` 表示文件在该修订中缺失或尚未加载。
    ///
    /// 与 [`GitStore::revision_document_loaded`] 搭配区分“未加载”和“确实不存在”。
    pub fn revision_document(
        &self,
        revision: GitRevision,
        path: &Path,
    ) -> Option<Entity<LanguageBuffer>> {
        self.revision_documents
            .get(&(revision, normalize_for_comparison(path).ok()?))
            .and_then(|state| state.document.as_ref())
            .and_then(RevisionDocument::present)
    }

    /// 修订文档的 diff 新侧；修订缺失时返回 GitStore 拥有的稳定空语言文档。
    ///
    /// 空侧与工作区 Buffer 身份分离，因此 index 缺失时不会误用同路径的磁盘文件。
    pub fn revision_diff_document(
        &mut self,
        revision: GitRevision,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Option<Entity<LanguageBuffer>> {
        let key = (revision, normalize_for_comparison(path).ok()?);
        let language_registry = Arc::clone(&self.language_registry);
        let absolute_path = key.1.as_path().to_path_buf();
        match self.revision_documents.get_mut(&key)?.document.as_mut()? {
            RevisionDocument::Present(document) => Some(document.clone()),
            RevisionDocument::Unsupported(_) => None,
            RevisionDocument::Missing { empty_diff_source } => {
                if let Some(document) = empty_diff_source {
                    return Some(document.clone());
                }
                let buffer = Buffer::from_text(String::new(), BufferConfig::default())
                    .expect("缺失修订的 diff 空侧必须能创建 Buffer");
                let document = cx.new(|cx| {
                    LanguageBuffer::new(
                        buffer,
                        Some(FileHandle::new(absolute_path, FileDiskState::Historic)),
                        language_registry,
                        cx,
                    )
                });
                *empty_diff_source = Some(document.clone());
                Some(document)
            }
        }
    }

    /// 修订文档的完整文本；修订尚未加载或文件缺失时返回 None。
    pub fn revision_text(&self, revision: GitRevision, path: &Path, cx: &App) -> Option<String> {
        let document = self.revision_document(revision, path)?;
        Some(snapshot_text(&document.read(cx).text_snapshot()))
    }

    /// diff 的 index 参照：确认缺失时以空文本参与暂存判定；尚未加载仍为 None。
    pub fn index_reference_text(&self, path: &Path, cx: &App) -> Option<Arc<str>> {
        let key = (GitRevision::Index, normalize_for_comparison(path).ok()?);
        match self.revision_documents.get(&key)?.document.as_ref()? {
            RevisionDocument::Present(document) => {
                Some(Arc::from(snapshot_text(&document.read(cx).text_snapshot())))
            }
            RevisionDocument::Missing { .. } => Some(Arc::from("")),
            RevisionDocument::Unsupported(_) => None,
        }
    }

    /// 创建 diff 语言缓冲时复用的语言注册表。
    pub fn language_registry(&self) -> Arc<LanguageRegistry> {
        Arc::clone(&self.language_registry)
    }

    /// 该修订文档是否已经完成一次加载（缺失也算已加载）。
    pub fn revision_document_loaded(&self, revision: GitRevision, path: &Path) -> bool {
        let Ok(path) = normalize_for_comparison(path) else {
            return false;
        };
        self.revision_documents
            .get(&(revision, path))
            .is_some_and(|state| state.document.is_some())
    }

    /// 已读取的修订内容不能作为文本组合进编辑器。
    pub fn revision_unsupported_reason(
        &self,
        revision: GitRevision,
        path: &Path,
    ) -> Option<UnsupportedTextReason> {
        let path = normalize_for_comparison(path).ok()?;
        match self
            .revision_documents
            .get(&(revision, path))?
            .document
            .as_ref()?
        {
            RevisionDocument::Unsupported(reason) => Some(*reason),
            RevisionDocument::Present(_) | RevisionDocument::Missing { .. } => None,
        }
    }

    /// 修订内容可能变化：对已加载或被共享 diff 引用的路径就地重新读取。
    ///
    /// 未加载且无引用的路径直接跳过——首次读取时拿到的就是当前文本。
    /// 安装时把新文本经 push_revision_text_to_diffs 增量推入同一 diff 实体。
    fn refresh_revision_documents(
        &mut self,
        revision: GitRevision,
        paths: &[AbsolutePathBuf],
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        // 目录／仓库元数据事件覆盖其下已加载、正在加载或被 diff 引用的文件。
        let mut targets: BTreeSet<AbsolutePathBuf> = self
            .revision_documents
            .keys()
            .filter(|(cached, path)| {
                *cached == revision
                    && paths
                        .iter()
                        .any(|changed| path.starts_with(changed.as_path()))
            })
            .map(|(_, path)| path.clone())
            .collect();
        targets.extend(
            self.shared_diffs
                .iter()
                .filter(|(key, diff)| {
                    (diff.base_revision == revision || revision == GitRevision::Index)
                        && paths
                            .iter()
                            .any(|changed| key.0.starts_with(changed.as_path()))
                })
                .map(|(key, _)| key.0.clone()),
        );
        for path in targets {
            self.start_revision_load((revision, path), cx);
        }
    }

    /// 刷新某修订下所有已加载或被引用的路径（HEAD 整体改写时使用）。
    fn refresh_all_revision_documents(&mut self, revision: GitRevision, cx: &mut Context<Self>) {
        let mut paths: BTreeSet<AbsolutePathBuf> = self
            .revision_documents
            .keys()
            .filter(|(cached, _)| *cached == revision)
            .map(|(_, path)| path.clone())
            .collect();
        paths.extend(
            self.shared_diffs
                .iter()
                .filter(|(_, diff)| {
                    diff.base_revision == revision || revision == GitRevision::Index
                })
                .map(|(key, _)| key.0.clone()),
        );
        let paths: Vec<AbsolutePathBuf> = paths.into_iter().collect();
        self.refresh_revision_documents(revision, &paths, cx);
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

/// GitStore 提供的变更块操作实现：把界面线程确定的编辑交给后台执行。
struct GitDiffOperations {
    store: WeakEntity<GitStore>,
    base: GitRevision,
}

impl DiffOperations for GitDiffOperations {
    fn supports_staging(&self) -> bool {
        self.base == GitRevision::Index
    }

    fn supports_unstaging(&self) -> bool {
        self.base == GitRevision::Head
    }

    fn supports_restore(&self) -> bool {
        self.base == GitRevision::Index
    }

    fn stage(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        store.update(cx, |store, cx| {
            store.apply_hunk_edits(GitHunkOperation::Stage, diff, ranges, cx);
        });
    }

    fn unstage(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        store.update(cx, |store, cx| {
            store.apply_hunk_edits(GitHunkOperation::Unstage, diff, ranges, cx);
        });
    }

    fn restore(&self, diff: Entity<BufferDiff>, ranges: Vec<Range<Anchor>>, cx: &mut App) {
        let Some(store) = self.store.upgrade() else {
            return;
        };
        store.update(cx, |store, cx| {
            store.apply_hunk_edits(GitHunkOperation::Restore, diff, ranges, cx);
        });
    }
}

/// 读取快照全文；修订文档派生文本的唯一转换点。
fn snapshot_text(snapshot: &Snapshot) -> String {
    snapshot
        .slice_text(
            TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).expect("全文范围必须有序"),
        )
        .expect("全文范围必须有效")
        .as_str()
        .to_owned()
}

impl EventEmitter<GitStoreEvent> for GitStore {}

struct JobPreparation {
    roots: Vec<AbsolutePathBuf>,
    repositories: Vec<Arc<dyn GitRepository>>,
    grouped_paths: Vec<Vec<RelativePathBuf>>,
}

#[cfg(test)]
#[path = "tests/store/mod.rs"]
mod tests;
