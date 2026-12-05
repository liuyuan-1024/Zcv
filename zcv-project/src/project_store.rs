//! 项目级状态与服务协调。
//!
//! `Project` 管理工作区根集合、目录快照（Worktree）、文件 Buffer 生命周期和文件系统监听。
//! 窗口布局、Pane、Dock 与其他界面状态仍由 `Workspace` 管理。

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs::{self, File, OpenOptions},
    mem,
    path::{Component, Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::Context as _;
use futures::StreamExt as _;
use gpui::{
    App, AppContext, AsyncApp, Context, Entity, EntityId, EventEmitter, Subscription, Task,
    WeakEntity,
};
use zcv_fs_watch::{FsWatcher, PathEvent, PathEventKind, Watcher};
use zcv_git::{ConflictChoice, FileStatus, parse_conflict_regions, resolve_conflict};
use zcv_language::{FileHandle, LanguageBuffer, LanguageBufferEvent, LanguageRegistry};
use zcv_path::{
    AbsolutePathBuf, DisplayPath, ProjectPath, ProjectRootDisplay, ProjectRootId,
    normalize_for_comparison,
};
use zcv_settings::SettingsStore;
use zcv_text::{ByteOffset, Edit, Snapshot, TextRange, TextResult, TransactionMetadata};

use crate::{
    image_store::{ImageDocument, ImageStore},
    search::SearchQuery,
};

#[path = "autosave.rs"]
mod autosave;
#[path = "discard.rs"]
mod discard;
mod platform;

use super::{
    buffer_store::{BufferStore, load_buffer},
    git_store::{GitStatusSnapshot, GitStore},
    search::{self, SearchResults},
    text_file::{
        BufferLoadError, BufferSaveError, decode_to_string, local_file_handle, write_buffer_to,
    },
    worktree::{Worktree, WorktreeEntry, WorktreeSearchPlan, children_sorted},
};

/// 项目文件监听的合并窗口；对齐 worktree 的 FS_WATCH_LATENCY。
const FS_WATCH_LATENCY: Duration = Duration::from_millis(100);
/// 外部写入期间文件暂时不可读时，重载任务保持存活并逐步退避。
const RELOAD_RETRY_INITIAL: Duration = Duration::from_millis(100);
const RELOAD_RETRY_MAX: Duration = Duration::from_secs(2);

enum ReloadStep {
    Done,
    ReadAgain,
    WaitForFile,
}

#[derive(Clone, Copy)]
enum SaveMode {
    Manual(FileSaveConflictPolicy),
    Automatic { format: bool },
}

/// 保存时如何处理文档已知的磁盘冲突。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSaveConflictPolicy {
    Reject,
    Overwrite,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileWatcherOperation {
    Add,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileWatcherError {
    pub operation: FileWatcherOperation,
    pub path: PathBuf,
    pub error: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectEvent {
    /// 工作区新增一个项目根。
    WorktreeAdded {
        id: ProjectRootId,
        root: PathBuf,
    },
    /// 工作区移除一个项目根；移除最后一个根后进入空工作区。
    WorktreeRemoved {
        id: ProjectRootId,
        root: PathBuf,
    },
    /// 项目根被重命名：id 保持不变，持有路径状态的一方按 from → to 迁移。
    WorktreeRootChanged {
        id: ProjectRootId,
        from: PathBuf,
        to: PathBuf,
    },
    PathChanged {
        from: PathBuf,
        to: PathBuf,
    },
    PathsDeleted {
        paths: Vec<PathBuf>,
    },
    EntriesChanged,
    /// 已请求目录的扫描结束，供等待首次加载的面板完成显示投影。
    WorktreeScanCompleted,
    DirectoryScanFailed {
        path: PathBuf,
        error: String,
    },
    /// 磁盘路径可能变化；供直接搜索文件系统的消费方失效缓存。
    FileSystemChanged,
    FileWatcherError(FileWatcherError),
    AutosaveFailed {
        buffer_id: EntityId,
        path: PathBuf,
        conflict: bool,
        error: String,
    },
}

#[derive(Clone, PartialEq, Eq)]
struct FileLoadLocation {
    path: PathBuf,
    revision: u64,
}

pub struct Project {
    /// 工作区根集合（有序；首个为主根，承担展示与 git init 等单根语义）。
    /// Project 始终存在，集合可以为空（空工作区）。
    worktrees: Vec<ProjectWorktree>,
    /// 当前应用的目录扫描排除名单；新添加的 worktree 沿用同一份。
    scan_exclusions: Vec<String>,
    loading_files: Vec<Weak<RefCell<FileLoadLocation>>>,
    /// git store 属于 Project 而非 worktree，无 worktree 时以无根状态存在（仓库查询与 git job 为空操作）。
    git_store: Entity<GitStore>,
    buffer_store: BufferStore,
    image_store: ImageStore,
    fs_watcher: Arc<dyn Watcher>,
    _fs_task: Task<()>,
    external_watch_counts: HashMap<AbsolutePathBuf, usize>,
    external_document_watches: HashMap<EntityId, AbsolutePathBuf>,
    buffer_subscriptions: HashMap<EntityId, (Subscription, Subscription)>,
    image_subscriptions: HashMap<EntityId, Subscription>,
    reload_tasks: HashMap<EntityId, (u64, Task<()>)>,
    autosave_tasks: HashMap<EntityId, Task<()>>,
    disk_text_hashes: HashMap<EntityId, [u8; 32]>,
    _settings_subscription: Subscription,
    next_reload_id: u64,
    /// 应用装配层创建并注入的唯一语言注册表；项目内所有语言 Buffer 与 diff 源共享同一份，避免多处独立加载。
    language_registry: Arc<LanguageRegistry>,
    /// 项目创建阶段尚未建立工作区订阅时产生的监听错误。
    pending_file_watcher_errors: Vec<FileWatcherError>,
    /// 下一个待分配的根 id；根移除后不复用。
    next_root_id: u64,
    requested_expanded: HashSet<AbsolutePathBuf>,
    scan_generation: u64,
    scan_in_flight: bool,
    scan_task: Option<Task<()>>,
    worktree_invalidation_epoch: u64,
}

struct ProjectWorktree {
    id: ProjectRootId,
    root: AbsolutePathBuf,
    snapshot: Worktree,
    /// 注册失败时不可把同路径的外部文档监听当作根监听移除。
    watch_registered: bool,
}

impl Project {
    /// 使用默认文件监听后端创建项目。
    ///
    /// 语言注册表由应用装配层创建并显式注入，项目只持有同一份 Arc，不在内部新建。
    /// 调用前必须注册 SettingsStore；项目在构造时读取有效设置并订阅后续变化。
    pub fn new(
        roots: Vec<AbsolutePathBuf>,
        languages: Arc<LanguageRegistry>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_normalized_roots(roots, Arc::new(FsWatcher::new()), languages, cx)
    }

    /// 使用指定的文件监听后端创建项目。
    ///
    /// 项目负责监听器的生命周期和事件消费；调用方负责选择符合当前运行环境的后端。
    /// 语言注册表由应用装配层创建并显式注入，项目内的语言 Buffer 与 diff 源共享同一份。
    /// 调用前必须注册 SettingsStore；文件监听后端的注入不替代设置初始化。
    pub fn new_with_watcher(
        roots: Vec<PathBuf>,
        fs_watcher: Arc<dyn Watcher>,
        languages: Arc<LanguageRegistry>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Self> {
        let mut normalized = Vec::with_capacity(roots.len());
        let mut seen = HashSet::new();
        for root in roots {
            let root = AbsolutePathBuf::canonicalize(&root)
                .with_context(|| format!("无法规范化项目根目录：{}", root.display()))?;
            // CLI 等装配入口可能重复传入同一目录，规范化后按路径去重。
            if seen.insert(root.as_path().to_path_buf()) {
                normalized.push(root);
            }
        }
        Ok(Self::new_with_normalized_roots(
            normalized, fs_watcher, languages, cx,
        ))
    }

    fn new_with_normalized_roots(
        roots: Vec<AbsolutePathBuf>,
        fs_watcher: Arc<dyn Watcher>,
        languages: Arc<LanguageRegistry>,
        cx: &mut Context<Self>,
    ) -> Self {
        // ProjectWorktree、文件监听器和 GitStore 共用装配入口提供的绝对根路径。
        let fs_task = Self::spawn_fs_task(&fs_watcher, cx);

        let mut pending_file_watcher_errors = Vec::new();
        let scan_exclusions = SettingsStore::file_scan_exclusions(cx);
        let worktrees: Vec<_> = roots
            .into_iter()
            .enumerate()
            .map(|(index, root)| {
                let watch_registered = match fs_watcher.add(root.as_path()) {
                    Ok(()) => true,
                    Err(error) => {
                        pending_file_watcher_errors.push(FileWatcherError {
                            operation: FileWatcherOperation::Add,
                            path: root.as_path().to_path_buf(),
                            error: format!("{error:#}"),
                        });
                        false
                    }
                };
                ProjectWorktree {
                    id: ProjectRootId::new(index as u64 + 1),
                    root: root.clone(),
                    snapshot: {
                        let mut snapshot = Worktree::new(root);
                        snapshot.set_exclusions(&scan_exclusions);
                        snapshot
                    },
                    watch_registered,
                }
            })
            .collect();

        let git_store = cx.new(|cx| {
            GitStore::new(
                worktrees
                    .iter()
                    .map(|worktree| worktree.root.as_path().to_path_buf())
                    .collect(),
                Arc::clone(&languages),
                cx,
            )
        });
        if !worktrees.is_empty() {
            git_store.update(cx, |store, cx| store.schedule_scan(cx));
        }

        let mut autosave_setting = SettingsStore::autosave(cx);
        let settings_subscription = cx.observe_global::<SettingsStore>(move |project, cx| {
            let exclusions = SettingsStore::file_scan_exclusions(cx);
            if project.scan_exclusions != exclusions {
                project.set_exclusions(&exclusions);
                let expanded = project.requested_expanded.clone();
                project.request_expanded_directories(expanded, cx);
                cx.emit(ProjectEvent::EntriesChanged);
            }
            let setting = SettingsStore::autosave(cx);
            if setting != autosave_setting {
                autosave_setting = setting;
                project.update_autosave_setting(cx);
            }
        });
        let next_root_id = worktrees.len() as u64 + 1;
        Self {
            worktrees,
            scan_exclusions,
            loading_files: Vec::new(),
            git_store,
            buffer_store: BufferStore::new(Arc::clone(&languages)),
            image_store: ImageStore::new(),
            fs_watcher,
            _fs_task: fs_task,
            external_watch_counts: HashMap::new(),
            external_document_watches: HashMap::new(),
            buffer_subscriptions: HashMap::new(),
            image_subscriptions: HashMap::new(),
            reload_tasks: HashMap::new(),
            autosave_tasks: HashMap::new(),
            disk_text_hashes: HashMap::new(),
            _settings_subscription: settings_subscription,
            next_reload_id: 0,
            language_registry: languages,
            pending_file_watcher_errors,
            next_root_id,
            requested_expanded: HashSet::new(),
            scan_generation: 0,
            scan_in_flight: false,
            scan_task: None,
            worktree_invalidation_epoch: 0,
        }
    }

    /// 创建没有项目根的项目；调用前同样必须注册 SettingsStore。
    pub fn empty_with_watcher(
        languages: Arc<LanguageRegistry>,
        fs_watcher: Arc<dyn Watcher>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_normalized_roots(Vec::new(), fs_watcher, languages, cx)
    }

    fn spawn_fs_task(fs_watcher: &Arc<dyn Watcher>, cx: &mut Context<Self>) -> Task<()> {
        let mut fs_events = fs_watcher.watch(FS_WATCH_LATENCY);
        cx.spawn(|project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                while let Some(events) = fs_events.next().await {
                    let _ = project.update(&mut cx, |project, cx| {
                        project.process_fs_events(events, cx);
                    });
                }
            }
        })
    }

    /// 项目唯一的语言注册表。
    pub fn language_registry(&self) -> Arc<LanguageRegistry> {
        Arc::clone(&self.language_registry)
    }

    /// 取出项目创建期间尚未通过 ProjectEvent 投递的文件监听错误。
    pub fn take_pending_file_watcher_errors(&mut self) -> Vec<FileWatcherError> {
        mem::take(&mut self.pending_file_watcher_errors)
    }

    /// 主根：首个工作区根，供窗口标题等单根展示语义使用。
    pub fn main_root(&self) -> Option<&Path> {
        self.worktrees
            .first()
            .map(|worktree| worktree.root.as_path())
    }

    /// 全部工作区根（有序）。
    pub fn roots(&self) -> impl Iterator<Item = &Path> + '_ {
        self.worktrees
            .iter()
            .map(|worktree| worktree.root.as_path())
    }

    pub fn has_worktrees(&self) -> bool {
        !self.worktrees.is_empty()
    }

    pub fn has_multiple_roots(&self) -> bool {
        self.worktrees.len() > 1
    }

    /// 路径所属的 worktree 下标；嵌套根命中多个时取最长前缀（最内层根）。
    fn worktree_index_for_path(&self, path: &Path) -> Option<usize> {
        self.worktrees
            .iter()
            .enumerate()
            .filter(|(_, worktree)| path.starts_with(worktree.root.as_path()))
            .max_by_key(|(_, worktree)| worktree.root.as_path().as_os_str().len())
            .map(|(index, _)| index)
    }

    /// 路径所属的工作区根；供展示层做相对化，嵌套根命中多个时取最内层根。
    pub fn root_for_path(&self, path: &Path) -> Option<&Path> {
        self.worktree_index_for_path(path)
            .map(|index| self.worktrees[index].root.as_path())
    }

    /// 路径的面包屑/搜索结果显示投影；根标签由 Project 统一消歧。
    pub fn display_path_for_path(&self, path: &Path) -> Option<DisplayPath> {
        let index = self.worktree_index_for_path(path)?;
        let relative = self.worktrees[index].root.relative_path(path)?;
        Some(DisplayPath::new(self.root_display(index), relative))
    }

    /// 路径相对其所属工作区根的展示形式；路径在所有根之外时返回 None。
    pub fn relative_display_path<'p>(&self, path: &'p Path) -> Option<&'p Path> {
        self.root_for_path(path)
            .and_then(|root| path.strip_prefix(root).ok())
    }

    fn root_display(&self, index: usize) -> ProjectRootDisplay {
        let worktree = &self.worktrees[index];
        ProjectRootDisplay {
            id: worktree.id,
            label: self.root_display_label(index),
            full_path: worktree.root.clone(),
        }
    }

    /// 根标签默认使用目录名；多个根同名时取最短唯一路径后缀。
    fn root_display_label(&self, index: usize) -> Arc<str> {
        let root = self.worktrees[index].root.as_path();
        let basename = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| root.to_string_lossy().into_owned());
        let is_unique = |label: &str| {
            self.worktrees
                .iter()
                .enumerate()
                .all(|(other_index, worktree)| {
                    other_index == index
                        || worktree
                            .root
                            .as_path()
                            .file_name()
                            .is_none_or(|name| name.to_string_lossy() != label)
                })
        };
        if is_unique(&basename) {
            return Arc::from(basename);
        }

        let components = root
            .components()
            .map(|component| component.as_os_str().to_os_string())
            .collect::<Vec<_>>();
        for length in 1..=components.len() {
            let suffix = &components[components.len() - length..];
            let label = suffix
                .iter()
                .map(|component| component.to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            let unique = self
                .worktrees
                .iter()
                .enumerate()
                .all(|(other_index, worktree)| {
                    other_index == index
                        || !path_ends_with_components(worktree.root.as_path(), suffix)
                });
            if unique {
                return Arc::from(label);
            }
        }
        Arc::from(root.to_string_lossy().into_owned())
    }

    /// 路径是否位于任一工作区根下（含根自身）。
    fn is_worktree_path(&self, path: &Path) -> bool {
        self.worktrees
            .iter()
            .any(|worktree| path.starts_with(worktree.root.as_path()))
    }

    /// 添加一个项目根：注册文件监听、建立目录快照并重新发现仓库。
    ///
    /// 与现有根重复时返回错误；嵌套根允许存在，归属查询取最内层根。
    pub fn add_worktree(&mut self, root: PathBuf, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let root = AbsolutePathBuf::canonicalize(&root)
            .with_context(|| format!("无法规范化项目根目录：{}", root.display()))?;
        anyhow::ensure!(
            self.worktrees
                .iter()
                .all(|worktree| worktree.root.as_path() != root.as_path()),
            "项目已在工作区中：{}",
            root.display()
        );
        let watch_registered = match self.fs_watcher.add(root.as_path()) {
            Ok(()) => true,
            Err(error) => {
                cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                    operation: FileWatcherOperation::Add,
                    path: root.as_path().to_path_buf(),
                    error: format!("{error:#}"),
                }));
                false
            }
        };
        let mut snapshot = Worktree::new(root.clone());
        snapshot.set_exclusions(&self.scan_exclusions);
        let id = ProjectRootId::new(self.next_root_id);
        self.next_root_id += 1;
        self.worktrees.push(ProjectWorktree {
            id,
            root: root.clone(),
            snapshot,
            watch_registered,
        });
        self.cancel_worktree_scan();
        if watch_registered {
            let covered_buffers = self
                .external_document_watches
                .iter()
                .filter(|(_, parent)| parent.as_path().starts_with(root.as_path()))
                .map(|(id, _)| *id)
                .collect::<Vec<_>>();
            for id in covered_buffers {
                self.release_external_watch(id, cx);
            }
        }
        self.sync_git_roots(cx);
        self.refresh_buffer_locations(cx);
        cx.emit(ProjectEvent::WorktreeAdded {
            id,
            root: root.into_path_buf(),
        });
        Ok(())
    }

    /// 移除一个项目根：注销文件监听并重新发现仓库。
    ///
    /// 根下已打开的文档保持存活，不再被根监听覆盖，提升为外部文档监听（父目录级）。
    /// 移除最后一个根后进入空工作区。
    pub fn remove_worktree(&mut self, root: &Path, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let root = normalize_for_comparison(root)?;
        let index = self
            .worktrees
            .iter()
            .position(|worktree| worktree.root.as_path() == root.as_path())
            .ok_or_else(|| anyhow::anyhow!("项目不在工作区中：{}", root.display()))?;
        let removed = self.worktrees.remove(index);
        self.cancel_worktree_scan();
        if removed.watch_registered
            && let Err(error) = self.fs_watcher.remove(root.as_path())
        {
            cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                operation: FileWatcherOperation::Remove,
                path: root.as_path().to_path_buf(),
                error: format!("{error:#}"),
            }));
        }
        // 根移除后其下已打开的文档不再被根监听覆盖：提升为外部文档监听。
        let open_buffers = self.buffer_store.buffers_under_path(&root);
        let buffer_paths = open_buffers
            .iter()
            .filter_map(|buffer| {
                self.buffer_store
                    .path_for_buffer(buffer)
                    .map(|path| (buffer.entity_id(), path))
            })
            .collect::<Vec<_>>();
        for (id, path) in buffer_paths {
            self.watch_external_document(id, path.as_path(), cx);
        }
        let open_images = self.image_store.images_under_path(&root);
        let image_paths = open_images
            .iter()
            .map(|image| (image.entity_id(), image.read(cx).path().to_path_buf()))
            .collect::<Vec<_>>();
        for (id, path) in image_paths {
            self.watch_external_document(id, &path, cx);
        }
        self.sync_git_roots(cx);
        self.refresh_buffer_locations(cx);
        cx.emit(ProjectEvent::WorktreeRemoved {
            id: removed.id,
            root: root.into_path_buf(),
        });
        Ok(())
    }

    /// 把当前根集合同步为 GitStore 的扫描基准（worktree 增删/重命名后调用）。
    fn sync_git_roots(&self, cx: &mut Context<Self>) {
        let roots = self
            .worktrees
            .iter()
            .map(|worktree| worktree.root.clone())
            .collect::<Vec<_>>();
        self.git_store
            .update(cx, |store, cx| store.set_roots(roots, cx));
    }

    /// 更新目录扫描的排除规则（设置变化时由设置订阅方调用）；新添加的 worktree 沿用同一份名单。
    fn set_exclusions(&mut self, exclusions: &[String]) {
        if self.scan_exclusions == exclusions {
            return;
        }
        self.scan_exclusions = exclusions.to_vec();
        for worktree in &mut self.worktrees {
            worktree.snapshot.set_exclusions(exclusions);
        }
        self.cancel_worktree_scan();
    }

    fn cancel_worktree_scan(&mut self) {
        self.scan_generation += 1;
        self.scan_in_flight = false;
        self.scan_task = None;
    }

    /// 项目树提交当前展开意图；Worktree 只加载尚未缓存或已失效的目录。
    pub fn request_expanded_directories(
        &mut self,
        expanded: HashSet<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.requested_expanded = expanded;
        self.schedule_worktree_scan(cx);
    }

    pub fn expanded_directories_loaded(&self, expanded: &HashSet<AbsolutePathBuf>) -> bool {
        self.worktrees
            .iter()
            .all(|worktree| worktree.snapshot.expanded_directories_loaded(expanded))
    }

    fn schedule_worktree_scan(&mut self, cx: &mut Context<Self>) {
        if self.scan_in_flight {
            return;
        }
        let plans = self
            .worktrees
            .iter()
            .filter_map(|worktree| {
                let directories = worktree
                    .snapshot
                    .directories_to_scan(&self.requested_expanded);
                (!directories.is_empty()).then(|| {
                    (
                        worktree.id,
                        worktree.root.clone(),
                        worktree.snapshot.filter(),
                        directories,
                    )
                })
            })
            .collect::<Vec<_>>();
        if plans.is_empty() {
            return;
        }
        self.scan_in_flight = true;
        self.scan_generation += 1;
        let generation = self.scan_generation;
        let invalidation_epoch = self.worktree_invalidation_epoch;
        self.scan_task = Some(cx.spawn(
            move |project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
                let mut cx = asynccx.clone();
                async move {
                    let scans = cx
                        .background_executor()
                        .spawn(async move {
                            plans
                                .into_iter()
                                .flat_map(|(id, root, filter, directories)| {
                                    directories
                                        .into_iter()
                                        .map(move |directory| {
                                            let entries = children_sorted(
                                                directory.as_path(),
                                                root.as_path(),
                                                &filter,
                                            );
                                            (id, directory, entries)
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .collect::<Vec<_>>()
                        })
                        .await;
                    let _ = project.update(&mut cx, |project, cx| {
                        if generation != project.scan_generation {
                            return;
                        }
                        project.scan_in_flight = false;
                        let rescan = invalidation_epoch != project.worktree_invalidation_epoch;
                        let mut changed = false;
                        let mut existing_changed = false;
                        for (id, directory, entries) in scans {
                            if let Some(worktree) =
                                project.worktrees.iter_mut().find(|tree| tree.id == id)
                            {
                                let entries = match entries {
                                    Ok(entries) => entries,
                                    Err(error) => {
                                        worktree.snapshot.scan_failed(directory.clone());
                                        cx.emit(ProjectEvent::DirectoryScanFailed {
                                            path: directory.into_path_buf(),
                                            error: error.to_string(),
                                        });
                                        continue;
                                    }
                                };
                                let (entry_changed, prior_changed) =
                                    worktree.snapshot.apply_scan(directory.clone(), entries);
                                if rescan {
                                    worktree.snapshot.mark_scanned_directory_dirty(directory);
                                }
                                changed |= entry_changed;
                                existing_changed |= prior_changed;
                            }
                        }
                        if changed {
                            if existing_changed {
                                project
                                    .git_store
                                    .update(cx, |store, cx| store.schedule_scan(cx));
                            }
                            cx.emit(ProjectEvent::EntriesChanged);
                        } else {
                            cx.emit(ProjectEvent::WorktreeScanCompleted);
                        }
                        project.schedule_worktree_scan(cx);
                    });
                }
            },
        ));
    }

    fn invalidate_worktree_paths(&mut self, paths: &[(&Path, bool)], cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.loading_files.retain(|load| {
            let Some(location) = load.upgrade() else {
                return false;
            };
            let mut location = location.borrow_mut();
            if paths.iter().any(|(path, recursive)| {
                location.path == *path || (*recursive && location.path.starts_with(path))
            }) {
                location.revision += 1;
            }
            true
        });
        for &(path, recursive) in paths {
            for worktree in &mut self.worktrees {
                if path.starts_with(worktree.root.as_path()) {
                    worktree.snapshot.invalidate(path, recursive);
                }
            }
        }
        self.worktree_invalidation_epoch += 1;
        self.schedule_worktree_scan(cx);
        cx.emit(ProjectEvent::FileSystemChanged);
    }

    /// 从 Worktree 条目快照收集当前可见行，并同帧派生每行的 Git 状态。
    ///
    /// 条目快照与状态查询在同一个后台任务内合并，返回可直接渲染的完整行集，避免行模型先落地、状态再异步回填造成「无状态中间帧」。
    /// 忽略状态也随这次派生一并确定，不再作为单独的渲染期查询。
    pub fn collect_visible_rows(
        &self,
        expanded: HashSet<AbsolutePathBuf>,
        cx: &App,
    ) -> Task<Vec<(WorktreeEntry, Option<FileStatus>)>> {
        if self.worktrees.is_empty() {
            // 空工作区：直接返回空结果。
            return cx
                .background_executor()
                .spawn(async { Vec::<(WorktreeEntry, Option<FileStatus>)>::new() });
        }
        let entries = self
            .worktrees
            .iter()
            .flat_map(|worktree| worktree.snapshot.visible_entries(&expanded))
            .collect::<Vec<_>>();
        // 在 UI 线程捕获不可变状态快照，后台任务只读；GitStore 仍是状态的唯一所有者。
        let snapshot: Arc<GitStatusSnapshot> = self.git_store.read(cx).status_snapshot();
        cx.background_executor().spawn(async move {
            let mut entries = entries;
            let rows = entries
                .iter()
                .map(|entry| (entry.path.clone(), entry.is_dir))
                .collect::<Vec<_>>();
            let statuses = snapshot.statuses_for_rows(&rows);
            // 忽略标志写在条目上，状态色则单独投影。
            for entry in &mut entries {
                entry.is_ignored = statuses
                    .get(&entry.path)
                    .is_some_and(|status| status.is_ignored());
            }
            entries
                .into_iter()
                .map(|entry| {
                    let status = statuses.get(&entry.path).copied();
                    (entry, status)
                })
                .collect()
        })
    }

    /// 后台批量查询可见行的 Git 状态（Git 事件驱动，不重扫目录）。
    ///
    /// `rows` 为 (路径, 是否目录) 对：目录行取聚合状态，文件行取精确状态。
    pub fn git_statuses_for_rows(
        &self,
        rows: Vec<(AbsolutePathBuf, bool)>,
        cx: &App,
    ) -> Task<HashMap<AbsolutePathBuf, FileStatus>> {
        let snapshot: Arc<GitStatusSnapshot> = self.git_store.read(cx).status_snapshot();
        cx.background_executor()
            .spawn(async move { snapshot.statuses_for_rows(&rows) })
    }

    pub fn git_store(&self) -> Entity<GitStore> {
        self.git_store.clone()
    }

    /// 仅在有工作区根时返回 git store（空工作区不做 git 操作）。
    pub fn try_git_store(&self) -> Option<Entity<GitStore>> {
        self.has_worktrees().then_some(self.git_store.clone())
    }

    pub fn open_buffer(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<Entity<LanguageBuffer>, BufferLoadError> {
        let buffer = self.buffer_store.open_buffer(path, cx)?;
        self.subscribe_to_buffer(&buffer, true, cx);
        Ok(buffer)
    }

    /// 在后台检查磁盘内容并读取文件，在 Project 的文档索引中安装或复用源文档。
    /// 即使文档已打开，也要确认当前文件仍能作为文本参与组合文档。
    pub fn open_buffer_async(
        &mut self,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Task<Result<Entity<LanguageBuffer>, BufferLoadError>> {
        let path = match normalize_for_comparison(&path) {
            Ok(path) => path.into_path_buf(),
            Err(error) => return Task::ready(Err(BufferLoadError::Io(error))),
        };
        let location = Rc::new(RefCell::new(FileLoadLocation { path, revision: 0 }));
        self.loading_files.retain(|load| load.strong_count() > 0);
        self.loading_files.push(Rc::downgrade(&location));
        cx.spawn(async move |this, cx| {
            loop {
                let requested = location.borrow().clone();
                let read_path = requested.path.clone();
                let loaded = cx
                    .background_executor()
                    .spawn(async move { load_buffer(&read_path) })
                    .await;
                let result: Result<Option<Entity<LanguageBuffer>>, BufferLoadError> = this
                    .update(cx, |project, cx| {
                        if *location.borrow() != requested {
                            return Ok(None);
                        }
                        let buffer = project.buffer_store.install_loaded_buffer(
                            &requested.path,
                            loaded?,
                            cx,
                        )?;
                        project.subscribe_to_buffer(&buffer, true, cx);
                        Ok(Some(buffer))
                    })
                    .map_err(|_| {
                        BufferLoadError::Io(std::io::Error::other("文件加载期间项目已关闭"))
                    })?;
                if let Some(buffer) = result? {
                    return Ok(buffer);
                }
            }
        })
    }

    /// 解决工作区文件中的一个 Git 冲突，并把结果保存回文件。
    ///
    /// 冲突解析属于项目工作区事务：
    /// 调用方只提交路径、冲突序号和选择，Buffer 编辑、落盘及 Git 状态刷新由 Project 统一完成。
    pub fn resolve_conflict(
        &mut self,
        path: &Path,
        conflict_index: usize,
        choice: ConflictChoice,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let language_buffer = self.open_buffer(path, cx)?;
        let snapshot = language_buffer.read(cx).text_snapshot();
        let text_range = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes())?;
        let text = snapshot.slice_text(text_range)?.to_string();
        let regions = parse_conflict_regions(&text);
        let region = regions
            .get(conflict_index)
            .ok_or_else(|| anyhow::anyhow!("冲突序号无效：{conflict_index}"))?;
        let resolved = resolve_conflict(&text, region, choice);
        let full_range = TextRange::new(ByteOffset::ZERO, ByteOffset::new(text.len()))?;
        language_buffer.update(cx, |language_buffer, cx| {
            language_buffer.edit(
                [Edit::replace(full_range, resolved)],
                TransactionMetadata::default(),
                cx,
            )
        })?;
        self.save_file_buffers(
            vec![(language_buffer, path.to_path_buf())],
            FileSaveConflictPolicy::Reject,
            cx,
        )?;
        Ok(())
    }

    /// 为 Git 删除状态打开空的工作区侧文档。
    ///
    /// 该入口只负责文件 Buffer 生命周期；
    /// HEAD 文本和 hunk 仍由 GitStore 持有。
    pub fn open_deleted_buffer(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<Entity<LanguageBuffer>, BufferLoadError> {
        let buffer = self.buffer_store.open_deleted_buffer(path, cx)?;
        self.subscribe_to_buffer(&buffer, false, cx);
        Ok(buffer)
    }

    /// 打开图片文件文档；同一路径复用仍然存活的文档实体。
    ///
    /// 图片和文本一样由 `Project` 拥有文档生命周期：
    /// 这里只负责取用并登记监听，内容加载与重载由 `ImageDocument` 承担。
    pub fn open_image(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Entity<ImageDocument>> {
        let image = self.image_store.open_image(path, cx)?;
        self.subscribe_to_image(&image, cx);
        Ok(image)
    }

    /// 通知一批图片文档核对磁盘并重载已变化的内容。
    ///
    /// 文件监听是变化提示而不是内容本身：文档自己比较磁盘状态，未变化时不做任何工作。
    pub fn reload_images(&self, images: Vec<Entity<ImageDocument>>, cx: &mut Context<Self>) {
        for image in images {
            image.update(cx, |image, cx| image.file_changed_on_disk(cx));
        }
    }

    fn subscribe_to_image(&mut self, image: &Entity<ImageDocument>, cx: &mut Context<Self>) {
        let id = image.entity_id();
        let path = image.read(cx).path().to_path_buf();
        self.watch_external_document(id, &path, cx);
        if self.image_subscriptions.contains_key(&id) {
            return;
        }
        let release = cx.observe_release(image, move |project, _, cx| {
            project.release_external_watch(id, cx);
            project.image_store.release_image(id);
            project.image_subscriptions.remove(&id);
        });
        self.image_subscriptions.insert(id, release);
    }

    fn subscribe_to_buffer(
        &mut self,
        buffer: &Entity<LanguageBuffer>,
        on_disk: bool,
        cx: &mut Context<Self>,
    ) {
        let id = buffer.entity_id();
        let file = buffer
            .read(cx)
            .file()
            .expect("项目文件 Buffer 必须有关联文件");
        let file = self.file_with_project_location(file);
        buffer.update(cx, |buffer, cx| buffer.file_updated(file, cx));
        if let Some(path) = self.buffer_store.path_for_buffer(buffer) {
            self.watch_external_document(id, path.as_path(), cx);
        }
        if self.buffer_subscriptions.contains_key(&id) {
            return;
        }
        if on_disk {
            self.remember_disk_text(id, &buffer.read(cx).text_snapshot());
        }
        let subscription = cx.subscribe(buffer, |project, buffer, event, cx| {
            if *event == LanguageBufferEvent::TextChanged {
                project.schedule_autosave(&buffer, cx);
            }
            if *event == LanguageBufferEvent::ReloadNeeded
                && let Some(path) = project.buffer_store.path_for_buffer(&buffer)
            {
                project.schedule_buffer_reload(path, buffer.clone(), cx);
            }
        });
        let release = cx.observe_release(buffer, move |project, _, cx| {
            project.release_external_watch(id, cx);
            project.buffer_store.release_buffer(id);
            project.buffer_subscriptions.remove(&id);
            project.reload_tasks.remove(&id);
            project.autosave_tasks.remove(&id);
            project.disk_text_hashes.remove(&id);
        });
        self.buffer_subscriptions
            .insert(id, (subscription, release));
    }

    /// 为一个不在工作区根覆盖范围内的存活文档注册父目录监听。
    ///
    /// 缓冲区与图片文档共用同一套外部监听引用计数：同一父目录只注册一次，最后一个文档释放时才撤销。
    fn watch_external_document(&mut self, id: EntityId, path: &Path, cx: &mut Context<Self>) {
        if self.external_document_watches.contains_key(&id) {
            return;
        }
        if self.is_worktree_path(path) {
            return;
        }
        let Some(parent) = path.parent() else {
            return;
        };
        let Ok(parent) = AbsolutePathBuf::new(parent.to_path_buf()) else {
            return;
        };
        if !self.external_watch_counts.contains_key(&parent)
            && let Err(error) = self.fs_watcher.add(parent.as_path())
        {
            cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                operation: FileWatcherOperation::Add,
                path: parent.as_path().to_path_buf(),
                error: format!("{error:#}"),
            }));
            return;
        }
        *self
            .external_watch_counts
            .entry(parent.clone())
            .or_default() += 1;
        self.external_document_watches.insert(id, parent);
    }

    fn release_external_watch(&mut self, id: EntityId, cx: &mut Context<Self>) {
        let Some(parent) = self.external_document_watches.remove(&id) else {
            return;
        };
        let count = self
            .external_watch_counts
            .get_mut(&parent)
            .expect("外部文档的目录监听引用计数必须存在");
        *count -= 1;
        if *count == 0 {
            self.external_watch_counts.remove(&parent);
            // 新根可能复用原外部目录的同一后端注册，此时只交出外部文档的所有权。
            let root_owns_watch = self.worktrees.iter().any(|worktree| {
                worktree.watch_registered && worktree.root.as_path() == parent.as_path()
            });
            if !root_owns_watch && let Err(error) = self.fs_watcher.remove(parent.as_path()) {
                cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                    operation: FileWatcherOperation::Remove,
                    path: parent.as_path().to_path_buf(),
                    error: format!("{error:#}"),
                }));
            }
        }
    }

    fn schedule_buffer_reload(
        &mut self,
        path: AbsolutePathBuf,
        buffer: Entity<LanguageBuffer>,
        cx: &mut Context<Self>,
    ) {
        let id = buffer.entity_id();
        let weak_buffer = buffer.downgrade();
        self.next_reload_id += 1;
        let reload_id = self.next_reload_id;
        let task = cx.spawn(move |project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                let mut retry_delay = RELOAD_RETRY_INITIAL;
                loop {
                    let Ok(Some(version)) = project.update(&mut cx, |project, cx| {
                        let buffer = weak_buffer.upgrade()?;
                        if project.buffer_store.path_for_buffer(&buffer).as_ref() != Some(&path) {
                            return None;
                        }
                        let version = buffer.read(cx).version();
                        Some(version)
                    }) else {
                        break;
                    };

                    let load_path = path.clone();
                    let loaded = cx
                        .background_executor()
                        .spawn(async move {
                            let file = File::open(load_path.as_path())?;
                            let text = decode_to_string(file)?;
                            let file = local_file_handle(load_path.into_path_buf())?;
                            Ok::<_, BufferLoadError>((text, file))
                        })
                        .await;
                    let Ok(step) = project.update(&mut cx, |project, cx| {
                        let Some(buffer) = weak_buffer.upgrade() else {
                            return ReloadStep::Done;
                        };
                        if project.buffer_store.path_for_buffer(&buffer).as_ref() != Some(&path) {
                            return ReloadStep::Done;
                        }
                        let loaded = loaded
                            .map(|(text, file)| (text, project.file_with_project_location(file)));
                        let mut reloaded = false;
                        let step = buffer.update(cx, |buffer, cx| {
                            if buffer.is_dirty() {
                                buffer.file_changed_on_disk(cx);
                                return ReloadStep::Done;
                            }
                            if buffer.version() != version {
                                return ReloadStep::ReadAgain;
                            }
                            match loaded {
                                Ok((text, file)) => {
                                    reloaded = buffer.replace_text(text, cx).is_ok();
                                    if reloaded {
                                        buffer.file_updated(file, cx);
                                    }
                                    ReloadStep::Done
                                }
                                Err(BufferLoadError::Io(_)) => ReloadStep::WaitForFile,
                                Err(_) => ReloadStep::Done,
                            }
                        });
                        if reloaded {
                            project.remember_disk_text(id, &buffer.read(cx).text_snapshot());
                        }
                        step
                    }) else {
                        break;
                    };
                    match step {
                        ReloadStep::Done => break,
                        ReloadStep::ReadAgain => continue,
                        ReloadStep::WaitForFile => {
                            cx.background_executor().timer(retry_delay).await;
                            retry_delay = (retry_delay * 2).min(RELOAD_RETRY_MAX);
                        }
                    }
                }
                let _ = project.update(&mut cx, |project, _| {
                    if project
                        .reload_tasks
                        .get(&id)
                        .is_some_and(|(current_id, _)| *current_id == reload_id)
                        && let Some((_, task)) = project.reload_tasks.remove(&id)
                    {
                        task.detach();
                    }
                });
            }
        });
        self.reload_tasks.insert(id, (reload_id, task));
    }

    /// 为单个根构造搜索计划：根 id、显示标签和嵌套根排除集合在同一处确定。
    fn search_plan_for(&self, index: usize) -> WorktreeSearchPlan {
        let worktree = &self.worktrees[index];
        let nested_roots = self
            .worktrees
            .iter()
            .enumerate()
            .filter(|(other_index, other)| {
                *other_index != index
                    && other.root.as_path() != worktree.root.as_path()
                    && other.root.as_path().starts_with(worktree.root.as_path())
            })
            .map(|(_, other)| other.root.clone())
            .collect();
        WorktreeSearchPlan::new(
            worktree.id,
            worktree.root.clone(),
            self.root_display(index),
            worktree.snapshot.filter(),
            nested_roots,
        )
    }

    /// 搜索计划按稳定根 id 升序；不依赖 worktrees 的存储顺序。
    fn search_plans(&self) -> Vec<WorktreeSearchPlan> {
        let mut plans = (0..self.worktrees.len())
            .map(|index| self.search_plan_for(index))
            .collect::<Vec<_>>();
        plans.sort_by_key(|plan| plan.root_id);
        plans
    }

    /// 在后台逐文件扫描 worktree 并匹配文本。
    ///
    /// 未打开文件只经唯一文件解码入口读取只读文本视图，搜索不登记权威文档；
    /// 权威文档由调用方按命中路径 `open_buffer` 打开并复用。
    /// 结果经流式通道产出，由 UI 线程按批装配进 MultiBuffer。
    pub fn search(&mut self, query: SearchQuery, cx: &mut Context<Self>) -> SearchResults {
        if self.worktrees.is_empty() {
            return SearchResults::empty();
        }
        let plans = self.search_plans();
        let opened_snapshots = self.buffer_store.opened_snapshots(cx);
        let background_executor = cx.background_executor().clone();
        let language_registry = Arc::clone(&self.language_registry);
        let (tx, rx) = async_channel::bounded(8);
        let task = cx.background_executor().spawn(async move {
            // 逐根顺序搜索：结果按稳定根 id 递增流式产出，跨根追加顺序与 PathKey 一致。
            for plan in plans {
                let _ = search::search_worktree(
                    plan,
                    opened_snapshots.clone(),
                    query.clone(),
                    Arc::clone(&language_registry),
                    tx.clone(),
                    background_executor.clone(),
                )
                .await;
            }
        });
        SearchResults { task, rx }
    }

    /// 后台列出可供项目文件快速打开的路径，与项目内容搜索使用同一候选集。
    pub fn searchable_file_paths(&self, cx: &App) -> Task<Vec<PathBuf>> {
        if self.worktrees.is_empty() {
            return Task::ready(Vec::new());
        }
        let plans = self.search_plans();
        cx.background_executor().spawn(async move {
            let mut paths = Vec::new();
            for plan in &plans {
                paths.extend(
                    search::searchable_file_paths(plan)
                        .into_iter()
                        .map(AbsolutePathBuf::into_path_buf),
                );
            }
            paths
        })
    }

    /// 保存真实源文件的 Buffer；组合投影不会参与落盘。
    pub fn save_file_buffers(
        &mut self,
        buffers: Vec<(Entity<LanguageBuffer>, PathBuf)>,
        conflict_policy: FileSaveConflictPolicy,
        cx: &mut Context<Self>,
    ) -> Result<(), BufferSaveError> {
        self.save_file_buffers_with_mode(buffers, SaveMode::Manual(conflict_policy), cx)
    }

    fn save_file_buffers_with_mode(
        &mut self,
        buffers: Vec<(Entity<LanguageBuffer>, PathBuf)>,
        mode: SaveMode,
        cx: &mut Context<Self>,
    ) -> Result<(), BufferSaveError> {
        let started = Instant::now();
        let count = buffers.len();
        let result: Result<(), BufferSaveError> = (|| {
            if !matches!(mode, SaveMode::Manual(FileSaveConflictPolicy::Overwrite))
                && let Some((_, path)) = buffers
                    .iter()
                    .find(|(buffer, _)| buffer.read(cx).has_disk_conflict())
            {
                return Err(BufferSaveError::Conflict(path.clone()));
            }
            let mut saved_paths = Vec::with_capacity(buffers.len());
            let mut resolved_conflict_paths: Vec<AbsolutePathBuf> = Vec::new();
            for (language_buffer, path) in buffers {
                let file = match mode {
                    SaveMode::Automatic { .. } => {
                        Some(self.open_autosave_target(&language_buffer, &path, cx)?)
                    }
                    SaveMode::Manual(_) => None,
                };
                if !matches!(mode, SaveMode::Automatic { format: false }) {
                    language_buffer.update(cx, format_buffer_for_save)?;
                }
                let snapshot = language_buffer.read(cx).text_snapshot();
                let is_unmerged = self
                    .git_store
                    .read(cx)
                    .status_for_path(&path)
                    .is_some_and(|entry| entry.status == FileStatus::Unmerged);
                if is_unmerged {
                    let range = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes())
                        .expect("文本快照的全文范围必须有效");
                    let text = snapshot
                        .slice_text(range)
                        .expect("文本快照必须可切片")
                        .to_string();
                    if parse_conflict_regions(&text).is_empty() {
                        resolved_conflict_paths.push(
                            AbsolutePathBuf::canonicalize(&path)
                                .expect("已保存的冲突路径必须是绝对路径"),
                        );
                    }
                }
                let saved_version = snapshot.version();
                match file {
                    Some(mut file) => write_snapshot_to_file(&snapshot, &mut file)?,
                    None => write_buffer_to_path(&snapshot, &path)?,
                }
                let file = local_file_handle(path.clone())?;
                let file = self.file_with_project_location(file);
                self.remember_disk_text(language_buffer.entity_id(), &snapshot);
                self.autosave_tasks.remove(&language_buffer.entity_id());
                language_buffer.update(cx, |language_buffer, cx| {
                    language_buffer.file_updated(file, cx);
                    language_buffer.did_save(saved_version, cx);
                });
                saved_paths.push(path);
            }
            // 保存成功后立即刷新 git 状态（快路径，不等 fs 事件；
            // fs 事件晚到会被 job 去重吸收）。
            if !saved_paths.is_empty() {
                self.git_store.update(cx, |store, cx| {
                    store.refresh_statuses_for_paths(&saved_paths, cx);
                    if !resolved_conflict_paths.is_empty() {
                        store.resolve_conflicts(resolved_conflict_paths, cx);
                    }
                });
            }
            Ok(())
        })();
        if result.is_err() {
            log::error!("event=保存文档失败 count={count}");
        }
        log::debug!(
            "event=保存文档完成 count={count} success={} elapsed_us={}",
            result.is_ok(),
            started.elapsed().as_micros()
        );
        result
    }

    /// 用户选择磁盘版本后，后台读取冲突文件，并在文档版本未变化时整体替换源文本。
    pub fn reload_conflicted_file_buffers(
        &mut self,
        buffers: Vec<(Entity<LanguageBuffer>, PathBuf)>,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let sources = buffers
            .into_iter()
            .map(|(buffer, path)| {
                let version = buffer.read(cx).version();
                (buffer, path, version)
            })
            .collect::<Vec<_>>();
        let paths = sources
            .iter()
            .map(|(_, path, _)| path.clone())
            .collect::<Vec<_>>();
        let read_task = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .map(|path| {
                    let file = File::open(&path)
                        .with_context(|| format!("无法读取磁盘文件：{}", path.display()))?;
                    decode_to_string(file)
                        .with_context(|| format!("无法解码磁盘文件：{}", path.display()))
                })
                .collect::<anyhow::Result<Vec<_>>>()
        });
        cx.spawn(move |this: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                let texts = read_task.await?;
                this.update(&mut cx, |project, cx| {
                    for (buffer, path, version) in &sources {
                        let indexed_path = normalize_for_comparison(path)?;
                        anyhow::ensure!(
                            project.buffer_store.path_for_buffer(buffer).as_ref()
                                == Some(&indexed_path)
                                && buffer.read(cx).version() == *version
                                && buffer.read(cx).has_disk_conflict(),
                            "还原期间文档已变化：{}",
                            path.display()
                        );
                    }
                    for ((buffer, _, _), text) in sources.into_iter().zip(texts) {
                        buffer.update(cx, |buffer, cx| buffer.replace_text(text, cx))?;
                        project.remember_disk_text(
                            buffer.entity_id(),
                            &buffer.read(cx).text_snapshot(),
                        );
                    }
                    Ok(())
                })?
            }
        })
    }

    fn file_with_project_location(&self, file: FileHandle) -> FileHandle {
        let location = self.worktree_index_for_path(file.path()).map(|index| {
            let worktree = &self.worktrees[index];
            let relative = worktree
                .root
                .relative_path(file.path())
                .expect("项目文件必须位于所属根下");
            (
                ProjectPath::new(worktree.id, relative.clone()),
                DisplayPath::new(self.root_display(index), relative),
            )
        });
        file.with_project_location(location)
    }

    fn refresh_buffer_locations(&self, cx: &mut Context<Self>) {
        for (buffer, _) in self.buffer_store.opened_file_buffers() {
            let file = buffer.read(cx).file().expect("文件索引必须关联文件");
            let file = self.file_with_project_location(file);
            buffer.update(cx, |buffer, cx| buffer.file_updated(file, cx));
        }
    }

    fn relocate_documents(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        self.loading_files.retain(|load| {
            if let Some(location) = load.upgrade() {
                let mut location = location.borrow_mut();
                let path = crate::translate_path(&location.path, from, to);
                if path != location.path {
                    location.path = path;
                    location.revision += 1;
                }
                true
            } else {
                false
            }
        });
        let buffers = self.buffer_store.relocate(from, to);
        let images = self.image_store.relocate(from, to);
        for (buffer, target) in &buffers {
            let file = buffer
                .read(cx)
                .file()
                .expect("文件索引中的文档必须关联文件")
                .relocated(target.clone());
            let file = self.file_with_project_location(file);
            buffer.update(cx, |buffer, cx| buffer.file_updated(file, cx));
        }
        for (image, target) in &images {
            let file = image.read(cx).file().relocated(target.clone());
            let file = self.file_with_project_location(file);
            image.update(cx, |image, cx| image.file_updated(file, cx));
        }
        for (buffer, _) in buffers {
            let id = buffer.entity_id();
            let path = buffer.read(cx).file_path().expect("文件文档必须有路径");
            self.release_external_watch(id, cx);
            self.watch_external_document(id, &path, cx);
            if self.reload_tasks.remove(&id).is_some() {
                self.schedule_buffer_reload(
                    AbsolutePathBuf::new(path).expect("文档路径必须为绝对路径"),
                    buffer,
                    cx,
                );
            }
        }
        for (image, _) in images {
            let id = image.entity_id();
            let path = image.read(cx).path().to_path_buf();
            self.release_external_watch(id, cx);
            self.watch_external_document(id, &path, cx);
        }
    }

    /// 在同一父目录内重命名文件或目录，并迁移项目持有的路径状态。
    pub fn rename_path(
        &mut self,
        from: &Path,
        to: &Path,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let from = normalize_for_comparison(from)?;
        let to = normalize_for_comparison(to)?;
        anyhow::ensure!(from != to, "新旧路径不能相同");
        anyhow::ensure!(from.parent() == to.parent(), "重命名不能移动条目");
        let index = self
            .worktree_index_for_path(&from)
            .ok_or_else(|| anyhow::anyhow!("条目不在当前工作区中"))?;
        let indexed_from = AbsolutePathBuf::canonicalize(&from)?;
        if to.exists() {
            anyhow::ensure!(
                AbsolutePathBuf::canonicalize(&to)?.as_path() == indexed_from.as_path(),
                "目标已存在：{}",
                to.display()
            );
        }
        let indexed_to = indexed_from
            .parent()
            .and_then(|parent| to.file_name().map(|name| parent.join(name)))
            .ok_or_else(|| anyhow::anyhow!("无法确定重命名目标路径"))?;
        self.buffer_store
            .validate_relocation(indexed_from.as_path(), &indexed_to)?;
        self.image_store
            .validate_relocation(indexed_from.as_path(), &indexed_to)?;
        fs::rename(&from, &to)?;
        let root_change = if from.as_path() == self.worktrees[index].root.as_path() {
            let new_root = AbsolutePathBuf::canonicalize(&to)?;
            if let Err(error) = self.fs_watcher.add(&to) {
                cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                    operation: FileWatcherOperation::Add,
                    path: to.as_path().to_path_buf(),
                    error: format!("{error:#}"),
                }));
            }
            if let Err(error) = self.fs_watcher.remove(&from) {
                cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                    operation: FileWatcherOperation::Remove,
                    path: from.as_path().to_path_buf(),
                    error: format!("{error:#}"),
                }));
            }
            let worktree = &mut self.worktrees[index];
            let id = worktree.id;
            worktree.root = new_root.clone();
            worktree.snapshot.set_root(new_root.clone());
            self.cancel_worktree_scan();
            // 根路径变化后 GitStore 的扫描基准与路径归属同步更新。
            self.sync_git_roots(cx);
            Some(ProjectEvent::WorktreeRootChanged {
                id,
                from: from.as_path().to_path_buf(),
                to: new_root.as_path().to_path_buf(),
            })
        } else {
            self.invalidate_worktree_paths(&[(&from, true), (&to, true)], cx);
            None
        };
        self.relocate_documents(indexed_from.as_path(), &indexed_to, cx);
        self.refresh_buffer_locations(cx);
        cx.emit(ProjectEvent::PathChanged {
            from: from.into_path_buf(),
            to: to.into_path_buf(),
        });
        if let Some(event) = root_change {
            cx.emit(event);
        }
        Ok(())
    }

    /// 在项目内新建一个空文件或目录，并补齐缺失的父目录。
    pub fn create_path(
        &mut self,
        path: &Path,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let path = normalize_for_comparison(path)?;
        let root = self
            .root_for_path(&path)
            .ok_or_else(|| anyhow::anyhow!("条目不在当前工作区中"))?;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| anyhow::anyhow!("条目不在当前工作区中"))?;
        anyhow::ensure!(
            relative
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
            "条目路径不安全：{}",
            path.display()
        );
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("条目没有父目录"))?;
        anyhow::ensure!(!path.exists(), "目标已存在：{}", path.display());

        fs::create_dir_all(parent)?;
        if is_dir {
            fs::create_dir(&path)?;
        } else {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
        }
        self.invalidate_worktree_paths(&[(&path, false)], cx);
        Ok(())
    }

    /// 将文件或目录交给系统回收站。
    ///
    /// 同步完成路径校验后返回驱动任务：回收站调用在后台线程执行，避免 Shell 的模态消息循环
    /// 在 UI 线程重入 gpui 导致崩溃（与 `copy_path` 的边界一致）。是否真正回收、回收站已满时
    /// 如何处置，全部交给系统决定；成功后由 Worktree 核对受影响目录。
    pub fn trash_path(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Task<anyhow::Result<()>>> {
        let path = normalize_for_comparison(path)?;
        anyhow::ensure!(
            self.is_worktree_path(path.as_path()),
            "条目不在当前工作区中：{}",
            path.display()
        );
        anyhow::ensure!(
            self.worktrees
                .iter()
                .all(|worktree| worktree.root.as_path() != path.as_path()),
            "不能删除项目根目录"
        );
        let path = path.as_path().to_path_buf();
        Ok(
            cx.spawn(move |project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
                let mut cx = asynccx.clone();
                async move {
                    let target = path.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move { platform::recycle(&target) })
                        .await;
                    match result {
                        Ok(()) => {
                            let _ = project.update(&mut cx, |project, cx| {
                                project.invalidate_worktree_paths(&[(&path, true)], cx);
                                cx.emit(ProjectEvent::PathsDeleted {
                                    paths: vec![path.clone()],
                                });
                            });
                            Ok(())
                        }
                        Err(error) => Err(error),
                    }
                }
            }),
        )
    }

    /// 在工作区内移动文件或目录到新位置（可跨目录、跨项目根），并迁移项目持有的路径状态。
    ///
    /// 与 `rename_path` 的区别：不要求同父目录；`overwrite` 为真时允许替换已存在的目标。
    pub fn move_path(
        &mut self,
        from: &Path,
        to: &Path,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let from = normalize_for_comparison(from)?;
        let to = normalize_for_comparison(to)?;
        anyhow::ensure!(from != to, "新旧路径不能相同");
        anyhow::ensure!(
            self.is_worktree_path(from.as_path()),
            "条目不在当前工作区中"
        );
        anyhow::ensure!(
            self.worktrees
                .iter()
                .all(|worktree| worktree.root.as_path() != from.as_path()),
            "不能移动项目根目录"
        );
        anyhow::ensure!(self.is_worktree_path(to.as_path()), "目标不在当前工作区中");
        anyhow::ensure!(!to.starts_with(&from), "不能把条目移动到自身内部");
        // 对称守卫：目标是源的祖先目录时，覆盖路径的「先删目标」会把源一起递归删掉。
        anyhow::ensure!(
            !from.starts_with(&to),
            "不能把条目移动到自身的祖先目录：{}",
            to.display()
        );
        if to.exists() {
            anyhow::ensure!(overwrite, "目标已存在：{}", to.display());
        }
        let indexed_from = AbsolutePathBuf::canonicalize(&from)?.into_path_buf();
        let parent = to
            .parent()
            .ok_or_else(|| anyhow::anyhow!("无法确定移动目标路径"))?;
        let name = to
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("无法确定移动目标路径"))?;
        // 目标父目录必须已存在：目录移动场景下由调用方保证，缺失时在 canonicalize 处报错。
        let indexed_to = AbsolutePathBuf::canonicalize(parent)?.as_path().join(name);
        self.buffer_store
            .validate_relocation(&indexed_from, &indexed_to)?;
        self.image_store
            .validate_relocation(&indexed_from, &indexed_to)?;
        // 优先直接 rename：同文件系统上 POSIX rename 原子替换文件/空目录目标，没有「先删后写」的危险中间态；
        // 仅当失败且目标是非空目录（rename 无法原地替换的唯一情形）才退化为「删目标再 rename」，最终失败经 Result 向上传播。
        if let Err(error) = fs::rename(&from, &to) {
            let is_nonempty_dir =
                to.is_dir() && fs::read_dir(&to).is_ok_and(|mut entries| entries.next().is_some());
            if !(overwrite && is_nonempty_dir) {
                return Err(error)
                    .with_context(|| format!("移动失败：{} → {}", from.display(), to.display()));
            }
            remove_entry(&to)?;
            fs::rename(&from, &to)
                .with_context(|| format!("移动失败：{} → {}", from.display(), to.display()))?;
        }
        self.relocate_documents(&indexed_from, &indexed_to, cx);
        cx.emit(ProjectEvent::PathChanged {
            from: from.as_path().to_path_buf(),
            to: to.as_path().to_path_buf(),
        });
        // from 不可能是根（校验已排除），条目变化无需区分 WorktreeRootChanged。
        self.invalidate_worktree_paths(&[(&from, true), (&to, true)], cx);
        Ok(())
    }

    /// 在工作区内递归复制文件或目录到新位置（可跨项目根；后台执行，不阻塞 UI 线程）。
    ///
    /// 同步完成参数校验后返回驱动任务：复制本体在后台线程执行，完成后由 Worktree 核对目标目录；
    /// 任务返回值携带执行结果（调用方驱动进度用）。
    /// 失败通过任务结果交给调用方展示；失败项不发出变更事件。
    pub fn copy_path(
        &mut self,
        source: &Path,
        destination: &Path,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Task<anyhow::Result<()>>> {
        self.copy_path_impl(source, destination, overwrite, false, cx)
    }

    /// 从系统文件输入复制文件或目录到项目内，源路径可位于项目外。
    /// 源路径只读，目标仍由项目文件边界校验和通知。
    pub fn copy_external_path(
        &mut self,
        source: &Path,
        destination: &Path,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Task<anyhow::Result<()>>> {
        self.copy_path_impl(source, destination, overwrite, true, cx)
    }

    fn copy_path_impl(
        &mut self,
        source: &Path,
        destination: &Path,
        overwrite: bool,
        external: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Task<anyhow::Result<()>>> {
        let source = normalize_for_comparison(source)?;
        let destination = normalize_for_comparison(destination)?;
        anyhow::ensure!(
            self.worktrees
                .iter()
                .all(|worktree| worktree.root.as_path() != source.as_path()),
            "不能复制项目根目录"
        );
        if !external {
            anyhow::ensure!(
                self.is_worktree_path(source.as_path()),
                "条目不在当前工作区中"
            );
        }
        anyhow::ensure!(
            self.is_worktree_path(destination.as_path()),
            "目标不在当前工作区中"
        );
        anyhow::ensure!(
            !destination.starts_with(&source),
            "不能把条目复制到自身内部"
        );
        // 对称守卫：目标是源的祖先目录时，覆盖路径的「先删目标」会把源一起递归删掉。
        anyhow::ensure!(
            !source.starts_with(&destination),
            "不能把条目复制到自身的祖先目录：{}",
            destination.display()
        );
        anyhow::ensure!(
            overwrite || !destination.exists(),
            "目标已存在：{}",
            destination.display()
        );
        anyhow::ensure!(source.exists(), "源条目不存在：{}", source.display());
        // 不在同步阶段预删已存在目标：后台复制先把完整副本落到同级临时条目，成功后才替换目标（见 `copy_entry_overwrite`），任何一步失败原目标内容完好。
        let source = source.as_path().to_path_buf();
        let destination = destination.as_path().to_path_buf();
        // 任务交由调用方驱动（drop 即取消）：进度面板逐项 await 推进，不随 Project 持久保存字段。
        Ok(
            cx.spawn(move |project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
                let mut cx = asynccx.clone();
                async move {
                    let target = destination.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move { copy_entry_overwrite(&source, &destination) })
                        .await;
                    match result {
                        Ok(()) => {
                            let _ = project.update(&mut cx, |project, cx| {
                                project.invalidate_worktree_paths(&[(&target, true)], cx);
                            });
                            Ok(())
                        }
                        Err(error) => Err(error),
                    }
                }
            }),
        )
    }

    fn process_fs_events(&mut self, events: Vec<PathEvent>, cx: &mut Context<Self>) {
        let events: Vec<_> = events
            .into_iter()
            .map(|mut event| {
                let Ok(path) = normalize_for_comparison(&event.path) else {
                    return event;
                };
                event.path = path;
                event
            })
            .filter(|event| {
                self.is_worktree_path(event.path.as_path())
                    || !self.buffer_store.buffers_under_path(&event.path).is_empty()
                    || !self.image_store.images_under_path(&event.path).is_empty()
            })
            .collect();
        if events.is_empty() {
            return;
        }

        let mut notified_buffers = HashSet::new();
        for event in &events {
            for buffer in self.buffer_store.buffers_under_path(&event.path) {
                if notified_buffers.insert(buffer.entity_id())
                    && !(buffer.read(cx).is_dirty()
                        && SettingsStore::autosave(cx) != zcv_settings::AutosaveSetting::Off
                        && self.disk_matches_baseline(&buffer))
                {
                    buffer.update(cx, |buffer, cx| buffer.file_changed_on_disk(cx));
                }
            }
        }

        // 图片文档同样按路径接收磁盘变化提示；是否真正重载由文档自己核对磁盘状态。
        let mut notified_images = HashSet::new();
        let mut changed_images = Vec::new();
        for event in &events {
            for image in self.image_store.images_under_path(&event.path) {
                if notified_images.insert(image.entity_id()) {
                    changed_images.push(image);
                }
            }
        }
        self.reload_images(changed_images, cx);

        // git 状态刷新：删除/失步走全量扫描（涉及条目消失），文件变化走增量。
        // `.git/` 内只放行影响 git 状态的路径（HEAD/refs/index/packed-refs）：
        // 保住外部 checkout 兜底（HEAD/refs 变化触发 head 重读），砍掉 git 操作期间的对象/日志噪声风暴。
        let worktree_events: Vec<_> = events
            .iter()
            .filter(|event| self.is_worktree_path(event.path.as_path()))
            .collect();
        let structural = worktree_events.iter().any(|event| {
            matches!(
                event.kind,
                Some(PathEventKind::Removed | PathEventKind::Rescan) | None
            )
        });
        let changed: Vec<PathBuf> = worktree_events
            .iter()
            .filter(|event| {
                matches!(
                    event.kind,
                    Some(PathEventKind::Changed | PathEventKind::Created)
                )
            })
            .map(|event| event.path.clone().into_path_buf())
            .filter(|path| keep_git_state_event(path))
            .collect();
        if !worktree_events.is_empty() {
            self.git_store.update(cx, |store, cx| {
                if structural {
                    store.schedule_scan(cx);
                } else if !changed.is_empty() {
                    store.refresh_statuses_for_paths(&changed, cx);
                }
            });
            // 事件只是失效提示；Worktree 核对已加载目录后才发布真实条目变化。
            // .git 内部事件只影响 Git 状态。
            let paths = worktree_events
                .iter()
                .filter(|event| !is_dot_git_path(&event.path))
                .map(|event| {
                    (
                        event.path.as_path(),
                        matches!(event.kind, Some(PathEventKind::Rescan) | None),
                    )
                })
                .collect::<Vec<_>>();
            self.invalidate_worktree_paths(&paths, cx);
        }
    }
}

/// 某个根的路径分量是否以给定后缀结尾；用于根标签重名时的最短唯一后缀。
fn path_ends_with_components(path: &Path, suffix: &[std::ffi::OsString]) -> bool {
    let components = path
        .components()
        .map(|component| component.as_os_str().to_os_string())
        .collect::<Vec<_>>();
    components.len() >= suffix.len() && components[components.len() - suffix.len()..] == *suffix
}

/// 路径是否位于 .git 内部：这些事件只更新 Git 状态，不影响项目树的可见行结构。
fn is_dot_git_path(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == ".git")
}

/// 保存策略先作为源文档事务生效；后续写盘只消费新版本快照。
fn format_buffer_for_save(
    buffer: &mut LanguageBuffer,
    cx: &mut Context<LanguageBuffer>,
) -> TextResult<()> {
    let settings = buffer.snapshot().settings;
    let whitespace_edits = if settings.remove_trailing_whitespace_on_save {
        buffer.text_snapshot().trailing_whitespace_edits()?
    } else {
        Vec::new()
    };
    let has_whitespace_edits = !whitespace_edits.is_empty();
    let final_newline_edit = if settings.ensure_final_newline_on_save && !has_whitespace_edits {
        buffer.text_snapshot().final_newline_edit()?
    } else {
        None
    };
    if !has_whitespace_edits && final_newline_edit.is_none() {
        return Ok(());
    }

    let started_session = buffer.start_transaction()?.is_some();
    let result = (|| {
        if has_whitespace_edits {
            buffer.edit(
                whitespace_edits,
                TransactionMetadata::default().with_description("保存时整理空白"),
                cx,
            )?;
        }
        if settings.ensure_final_newline_on_save {
            let edit = if !has_whitespace_edits {
                final_newline_edit
            } else {
                buffer.text_snapshot().final_newline_edit()?
            };
            if let Some(edit) = edit {
                buffer.edit(
                    [edit],
                    TransactionMetadata::default().with_description("保存时整理空白"),
                    cx,
                )?;
            }
        }
        Ok(())
    })();
    if started_session {
        buffer.end_transaction()?;
    }
    result
}

impl EventEmitter<ProjectEvent> for Project {}

/// `.git` 内路径只放行影响 git 状态的（HEAD/refs/index/packed-refs），其余丢弃。
///
/// git fetch/pull/push 期间 `.git` 下有大量对象/日志写入，全量进入增量 job 会触发无谓的 git 进程风暴；
/// HEAD/refs 变化仍放行，外部 checkout 的兜底语义不丢。
fn keep_git_state_event(path: &Path) -> bool {
    let mut components = path.components();
    while let Some(component) = components.next() {
        if component.as_os_str() == ".git" {
            let rest = components.as_path();
            return rest == Path::new("HEAD")
                || rest.starts_with("refs")
                || rest == Path::new("index")
                || rest == Path::new("packed-refs");
        }
    }
    // 非 .git 内路径一律放行。
    true
}

fn write_buffer_to_path(snapshot: &Snapshot, path: &Path) -> Result<(), BufferSaveError> {
    write_snapshot_to_file(snapshot, &mut File::create(path)?)
}

fn write_snapshot_to_file(snapshot: &Snapshot, file: &mut File) -> Result<(), BufferSaveError> {
    write_buffer_to(snapshot, snapshot.version(), file)?;
    file.set_len(snapshot.len_bytes().get() as u64)?;
    file.sync_all()?;
    Ok(())
}

/// 删除已存在的文件或目录（移动/复制以 overwrite 替换目标时调用）。
///
/// 用 `symlink_metadata` 判断类型：符号链接删除链接本身（`remove_dir_all` 对链接会失败）。
fn remove_entry(path: &Path) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// 生成目标的同级临时路径：同父目录，名称追加 `.zcv-copy-tmp` 后缀。
fn sibling_tmp_path(destination: &Path) -> PathBuf {
    let name = destination
        .file_name()
        .map(|name| format!("{}.zcv-copy-tmp", name.to_string_lossy()))
        .unwrap_or_else(|| ".zcv-copy-tmp".to_string());
    destination.with_file_name(name)
}

/// 递归复制并替换已存在目标：完整副本先落到目标的同级临时条目，成功后再 rename 入位。
///
/// 触碰已存在目标的唯一时机是复制完全成功之后（目录：删旧目标再 rename；
/// 文件：rename 原地替换），任何一步失败都清理临时产物并把错误传出，原目标内容不会被损坏。
fn copy_entry_overwrite(source: &Path, destination: &Path) -> anyhow::Result<()> {
    let tmp = sibling_tmp_path(destination);
    let result = copy_entry_overwrite_inner(source, destination, &tmp);
    if result.is_err() && tmp.symlink_metadata().is_ok() {
        // 失败清理：临时产物不残留（失败路径未触碰原目标，无需恢复）。
        let _ = remove_entry(&tmp);
    }
    result
}

fn copy_entry_overwrite_inner(source: &Path, destination: &Path, tmp: &Path) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(source)
        .with_context(|| format!("读取源条目失败：{}", source.display()))?;
    if metadata.file_type().is_dir() {
        // 目录：整树复制到临时目录 → 删除旧目标 → rename 入位。
        copy_entry_recursive(source, tmp)?;
        if destination.exists() {
            remove_entry(destination)?;
        }
        fs::rename(tmp, destination)
            .with_context(|| format!("临时目录入位失败：{}", destination.display()))?;
    } else {
        // 文件与符号链接：先写临时文件再 rename 入位（POSIX rename 原子替换文件目标）。
        copy_single_entry(source, tmp, metadata.file_type())?;
        // 已存在目标类型不匹配（如文件覆盖目录）时 rename 会失败：先行删除。
        if destination.exists() && !destination.is_file() {
            remove_entry(destination)?;
        }
        if fs::rename(tmp, destination).is_err() {
            // 兜底：个别平台 rename 不自动替换已存在文件目标，删除后重试一次。
            if destination.exists() {
                remove_entry(destination)?;
            }
            fs::rename(tmp, destination)
                .with_context(|| format!("临时文件入位失败：{}", destination.display()))?;
        }
    }
    Ok(())
}

/// 复制单个非目录条目（文件或符号链接）到目标路径。
///
/// 符号链接按链接本身复制（读出链接目标后重建），不跟随链接指向的内容。
fn copy_single_entry(
    source: &Path,
    destination: &Path,
    file_type: fs::FileType,
) -> anyhow::Result<()> {
    if file_type.is_symlink() {
        let target = fs::read_link(source)
            .with_context(|| format!("读取符号链接失败：{}", source.display()))?;
        platform::create_symlink(source, &target, destination, file_type)?;
    } else {
        fs::copy(source, destination)
            .with_context(|| format!("复制文件失败：{}", source.display()))?;
    }
    Ok(())
}

/// 递归复制文件或目录（同步实现，供后台线程调用）。
///
/// 类型判断基于 `symlink_metadata`：符号链接按链接本身复制，不跟随链接目标，避免指向祖先目录的链接环引发无限递归。
fn copy_entry_recursive(source: &Path, destination: &Path) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(source)
        .with_context(|| format!("读取源条目失败：{}", source.display()))?;
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        copy_single_entry(source, destination, file_type)?;
    } else if file_type.is_dir() {
        fs::create_dir_all(destination)
            .with_context(|| format!("创建目录失败：{}", destination.display()))?;
        for entry in
            fs::read_dir(source).with_context(|| format!("读取目录失败：{}", source.display()))?
        {
            let entry = entry?;
            copy_entry_recursive(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else {
        fs::copy(source, destination)
            .with_context(|| format!("复制文件失败：{}", source.display()))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "test/project_store_tests.rs"]
mod tests;
