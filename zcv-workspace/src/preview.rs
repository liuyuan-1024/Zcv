//! 源码派生预览的协议、注册与能力选择。独立文件由 ItemProvider 打开。

use std::{
    any::TypeId,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{App, Context, Entity, FocusHandle, Subscription, Window};
use zcv_multi_buffer::MultiBuffer;
use zcv_project::Project;

use crate::{
    Item, ItemEvent, ItemHandle, LoadedFile, Pane, PaneEvent, Workspace,
    provider_registry::ProviderRegistry,
};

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

fn source_provider_for(path: &Path, cx: &App) -> Option<Arc<dyn PreviewProvider>> {
    ProviderRegistry::<RegisteredPreview>::find_map(cx, |entry| match entry.as_ref() {
        RegisteredPreview::Tab(provider) if provider.supports(path, cx) => {
            Some(Arc::clone(provider))
        }
        _ => None,
    })
}

/// 用户显式触发的外部源码预览，例如通过系统阅读器或默认浏览器打开。
pub trait ExternalPreviewProvider: Send + Sync + 'static {
    fn supports(&self, item: &dyn ItemHandle, path: &Path, cx: &App) -> bool;

    fn label(&self) -> &'static str;

    fn open(
        &self,
        workspace: &mut Workspace,
        item: Box<dyn ItemHandle>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    );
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
            RegisteredPreview::Tab(provider)
                if provider.supports(&path, cx) && item.multi_buffer(cx).is_some() =>
            {
                Some(Self::Tab {
                    provider: Arc::clone(provider),
                    path: path.clone(),
                })
            }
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

/// 单次预览操作的宿主输入，不持有标签集合或派生状态。
pub(crate) struct PreviewContext {
    pub(crate) project: Entity<Project>,
    pub(crate) open_path: Option<OpenPathCallback>,
}

impl PreviewContext {
    fn create(
        &self,
        source: Box<dyn ItemHandle>,
        provider: &dyn PreviewProvider,
        cx: &mut App,
    ) -> Box<dyn ItemHandle> {
        let path = source.item_path(cx).expect("源码预览必须有文件位置");
        let multi_buffer = source.multi_buffer(cx).expect("源码预览必须有文档模型");
        provider.create(
            PreviewDocument {
                path,
                source_item: source,
                multi_buffer,
                project: self.project.clone(),
                open_path: self.open_path.clone(),
            },
            cx,
        )
    }
}

impl Workspace {
    pub(crate) fn preview_context(&self, cx: &Context<Self>) -> PreviewContext {
        let workspace = cx.weak_entity();
        PreviewContext {
            project: self.project().clone(),
            open_path: Some(Rc::new(move |path, window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.open_path(
                        path,
                        crate::OpenOptions {
                            focus: true,
                            transient: false,
                        },
                        window,
                        cx,
                    );
                });
            })),
        }
    }

    pub(crate) fn toggle_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let context = self.preview_context(cx);
        let external = self
            .pane()
            .update(cx, |pane, cx| toggle_preview(pane, &context, window, cx));
        if let Some((provider, item, path)) = external {
            provider.open(self, item, path, window, cx);
        }
    }
}

fn source_index(pane: &Pane, path: &Path, cx: &App) -> Option<usize> {
    pane.tabs().position(|item| {
        item.as_preview_item(cx).is_none() && item.item_path(cx).as_deref() == Some(path)
    })
}

fn preview_index(pane: &Pane, path: &Path, cx: &App) -> Option<usize> {
    pane.tabs().position(|item| {
        item.as_preview_item(cx).is_some() && item.item_path(cx).as_deref() == Some(path)
    })
}

/// 文件打开与恢复在构造视图之前解析同一源码实体。
pub(crate) fn source_for_file(pane: &Pane, file: LoadedFile, cx: &mut App) -> Box<dyn ItemHandle> {
    if let Some(index) = source_index(pane, file.path(), cx) {
        return pane.tabs().nth(index).unwrap().boxed_clone();
    }
    if let Some(index) = preview_index(pane, file.path(), cx) {
        return pane
            .tabs()
            .nth(index)
            .unwrap()
            .as_preview_item(cx)
            .unwrap()
            .source_item(cx);
    }
    file.build(cx)
}

/// 产品的文件打开策略：临时打开优先展示可用的渲染预览，固定打开显示源码。
pub(crate) fn open_source(
    pane: &mut Pane,
    mut source: Box<dyn ItemHandle>,
    transient: bool,
    context: &PreviewContext,
    window: &mut Window,
    cx: &mut Context<Pane>,
) -> FocusHandle {
    if let Some(path) = source.item_path(cx) {
        if let Some(index) = source_index(pane, &path, cx) {
            if !transient {
                let id = pane.tabs().nth(index).unwrap().item_id();
                pane.promote_transient_tab(id, cx);
            }
            let index = if transient {
                preview_index(pane, &path, cx).unwrap_or(index)
            } else {
                index
            };
            return pane.activate_item_at(index, window, cx);
        }
        if let Some(index) = preview_index(pane, &path, cx) {
            if transient {
                return pane.activate_item_at(index, window, cx);
            }
            source = pane
                .tabs()
                .nth(index)
                .unwrap()
                .as_preview_item(cx)
                .unwrap()
                .source_item(cx);
        }
        if transient
            && source.multi_buffer(cx).is_some()
            && let Some(provider) = source_provider_for(&path, cx)
        {
            let preview = context.create(source, provider.as_ref(), cx);
            return pane.open_item(preview, true, window, cx);
        }
    }
    pane.open_item(source, transient, window, cx)
}

pub(crate) fn open_persistent_preview(
    pane: &mut Pane,
    source: Box<dyn ItemHandle>,
    context: &PreviewContext,
    window: &mut Window,
    cx: &mut Context<Pane>,
) -> Option<FocusHandle> {
    let path = source.item_path(cx)?;
    let provider = source_provider_for(&path, cx)?;
    source.multi_buffer(cx)?;
    if let Some(index) = preview_index(pane, &path, cx) {
        let id = pane.tabs().nth(index)?.item_id();
        pane.promote_transient_tab(id, cx);
        return Some(pane.activate_item_at(index, window, cx));
    }
    let preview = context.create(source, provider.as_ref(), cx);
    Some(pane.add_item_at(preview, None, false, window, cx))
}

pub(crate) type PendingExternalPreview = (
    Arc<dyn ExternalPreviewProvider>,
    Box<dyn ItemHandle>,
    PathBuf,
);

pub(crate) fn toggle_preview(
    pane: &mut Pane,
    context: &PreviewContext,
    window: &mut Window,
    cx: &mut Context<Pane>,
) -> Option<PendingExternalPreview> {
    let item = pane.active_item()?.boxed_clone();
    let item_id = item.item_id();
    let transient = pane.is_transient_item(item_id);
    let focus = if let Some(preview) = item.as_preview_item(cx) {
        let source = preview.source_item(cx);
        let source_id = source.item_id();
        if let Some(index) = pane.index_for_item(source_id) {
            pane.activate_item_at(index, window, cx)
        } else {
            pane.add_item_at(source, None, transient, window, cx)
        }
    } else {
        match SourcePreview::for_item(item.as_ref(), cx)? {
            SourcePreview::External { provider, path } => {
                return Some((provider, item, path));
            }
            SourcePreview::Tab { provider, path } => {
                if let Some(index) = preview_index(pane, &path, cx) {
                    pane.activate_item_at(index, window, cx)
                } else {
                    let index = pane.index_for_item(item_id)?;
                    let preview = context.create(item, provider.as_ref(), cx);
                    pane.add_item_at(preview, Some(index + 1), transient, window, cx)
                }
            }
        }
    };
    window.focus(&focus, cx);
    window.refresh();
    None
}

/// 阅读位置交接消费激活事件，不在标签容器中保存源码或预览位置。
pub(crate) fn observe_pane(pane: &Entity<Pane>, cx: &mut App) -> Subscription {
    cx.subscribe(pane, |pane, event, cx| {
        let PaneEvent::ActivateItem {
            item_id,
            previous_item_id: Some(previous),
        } = event
        else {
            return;
        };
        let outgoing = pane
            .read(cx)
            .tabs()
            .find(|item| item.item_id() == *previous)
            .map(ItemHandle::boxed_clone);
        let incoming = pane
            .read(cx)
            .tabs()
            .find(|item| item.item_id() == *item_id)
            .map(ItemHandle::boxed_clone);
        if let (Some(outgoing), Some(incoming)) = (outgoing, incoming) {
            let path = outgoing.item_path(cx);
            if path.is_some()
                && path == incoming.item_path(cx)
                && let Some(anchor) = outgoing.visible_source_anchor(cx)
            {
                incoming.reveal_source_anchor(anchor, cx);
            }
        }
    })
}

/// 源元数据和编辑事实沿同一订阅传到派生视图，资源更新由格式实现处理。
pub fn subscribe_to_preview_source<T: Item<Event = ItemEvent>>(
    source: &dyn ItemHandle,
    cx: &mut Context<T>,
    update: impl Fn(&mut T, &ItemEvent, &mut Context<T>) + Send + 'static,
) -> Subscription {
    let preview = cx.weak_entity();
    source.subscribe_to_item_events(
        cx,
        Box::new(move |event, cx| {
            if matches!(
                event,
                ItemEvent::PathChanged
                    | ItemEvent::UpdateTab
                    | ItemEvent::UpdateBreadcrumbs
                    | ItemEvent::Edit
            ) {
                let _ = preview.update(cx, |view, cx| {
                    update(view, &event, cx);
                    cx.emit(event);
                    cx.notify();
                });
            }
        }),
    )
}

#[cfg(test)]
#[path = "tests/preview_tests.rs"]
mod tests;
