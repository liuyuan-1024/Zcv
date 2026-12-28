//! 源码派生预览的协议、注册与能力选择。独立文件由 ItemProvider 打开。

use std::{
    any::TypeId,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use anyhow::Context as _;
use gpui::{App, Context, Entity, EntityId, FocusHandle, Subscription, Window};
use zcv_multi_buffer::MultiBuffer;
use zcv_project::{FileSaveConflictPolicy, Project};

use crate::{
    Item, ItemEvent, ItemHandle, LoadedFile, OpenOptions, Pane, SplitDirection, Workspace,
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

    /// 当前预览格式是否支持与源码双向滚动同步。
    fn supports_scroll_sync(&self, cx: &App) -> bool;

    /// 当前预览是否已锁定与源码的双向滚动同步。
    fn is_scroll_sync_enabled(&self, cx: &App) -> bool;

    /// 切换预览与源码的双向滚动同步锁定状态。
    fn toggle_scroll_sync(&self, cx: &mut App);
}

/// 源码派生视图的协议。源码由预览持有，关闭源码标签不会销毁它。
pub trait PreviewItem: Item {
    fn source_item(&self, cx: &App) -> Box<dyn ItemHandle>;

    fn supports_scroll_sync(&self, _cx: &App) -> bool {
        false
    }

    fn is_scroll_sync_enabled(&self, _cx: &App) -> bool {
        false
    }

    fn toggle_scroll_sync(&mut self, _cx: &mut Context<Self>) {}
}

impl<T: PreviewItem> PreviewItemHandle for Entity<T> {
    fn source_item(&self, cx: &App) -> Box<dyn ItemHandle> {
        self.read(cx).source_item(cx)
    }

    fn supports_scroll_sync(&self, cx: &App) -> bool {
        self.read(cx).supports_scroll_sync(cx)
    }

    fn is_scroll_sync_enabled(&self, cx: &App) -> bool {
        self.read(cx).is_scroll_sync_enabled(cx)
    }

    fn toggle_scroll_sync(&self, cx: &mut App) {
        self.update(cx, |preview, cx| preview.toggle_scroll_sync(cx));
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
    fn supports(&self, path: &Path, cx: &App) -> bool;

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

pub(crate) enum PreviewAction {
    Source(Box<dyn PreviewItemHandle>),
    Tab {
        provider: Arc<dyn PreviewProvider>,
        path: PathBuf,
    },
    External {
        provider: Arc<dyn ExternalPreviewProvider>,
        path: PathBuf,
    },
}

impl Workspace {
    /// 外部预览只消费已落盘的源码，发生冲突时禁止覆盖。
    pub fn save_preview_source(
        &self,
        item: &dyn ItemHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> impl Future<Output = anyhow::Result<()>> + use<> {
        let save = item.save(
            self.project().clone(),
            FileSaveConflictPolicy::Reject,
            window,
            cx,
        );
        async move { save.await.context("保存预览源文件失败") }
    }
}

impl PreviewAction {
    pub(crate) fn for_item(item: &dyn ItemHandle, cx: &App) -> Option<Self> {
        if let Some(preview) = item.as_preview_item(cx) {
            return Some(Self::Source(preview));
        }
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
            RegisteredPreview::External(provider)
                if provider.supports(&path, cx)
                    && item
                        .multi_buffer(cx)
                        .is_some_and(|mb| mb.read(cx).singleton_source().is_some()) =>
            {
                Some(Self::External {
                    provider: Arc::clone(provider),
                    path: path.clone(),
                })
            }
            _ => None,
        })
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
                        OpenOptions {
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

    pub(crate) fn toggle_preview(
        &mut self,
        item_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((origin, item)) = self.panes().into_iter().find_map(|pane| {
            let item = pane.read(cx).active_item()?;
            (item.item_id() == item_id).then(|| (pane, item.boxed_clone()))
        }) else {
            return;
        };
        let transient = origin.read(cx).is_transient_item(item_id);
        let Some(action) = PreviewAction::for_item(item.as_ref(), cx) else {
            return;
        };
        let target = match action {
            PreviewAction::External { provider, path } => {
                provider.open(self, item, path, window, cx);
                return;
            }
            PreviewAction::Source(preview) => {
                let source = preview.source_item(cx);
                let id = source.item_id();
                if self.activate_preview_target(|pane, _| pane.index_for_item(id), window, cx) {
                    return;
                }
                source
            }
            PreviewAction::Tab { provider, path } => {
                if self.activate_preview_target(
                    |pane, cx| preview_index(pane, &path, cx),
                    window,
                    cx,
                ) {
                    return;
                }
                let anchor = item.visible_source_anchor(cx);
                let preview = self.preview_context(cx).create(item, provider.as_ref(), cx);
                if let Some(anchor) = anchor {
                    preview.reveal_source_anchor(anchor, cx);
                }
                preview
            }
        };

        let pane = self.find_or_create_adjacent_pane(&origin, SplitDirection::Right, window, cx);
        pane.update(cx, |pane, cx| {
            pane.add_item_at(target, None, transient, window, cx);
        });
        self.activate_pane(pane, window, cx);
    }

    fn activate_preview_target(
        &mut self,
        find: impl Fn(&Pane, &App) -> Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        for pane in self.panes() {
            if let Some(index) = find(pane.read(cx), cx) {
                pane.update(cx, |pane, cx| pane.activate_item_at(index, window, cx));
                self.activate_pane(pane, window, cx);
                return true;
            }
        }
        false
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

/// 源元数据、编辑与双向视口滚动同步统一由此订阅转发。
///
/// 只有用户主动滚动发射的 `ItemEvent::ScrollChanged` 会触发同步，被动对齐不回传事件，
/// 天然避免双向回弹循环；同步行为与 Pane/分屏拓扑无关。
pub fn subscribe_to_preview_source<T: PreviewItem<Event = ItemEvent>>(
    source: &dyn ItemHandle,
    cx: &mut Context<T>,
    update: impl Fn(&mut T, &ItemEvent, &mut Context<T>) + Send + 'static,
) -> Subscription {
    let preview = cx.weak_entity();
    let source_for_scroll = source.boxed_clone();
    let source_sub = source.subscribe_to_item_events(
        cx,
        Box::new(move |event, cx| match event {
            ItemEvent::PathChanged => {
                let _ = preview.update(cx, |view, cx| {
                    update(view, &event, cx);
                    cx.emit(ItemEvent::PathChanged);
                    cx.emit(ItemEvent::UpdateBreadcrumbs);
                    cx.notify();
                });
            }
            ItemEvent::UpdateTab | ItemEvent::Edit | ItemEvent::Close => {
                let _ = preview.update(cx, |view, cx| {
                    update(view, &event, cx);
                    cx.emit(event);
                    cx.notify();
                });
            }
            ItemEvent::ScrollChanged => {
                let preview = preview.clone();
                let source = source_for_scroll.boxed_clone();
                cx.defer(move |cx| {
                    let Some(preview) = preview.upgrade() else {
                        return;
                    };
                    if !preview.read(cx).is_scroll_sync_enabled(cx) {
                        return;
                    }
                    if let Some(anchor) = source.visible_source_anchor(cx) {
                        preview.update(cx, |view, cx| {
                            view.reveal_source_anchor(anchor, cx);
                        });
                    }
                });
            }
            // 预览视图仅展示文件路径面包屑（随 PathChanged 刷新），不转发源码的光标/符号面包屑事件。
            ItemEvent::UpdateBreadcrumbs | ItemEvent::Error(_) => {}
        }),
    );

    let source_for_reverse = source.boxed_clone();
    let preview_self = cx.entity();
    let reverse_sub = cx.subscribe(&preview_self, move |view, preview, event, cx| {
        if *event != ItemEvent::ScrollChanged || !view.is_scroll_sync_enabled(cx) {
            return;
        }
        let preview = preview.downgrade();
        let source = source_for_reverse.boxed_clone();
        cx.defer(move |cx| {
            let Some(preview) = preview.upgrade() else {
                return;
            };
            if !preview.read(cx).is_scroll_sync_enabled(cx) {
                return;
            }
            if let Some(anchor) = preview.update(cx, |view, cx| view.visible_source_anchor(cx)) {
                source.reveal_source_anchor(anchor, cx);
            }
        });
    });

    Subscription::join(source_sub, reverse_sub)
}

#[cfg(test)]
#[path = "tests/preview_tests.rs"]
mod tests;
