//! 源码派生预览的协议、注册与能力选择。独立文件由 ItemProvider 打开。

use std::{
    any::TypeId,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{App, Entity, Window};
use zcv_multi_buffer::MultiBuffer;
use zcv_project::Project;

use crate::{Item, ItemHandle, provider_registry::ProviderRegistry};

/// 预览内容请求打开工作区文件时使用的宿主能力。
pub type OpenPathCallback = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;

/// 源码预览的创建输入；文档事实仍由源码 Item 和 MultiBuffer 持有。
pub struct PreviewDocument {
    pub path: PathBuf,
    pub source_item: Box<dyn ItemHandle>,
    pub multi_buffer: Entity<MultiBuffer>,
    /// 预览中的本地链接使用宿主的文件打开能力。
    pub open_path: Option<OpenPathCallback>,
    pub project: Entity<Project>,
}

/// 预览视图 Item 的 object-safe 句柄，经 `Item::as_preview_item` 获取。
pub trait PreviewItemHandle: Send + 'static {
    /// 预览持有的源码 Item。
    fn source_item(&self, cx: &App) -> Box<dyn ItemHandle>;
}

/// 源码派生视图的协议。源码由预览持有，关闭源码标签不会销毁它。
pub trait PreviewItem: Item {
    fn source_item(&self, cx: &App) -> Box<dyn ItemHandle>;
}

impl<T: PreviewItem> PreviewItemHandle for Entity<T> {
    fn source_item(&self, cx: &App) -> Box<dyn ItemHandle> {
        self.read(cx).source_item(cx)
    }
}

/// 从已有源码创建具体预览 Item 的工厂。
pub trait PreviewProvider: Send + Sync + 'static {
    fn supports(&self, path: &Path, cx: &App) -> bool;

    fn create(&self, document: PreviewDocument, cx: &mut App) -> Box<dyn ItemHandle>;
}

enum RegisteredPreview {
    Tab(Arc<dyn PreviewProvider>),
    External(Arc<dyn ExternalPreviewProvider>),
}

/// 注册工作区内的格式预览。同一具体 Provider 类型只注册一次。
pub fn register<P: PreviewProvider>(provider: P, cx: &mut App) {
    ProviderRegistry::register(
        Arc::new(RegisteredPreview::Tab(Arc::new(provider))),
        TypeId::of::<P>(),
        cx,
    );
}

pub(crate) fn source_provider_for(path: &Path, cx: &App) -> Option<Arc<dyn PreviewProvider>> {
    ProviderRegistry::<RegisteredPreview>::find_map(cx, |entry| match entry.as_ref() {
        RegisteredPreview::Tab(provider) if provider.supports(path, cx) => {
            Some(Arc::clone(provider))
        }
        _ => None,
    })
}

/// 用户显式触发的外部源码预览，例如通过系统阅读器打开编译产物。
pub trait ExternalPreviewProvider: Send + Sync + 'static {
    fn supports(&self, item: &dyn ItemHandle, path: &Path, cx: &App) -> bool;

    fn label(&self) -> &'static str;

    fn open(&self, item: Box<dyn ItemHandle>, path: PathBuf, window: &mut Window, cx: &mut App);
}

pub fn register_external_preview<P: ExternalPreviewProvider>(provider: P, cx: &mut App) {
    ProviderRegistry::register(
        Arc::new(RegisteredPreview::External(Arc::new(provider))),
        TypeId::of::<P>(),
        cx,
    );
}

pub(crate) enum SourcePreview {
    Tab {
        provider: Arc<dyn PreviewProvider>,
        path: PathBuf,
        multi_buffer: Entity<MultiBuffer>,
    },
    External {
        provider: Arc<dyn ExternalPreviewProvider>,
        path: PathBuf,
    },
}

impl SourcePreview {
    pub(crate) fn for_item(item: &dyn ItemHandle, cx: &App) -> Option<Self> {
        let path = item.item_path(cx)?;
        ProviderRegistry::<RegisteredPreview>::find_map(cx, |entry| match entry.as_ref() {
            RegisteredPreview::Tab(provider) if provider.supports(&path, cx) => Some(Self::Tab {
                provider: Arc::clone(provider),
                path: path.clone(),
                multi_buffer: item.multi_buffer(cx)?,
            }),
            RegisteredPreview::External(provider) if provider.supports(item, &path, cx) => {
                Some(Self::External {
                    provider: Arc::clone(provider),
                    path: path.clone(),
                })
            }
            _ => None,
        })
    }

    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Tab { .. } => "预览",
            Self::External { provider, .. } => provider.label(),
        }
    }
}

#[cfg(test)]
#[path = "test/preview_tests.rs"]
mod tests;
