//! 项目级状态与服务协调。
//!
//! `Project` 管理工作区根集合、目录快照（Worktree）、文件 Buffer 生命周期和文件系统监听。
//! 窗口布局、Pane、Dock 与其他界面状态仍由 `Workspace` 管理。

use std::{
    cell::RefCell,
    collections::HashSet,
    fs::File,
    io::{self, BufWriter, Seek},
    path::{Path, PathBuf},
    rc::Rc,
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
use zcv_git::{ConflictChoice, parse_conflict_regions, resolve_conflict};
use zcv_language::{FileHandle, LanguageBuffer, LanguageBufferEvent, LanguageRegistry};
use zcv_path::{AbsolutePathBuf, DisplayPath, ProjectRootId, normalize_for_comparison};
use zcv_settings::SettingsStore;
use zcv_text::{
    ByteOffset, Edit, SearchQuery, Snapshot, TextRange, TextResult, TransactionMetadata,
};

use crate::image_store::{ImageDocument, ImageStore};

pub(crate) mod annotation_store;
use annotation_store::AnnotationStore;
mod autosave;
mod discard;
mod fs_ops;
mod platform;
mod worktrees;

pub use platform::{TrashId, TrashRestoreError};

use super::{
    buffer_store::{BufferStore, FileLoadLocation, load_buffer},
    git_store::GitStore,
    search::{self, SearchResults},
    text_file::{
        BufferLoadError, BufferSaveError, decode_to_text, decode_with_encoding, local_file_handle,
        write_buffer_to,
    },
    worktree::WorktreeEntry,
};
use worktrees::WorktreeSet;

/// 项目文件监听的合并窗口；对齐 worktree 的 FS_WATCH_LATENCY。
const FS_WATCH_LATENCY: Duration = Duration::from_millis(100);
/// 外部写入期间文件暂时不可读时，重载任务保持存活并逐步退避。
pub(crate) const RELOAD_RETRY_INITIAL: Duration = Duration::from_millis(100);
const RELOAD_RETRY_MAX: Duration = Duration::from_secs(2);

enum ReloadStep {
    Done,
    ReadAgain,
    RetryMissing,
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
    AnnotationsChanged,
    AnnotationError(String),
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
    /// 重命名或移动后的规范路径；消费方保存的文件身份必须使用同一规范。
    PathChanged {
        from: PathBuf,
        to: PathBuf,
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

pub struct Project {
    annotations: AnnotationStore,
    /// 工作区根集合、目录快照按需扫描与外部文档监听。
    worktrees: WorktreeSet,
    /// git store 属于 Project 而非 worktree，无 worktree 时以无根状态存在（仓库查询与 git job 为空操作）。
    git_store: Entity<GitStore>,
    buffer_store: BufferStore,
    image_store: ImageStore,
    trash_registry: platform::TrashRegistry,
    /// 应用装配层创建并注入的唯一语言注册表；项目内所有语言 Buffer 与 diff 源共享同一份，避免多处独立加载。
    language_registry: Arc<LanguageRegistry>,
    _settings_subscription: Subscription,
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
        // WorktreeSet、文件监听器和 GitStore 共用装配入口提供的绝对根路径。
        let fs_task = Self::spawn_fs_task(&fs_watcher, cx);
        let scan_exclusions = SettingsStore::file_scan_exclusions(cx);
        let worktrees = WorktreeSet::new(roots, scan_exclusions, fs_watcher, fs_task);

        let git_store = cx.new(|cx| {
            GitStore::new(
                worktrees.roots().map(Path::to_path_buf).collect(),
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
            if project.worktrees.update_exclusions(&exclusions, cx) {
                cx.emit(ProjectEvent::EntriesChanged);
            }
            let setting = SettingsStore::autosave(cx);
            if setting != autosave_setting {
                autosave_setting = setting;
                project.update_autosave_setting(cx);
            }
        });
        cx.subscribe_self(Self::annotation_event).detach();
        let annotations = AnnotationStore::open(worktrees.roots());
        Self {
            annotations,
            worktrees,
            git_store,
            buffer_store: BufferStore::new(Arc::clone(&languages)),
            image_store: ImageStore::new(),
            trash_registry: platform::TrashRegistry::default(),
            language_registry: languages,
            _settings_subscription: settings_subscription,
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
        self.worktrees.take_pending_file_watcher_errors()
    }

    /// 主根：首个工作区根，供窗口标题等单根展示语义使用。
    pub fn main_root(&self) -> Option<&Path> {
        self.worktrees.main_root()
    }

    /// 全部工作区根（有序）。
    pub fn roots(&self) -> impl Iterator<Item = &Path> + '_ {
        self.worktrees.roots()
    }

    pub fn has_worktrees(&self) -> bool {
        !self.worktrees.is_empty()
    }

    pub fn has_multiple_roots(&self) -> bool {
        self.worktrees.has_multiple_roots()
    }

    fn worktree_index_for_path(&self, path: &Path) -> Option<usize> {
        self.worktrees.index_for_path(path)
    }

    /// 路径所属的工作区根；供展示层做相对化，嵌套根命中多个时取最内层根。
    pub fn root_for_path(&self, path: &Path) -> Option<&Path> {
        self.worktrees.root_for_path(path)
    }

    /// 路径的面包屑/搜索结果显示投影；根标签由 Project 统一消歧。
    pub fn display_path_for_path(&self, path: &Path) -> Option<DisplayPath> {
        self.worktrees.display_path_for_path(path)
    }

    /// 路径在项目内的统一相对路径：
    /// - 单根项目：返回根内相对路径，项目根自身返回 `None`。
    /// - 多根项目：前置消歧后的根标签，项目根自身返回根标签。
    /// - 路径位于所有项目根之外时返回 `None`。
    pub fn project_relative_path(&self, path: &Path) -> Option<String> {
        self.worktrees.project_relative_path(path)
    }

    /// 路径是否位于任一工作区根下（含根自身）。
    fn is_worktree_path(&self, path: &Path) -> bool {
        self.worktrees.is_worktree_path(path)
    }

    /// 添加一个项目根：注册文件监听、建立目录快照并重新发现仓库。
    ///
    /// 与现有根重复时返回错误；嵌套根允许存在，归属查询取最内层根。
    pub fn add_worktree(&mut self, root: PathBuf, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let (id, root) = self.worktrees.add_root(root, cx)?;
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
        let (id, root) = self.worktrees.remove_root(root, cx)?;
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
        for (buffer_id, path) in buffer_paths {
            self.worktrees
                .watch_external_document(buffer_id, path.as_path(), cx);
        }
        let open_images = self.image_store.images_under_path(&root);
        let image_paths = open_images
            .iter()
            .map(|image| (image.entity_id(), image.read(cx).path().to_path_buf()))
            .collect::<Vec<_>>();
        for (image_id, path) in image_paths {
            self.worktrees.watch_external_document(image_id, &path, cx);
        }
        self.sync_git_roots(cx);
        self.refresh_buffer_locations(cx);
        cx.emit(ProjectEvent::WorktreeRemoved {
            id,
            root: root.into_path_buf(),
        });
        Ok(())
    }

    /// 把当前根集合同步为 GitStore 的扫描基准（worktree 增删/重命名后调用）。
    fn sync_git_roots(&self, cx: &mut Context<Self>) {
        let roots = self.worktrees.owned_roots();
        self.git_store
            .update(cx, |store, cx| store.set_roots(roots, cx));
    }

    /// 项目树提交当前展开意图；Worktree 只加载尚未缓存或已失效的目录。
    pub fn request_expanded_directories(
        &mut self,
        expanded: HashSet<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.worktrees.request_expanded_directories(expanded, cx);
    }

    pub fn expanded_directories_loaded(&self, expanded: &HashSet<AbsolutePathBuf>) -> bool {
        self.worktrees.expanded_directories_loaded(expanded)
    }

    /// 按项目扫描排除与目录排序规则，在后台读取一层导航候选；不改变项目树展开状态。
    pub fn directory_entries(
        &self,
        directory: PathBuf,
        cx: &Context<Self>,
    ) -> Task<anyhow::Result<Vec<WorktreeEntry>>> {
        self.worktrees.directory_entries(directory, cx)
    }

    fn invalidate_worktree_paths(&mut self, paths: &[(&Path, bool)], cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.buffer_store.invalidate_loading_files(paths);
        self.worktrees.invalidate_paths(paths, cx);
        cx.emit(ProjectEvent::FileSystemChanged);
    }

    /// 项目内主动删除文件或目录后，通知受影响路径下的已打开文档。
    pub(super) fn notify_path_deleted(&mut self, path: &Path, cx: &mut Context<Self>) {
        for buffer in self.buffer_store.buffers_under_path(path) {
            buffer.update(cx, |buffer, cx| buffer.mark_deleted(cx));
        }
        for image in self.image_store.images_under_path(path) {
            image.update(cx, |image, cx| image.mark_deleted(cx));
        }
    }

    /// 项目内主动修改磁盘条目后的统一失效入口：同步失效 Worktree、在途文档加载与 Git 状态。
    fn notify_worktree_mutation(&mut self, paths: &[(&Path, bool)], cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.invalidate_worktree_paths(paths, cx);
        let git_paths: Vec<PathBuf> = paths.iter().map(|(path, _)| path.to_path_buf()).collect();
        self.git_store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(&git_paths, cx);
        });
    }

    /// 从已加载的 Worktree 快照收集指定展开目录集合下的可见条目。
    pub fn visible_worktree_entries(
        &self,
        expanded: &HashSet<AbsolutePathBuf>,
    ) -> Vec<WorktreeEntry> {
        self.worktrees.visible_entries(expanded)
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
        self.buffer_store.track_loading_file(&location);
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
        if self.image_store.has_subscription(id) {
            return;
        }
        let release = cx.observe_release(image, move |project, _, cx| {
            project.release_external_watch(id, cx);
            project.image_store.release_image(id);
        });
        self.image_store.insert_subscription(id, release);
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
            self.bind_annotations(&path, buffer, cx);
        }
        if self.buffer_store.has_subscription(id) {
            return;
        }
        if on_disk {
            self.remember_disk_text(id, &buffer.read(cx).text_snapshot());
        }
        let subscription = cx.subscribe(buffer, |project, buffer, event, cx| {
            if matches!(
                event,
                LanguageBufferEvent::TextChanged | LanguageBufferEvent::MetadataChanged
            ) {
                project.refresh_annotations(&buffer, cx);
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
            project.annotations.release(id);
            project.buffer_store.release_buffer(id);
        });
        self.buffer_store
            .insert_subscription(id, (subscription, release));
    }

    fn watch_external_document(&mut self, id: EntityId, path: &Path, cx: &mut Context<Self>) {
        self.worktrees.watch_external_document(id, path, cx);
    }

    fn release_external_watch(&mut self, id: EntityId, cx: &mut Context<Self>) {
        self.worktrees.release_external_watch(id, cx);
    }

    fn schedule_buffer_reload(
        &mut self,
        path: AbsolutePathBuf,
        buffer: Entity<LanguageBuffer>,
        cx: &mut Context<Self>,
    ) {
        let id = buffer.entity_id();
        let weak_buffer = buffer.downgrade();
        let reload_id = self.buffer_store.next_reload_id();
        let task = cx.spawn(move |project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                let mut retry_delay = RELOAD_RETRY_INITIAL;
                let mut retried_missing = false;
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
                            let (text, encoding) = decode_to_text(file)?;
                            let file = local_file_handle(load_path.into_path_buf())?;
                            Ok::<_, BufferLoadError>((text, encoding, file))
                        })
                        .await;
                    let Ok(step) = project.update(&mut cx, |project, cx| {
                        let Some(buffer) = weak_buffer.upgrade() else {
                            return ReloadStep::Done;
                        };
                        if project.buffer_store.path_for_buffer(&buffer).as_ref() != Some(&path) {
                            return ReloadStep::Done;
                        }
                        let loaded = loaded.map(|(text, encoding, file)| {
                            (text, encoding, project.file_with_project_location(file))
                        });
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
                                Ok((text, encoding, file)) => {
                                    reloaded =
                                        buffer.replace_decoded_text(text, encoding, cx).is_ok();
                                    if reloaded {
                                        buffer.file_updated(file, cx);
                                    }
                                    ReloadStep::Done
                                }
                                Err(BufferLoadError::Io(error)) if is_missing_io_error(&error) => {
                                    if retried_missing {
                                        buffer.mark_deleted(cx);
                                        ReloadStep::Done
                                    } else {
                                        ReloadStep::RetryMissing
                                    }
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
                        ReloadStep::RetryMissing => {
                            retried_missing = true;
                            cx.background_executor().timer(RELOAD_RETRY_INITIAL).await;
                        }
                        ReloadStep::WaitForFile => {
                            cx.background_executor().timer(retry_delay).await;
                            retry_delay = (retry_delay * 2).min(RELOAD_RETRY_MAX);
                        }
                    }
                }
                let _ = project.update(&mut cx, |project, _| {
                    if let Some(task) = project.buffer_store.finish_reload_task(id, reload_id) {
                        task.detach();
                    }
                });
            }
        });
        self.buffer_store.set_reload_task(id, reload_id, task);
    }

    pub fn search(&mut self, query: SearchQuery, cx: &mut Context<Self>) -> SearchResults {
        if self.worktrees.is_empty() {
            return SearchResults::empty();
        }
        let plans = self.worktrees.search_plans();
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
        let plans = self.worktrees.search_plans();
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
                let is_unmerged = self.git_store.read(cx).is_path_unmerged(&path);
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
                match file {
                    Some(mut file) => write_snapshot_to_file(&snapshot, &mut file)?,
                    None => write_buffer_to_path(&snapshot, &path)?,
                }
                let file = local_file_handle(path.clone())?;
                let file = self.file_with_project_location(file);
                self.remember_disk_text(language_buffer.entity_id(), &snapshot);
                self.buffer_store
                    .cancel_autosave(language_buffer.entity_id());
                language_buffer.update(cx, |language_buffer, cx| {
                    language_buffer.file_updated(file, cx);
                    language_buffer.did_save(&snapshot, cx);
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
        if let Err(error) = &result {
            log::error!(
                "event=保存文档失败 count={count} {} elapsed_us={}",
                error.diagnostic(),
                started.elapsed().as_micros()
            );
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
                let snapshot = buffer.read(cx).text_snapshot();
                (buffer, path, snapshot)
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
                    decode_to_text(file)
                        .with_context(|| format!("无法解码磁盘文件：{}", path.display()))
                })
                .collect::<anyhow::Result<Vec<_>>>()
        });
        cx.spawn(move |this: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                let texts = read_task.await?;
                this.update(&mut cx, |project, cx| {
                    for (buffer, path, snapshot) in &sources {
                        let indexed_path = normalize_for_comparison(path)?;
                        anyhow::ensure!(
                            project.buffer_store.path_for_buffer(buffer).as_ref()
                                == Some(&indexed_path)
                                && buffer.read(cx).version() == snapshot.version()
                                && buffer.read(cx).line_ending() == snapshot.line_ending()
                                && buffer.read(cx).encoding() == snapshot.encoding()
                                && buffer.read(cx).has_disk_conflict(),
                            "还原期间文档已变化：{}",
                            path.display()
                        );
                    }
                    for ((buffer, _, _), (text, encoding)) in sources.into_iter().zip(texts) {
                        buffer.update(cx, |buffer, cx| {
                            buffer.replace_decoded_text(text, encoding, cx)
                        })?;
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

    /// 用指定编码重新读取磁盘文件并替换当前文档正文；仅允许干净的已关联文件文档。
    pub fn reopen_buffer_with_encoding(
        &mut self,
        buffer: Entity<LanguageBuffer>,
        encoding: zcv_text::TextEncoding,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let Some(path) = self.buffer_store.path_for_buffer(&buffer) else {
            return Task::ready(Err(anyhow::anyhow!(
                "当前文档尚未关联磁盘文件，无法按编码重新打开"
            )));
        };
        let source = buffer.read(cx);
        if source.is_dirty() {
            return Task::ready(Err(anyhow::anyhow!(
                "当前文档存在未保存修改，请先保存或放弃修改后再按编码重新打开"
            )));
        }
        let baseline = source.text_snapshot();
        let read_path = path.clone();
        let read_task = cx.background_executor().spawn(async move {
            let file = File::open(read_path.as_path())
                .with_context(|| format!("无法读取磁盘文件：{}", read_path.display()))?;
            let text = decode_with_encoding(file, encoding).with_context(|| {
                format!(
                    "无法按 {} 解码文件：{}",
                    encoding.label(),
                    read_path.display()
                )
            })?;
            let handle = local_file_handle(read_path.into_path_buf())
                .with_context(|| "无法读取文件元数据")?;
            Ok::<_, anyhow::Error>((text, handle))
        });
        let weak_buffer = buffer.downgrade();
        cx.spawn(move |this: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                let (text, handle) = read_task.await?;
                this.update(&mut cx, |project, cx| {
                    let Some(buffer) = weak_buffer.upgrade() else {
                        return Ok(());
                    };
                    anyhow::ensure!(
                        project.buffer_store.path_for_buffer(&buffer).as_ref() == Some(&path),
                        "重新打开期间文件路径已变化"
                    );
                    let source = buffer.read(cx);
                    anyhow::ensure!(
                        !source.is_dirty()
                            && source.version() == baseline.version()
                            && source.line_ending() == baseline.line_ending()
                            && source.encoding() == baseline.encoding(),
                        "重新打开期间文档已发生变化，已取消覆盖"
                    );
                    let handle = project.file_with_project_location(handle);
                    buffer.update(cx, |source, cx| {
                        source.replace_decoded_text(text, encoding, cx)?;
                        source.file_updated(handle, cx);
                        Ok::<_, zcv_text::TextError>(())
                    })?;
                    project
                        .remember_disk_text(buffer.entity_id(), &buffer.read(cx).text_snapshot());
                    Ok(())
                })?
            }
        })
    }

    fn file_with_project_location(&self, file: FileHandle) -> FileHandle {
        let location = self.worktrees.project_location_for_path(file.path());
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
        self.buffer_store.relocate_loading_files(from, to);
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
            if self.buffer_store.cancel_reload_task(id) {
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

    fn process_fs_events(&mut self, events: Vec<PathEvent>, cx: &mut Context<Self>) {
        self.watch_annotations(&events, cx);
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

        let worktree_events: Vec<_> = events
            .iter()
            .filter(|event| self.is_worktree_path(event.path.as_path()))
            .collect();
        if !worktree_events.is_empty() {
            let repositories = self
                .git_store
                .read(cx)
                .repositories()
                .map(|(path, _)| path.to_path_buf())
                .collect::<Vec<_>>();
            let changes = crate::git_store::GitFsChanges::new(&worktree_events, &repositories);
            self.git_store.update(cx, |store, cx| {
                if changes.rediscover {
                    store.schedule_scan(cx);
                } else if !changes.paths.is_empty() {
                    store.refresh_statuses_for_paths(&changes.paths, cx);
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

/// I/O 错误是否表示目标路径在磁盘上已不存在（权限不足或文件占用等不视为删除）。
pub(crate) fn is_missing_io_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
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

fn write_buffer_to_path(snapshot: &Snapshot, path: &Path) -> Result<(), BufferSaveError> {
    write_snapshot_to_file(snapshot, &mut File::create(path)?)
}

fn write_snapshot_to_file(snapshot: &Snapshot, file: &mut File) -> Result<(), BufferSaveError> {
    let mut writer = BufWriter::new(&mut *file);
    write_buffer_to(snapshot, snapshot.version(), &mut writer)?;
    drop(writer);
    let written_len = file.stream_position()?;
    file.set_len(written_len)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[path = "project_store/tests/mod.rs"]
mod tests;
