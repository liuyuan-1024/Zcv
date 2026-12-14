//! 工作区根集合（WorktreeSet）、目录按需扫描调度与文件系统外部监听计数。

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    mem,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::Context as _;
use gpui::{AppContext as _, AsyncApp, Context, EntityId, Task, WeakEntity};
use zcv_fs_watch::Watcher;
use zcv_path::{
    AbsolutePathBuf, DisplayPath, ProjectPath, ProjectRootDisplay, ProjectRootId,
    normalize_for_comparison,
};

use crate::worktree::{
    TreeFilter, Worktree, WorktreeEntry, WorktreeSearchPlan, children_sorted, read_directory,
};

use super::{FileWatcherError, FileWatcherOperation, Project, ProjectEvent};

pub(super) struct ProjectWorktree {
    pub(super) id: ProjectRootId,
    pub(super) root: AbsolutePathBuf,
    pub(super) snapshot: Worktree,
    /// 注册失败时不可把同路径的外部文档监听当作根监听移除。
    pub(super) watch_registered: bool,
}

pub(super) struct WorktreeSet {
    /// 工作区根集合（有序；首个为主根，承担展示与 git init 等单根语义）。
    pub(super) entries: Vec<ProjectWorktree>,
    /// 当前应用的目录扫描排除名单；新添加的 worktree 沿用同一份。
    scan_exclusions: Vec<String>,
    fs_watcher: Arc<dyn Watcher>,
    _fs_task: Task<()>,
    pub(super) external_watch_counts: HashMap<AbsolutePathBuf, usize>,
    pub(super) external_document_watches: HashMap<EntityId, AbsolutePathBuf>,
    /// 项目创建阶段尚未建立工作区订阅时产生的监听错误。
    pending_file_watcher_errors: Vec<FileWatcherError>,
    /// 下一个待分配的根 id；根移除后不复用。
    next_root_id: u64,
    requested_expanded: HashSet<AbsolutePathBuf>,
    scan_generation: u64,
    scan_in_flight: bool,
    scan_task: Option<Task<()>>,
    invalidation_epoch: u64,
}

impl WorktreeSet {
    pub(super) fn directory_entries(
        &self,
        directory: PathBuf,
        cx: &Context<Project>,
    ) -> Task<anyhow::Result<Vec<WorktreeEntry>>> {
        let (root, filter) = match self.index_for_path(&directory) {
            Some(index) => {
                let worktree = &self.entries[index];
                (
                    worktree.root.as_path().to_path_buf(),
                    worktree.snapshot.filter(),
                )
            }
            None => (directory.clone(), TreeFilter::new(&self.scan_exclusions)),
        };
        cx.background_spawn(async move {
            read_directory(&directory, &root, &filter)
                .with_context(|| format!("读取目录失败：{}", directory.display()))
        })
    }

    pub(super) fn new(
        roots: Vec<AbsolutePathBuf>,
        scan_exclusions: Vec<String>,
        fs_watcher: Arc<dyn Watcher>,
        fs_task: Task<()>,
    ) -> Self {
        let mut pending_file_watcher_errors = Vec::new();
        let mut entries = Vec::with_capacity(roots.len());
        for (index, root) in roots.into_iter().enumerate() {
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
            let mut snapshot = Worktree::new(root.clone());
            snapshot.set_exclusions(&scan_exclusions);
            entries.push(ProjectWorktree {
                id: ProjectRootId::new(index as u64 + 1),
                root,
                snapshot,
                watch_registered,
            });
        }
        let next_root_id = entries.len() as u64 + 1;
        Self {
            entries,
            scan_exclusions,
            fs_watcher,
            _fs_task: fs_task,
            external_watch_counts: HashMap::new(),
            external_document_watches: HashMap::new(),
            pending_file_watcher_errors,
            next_root_id,
            requested_expanded: HashSet::new(),
            scan_generation: 0,
            scan_in_flight: false,
            scan_task: None,
            invalidation_epoch: 0,
        }
    }

    pub(super) fn take_pending_file_watcher_errors(&mut self) -> Vec<FileWatcherError> {
        mem::take(&mut self.pending_file_watcher_errors)
    }

    pub(super) fn main_root(&self) -> Option<&Path> {
        self.entries.first().map(|worktree| worktree.root.as_path())
    }

    pub(super) fn roots(&self) -> impl Iterator<Item = &Path> + '_ {
        self.entries.iter().map(|worktree| worktree.root.as_path())
    }

    pub(super) fn owned_roots(&self) -> Vec<AbsolutePathBuf> {
        self.entries
            .iter()
            .map(|worktree| worktree.root.clone())
            .collect()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn has_multiple_roots(&self) -> bool {
        self.entries.len() > 1
    }

    pub(super) fn contains_root(&self, path: &Path) -> bool {
        self.entries
            .iter()
            .any(|worktree| worktree.root.as_path() == path)
    }

    /// 路径所属的 worktree 下标；嵌套根命中多个时取最长前缀（最内层根）。
    pub(super) fn index_for_path(&self, path: &Path) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, worktree)| path.starts_with(worktree.root.as_path()))
            .max_by_key(|(_, worktree)| worktree.root.as_path().as_os_str().len())
            .map(|(index, _)| index)
    }

    pub(super) fn root_for_path(&self, path: &Path) -> Option<&Path> {
        self.index_for_path(path)
            .map(|index| self.entries[index].root.as_path())
    }

    pub(super) fn root_at(&self, index: usize) -> &AbsolutePathBuf {
        &self.entries[index].root
    }

    pub(super) fn project_location_for_path(
        &self,
        path: &Path,
    ) -> Option<(ProjectPath, DisplayPath)> {
        let index = self.index_for_path(path)?;
        let worktree = &self.entries[index];
        let relative = worktree
            .root
            .relative_path(path)
            .expect("项目文件必须位于所属根下");
        Some((
            ProjectPath::new(worktree.id, relative.clone()),
            DisplayPath::new(self.root_display(index), relative),
        ))
    }

    pub(super) fn display_path_for_path(&self, path: &Path) -> Option<DisplayPath> {
        let index = self.index_for_path(path)?;
        let relative = self.entries[index].root.relative_path(path)?;
        Some(DisplayPath::new(self.root_display(index), relative))
    }

    pub(super) fn relative_display_path<'p>(&self, path: &'p Path) -> Option<&'p Path> {
        self.root_for_path(path)
            .and_then(|root| path.strip_prefix(root).ok())
    }

    pub(super) fn root_display(&self, index: usize) -> ProjectRootDisplay {
        let worktree = &self.entries[index];
        ProjectRootDisplay {
            id: worktree.id,
            label: self.root_display_label(index),
            full_path: worktree.root.clone(),
        }
    }

    /// 根标签默认使用目录名；多个根同名时取最短唯一路径后缀。
    fn root_display_label(&self, index: usize) -> Arc<str> {
        let root = self.entries[index].root.as_path();
        let basename = root
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| root.to_string_lossy().into_owned());
        let is_unique = |label: &str| {
            self.entries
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
                .entries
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
    pub(super) fn is_worktree_path(&self, path: &Path) -> bool {
        self.entries
            .iter()
            .any(|worktree| path.starts_with(worktree.root.as_path()))
    }

    pub(super) fn add_root(
        &mut self,
        root: PathBuf,
        cx: &mut Context<Project>,
    ) -> anyhow::Result<(ProjectRootId, AbsolutePathBuf)> {
        let root = AbsolutePathBuf::canonicalize(&root)
            .with_context(|| format!("无法规范化项目根目录：{}", root.display()))?;
        anyhow::ensure!(
            self.entries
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
        self.entries.push(ProjectWorktree {
            id,
            root: root.clone(),
            snapshot,
            watch_registered,
        });
        self.cancel_scan();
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
        Ok((id, root))
    }

    pub(super) fn remove_root(
        &mut self,
        root: &Path,
        cx: &mut Context<Project>,
    ) -> anyhow::Result<(ProjectRootId, AbsolutePathBuf)> {
        let root = normalize_for_comparison(root)?;
        let index = self
            .entries
            .iter()
            .position(|worktree| worktree.root.as_path() == root.as_path())
            .ok_or_else(|| anyhow::anyhow!("项目不在工作区中：{}", root.display()))?;
        let removed = self.entries.remove(index);
        self.cancel_scan();
        if removed.watch_registered
            && let Err(error) = self.fs_watcher.remove(root.as_path())
        {
            cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                operation: FileWatcherOperation::Remove,
                path: root.as_path().to_path_buf(),
                error: format!("{error:#}"),
            }));
        }
        Ok((removed.id, root))
    }

    /// 如果 `from` 正好是 `index` 处的工作区根，则迁移该根的监听与快照。
    pub(super) fn rename_root_if_matches(
        &mut self,
        index: usize,
        from: &AbsolutePathBuf,
        to: &AbsolutePathBuf,
        cx: &mut Context<Project>,
    ) -> Option<(ProjectRootId, PathBuf, PathBuf)> {
        if from.as_path() != self.entries[index].root.as_path() {
            return None;
        }
        let watch_registered = match self.fs_watcher.add(to.as_path()) {
            Ok(()) => true,
            Err(error) => {
                cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                    operation: FileWatcherOperation::Add,
                    path: to.as_path().to_path_buf(),
                    error: format!("{error:#}"),
                }));
                false
            }
        };
        if self.entries[index].watch_registered
            && let Err(error) = self.fs_watcher.remove(from.as_path())
        {
            cx.emit(ProjectEvent::FileWatcherError(FileWatcherError {
                operation: FileWatcherOperation::Remove,
                path: from.as_path().to_path_buf(),
                error: format!("{error:#}"),
            }));
        }
        let worktree = &mut self.entries[index];
        worktree.root = to.clone();
        worktree.watch_registered = watch_registered;
        worktree.snapshot.set_root(to.clone());
        let id = worktree.id;
        self.cancel_scan();
        Some((id, from.as_path().to_path_buf(), to.as_path().to_path_buf()))
    }

    pub(super) fn update_exclusions(
        &mut self,
        exclusions: &[String],
        cx: &mut Context<Project>,
    ) -> bool {
        if self.scan_exclusions == exclusions {
            return false;
        }
        self.scan_exclusions = exclusions.to_vec();
        for worktree in &mut self.entries {
            worktree.snapshot.set_exclusions(exclusions);
        }
        self.cancel_scan();
        self.schedule_scan(cx);
        true
    }

    pub(super) fn cancel_scan(&mut self) {
        self.scan_generation += 1;
        self.scan_in_flight = false;
        self.scan_task = None;
    }

    pub(super) fn request_expanded_directories(
        &mut self,
        expanded: HashSet<AbsolutePathBuf>,
        cx: &mut Context<Project>,
    ) {
        self.requested_expanded = expanded;
        self.schedule_scan(cx);
    }

    pub(super) fn expanded_directories_loaded(&self, expanded: &HashSet<AbsolutePathBuf>) -> bool {
        self.entries
            .iter()
            .all(|worktree| worktree.snapshot.expanded_directories_loaded(expanded))
    }

    pub(super) fn visible_entries(
        &self,
        expanded: &HashSet<AbsolutePathBuf>,
    ) -> Vec<WorktreeEntry> {
        self.entries
            .iter()
            .flat_map(|worktree| worktree.snapshot.visible_entries(expanded))
            .collect()
    }

    pub(super) fn invalidate_paths(&mut self, paths: &[(&Path, bool)], cx: &mut Context<Project>) {
        for &(path, recursive) in paths {
            for worktree in &mut self.entries {
                if path.starts_with(worktree.root.as_path()) {
                    worktree.snapshot.invalidate(path, recursive);
                }
            }
        }
        self.invalidation_epoch += 1;
        self.schedule_scan(cx);
    }

    pub(super) fn schedule_scan(&mut self, cx: &mut Context<Project>) {
        if self.scan_in_flight {
            return;
        }
        let plans = self
            .entries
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
        let invalidation_epoch = self.invalidation_epoch;
        self.scan_task = Some(cx.spawn(
            move |project: WeakEntity<Project>, asynccx: &mut AsyncApp| {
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
                        let worktrees = &mut project.worktrees;
                        if generation != worktrees.scan_generation {
                            return;
                        }
                        worktrees.scan_in_flight = false;
                        let rescan = invalidation_epoch != worktrees.invalidation_epoch;
                        let mut changed = false;
                        let mut existing_changed = false;
                        for (id, directory, entries) in scans {
                            if let Some(worktree) =
                                worktrees.entries.iter_mut().find(|tree| tree.id == id)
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
                        project.worktrees.schedule_scan(cx);
                    });
                }
            },
        ));
    }

    /// 为一个不在工作区根覆盖范围内的存活文档注册父目录监听。
    ///
    /// 缓冲区与图片文档共用同一套外部监听引用计数：同一父目录只注册一次，最后一个文档释放时才撤销。
    pub(super) fn watch_external_document(
        &mut self,
        id: EntityId,
        path: &Path,
        cx: &mut Context<Project>,
    ) {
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

    pub(super) fn release_external_watch(&mut self, id: EntityId, cx: &mut Context<Project>) {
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
            let root_owns_watch = self.entries.iter().any(|worktree| {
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

    /// 为单个根构造搜索计划：根 id、显示标签和嵌套根排除集合在同一处确定。
    fn search_plan_for(&self, index: usize) -> WorktreeSearchPlan {
        let worktree = &self.entries[index];
        let nested_roots = self
            .entries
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
    pub(super) fn search_plans(&self) -> Vec<WorktreeSearchPlan> {
        let mut plans = (0..self.entries.len())
            .map(|index| self.search_plan_for(index))
            .collect::<Vec<_>>();
        plans.sort_by_key(|plan| plan.root_id);
        plans
    }
}

fn path_ends_with_components(path: &Path, suffix: &[OsString]) -> bool {
    let mut components = path.components().rev();
    for expected in suffix.iter().rev() {
        let Some(component) = components.next() else {
            return false;
        };
        if component.as_os_str() != expected {
            return false;
        }
    }
    true
}
