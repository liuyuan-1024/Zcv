//! ItemProvider 注册表：文件路径 → Workspace Item 的工厂。
//!
//! 具体文件类型（如文本编辑器）的 Item 构造由各 crate 注册，框架打开文件时经注册表分发，不依赖具体视图类型。

use std::{
    any::TypeId,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{App, Context, Entity, Task, Window};
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;

use crate::{Workspace, item::ItemHandle, provider_registry::ProviderRegistry};

type ItemBuilder = Box<dyn FnOnce(&mut App) -> Box<dyn ItemHandle>>;

/// 已加载的文件与按需构造器；文档模型由闭包持有，只有 Pane 确认需要新标签时才创建视图。
pub struct LoadedFile {
    path: PathBuf,
    build: ItemBuilder,
}

impl LoadedFile {
    pub fn new(
        path: PathBuf,
        build: impl FnOnce(&mut App) -> Box<dyn ItemHandle> + 'static,
    ) -> Self {
        Self {
            path,
            build: Box::new(build),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn build(self, cx: &mut App) -> Box<dyn ItemHandle> {
        (self.build)(cx)
    }
}

/// 文件加载协议；视图构造与标签复用由 Pane 决定。
pub trait ItemProvider: Send + Sync + 'static {
    fn supports(&self, path: &Path, cx: &App) -> bool;

    fn load(
        &self,
        path: PathBuf,
        project: Entity<Project>,
        cx: &mut App,
    ) -> Task<anyhow::Result<LoadedFile>>;
}

/// 注册文件 Item Provider。同一具体 Provider 类型只注册一次。
pub fn register_item_provider<P: ItemProvider>(provider: P, cx: &mut App) {
    ProviderRegistry::<dyn ItemProvider>::register(Arc::new(provider), TypeId::of::<P>(), cx);
}

/// 非文件标签的持久化恢复工厂。
///
/// 特殊 Item 只保存稳定类型与自身状态；
/// 恢复时由该工厂基于当前 Project 状态创建新视图。
pub trait SerializedItemProvider: Send + Sync + 'static {
    fn kind(&self) -> &'static str;

    fn restore(
        &self,
        state: serde_json::Value,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>>;
}

/// 注册非文件标签的持久化恢复工厂。同一具体 Provider 类型只注册一次。
pub fn register_serialized_item_provider<P: SerializedItemProvider>(provider: P, cx: &mut App) {
    ProviderRegistry::<dyn SerializedItemProvider>::register(
        Arc::new(provider),
        TypeId::of::<P>(),
        cx,
    );
}

/// 返回最后注册且支持该路径的 Item Provider。
pub(crate) fn item_provider_for_path(path: &Path, cx: &App) -> Option<Arc<dyn ItemProvider>> {
    ProviderRegistry::<dyn ItemProvider>::find(cx, |provider| provider.supports(path, cx))
}

/// 普通打开与布局恢复共用的文件规范化和加载入口。
pub(crate) fn load_file(
    path: PathBuf,
    project: Entity<Project>,
    cx: &mut App,
) -> Task<anyhow::Result<LoadedFile>> {
    let path = match AbsolutePathBuf::canonicalize(&path) {
        Ok(path) => path.into_path_buf(),
        Err(error) => return Task::ready(Err(error.into())),
    };
    let Some(provider) = item_provider_for_path(&path, cx) else {
        return Task::ready(Err(anyhow::anyhow!(
            "文件没有已注册的显示 Provider：{}",
            path.display()
        )));
    };
    provider.load(path, project, cx)
}

/// 返回指定持久化类型的恢复工厂。
pub(crate) fn serialized_item_provider_for_kind(
    kind: &str,
    cx: &App,
) -> Option<Arc<dyn SerializedItemProvider>> {
    ProviderRegistry::<dyn SerializedItemProvider>::find(cx, |provider| provider.kind() == kind)
}

#[cfg(test)]
#[path = "test/item_provider_tests.rs"]
mod tests;
