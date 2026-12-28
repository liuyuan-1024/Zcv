//! 图片文件文档：磁盘身份、磁盘状态与解码内容的唯一所有者。
//!
//! 图片和文本一样是文件文档：`Project` 的文件监听按路径把磁盘变化交给这里，文档持有解码后的 `Arc<RenderImage>`，预览只消费文档句柄，不自行读盘或缓存字节。

use std::{collections::HashMap, fs, path::Path, sync::Arc};
use zcv_language::{FileDiskState, FileHandle};

use crate::{document_index::DocumentIndex, project_store::RELOAD_RETRY_INITIAL};
use gpui::{
    App, AppContext, Context, Entity, EntityId, EventEmitter, Image, ImageFormat, RenderImage,
    Subscription, Task,
};
use zcv_path::normalize_for_comparison;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageDocumentEvent {
    /// 图片内容已从磁盘重新加载：初次加载完成或文件变化后重载。
    Reloaded,
    FileChanged,
    /// 图片关联的磁盘文件已被删除。
    Deleted,
}

/// 一张已打开的图片文档。
pub struct ImageDocument {
    file: FileHandle,
    image: Option<Arc<RenderImage>>,
    error: Option<String>,
    load_generation: u64,
    /// 持有进行中的加载任务；替换或释放文档时随字段一并取消。
    load_task: Option<Task<()>>,
    /// 持有进行中的磁盘变更核对任务；新事件或替换时覆盖取消。
    check_task: Option<Task<()>>,
}

impl EventEmitter<ImageDocumentEvent> for ImageDocument {}

impl ImageDocument {
    fn new(file: FileHandle, cx: &mut Context<Self>) -> Self {
        let mut document = Self {
            file,
            image: None,
            error: None,
            load_generation: 0,
            load_task: None,
            check_task: None,
        };
        document.start_load(cx);
        document
    }

    pub(crate) fn file(&self) -> &FileHandle {
        &self.file
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    pub(crate) fn file_updated(&mut self, file: FileHandle, cx: &mut Context<Self>) {
        let path_changed = self.file.path() != file.path();
        self.file = file;
        self.check_task = None;
        self.start_load(cx);
        if path_changed {
            cx.emit(ImageDocumentEvent::FileChanged);
        }
    }

    pub fn image(&self) -> Option<Arc<RenderImage>> {
        self.image.clone()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// 从磁盘重新读取并解码图片内容；旧内容在重载期间保持可见，完成后整体替换。
    fn start_load(&mut self, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        let path = self.file.path().to_path_buf();
        let renderer = cx.svg_renderer();
        let load = cx.background_spawn(async move {
            let bytes = fs::read(&path).map_err(|error| format!("读取图片失败：{error}"))?;
            let loaded = match image_format_for_path(&path) {
                Some(format) => Image::from_bytes(format, bytes).to_image_data(renderer),
                // 未识别的栅格扩展按 SVG 处理；渲染失败会显式成为错误状态。
                None => renderer
                    .render_single_frame(&bytes, 1.0)
                    .map_err(anyhow::Error::from),
            };
            loaded.map_err(|error| format!("解码图片失败：{error:#}"))
        });
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let result = load.await;
            let _ = this.update(cx, |document, cx| {
                if document.load_generation != generation {
                    return;
                }
                document.load_task = None;
                match result {
                    Ok(image) => {
                        document.image = Some(image);
                        document.error = None;
                    }
                    Err(error) => {
                        log::warn!("event=加载图片失败 generation={generation}");
                        document.error = Some(error);
                    }
                }
                cx.emit(ImageDocumentEvent::Reloaded);
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn mark_deleted(&mut self, cx: &mut Context<Self>) {
        self.check_task = None;
        self.file = FileHandle::new(self.file.path().to_path_buf(), FileDiskState::Deleted);
        cx.emit(ImageDocumentEvent::Deleted);
    }

    /// 文件监听通知：后台核对磁盘状态；短暂消失宽限重试一次，确认删除后发射 `Deleted`。
    pub(crate) fn file_changed_on_disk(&mut self, cx: &mut Context<Self>) {
        let expected_path = self.file.path().to_path_buf();
        self.check_task = Some(cx.spawn(async move |this, cx| {
            let mut retried_missing = false;
            loop {
                let probe_path = expected_path.clone();
                let probed = cx
                    .background_executor()
                    .spawn(async move { crate::text_file::local_file_handle(probe_path) })
                    .await;
                let retry_missing = match probed {
                    Ok(file) if file.disk_state() == FileDiskState::Deleted && !retried_missing => {
                        true
                    }
                    Ok(file) if file.disk_state() == FileDiskState::Deleted => {
                        let _ = this.update(cx, |document, cx| {
                            if document.file.path() != expected_path.as_path() {
                                return;
                            }
                            document.mark_deleted(cx);
                        });
                        false
                    }
                    Ok(file) => {
                        let _ = this.update(cx, |document, cx| {
                            if document.file.path() != expected_path.as_path() {
                                return;
                            }
                            document.check_task = None;
                            if file != document.file {
                                document.file_updated(file, cx);
                            }
                        });
                        false
                    }
                    Err(error) => {
                        let _ = this.update(cx, |document, cx| {
                            if document.file.path() != expected_path.as_path() {
                                return;
                            }
                            document.check_task = None;
                            document.error = Some(format!("读取图片元数据失败：{error}"));
                            cx.emit(ImageDocumentEvent::Reloaded);
                            cx.notify();
                        });
                        false
                    }
                };
                if !retry_missing {
                    break;
                }
                retried_missing = true;
                cx.background_executor().timer(RELOAD_RETRY_INITIAL).await;
            }
        }));
    }
}

/// 打开图片文件对应的扩展名与解码格式映射。
pub fn image_format_for_path(path: &Path) -> Option<ImageFormat> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let format = match extension.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "ico" => ImageFormat::Ico,
        "pbm" | "pgm" | "ppm" | "pnm" => ImageFormat::Pnm,
        _ => return None,
    };
    Some(format)
}

/// 已打开图片文档的弱索引；文档实体由消费者持有，全部释放后自动结束。
pub(crate) struct ImageStore {
    opened_images: DocumentIndex<ImageDocument>,
    subscriptions: HashMap<EntityId, Subscription>,
}

impl ImageStore {
    pub(crate) fn new() -> Self {
        Self {
            opened_images: DocumentIndex::new(),
            subscriptions: HashMap::new(),
        }
    }

    /// 打开图片文件；同一个规范化路径始终复用仍然存活的图片文档。
    pub(crate) fn open_image(
        &mut self,
        path: &Path,
        cx: &mut App,
    ) -> anyhow::Result<Entity<ImageDocument>> {
        let path = normalize_for_comparison(path)?;
        if let Some(document) = self.opened_images.get(&path) {
            return Ok(document);
        }
        let file = crate::text_file::local_file_handle(path.as_path().to_path_buf())?;
        let document = cx.new(|cx| ImageDocument::new(file, cx));
        self.opened_images.insert(path, &document);
        Ok(document)
    }

    /// 文件事件可能只报告目录或 Rescan 根；返回受该路径覆盖的存活图片文档。
    pub(crate) fn images_under_path(&self, path: &Path) -> Vec<Entity<ImageDocument>> {
        self.opened_images.under_path(path)
    }
    pub(crate) fn release_image(&mut self, id: EntityId) {
        self.opened_images.release(id);
        self.subscriptions.remove(&id);
    }

    pub(crate) fn has_subscription(&self, id: EntityId) -> bool {
        self.subscriptions.contains_key(&id)
    }

    pub(crate) fn insert_subscription(&mut self, id: EntityId, subscription: Subscription) {
        self.subscriptions.insert(id, subscription);
    }
    pub(crate) fn validate_relocation(&self, from: &Path, to: &Path) -> anyhow::Result<()> {
        self.opened_images.validate_relocation(from, to)
    }
    pub(crate) fn relocate(
        &mut self,
        from: &Path,
        to: &Path,
    ) -> Vec<(Entity<ImageDocument>, std::path::PathBuf)> {
        self.opened_images.relocate(from, to)
    }
}

#[cfg(test)]
#[path = "tests/image_store_tests.rs"]
mod tests;
