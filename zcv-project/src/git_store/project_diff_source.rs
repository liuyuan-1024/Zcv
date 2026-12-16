//! 项目差异的成员协调、源文档加载和加载结果生命周期。
use super::{
    DiffFileList, GitChangeFile, GitStoreEvent, ProjectDiffKind, RevisionLoadResult, diff_file_list,
};
use crate::{BufferLoadError, Project};
use gpui::{App, Context, Entity, EntityId, EventEmitter, Subscription, Task};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use zcv_git::{FileStatus, GitRevision};
use zcv_language::LanguageBuffer;
use zcv_text::{BufferVersion, ByteOffset, Snapshot, TextRange};

const MAX_CONCURRENT_BUFFER_LOADS: usize = 16;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectDiffContent {
    Loading,
    Text(Arc<LoadedProjectDiff>),
    Unsupported,
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct LoadedProjectDiff {
    pub source: Entity<LanguageBuffer>,
    pub base_text: Option<Arc<str>>,
    pub index_text: Option<Arc<str>>,
}

type RevisionVersions = Vec<Option<(EntityId, BufferVersion)>>;

struct FileLoad {
    status: FileStatus,
    // 刷新期间保留最后一次发布的内容，本轮任务的生命周期由 state 表达。
    content: ProjectDiffContent,
    state: LoadState,
    revision_support: Vec<bool>,
    revision_versions: RevisionVersions,
    revision_subscriptions: Vec<Subscription>,
}
impl FileLoad {
    fn new(status: FileStatus) -> Self {
        Self {
            status,
            content: ProjectDiffContent::Loading,
            state: LoadState::Pending,
            revision_support: Vec::new(),
            revision_versions: Vec::new(),
            revision_subscriptions: Vec::new(),
        }
    }

    fn mark_pending_with_revisions(&mut self, support: Vec<bool>, versions: RevisionVersions) {
        self.revision_support = support;
        self.revision_versions = versions;
        self.state = LoadState::Pending;
    }
}
enum LoadState {
    Pending,
    // 切换状态会释放任务；完成回调还必须匹配当前请求，才能发布结果。
    Running { _task: Task<()>, request: Arc<()> },
    Settled,
}

struct ProjectDiffLoad {
    working: Option<Task<Result<Entity<LanguageBuffer>, BufferLoadError>>>,
    revisions: Vec<Task<RevisionLoadResult>>,
}

pub struct ProjectDiffSource {
    project: Entity<Project>,
    snapshot: DiffFileList,
    records: HashMap<PathBuf, FileLoad>,
    _subscription: Subscription,
}

pub struct ProjectDiffSourceChanged;

impl EventEmitter<ProjectDiffSourceChanged> for ProjectDiffSource {}

impl ProjectDiffSource {
    pub fn new(kind: ProjectDiffKind, project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        let store = project.read(cx).git_store();
        let snapshot = Self::read_snapshot(kind, &project, cx);
        let subscription = cx.subscribe(&store, |this, _, event, cx| match event {
            GitStoreEvent::WorktreeChanged(paths) => this.invalidate_worktree_paths(paths),
            GitStoreEvent::Repositories
            | GitStoreEvent::RepositoryDiscoveryChanged
            | GitStoreEvent::Statuses
            | GitStoreEvent::Head
            | GitStoreEvent::RevisionSupportChanged
            | GitStoreEvent::ActiveRepositoryChanged
            | GitStoreEvent::StatusRefreshFinished
                if this.is_ready(cx) =>
            {
                this.reconcile(cx);
            }
            _ => {}
        });
        let mut source = Self {
            project,
            snapshot,
            records: HashMap::new(),
            _subscription: subscription,
        };
        source.reconcile(cx);
        source
    }

    fn read_snapshot(kind: ProjectDiffKind, project: &Entity<Project>, cx: &App) -> DiffFileList {
        let store = project.read(cx).git_store();
        let store = store.read(cx);
        diff_file_list(
            kind,
            store.active_repository_workdir(),
            store
                .repositories()
                .map(|(path, state)| (path, state.ready())),
        )
    }

    pub fn snapshot(&self) -> &DiffFileList {
        &self.snapshot
    }

    fn is_ready(&self, cx: &App) -> bool {
        !self
            .project
            .read(cx)
            .git_store()
            .read(cx)
            .status_refresh_pending()
    }

    /// 任务由差异模型持有；工作区及修订文档继续由项目和 GitStore 持有。
    fn start_load(&self, file: &GitChangeFile, cx: &mut App) -> ProjectDiffLoad {
        let working = (self.snapshot.kind != ProjectDiffKind::Staged).then(|| {
            self.project.update(cx, |project, cx| {
                if self.snapshot.kind.is_deleted(file.status) && !file.path.exists() {
                    Task::ready(project.open_deleted_buffer(&file.path, cx))
                } else {
                    project.open_buffer_async(file.path.clone(), cx)
                }
            })
        });
        let store = self.project.read(cx).git_store();
        let revisions = store.update(cx, |store, cx| {
            self.snapshot
                .kind
                .revisions()
                .iter()
                .map(|revision| store.load_revision_document(*revision, &file.path, cx))
                .collect()
        });
        ProjectDiffLoad { working, revisions }
    }
    pub fn content(&self, path: &Path) -> Option<&ProjectDiffContent> {
        self.records.get(path).map(|record| &record.content)
    }
    fn reconcile(&mut self, cx: &mut Context<Self>) {
        let changed = Self::read_snapshot(self.snapshot.kind, &self.project, cx);
        if self.snapshot.repository != changed.repository {
            self.records.clear();
        }
        self.snapshot = changed;
        self.records
            .retain(|path, _| self.snapshot.files.iter().any(|file| &file.path == path));
        for file in &self.snapshot.files {
            let support = self.revision_support(&file.path, cx);
            let versions = self.revision_versions(&file.path, cx);
            let record = self
                .records
                .entry(file.path.clone())
                .or_insert_with(|| FileLoad::new(file.status));
            if record.status != file.status
                || record.revision_support != support
                || record.revision_versions != versions
                || matches!(record.content, ProjectDiffContent::Failed(_))
            {
                record.status = file.status;
                record.mark_pending_with_revisions(support, versions);
            }
        }
        cx.emit(ProjectDiffSourceChanged);
        self.load_pending_files(cx);
    }
    fn revision_versions(&self, path: &Path, cx: &App) -> RevisionVersions {
        let store = self.project.read(cx).git_store();
        revision_versions(store.read(cx), self.snapshot.kind, path, cx)
    }
    fn observe_revisions(&mut self, path: &Path, cx: &mut Context<Self>) {
        let store = self.project.read(cx).git_store();
        let documents = self
            .snapshot
            .kind
            .revisions()
            .iter()
            .filter_map(|revision| store.read(cx).revision_document(*revision, path))
            .collect::<Vec<_>>();
        let subscriptions = documents
            .iter()
            .map(|document| {
                let path = path.to_path_buf();
                cx.observe(document, move |model, _, cx| {
                    let support = model.revision_support(&path, cx);
                    let versions = model.revision_versions(&path, cx);
                    if let Some(record) = model.records.get_mut(&path)
                        && (record.revision_support != support
                            || record.revision_versions != versions)
                    {
                        record.mark_pending_with_revisions(support, versions);
                        model.load_pending_files(cx);
                    }
                })
            })
            .collect();
        self.records.get_mut(path).unwrap().revision_subscriptions = subscriptions;
    }
    fn revision_support(&self, path: &Path, cx: &App) -> Vec<bool> {
        let store = self.project.read(cx).git_store();
        revision_support(store.read(cx), self.snapshot.kind, path)
    }
    fn invalidate_worktree_paths(&mut self, paths: &[PathBuf]) {
        if self.snapshot.kind == ProjectDiffKind::Staged {
            return;
        }
        for (path, record) in &mut self.records {
            if paths.iter().any(|changed| path.starts_with(changed)) {
                record.state = LoadState::Pending;
            }
        }
    }
    fn load_pending_files(&mut self, cx: &mut Context<Self>) {
        if !self.is_ready(cx) {
            return;
        }
        let active = self
            .records
            .values()
            .filter(|record| matches!(record.state, LoadState::Running { .. }))
            .count();
        let files = self
            .snapshot
            .files
            .iter()
            .filter(|file| {
                self.records
                    .get(&file.path)
                    .is_some_and(|record| matches!(record.state, LoadState::Pending))
            })
            .take(MAX_CONCURRENT_BUFFER_LOADS.saturating_sub(active))
            .cloned()
            .collect::<Vec<_>>();
        for file in files {
            let git_store = self.project.read(cx).git_store();
            let kind = self.snapshot.kind;
            let background = cx.background_executor().clone();
            let request = Arc::new(());
            let path = file.path.clone();
            let load = self.start_load(&file, cx);
            let completion = request.clone();
            let task = cx.spawn(async move |this, cx| {
                let source_load = load.working;
                let tasks = load.revisions;
                let mut error = None;
                for task in tasks {
                    if let Err(failure) = task.await {
                        error = Some(format!("{failure:#}"));
                    }
                }
                let mut unsupported = false;
                let working = if let Some(source_load) = source_load {
                    match source_load.await {
                        Ok(source) => Some(source),
                        Err(failure) => {
                            if failure.unsupported_reason().is_some() {
                                unsupported = true;
                            } else {
                                error = Some(format!("{failure:#}"));
                            }
                            None
                        }
                    }
                } else {
                    None
                };
                let revision_support = git_store.read_with(cx, |store, _| {
                    revision_support(store, kind, &file.path)
                });
                unsupported |= revision_support.iter().any(|unsupported| *unsupported);
                let loaded_versions = git_store.read_with(cx, |store, cx| {
                    revision_versions(store, kind, &file.path, cx)
                });
                let revision_texts =
                    if error.is_none() && !unsupported && kind != ProjectDiffKind::Conflict {
                        let (base, index) = git_store.update(cx, |store, cx| {
                            let base = store
                                .revision_document(kind.base_revision(), &file.path)
                                .map(|source| source.read(cx).text_snapshot());
                            let index = (kind == ProjectDiffKind::Staged)
                                .then(|| store.revision_document(GitRevision::Index, &file.path))
                                .flatten()
                                .map(|source| source.read(cx).text_snapshot());
                            (base, index)
                        });
                        background
                            .spawn(async move {
                                let base = base.map(revision_snapshot_text);
                                let index = if kind == ProjectDiffKind::Staged {
                                    Some(
                                        index
                                            .map(revision_snapshot_text)
                                            .unwrap_or_else(|| Arc::from("")),
                                    )
                                } else {
                                    base.clone()
                                };
                                (base, index)
                            })
                            .await
                    } else {
                        (None, None)
                    };

                let _ = this.update(cx, |model, cx| {
                    if !model
                        .records
                        .get(&file.path)
                        .is_some_and(|record| matches!(&record.state, LoadState::Running { request: current, .. } if Arc::ptr_eq(current, &request)))
                    {
                        return;
                    }
                    let current_versions = git_store.read_with(cx, |store, cx| {
                        revision_versions(store, kind, &file.path, cx)
                    });
                    let current_support = model.revision_support(&file.path, cx);
                    if current_versions != loaded_versions
                        || current_support != revision_support
                    {
                        let record = model.records.get_mut(&file.path).unwrap();
                        record.mark_pending_with_revisions(current_support, current_versions);
                        model.load_pending_files(cx);
                        return;
                    }
                    let content = if let Some(error) = error {
                        ProjectDiffContent::Failed(error)
                    } else if unsupported {
                        ProjectDiffContent::Unsupported
                    } else {
                        let source = if kind == ProjectDiffKind::Staged {
                            git_store.update(cx, |store, cx| {
                                store.revision_diff_document(GitRevision::Index, &file.path, cx)
                            })
                        } else {
                            working
                        };
                        let (base_text, index_text) = revision_texts;
                        ProjectDiffContent::Text(Arc::new(LoadedProjectDiff {
                            source: source.expect("可用差异条目必须有已加载的源文档"),
                            base_text,
                            index_text,
                        }))
                    };
                    let record = model.records.get_mut(&file.path).unwrap();
                    record.state = LoadState::Settled;
                    record.revision_support = current_support;
                    record.revision_versions = loaded_versions;
                    record.content = content;
                    model.observe_revisions(&file.path, cx);
                    cx.emit(ProjectDiffSourceChanged);
                    model.load_pending_files(cx);
                });
            });
            self.records.get_mut(&path).unwrap().state = LoadState::Running {
                _task: task,
                request: completion,
            };
        }
    }
}

fn revision_snapshot_text(snapshot: Snapshot) -> Arc<str> {
    let range =
        TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).expect("修订全文范围必须有效");
    Arc::from(
        snapshot
            .slice_text(range)
            .expect("修订全文必须可读")
            .as_str(),
    )
}

fn revision_support(store: &super::GitStore, kind: ProjectDiffKind, path: &Path) -> Vec<bool> {
    kind.revisions()
        .iter()
        .map(|revision| store.revision_unsupported_reason(*revision, path).is_some())
        .collect()
}

fn revision_versions(
    store: &super::GitStore,
    kind: ProjectDiffKind,
    path: &Path,
    cx: &App,
) -> RevisionVersions {
    kind.revisions()
        .iter()
        .map(|revision| {
            store.revision_document(*revision, path).map(|source| {
                (
                    source.entity_id(),
                    source.read(cx).text_snapshot().version(),
                )
            })
        })
        .collect()
}
