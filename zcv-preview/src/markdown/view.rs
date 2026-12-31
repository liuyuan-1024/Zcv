//! Markdown 预览 Item：观察源码 MultiBuffer，编排文档解析、富媒体渲染、图片引用与选区交互。

mod document_pipeline;
mod images;
mod interaction;
mod media;
mod render;

use std::{any::TypeId, cell::Cell, ops::Range, path::Path, rc::Rc, sync::Arc};

use gpui::{
    AnyEntity, App, Context, CursorStyle, DispatchPhase, Entity, EventEmitter, FocusHandle,
    Focusable, HitboxBehavior, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Render, Subscription, Window, canvas, div, list,
    prelude::*, px,
};
use zcv_actions::{Copy, SelectAll, SelectDown, SelectLeft, SelectRight, SelectUp};
use zcv_editor::Editor;
use zcv_multi_buffer::{MultiBuffer, MultiBufferAnchor, MultiBufferEvent};
use zcv_project::Project;
use zcv_text::Affinity;
use zcv_theme::{color, scale};
use zcv_ui::{Divider, Scrollbar};
use zcv_workspace::{
    Item, ItemEvent, ItemHandle, OpenPathCallback, PreviewDocument, PreviewItem,
    typography_for_window,
};

use crate::markdown::document::Block;

use self::{
    document_pipeline::DocumentPipeline,
    images::PreviewImageStore,
    interaction::SelectionController,
    media::MediaRenderer,
    render::{MarkdownRenderContext, open_markdown_link, render_block},
};

pub(crate) struct MarkdownPreviewView {
    source_item: Box<dyn ItemHandle>,
    multi_buffer: Entity<MultiBuffer>,
    /// 预览解析图片文件文档所需的项目宿主。
    project: Entity<Project>,
    open_path: Option<OpenPathCallback>,
    focus: FocusHandle,
    list_state: ListState,
    scrollbar: Scrollbar<ListState>,
    /// 列表高度缓存所依赖的正文字号与行高；字号缩放变化时重置测量。
    measurement_basis: Option<(Pixels, Pixels)>,
    /// 待执行的滚动揭示请求。以源码锚点保存，重解析或 debounce 后仍能按当前快照解析。
    pending_reveal: Option<MultiBufferAnchor>,
    /// 是否锁定与源码的双向滚动同步（默认锁定）。
    scroll_sync_enabled: bool,
    /// 最近一次已对齐或已同步的垂直滚动偏移，用于区分用户主动滚动与被动跟随。
    last_scroll_y: Rc<Cell<Pixels>>,
    document: DocumentPipeline,
    media: MediaRenderer,
    images: PreviewImageStore,
    interaction: SelectionController,
    _document_subscription: Subscription,
    _item_subscription: Subscription,
}

impl MarkdownPreviewView {
    pub(crate) fn new(document: PreviewDocument, cx: &mut Context<Self>) -> Self {
        let PreviewDocument {
            source_item,
            multi_buffer,
            open_path,
            project,
            ..
        } = document;
        let document_subscription = cx.subscribe(&multi_buffer, |view, _, event, cx| {
            if matches!(event, MultiBufferEvent::TextChanged) {
                view.document.schedule_refresh(cx);
            }
        });
        let item_subscription =
            zcv_workspace::subscribe_to_preview_source(source_item.as_ref(), cx, |_, _, _| {});
        let list_state = ListState::new(0, ListAlignment::Top, px(240.0));
        let language_registry = multi_buffer
            .read(cx)
            .language_registry(cx)
            .expect("源码派生 Markdown 预览要求 MultiBuffer 携带语言注册表；缺少说明装配顺序错误");
        let mut view = Self {
            source_item,
            multi_buffer,
            project,
            open_path,
            focus: cx.focus_handle(),
            scrollbar: Scrollbar::vertical(list_state.clone(), cx.entity_id()),
            list_state,
            measurement_basis: None,
            pending_reveal: None,
            scroll_sync_enabled: true,
            last_scroll_y: Rc::new(Cell::new(Pixels::ZERO)),
            document: DocumentPipeline::new(),
            media: MediaRenderer::new(language_registry),
            images: PreviewImageStore::default(),
            interaction: SelectionController::new(cx),
            _document_subscription: document_subscription,
            _item_subscription: item_subscription,
        };
        view.refresh(cx);
        view
    }

    pub(self) fn refresh(&mut self, cx: &mut Context<Self>) {
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        self.document.parse_snapshot(&snapshot);
        self.reset_list_measurements();
        // 源码已变化：选择坐标空间随块树重建，既有选择失效。
        self.interaction.reset_for_blocks(&self.document.blocks);

        let source_directory = self
            .source_item
            .item_path(cx)
            .and_then(|path| path.parent().map(Path::to_path_buf));
        let project = self.project.clone();
        self.images.sync(
            &self.document.blocks,
            source_directory.as_deref(),
            &project,
            cx,
        );
        let blocks = Arc::clone(&self.document.blocks);
        self.media.restart_for_blocks(&blocks, cx);
        cx.notify();
    }

    /// 块树或字号基准变化后重置虚拟列表高度缓存，同时尽量保留当前逻辑滚动位置。
    fn reset_list_measurements(&self) {
        let count = self.document.blocks.len();
        let previous = self.list_state.logical_scroll_top();
        self.list_state.reset(count);
        if count > 0 {
            self.list_state.scroll_to(ListOffset {
                item_ix: previous.item_ix.min(count - 1),
                offset_in_item: previous.offset_in_item,
            });
        }
    }

    /// 当前视口顶部对应的源码锚点（支持块内连续比例插值）；无块或无布局信息时返回 None。
    fn top_visible_source_anchor(&self, cx: &mut App) -> Option<MultiBufferAnchor> {
        let top = self.list_state.logical_scroll_top();
        let block = self.document.blocks.get(top.item_ix)?;
        let offset = if let Some(bounds) = self.list_state.bounds_for_item(top.item_ix)
            && bounds.size.height > Pixels::ZERO
            && top.offset_in_item > Pixels::ZERO
            && block.source.end > block.source.start
        {
            let fraction = (top.offset_in_item / bounds.size.height).clamp(0.0, 1.0);
            let span = (block.source.end - block.source.start) as f32;
            block.source.start + (span * fraction) as usize
        } else {
            block.source.start
        };
        Some(self.multi_buffer.update(cx, |buffer, cx| {
            let snapshot = buffer.snapshot(cx);
            let clamped = offset.min(snapshot.len_bytes().get());
            snapshot.anchor_at(clamped, Affinity::Before)
        }))
    }

    fn handle_select_all(&mut self, _: &SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
        self.interaction.select_all(cx);
    }

    fn handle_select_left(&mut self, _: &SelectLeft, _window: &mut Window, cx: &mut Context<Self>) {
        self.interaction.select_left(cx);
    }

    fn handle_select_right(
        &mut self,
        _: &SelectRight,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.interaction.select_right(cx);
    }

    fn handle_select_up(&mut self, _: &SelectUp, _window: &mut Window, cx: &mut Context<Self>) {
        self.interaction.select_vertical(true, cx);
    }

    fn handle_select_down(&mut self, _: &SelectDown, _window: &mut Window, cx: &mut Context<Self>) {
        self.interaction.select_vertical(false, cx);
    }

    fn handle_copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        self.interaction.copy_selected(cx);
    }
}

impl EventEmitter<ItemEvent> for MarkdownPreviewView {}

impl Focusable for MarkdownPreviewView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MarkdownPreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.interaction
            .ensure_blink_listeners(&self.focus, window, cx);
        self.interaction
            .sync_cursor_blinking(&self.focus, window, cx);
        let (selection_snapshot, caret) = self.interaction.begin_frame(&self.focus, window, cx);
        let type_scale = typography_for_window(window, cx);
        let basis = (type_scale.content_size(), type_scale.content_line());
        if self.measurement_basis != Some(basis) {
            self.measurement_basis = Some(basis);
            self.reset_list_measurements();
        }
        let blocks = Arc::clone(&self.document.blocks);
        self.media.ensure_math_render(
            &blocks,
            type_scale.content_size(),
            color::current(cx).text,
            cx,
        );
        let source_path = self.source_item.item_path(cx);
        let source_directory = source_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        // 待执行的揭示请求直接通过虚拟列表逻辑偏移定位，不依赖全量预排版整篇文档。
        let reveal_offset = self
            .pending_reveal
            .take()
            .and_then(|anchor| {
                self.multi_buffer.update(cx, |buffer, cx| {
                    buffer.snapshot(cx).anchor_offset(&anchor).ok()
                })
            })
            .map(|offset| offset.get());
        if let Some(offset) = reveal_offset {
            reveal_offset_in_list(&blocks, &self.list_state, &self.last_scroll_y, offset);
        }
        let block_count = blocks.len();
        let block_list = list(
            self.list_state.clone(),
            cx.processor(move |view, index, window, cx| {
                let Some(block) = view.document.blocks.get(index) else {
                    return div().into_any_element();
                };
                let render_context = MarkdownRenderContext {
                    image_documents: &view.images.documents,
                    type_scale,
                    math_images: &view.media.math_images,
                    mermaid_images: &view.media.mermaid_images,
                    selection_layout: &view.interaction.layout,
                    selection: selection_snapshot.clone(),
                    caret,
                    window,
                    cx,
                };
                let mut next_key = 0;
                let is_first = index == 0;
                let is_last = index + 1 == block_count;
                div()
                    .w_full()
                    .px(scale::S6)
                    .when(is_first, |el| el.pt(scale::S6))
                    .when(is_last, |el| el.pb(scale::S6))
                    .when(!is_last, |el| el.pb(scale::S16))
                    .child(render_block(
                        block,
                        &mut next_key,
                        0,
                        index,
                        &render_context,
                    ))
                    .into_any_element()
            }),
        )
        .size_full();
        // 事件表面：插入 hitbox 并注册窗口级鼠标监听，对齐 Editor 的事件接线。
        // 监听是窗口级的，拖拽越出预览区域仍能继续延伸选区。
        // 元素必须排在内容之前：冒泡阶段靠后的兄弟先收到事件，链接等内联交互要先于本表面合成点击，否则会被 stop_propagation 阻断；
        // hitbox 位于滚动条之下，点击滚动条时被其 BlockMouse 遮挡，不会误启选择。
        let view = cx.entity();
        let selection_layout = Rc::clone(&self.interaction.layout);
        let focus = self.focus.clone();
        let autoscroll_line_height = type_scale.content_line();
        let link_source_directory = source_directory.clone();
        let link_open_path = self.open_path.clone();
        let link_heading_anchors = self.document.heading_anchors.clone();
        let event_surface = canvas(
            move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _cx| {
                window.on_mouse_event({
                    let view = view.clone();
                    let selection_layout = selection_layout.clone();
                    let focus = focus.clone();
                    let hitbox = hitbox.clone();
                    let source_directory = link_source_directory.clone();
                    let open_path = link_open_path.clone();
                    let heading_anchors = link_heading_anchors.clone();
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble
                            || event.button != MouseButton::Left
                            || !hitbox.is_hovered_at(event.position, window)
                        {
                            return;
                        }
                        // 链接命中优先于选择：一次按下直接跳转，不落光标。
                        if let Some(target) =
                            selection_layout.borrow().link_for_position(event.position)
                        {
                            open_markdown_link(
                                &target,
                                source_directory.as_deref(),
                                open_path.as_ref(),
                                &heading_anchors,
                                &view,
                                window,
                                cx,
                            );
                            cx.stop_propagation();
                            return;
                        }
                        let Some(offset) =
                            selection_layout.borrow().index_for_position(event.position)
                        else {
                            return;
                        };
                        view.update(cx, |view, cx| {
                            window.focus(&focus, cx);
                            view.interaction.begin_pointer_selection(
                                offset,
                                event.click_count,
                                event.modifiers.shift,
                                cx,
                            );
                        });
                        cx.stop_propagation();
                    }
                });
                window.on_mouse_event({
                    let view = view.clone();
                    let viewport = hitbox.bounds;
                    move |event: &MouseMoveEvent, phase, _window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        view.update(cx, |view, cx| {
                            view.interaction.handle_pointer_move(
                                event.position,
                                event.dragging(),
                                viewport,
                                autoscroll_line_height,
                                cx,
                            );
                        });
                    }
                });
                window.on_mouse_event({
                    let view = view.clone();
                    move |_: &MouseUpEvent, phase, _window, cx| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        view.update(cx, |view, cx| {
                            view.interaction.end_pointer_selection(cx);
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        div()
            .id("markdown-preview")
            .track_focus(&self.focus)
            .key_context("MarkdownPreview")
            .tab_index(0)
            .size_full()
            .on_action(cx.listener(Self::handle_select_all))
            .on_action(cx.listener(Self::handle_copy))
            .on_action(cx.listener(Self::handle_select_left))
            .on_action(cx.listener(Self::handle_select_right))
            .on_action(cx.listener(Self::handle_select_up))
            .on_action(cx.listener(Self::handle_select_down))
            .relative()
            .overflow_hidden()
            .child(event_surface)
            .child(
                div()
                    .id("markdown-preview-scroll-container")
                    .size_full()
                    .text_color(color::current(cx).text)
                    .text_size(type_scale.content_size())
                    .line_height(type_scale.content_line())
                    .cursor(CursorStyle::IBeam)
                    .child(block_list),
            )
            .child(
                // 观测用户主动滚动：在列表完成本帧布局后比较纵向偏移，排除被动跟随。
                canvas(
                    {
                        let list_state = self.list_state.clone();
                        let last_scroll_y = Rc::clone(&self.last_scroll_y);
                        let view = cx.weak_entity();
                        move |_, _, cx| {
                            let current_y = list_state.scroll_px_offset_for_scrollbar().y;
                            if reveal_offset.is_some() {
                                last_scroll_y.set(current_y);
                            } else if (current_y - last_scroll_y.get()).abs() > px(0.5) {
                                last_scroll_y.set(current_y);
                                let view = view.clone();
                                cx.defer(move |cx| {
                                    let _ = view.update(cx, |_, cx| {
                                        cx.emit(ItemEvent::ScrollChanged);
                                    });
                                });
                            }
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(Divider::vertical_scroll_top_fade_overlay(
                self.list_state.clone(),
                color::current(cx).canvas,
            ))
            .child(self.scrollbar.overlay())
    }
}

/// 把源码偏移按块索引与块内比例换算为虚拟列表逻辑偏移，使命中位置对齐到视口顶部。
///
/// 同步写入 `last_scroll_y`，确保被动跟随不会被下一帧误判为用户主动滚动。
fn reveal_offset_in_list(
    blocks: &[Block],
    list_state: &ListState,
    last_scroll_y: &Cell<Pixels>,
    offset: usize,
) {
    let items = blocks.iter().enumerate();
    let entry = items
        .clone()
        .filter(|(_, block)| block.source.start <= offset && offset < block.source.end)
        .max_by_key(|(_, block)| block.source.start)
        .or_else(|| {
            items
                .clone()
                .filter(|(_, block)| block.source.start <= offset)
                .max_by_key(|(_, block)| block.source.start)
        })
        .or_else(|| items.min_by_key(|(_, block)| block.source.start));
    let Some((index, block)) = entry else {
        return;
    };
    let fraction = if block.source.end > block.source.start && offset >= block.source.start {
        ((offset - block.source.start) as f32 / (block.source.end - block.source.start) as f32)
            .clamp(0.0, 1.0)
    } else {
        0.0
    };
    let offset_in_item = list_state
        .bounds_for_item(index)
        .map_or(Pixels::ZERO, |bounds| bounds.size.height * fraction);
    list_state.scroll_to(ListOffset {
        item_ix: index,
        offset_in_item,
    });
    last_scroll_y.set(list_state.scroll_px_offset_for_scrollbar().y);
}

impl Item for MarkdownPreviewView {
    type Event = ItemEvent;

    zcv_workspace::delegate_source_preview_item_methods!(|cx| zcv_i18n::t(
        cx,
        zcv_i18n::key::preview::MARKDOWN_DEFAULT_TITLE
    ));

    fn navigate_to_byte_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> bool {
        let len = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx).len_bytes().get());
        if range.end > len {
            return false;
        }
        let anchor = self.multi_buffer.update(cx, |buffer, cx| {
            buffer.snapshot(cx).anchor_at(range.start, Affinity::Before)
        });
        self.pending_reveal = Some(anchor);
        cx.notify();
        true
    }

    fn navigate_to_line_column(
        &mut self,
        line: usize,
        column: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.source_item.navigate_to_line_column(line, column, cx) {
            return false;
        }
        if let Some(editor) = self.source_item.act_as::<Editor>(cx) {
            let anchor = editor.read(cx).cursor_anchor();
            self.pending_reveal = Some(anchor);
            cx.notify();
        }
        true
    }

    fn can_navigate_to_line_column(&self, cx: &App) -> bool {
        self.source_item.can_navigate_to_line_column(cx)
    }

    fn visible_source_anchor(&mut self, cx: &mut Context<Self>) -> Option<MultiBufferAnchor> {
        self.top_visible_source_anchor(cx)
    }

    fn reveal_source_anchor(&mut self, anchor: MultiBufferAnchor, cx: &mut Context<Self>) -> bool {
        self.pending_reveal = Some(anchor);
        cx.notify();
        true
    }

    fn act_as_type(
        &self,
        type_id: TypeId,
        self_handle: &Entity<Self>,
        cx: &App,
    ) -> Option<AnyEntity> {
        if type_id == TypeId::of::<Self>() {
            Some(self_handle.clone().into())
        } else if type_id == TypeId::of::<Editor>() {
            self.source_item.act_as_type(type_id, cx)
        } else {
            None
        }
    }
}

impl PreviewItem for MarkdownPreviewView {
    fn source_item(&self, _cx: &App) -> Box<dyn ItemHandle> {
        self.source_item.boxed_clone()
    }

    fn supports_scroll_sync(&self, _cx: &App) -> bool {
        true
    }

    fn is_scroll_sync_enabled(&self, _cx: &App) -> bool {
        self.scroll_sync_enabled
    }

    fn toggle_scroll_sync(&mut self, cx: &mut Context<Self>) {
        self.scroll_sync_enabled = !self.scroll_sync_enabled;
        if self.scroll_sync_enabled {
            let source = self.source_item.boxed_clone();
            let preview = cx.weak_entity();
            cx.defer(move |cx| {
                if let Some(anchor) = source.visible_source_anchor(cx) {
                    let _ = preview.update(cx, |view, cx| {
                        view.reveal_source_anchor(anchor, cx);
                    });
                }
            });
        }
        cx.notify();
    }
}

#[cfg(test)]
#[path = "view/tests/view_tests.rs"]
mod tests;
