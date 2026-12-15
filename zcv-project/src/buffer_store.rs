//! 文件路径到共享 LanguageBuffer 文档实体的索引。
//!
//! Store 只保留弱引用；只要还有 Editor 或 View 持有文档，它就能按路径复用，最后一个使用者释放后，整条文档实体链也随之结束。

use std::{
    cell::RefCell,
    collections::HashMap,
    fs::File,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
    time::Instant,
};

use crate::{
    document_index::DocumentIndex,
    text_file::{BufferLoadError, decode_to_text},
};
use gpui::{App, AppContext, Entity, EntityId, Subscription, Task};
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_path::{AbsolutePathBuf, normalize_for_comparison};
use zcv_text::{Buffer, BufferConfig, Snapshot};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FileLoadLocation {
    pub(crate) path: PathBuf,
    pub(crate) revision: u64,
}

/// 从磁盘读取并解码文件，创建文本 `Buffer`。
///
/// 这是文件解码与文本 `Buffer` 创建的唯一入口：
/// `open_buffer` 与后台搜索都经这里，保证 BOM 剥离与非法 UTF-8 拒绝策略一致。
pub(crate) fn load_buffer(path: &Path) -> Result<Buffer, BufferLoadError> {
    let started = Instant::now();
    let result = (|| {
        let file = File::open(path)?;
        let (text, encoding) = decode_to_text(file)?;
        Buffer::from_text_with_encoding(text, encoding, BufferConfig::default())
            .map_err(BufferLoadError::Text)
    })();
    if let Err(error) = &result {
        log::debug!(
            "event=读取文档失败 {} elapsed_us={}",
            error.diagnostic(),
            started.elapsed().as_micros()
        );
    }
    log::debug!(
        "event=读取文档完成 success={} elapsed_us={}",
        result.is_ok(),
        started.elapsed().as_micros()
    );
    result
}

pub(crate) struct BufferStore {
    opened_buffers: DocumentIndex<LanguageBuffer>,
    language_registry: Arc<LanguageRegistry>,
    loading_files: Vec<Weak<RefCell<FileLoadLocation>>>,
    pub(crate) subscriptions: HashMap<EntityId, (Subscription, Subscription)>,
    pub(crate) reload_tasks: HashMap<EntityId, (u64, Task<()>)>,
    next_reload_id: u64,
    autosave_tasks: HashMap<EntityId, Task<()>>,
    disk_text_hashes: HashMap<EntityId, [u8; 32]>,
}

impl BufferStore {
    pub(crate) fn new(language_registry: Arc<LanguageRegistry>) -> Self {
        Self {
            opened_buffers: DocumentIndex::new(),
            language_registry,
            loading_files: Vec::new(),
            subscriptions: HashMap::new(),
            reload_tasks: HashMap::new(),
            next_reload_id: 0,
            autosave_tasks: HashMap::new(),
            disk_text_hashes: HashMap::new(),
        }
    }

    /// 打开文件；同一个规范化路径始终复用仍然存活的 LanguageBuffer。
    pub(crate) fn open_buffer(
        &mut self,
        path: &Path,
        cx: &mut App,
    ) -> Result<Entity<LanguageBuffer>, BufferLoadError> {
        self.get_or_load_buffer(path, || load_buffer(path), cx)
    }

    pub(crate) fn install_loaded_buffer(
        &mut self,
        path: &Path,
        buffer: Buffer,
        cx: &mut App,
    ) -> Result<Entity<LanguageBuffer>, BufferLoadError> {
        self.get_or_load_buffer(path, || Ok(buffer), cx)
    }

    /// 打开工作区侧已经不存在的文件。
    ///
    /// 删除状态的 Git 变更仍需要一个空的工作区 Buffer 作为可编辑侧；
    /// HEAD 内容由差异模型单独提供。
    /// 若用户在该位置输入并保存，文件会按正常保存路径重新创建。
    pub(crate) fn open_deleted_buffer(
        &mut self,
        path: &Path,
        cx: &mut App,
    ) -> Result<Entity<LanguageBuffer>, BufferLoadError> {
        self.get_or_load_buffer(
            path,
            || {
                Ok(Buffer::from_text(String::new(), BufferConfig::default())
                    .expect("空的删除文件 Buffer 应能创建"))
            },
            cx,
        )
    }

    /// 索引命中时不加载内容；磁盘加载只经 `load_buffer` 这一文件解码入口。
    fn get_or_load_buffer(
        &mut self,
        path: &Path,
        load: impl FnOnce() -> Result<Buffer, BufferLoadError>,
        cx: &mut App,
    ) -> Result<Entity<LanguageBuffer>, BufferLoadError> {
        let path = normalize_for_comparison(path).map_err(BufferLoadError::Io)?;
        if let Some(buffer) = self.opened_buffers.get(&path) {
            return Ok(buffer);
        }
        let buffer = load()?;
        let file = crate::text_file::local_file_handle(path.as_path().to_path_buf())
            .map_err(BufferLoadError::Io)?;
        let language_buffer = cx.new(|cx| {
            LanguageBuffer::new(buffer, Some(file), Arc::clone(&self.language_registry), cx)
        });
        self.opened_buffers.insert(path, &language_buffer);
        Ok(language_buffer)
    }

    pub(crate) fn opened_snapshots(&self, cx: &App) -> HashMap<AbsolutePathBuf, Snapshot> {
        self.opened_buffers
            .living()
            .map(|(path, buffer)| (path.clone(), buffer.read(cx).text_snapshot()))
            .collect()
    }
    pub(crate) fn opened_file_buffers(&self) -> Vec<(Entity<LanguageBuffer>, PathBuf)> {
        self.opened_buffers
            .living()
            .map(|(path, buffer)| (buffer, path.as_path().to_path_buf()))
            .collect()
    }
    pub(crate) fn buffers_under_path(&self, path: &Path) -> Vec<Entity<LanguageBuffer>> {
        self.opened_buffers.under_path(path)
    }
    pub(crate) fn path_for_buffer(
        &self,
        buffer: &Entity<LanguageBuffer>,
    ) -> Option<AbsolutePathBuf> {
        self.opened_buffers.path_for(buffer)
    }
    pub(crate) fn release_buffer(&mut self, id: EntityId) {
        self.opened_buffers.release(id);
        self.subscriptions.remove(&id);
        self.reload_tasks.remove(&id);
        self.autosave_tasks.remove(&id);
        self.disk_text_hashes.remove(&id);
    }

    pub(crate) fn has_subscription(&self, id: EntityId) -> bool {
        self.subscriptions.contains_key(&id)
    }

    pub(crate) fn insert_subscription(
        &mut self,
        id: EntityId,
        subscriptions: (Subscription, Subscription),
    ) {
        self.subscriptions.insert(id, subscriptions);
    }

    pub(crate) fn track_loading_file(&mut self, location: &Rc<RefCell<FileLoadLocation>>) {
        self.loading_files.retain(|load| load.strong_count() > 0);
        self.loading_files.push(Rc::downgrade(location));
    }

    pub(crate) fn invalidate_loading_files(&mut self, paths: &[(&Path, bool)]) {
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
    }

    pub(crate) fn relocate_loading_files(&mut self, from: &Path, to: &Path) {
        self.loading_files.retain(|load| {
            let Some(location) = load.upgrade() else {
                return false;
            };
            let mut location = location.borrow_mut();
            let path = crate::translate_path(&location.path, from, to);
            if path != location.path {
                location.path = path;
                location.revision += 1;
            }
            true
        });
    }

    pub(crate) fn next_reload_id(&mut self) -> u64 {
        self.next_reload_id += 1;
        self.next_reload_id
    }

    pub(crate) fn set_reload_task(&mut self, id: EntityId, reload_id: u64, task: Task<()>) {
        self.reload_tasks.insert(id, (reload_id, task));
    }

    pub(crate) fn finish_reload_task(&mut self, id: EntityId, reload_id: u64) -> Option<Task<()>> {
        if self
            .reload_tasks
            .get(&id)
            .is_some_and(|(current, _)| *current == reload_id)
        {
            self.reload_tasks.remove(&id).map(|(_, task)| task)
        } else {
            None
        }
    }

    pub(crate) fn cancel_reload_task(&mut self, id: EntityId) -> bool {
        self.reload_tasks.remove(&id).is_some()
    }

    pub(crate) fn clear_autosave_tasks(&mut self) {
        self.autosave_tasks.clear();
    }

    pub(crate) fn cancel_autosave(&mut self, id: EntityId) {
        self.autosave_tasks.remove(&id);
    }

    pub(crate) fn take_autosave(&mut self, id: EntityId) -> Option<Task<()>> {
        self.autosave_tasks.remove(&id)
    }

    pub(crate) fn set_autosave(&mut self, id: EntityId, task: Task<()>) {
        self.autosave_tasks.insert(id, task);
    }

    pub(crate) fn set_disk_text_hash(&mut self, id: EntityId, hash: [u8; 32]) {
        self.disk_text_hashes.insert(id, hash);
    }

    pub(crate) fn has_disk_text_hash(&self, id: EntityId) -> bool {
        self.disk_text_hashes.contains_key(&id)
    }

    pub(crate) fn disk_text_hash(&self, id: EntityId) -> Option<&[u8; 32]> {
        self.disk_text_hashes.get(&id)
    }
    pub(crate) fn validate_relocation(&self, from: &Path, to: &Path) -> anyhow::Result<()> {
        self.opened_buffers.validate_relocation(from, to)
    }
    pub(crate) fn relocate(
        &mut self,
        from: &Path,
        to: &Path,
    ) -> Vec<(Entity<LanguageBuffer>, PathBuf)> {
        self.opened_buffers.relocate(from, to)
    }
}

#[cfg(test)]
#[path = "tests/buffer_store_tests.rs"]
mod tests;
