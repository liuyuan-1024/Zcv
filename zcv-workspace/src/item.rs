//! Item 协议：工作区标签页中文档视图的集成能力。
//!
//! 定义标签页与 Pane/Workspace 的稳定交互，不依赖具体 Editor、具体预览格式或 Pane 内部实现。
//! Item 只通过 `show_pane_toolbar` 与面包屑数据参与工具区；
//! 工具项显隐与 git 投影由装配层按活动 Item 的类型与能力决定，不作为 Item 的能力标志。
//! 预览视图等可选能力通过 [`Item::as_preview_item`] 桥接获取，不占用 Item 主接口。

use std::{
    any::TypeId,
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{
    AnyEntity, AnyView, App, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable, Font,
    Render, SharedString, Subscription, Task, Window,
};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{MultiBuffer, MultiBufferAnchor};
use zcv_project::{FileSaveConflictPolicy, Project};

use crate::{SerializedPaneItem, preview::PreviewItemHandle, searchable::SearchableItemHandle};

/// 光标所处符号的显示名称与稳定导航目标，由文档视图从当前快照派生。
#[derive(Clone, Debug)]
pub struct BreadcrumbSymbol {
    pub name: SharedString,
    pub range: Range<MultiBufferAnchor>,
}

/// Item 向 Pane/Workspace 上报的工作区事件。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ItemEvent {
    /// Item 的稳定身份路径发生变化。
    PathChanged,
    /// 标签标题等内容需要刷新。
    UpdateTab,
    /// 面包屑路径需要刷新。
    UpdateBreadcrumbs,
    /// 文档内容被编辑。
    Edit,
    /// 用户主动滚动导致视口阅读位置变化（被动同步跟随不发射此事件）。
    ScrollChanged,
    /// 用户主动操作失败，需要由工作区向用户展示。
    Error(String),
    /// Item 关联的底层资源已不存在，请求所在 Pane 关闭该标签页。
    Close,
}

pub trait Item: Focusable + EventEmitter<Self::Event> + Render + Sized + 'static {
    type Event;

    fn tab_content_text(&self, cx: &App) -> SharedString;

    /// 自定义标签图标（SVG 资源路径）；None 时由 Pane 按文件路径推断。
    fn tab_icon(&self, _cx: &App) -> Option<SharedString> {
        None
    }

    /// 当前 Item 是否允许 Pane 显示工具区；工具项内容由装配层注册，不经过 Item。
    fn show_pane_toolbar(&self) -> bool {
        true
    }

    fn to_item_events(_event: &Self::Event, _emit: &mut dyn FnMut(ItemEvent)) {}

    fn is_dirty(&self, _cx: &App) -> bool {
        false
    }

    /// 标签去重、持久化与文件操作使用的稳定身份路径。
    fn item_path(&self, _cx: &App) -> Option<PathBuf> {
        None
    }

    /// 固定标签写入布局时的身份描述。
    ///
    /// 默认以单文件路径恢复；
    /// 组合文档等没有单一路径身份的 Item 必须覆盖此方法，返回由宿主注册表重建的 `Custom` 描述。
    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        self.item_path(cx).map(SerializedPaneItem::File)
    }

    /// 当前光标/视图对应的活动路径。组合文档可与标签身份路径不同。
    fn active_path(&self, cx: &App) -> Option<PathBuf> {
        self.item_path(cx)
    }

    /// 当前文档的根内路径片段；根段由 Breadcrumbs 统一添加。
    fn breadcrumbs(
        &self,
        _relative_path: Option<&Path>,
        _cx: &App,
    ) -> Option<(Vec<SharedString>, Option<Font>)> {
        None
    }

    /// 当前光标处的外层到内层符号链。
    fn breadcrumb_symbols(&self, _cx: &App) -> Vec<BreadcrumbSymbol> {
        Vec::new()
    }

    /// 在 Pane 移除 Item 前释放其拥有的外部资源，由 Pane 转交关闭错误。
    fn close(&mut self, _cx: &mut Context<Self>) -> anyhow::Result<()> {
        Ok(())
    }

    /// Item 对应的编辑器文档模型；非文本 Item 返回 None。
    fn multi_buffer(&self, _cx: &App) -> Option<Entity<MultiBuffer>> {
        None
    }

    /// Item 持有的真实文件文档；保存与关闭不依赖当前可见投影。
    fn file_buffers(&self, cx: &App) -> Vec<(Entity<LanguageBuffer>, PathBuf)> {
        self.multi_buffer(cx)
            .map(|buffer| buffer.read(cx).file_buffers(cx))
            .unwrap_or_default()
    }

    /// 把 Item 定位到 UTF-8 字节范围；不支持文本定位的 Item 返回 false。
    fn navigate_to_byte_range(&mut self, _range: Range<usize>, _cx: &mut Context<Self>) -> bool {
        false
    }

    /// 当前视口顶部对应的源码锚点；不支持该能力的 Item 返回 None。
    fn visible_source_anchor(&mut self, _cx: &mut Context<Self>) -> Option<MultiBufferAnchor> {
        None
    }

    /// 按源码锚点揭示位置；不支持该能力的 Item 返回 false。
    fn reveal_source_anchor(
        &mut self,
        _anchor: MultiBufferAnchor,
        _cx: &mut Context<Self>,
    ) -> bool {
        false
    }

    /// 把 Item 定位到源锚点范围（如语法符号名称）；不支持的 Item 返回 false。
    fn navigate_to_anchor_range(
        &mut self,
        _range: Range<MultiBufferAnchor>,
        _cx: &mut Context<Self>,
    ) -> bool {
        false
    }

    /// 定位到 0-indexed 逻辑行列；列按 Unicode scalar value 计数。
    fn navigate_to_line_column(
        &mut self,
        _line: usize,
        _column: usize,
        _cx: &mut Context<Self>,
    ) -> bool {
        false
    }

    /// 当前 Item 是否支持以源码逻辑行列定位，与某个具体坐标是否有效无关。
    fn can_navigate_to_line_column(&self, _cx: &App) -> bool {
        false
    }

    /// 预览视图 Item 把自己暴露给 Pane。
    /// 非预览视图返回 None，无需实现。
    fn as_preview_item(
        &self,
        _self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        None
    }

    /// 可搜索 Item 把自己暴露给搜索条。
    /// 不可搜索的 Item 返回 None，无需实现。
    fn as_searchable(
        &self,
        _self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn SearchableItemHandle>> {
        None
    }

    fn can_save(&self, _cx: &App) -> bool {
        false
    }

    /// 返回当前 Item 中需要用户决定保存版本的源文件路径。
    fn conflicted_file_paths(&self, _cx: &App) -> Vec<PathBuf> {
        Vec::new()
    }

    fn save(
        &mut self,
        _project: Entity<Project>,
        _conflict_policy: FileSaveConflictPolicy,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        Task::ready(Ok(()))
    }

    /// 用磁盘内容还原发生冲突的源文件。
    fn reload_conflicted_files(
        &mut self,
        _project: Entity<Project>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        Task::ready(Err(anyhow::anyhow!("该标签页不支持还原冲突文件")))
    }

    /// 分屏时克隆当前 Item 视图（如共享底层文档模型的独立 Editor）。
    /// 不支持克隆的 Item 返回 `None`，由工作区将原 Item 移动到新分屏。
    fn clone_on_split(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Box<dyn ItemHandle>> {
        None
    }

    fn act_as_type(
        &self,
        type_id: TypeId,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<AnyEntity> {
        (TypeId::of::<Self>() == type_id).then(|| self_handle.clone().into())
    }
}

pub(crate) type ItemEventHandler = Box<dyn Fn(ItemEvent, &mut App) + Send>;

pub trait ItemHandle: Send + 'static {
    fn item_id(&self) -> EntityId;
    fn item_focus_handle(&self, cx: &App) -> FocusHandle;
    fn to_any_view(&self) -> AnyView;
    fn boxed_clone(&self) -> Box<dyn ItemHandle>;
    fn tab_content_text(&self, cx: &App) -> SharedString;
    fn tab_icon(&self, cx: &App) -> Option<SharedString>;
    fn show_pane_toolbar(&self, cx: &App) -> bool;
    fn is_dirty(&self, cx: &App) -> bool;
    fn item_path(&self, cx: &App) -> Option<PathBuf>;
    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem>;
    fn active_path(&self, cx: &App) -> Option<PathBuf>;
    fn close(&self, cx: &mut App) -> anyhow::Result<()>;
    fn multi_buffer(&self, cx: &App) -> Option<Entity<MultiBuffer>>;
    fn file_buffers(&self, cx: &App) -> Vec<(Entity<LanguageBuffer>, PathBuf)>;
    fn navigate_to_byte_range(&self, range: Range<usize>, cx: &mut App) -> bool;
    fn visible_source_anchor(&self, cx: &mut App) -> Option<MultiBufferAnchor>;
    fn reveal_source_anchor(&self, anchor: MultiBufferAnchor, cx: &mut App) -> bool;
    fn navigate_to_anchor_range(&self, range: Range<MultiBufferAnchor>, cx: &mut App) -> bool;
    fn navigate_to_line_column(&self, line: usize, column: usize, cx: &mut App) -> bool;
    fn can_navigate_to_line_column(&self, cx: &App) -> bool;
    fn as_preview_item(&self, cx: &App) -> Option<Box<dyn PreviewItemHandle>>;
    fn as_searchable(&self, cx: &App) -> Option<Box<dyn SearchableItemHandle>>;
    fn can_save(&self, cx: &App) -> bool;
    fn conflicted_file_paths(&self, cx: &App) -> Vec<PathBuf>;
    fn save(
        &self,
        project: Entity<Project>,
        conflict_policy: FileSaveConflictPolicy,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>>;
    fn reload_conflicted_files(
        &self,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>>;
    fn clone_on_split(&self, window: &mut Window, cx: &mut App) -> Option<Box<dyn ItemHandle>>;
    fn act_as_type(&self, type_id: TypeId, cx: &App) -> Option<AnyEntity>;
    fn subscribe_to_item_events(&self, cx: &mut App, handler: ItemEventHandler) -> Subscription;
    fn breadcrumbs(
        &self,
        relative_path: Option<&Path>,
        cx: &App,
    ) -> Option<(Vec<SharedString>, Option<Font>)>;
    fn breadcrumb_symbols(&self, cx: &App) -> Vec<BreadcrumbSymbol>;
}

impl dyn ItemHandle {
    pub fn act_as<T: 'static>(&self, cx: &App) -> Option<Entity<T>> {
        self.act_as_type(TypeId::of::<T>(), cx)?.downcast().ok()
    }
}

impl Clone for Box<dyn ItemHandle> {
    fn clone(&self) -> Self {
        self.boxed_clone()
    }
}

impl<T: Item> ItemHandle for Entity<T> {
    fn item_id(&self) -> EntityId {
        self.entity_id()
    }

    fn item_focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus_handle(cx)
    }

    fn to_any_view(&self) -> AnyView {
        self.clone().into()
    }

    fn boxed_clone(&self) -> Box<dyn ItemHandle> {
        Box::new(self.clone())
    }

    fn tab_content_text(&self, cx: &App) -> SharedString {
        self.read(cx).tab_content_text(cx)
    }

    fn tab_icon(&self, cx: &App) -> Option<SharedString> {
        self.read(cx).tab_icon(cx)
    }

    fn show_pane_toolbar(&self, cx: &App) -> bool {
        self.read(cx).show_pane_toolbar()
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.read(cx).is_dirty(cx)
    }

    fn item_path(&self, cx: &App) -> Option<PathBuf> {
        self.read(cx).item_path(cx)
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        self.read(cx).serialized_pane_item(cx)
    }

    fn active_path(&self, cx: &App) -> Option<PathBuf> {
        self.read(cx).active_path(cx)
    }

    fn close(&self, cx: &mut App) -> anyhow::Result<()> {
        self.update(cx, |item, cx| item.close(cx))
    }

    fn multi_buffer(&self, cx: &App) -> Option<Entity<MultiBuffer>> {
        self.read(cx).multi_buffer(cx)
    }

    fn file_buffers(&self, cx: &App) -> Vec<(Entity<LanguageBuffer>, PathBuf)> {
        self.read(cx).file_buffers(cx)
    }

    fn navigate_to_byte_range(&self, range: Range<usize>, cx: &mut App) -> bool {
        self.update(cx, |item, cx| item.navigate_to_byte_range(range, cx))
    }

    fn visible_source_anchor(&self, cx: &mut App) -> Option<MultiBufferAnchor> {
        self.update(cx, |item, cx| item.visible_source_anchor(cx))
    }

    fn reveal_source_anchor(&self, anchor: MultiBufferAnchor, cx: &mut App) -> bool {
        self.update(cx, |item, cx| item.reveal_source_anchor(anchor, cx))
    }

    fn navigate_to_anchor_range(&self, range: Range<MultiBufferAnchor>, cx: &mut App) -> bool {
        self.update(cx, |item, cx| item.navigate_to_anchor_range(range, cx))
    }

    fn navigate_to_line_column(&self, line: usize, column: usize, cx: &mut App) -> bool {
        self.update(cx, |item, cx| {
            item.navigate_to_line_column(line, column, cx)
        })
    }

    fn can_navigate_to_line_column(&self, cx: &App) -> bool {
        self.read(cx).can_navigate_to_line_column(cx)
    }

    fn as_preview_item(&self, cx: &App) -> Option<Box<dyn PreviewItemHandle>> {
        self.read(cx).as_preview_item(self, cx)
    }

    fn as_searchable(&self, cx: &App) -> Option<Box<dyn SearchableItemHandle>> {
        self.read(cx).as_searchable(self, cx)
    }

    fn can_save(&self, cx: &App) -> bool {
        self.read(cx).can_save(cx)
    }

    fn conflicted_file_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.read(cx).conflicted_file_paths(cx)
    }

    fn save(
        &self,
        project: Entity<Project>,
        conflict_policy: FileSaveConflictPolicy,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>> {
        self.update(cx, |item, cx| {
            item.save(project, conflict_policy, window, cx)
        })
    }

    fn reload_conflicted_files(
        &self,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<()>> {
        self.update(cx, |item, cx| {
            item.reload_conflicted_files(project, window, cx)
        })
    }

    fn clone_on_split(&self, window: &mut Window, cx: &mut App) -> Option<Box<dyn ItemHandle>> {
        self.update(cx, |item, cx| item.clone_on_split(window, cx))
    }

    fn act_as_type(&self, type_id: TypeId, cx: &App) -> Option<AnyEntity> {
        self.read(cx).act_as_type(type_id, self, cx)
    }

    fn subscribe_to_item_events(&self, cx: &mut App, handler: ItemEventHandler) -> Subscription {
        cx.subscribe(self, move |_, event: &T::Event, cx| {
            T::to_item_events(event, &mut |event| handler(event, cx));
        })
    }

    fn breadcrumbs(
        &self,
        relative_path: Option<&Path>,
        cx: &App,
    ) -> Option<(Vec<SharedString>, Option<Font>)> {
        self.read(cx).breadcrumbs(relative_path, cx)
    }

    fn breadcrumb_symbols(&self, cx: &App) -> Vec<BreadcrumbSymbol> {
        self.read(cx).breadcrumb_symbols(cx)
    }
}

/// 为持有 `source_item` 与 `multi_buffer` 字段的源码派生预览视图展开共用的 `Item` 委托方法。
#[macro_export]
macro_rules! delegate_source_preview_item_methods {
    ($fallback_title:expr) => {
        fn tab_content_text(&self, cx: &::gpui::App) -> ::gpui::SharedString {
            self.source_item
                .item_path(cx)
                .and_then(|path| {
                    path.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| ($fallback_title)(cx).to_owned())
                .into()
        }

        fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut($crate::ItemEvent)) {
            emit(event.clone());
        }

        fn serialized_pane_item(&self, cx: &::gpui::App) -> Option<$crate::SerializedPaneItem> {
            self.source_item
                .item_path(cx)
                .map($crate::SerializedPaneItem::Preview)
        }

        fn is_dirty(&self, cx: &::gpui::App) -> bool {
            self.source_item.is_dirty(cx)
        }

        fn item_path(&self, cx: &::gpui::App) -> Option<::std::path::PathBuf> {
            self.source_item.item_path(cx)
        }

        fn multi_buffer(
            &self,
            _cx: &::gpui::App,
        ) -> Option<::gpui::Entity<::zcv_multi_buffer::MultiBuffer>> {
            Some(self.multi_buffer.clone())
        }

        fn as_preview_item(
            &self,
            self_handle: &::gpui::Entity<Self>,
            _cx: &::gpui::App,
        ) -> Option<Box<dyn $crate::PreviewItemHandle>> {
            Some(Box::new(self_handle.clone()))
        }

        fn can_save(&self, cx: &::gpui::App) -> bool {
            self.source_item.can_save(cx)
        }

        fn conflicted_file_paths(&self, cx: &::gpui::App) -> Vec<::std::path::PathBuf> {
            self.source_item.conflicted_file_paths(cx)
        }

        fn save(
            &mut self,
            project: ::gpui::Entity<::zcv_project::Project>,
            conflict_policy: ::zcv_project::FileSaveConflictPolicy,
            window: &mut ::gpui::Window,
            cx: &mut ::gpui::Context<Self>,
        ) -> ::gpui::Task<::anyhow::Result<()>> {
            self.source_item.save(project, conflict_policy, window, cx)
        }

        fn reload_conflicted_files(
            &mut self,
            project: ::gpui::Entity<::zcv_project::Project>,
            window: &mut ::gpui::Window,
            cx: &mut ::gpui::Context<Self>,
        ) -> ::gpui::Task<::anyhow::Result<()>> {
            self.source_item
                .reload_conflicted_files(project, window, cx)
        }
    };
}
