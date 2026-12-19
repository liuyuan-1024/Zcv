//! 可复用于不同滚动容器的滚动条。

use core::panic::Location;
use std::{cell::Cell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Corners, CursorStyle, DefiniteLength, DispatchPhase, Div, Element,
    ElementId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, ScrollEvent, ScrollHandle, Style, Styled, UniformListDecoration,
    UniformListScrollHandle, Window, div, fill, point, px, relative, size,
};
use zcv_theme::{color, scale};

const WIDTH: DefiniteLength = scale::S6;
/// 滑块距滚动视口边缘与轨道两端的统一留白（交互命中区同宽扩展到边缘）。
const INSET: DefiniteLength = scale::S2;
/// thumb 最小高度。
pub(crate) const MIN_THUMB_SIZE: Pixels = px(25.);

/// 统一滚动条所需的滚动容器接口。
///
/// 该抽象属于 UI 层，使滚动条不依赖某一种列表实现。
pub trait ScrollableHandle: 'static + Clone {
    fn max_offset(&self) -> Point<Pixels>;
    fn set_offset(&self, point: Point<Pixels>);
    fn offset(&self) -> Point<Pixels>;
    fn drag_started(&self) {}
    fn drag_ended(&self) {}
}

#[derive(Clone, Copy)]
enum ScrollbarAxis {
    Vertical,
    Horizontal,
}

impl ScrollbarAxis {
    fn max_offset(self, offset: Point<Pixels>) -> Pixels {
        match self {
            Self::Vertical => offset.y,
            Self::Horizontal => offset.x,
        }
    }

    fn coordinate(self, point: Point<Pixels>) -> Pixels {
        match self {
            Self::Vertical => point.y,
            Self::Horizontal => point.x,
        }
    }

    fn set_offset(self, point: &mut Point<Pixels>, value: Pixels) {
        match self {
            Self::Vertical => point.y = value,
            Self::Horizontal => point.x = value,
        }
    }
}

impl ScrollableHandle for UniformListScrollHandle {
    fn max_offset(&self) -> Point<Pixels> {
        self.0.borrow().base_handle.max_offset()
    }

    fn set_offset(&self, point: Point<Pixels>) {
        self.0.borrow().base_handle.set_offset(point);
    }

    fn offset(&self) -> Point<Pixels> {
        self.0.borrow().base_handle.offset()
    }
}

impl ScrollableHandle for ListState {
    fn max_offset(&self) -> Point<Pixels> {
        self.max_offset_for_scrollbar()
    }

    fn set_offset(&self, point: Point<Pixels>) {
        self.set_offset_from_scrollbar(point);
    }

    fn offset(&self) -> Point<Pixels> {
        self.scroll_px_offset_for_scrollbar()
    }

    fn drag_started(&self) {
        self.scrollbar_drag_started();
    }

    fn drag_ended(&self) {
        self.scrollbar_drag_ended();
    }
}

impl ScrollableHandle for ScrollHandle {
    fn max_offset(&self) -> Point<Pixels> {
        self.max_offset()
    }

    fn set_offset(&self, point: Point<Pixels>) {
        self.set_offset(point);
    }

    fn offset(&self) -> Point<Pixels> {
        self.offset()
    }
}

/// 共享垂直滚动条，可作为统一列表的 decoration 使用。
#[derive(Clone)]
pub struct Scrollbar<T: ScrollableHandle> {
    handle: T,
    axis: ScrollbarAxis,
    interaction: Rc<ScrollbarInteraction>,
}

impl<T: ScrollableHandle> Scrollbar<T> {
    pub fn vertical(handle: T) -> Self {
        Self {
            handle,
            axis: ScrollbarAxis::Vertical,
            interaction: Rc::new(ScrollbarInteraction::default()),
        }
    }

    pub fn horizontal(handle: T) -> Self {
        Self {
            handle,
            axis: ScrollbarAxis::Horizontal,
            interaction: Rc::new(ScrollbarInteraction::default()),
        }
    }

    /// 以覆盖层形式挂载到相对定位的滚动容器上，统一对齐视口边界。
    pub fn overlay(&self) -> Div {
        div().absolute().inset_0().child(self.clone())
    }
}

impl<T: ScrollableHandle> IntoElement for Scrollbar<T> {
    type Element = ScrollbarElement<T>;

    fn into_element(self) -> Self::Element {
        ScrollbarElement {
            handle: self.handle,
            axis: self.axis,
            interaction: self.interaction,
            origin: point(Pixels::ZERO, Pixels::ZERO),
        }
    }
}

impl<T: ScrollableHandle> UniformListDecoration for Scrollbar<T> {
    fn compute(
        &self,
        _visible_range: Range<usize>,
        _bounds: Bounds<Pixels>,
        scroll_offset: Point<Pixels>,
        _item_height: Pixels,
        _item_count: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        ScrollbarElement {
            handle: self.handle.clone(),
            axis: self.axis,
            interaction: Rc::clone(&self.interaction),
            origin: point(-scroll_offset.x, -scroll_offset.y),
        }
        .into_any_element()
    }
}

/// 滚动条滑块的唯一交互状态机。
///
/// 渲染阶段只读此状态，鼠标与滚轮事件作为唯一写入入口，状态实际变化时统一触发重绘，避免渲染期临时探测悬停导致刷新滞后。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum ThumbState {
    #[default]
    Idle,
    Hovered,
    Dragging {
        last_mouse_position: Pixels,
        /// 拖拽期间的乐观位置。
        /// 滚动容器异步更新时，不能每次都回读可能滞后的 offset。
        drag_scroll_position: Pixels,
    },
}

impl ThumbState {
    fn is_dragging(self) -> bool {
        matches!(self, Self::Dragging { .. })
    }
}

#[derive(Default)]
struct ScrollbarInteraction(Cell<ThumbState>);

impl ScrollbarInteraction {
    fn state(&self) -> ThumbState {
        self.0.get()
    }

    fn set_state(&self, next: ThumbState, window: &mut Window) {
        if self.0.get() != next {
            self.0.set(next);
            window.refresh();
        }
    }

    fn sync_hover(&self, hovered: bool, window: &mut Window) {
        let next = if hovered {
            ThumbState::Hovered
        } else {
            ThumbState::Idle
        };
        self.set_state(next, window);
    }

    fn finish_drag(
        &self,
        hovered: bool,
        handle: &impl ScrollableHandle,
        window: &mut Window,
    ) -> bool {
        if !self.state().is_dragging() {
            return false;
        }
        handle.drag_ended();
        self.sync_hover(hovered, window);
        true
    }
}

/// 纯几何：在长度为 `track_length` 的轨道上，由内容滚动范围与当前位置推导 thumb。
///
/// 返回 `(thumb_length, thumb_position, scroll_per_pixel)`；
/// `thumb_position` 相对轨道起点（不含 padding），内容不高于视口时返回 None。
///
/// 公式：
/// - total = max_scroll + track_length（内容总高，轨道长度即视口长度）
/// - thumb_length = track_length × track_length/total，夹 [MIN_THUMB_SIZE, track_length]
/// - travel = track_length − thumb_length（thumb 行程），下限 1px 防除零
/// - scroll_per_pixel = max_scroll / travel
/// - thumb_position = clamp(scroll_top, 0, max_scroll) / scroll_per_pixel
pub fn thumb_geometry(
    track_length: Pixels,
    max_scroll: Pixels,
    scroll_top: Pixels,
) -> Option<(Pixels, Pixels, f32)> {
    if max_scroll <= Pixels::ZERO || track_length <= Pixels::ZERO {
        return None;
    }
    let total = max_scroll + track_length;
    let thumb_length = (track_length * (track_length / total))
        .max(MIN_THUMB_SIZE)
        .min(track_length);
    let travel = (track_length - thumb_length).max(px(1.));
    let scroll_per_pixel = max_scroll / travel;
    let scroll_position = scroll_top.clamp(Pixels::ZERO, max_scroll);
    let thumb_position = scroll_position / scroll_per_pixel;
    Some((thumb_length, thumb_position, scroll_per_pixel))
}

/// 滚动条的可渲染元素；通常通过 [`Scrollbar`] 构造。
pub struct ScrollbarElement<T: ScrollableHandle> {
    handle: T,
    axis: ScrollbarAxis,
    interaction: Rc<ScrollbarInteraction>,
    origin: Point<Pixels>,
}

/// 滚动条在布局阶段计算出的交互区域与滑块位置。
pub struct ScrollbarLayout {
    hitbox: Hitbox,
    thumb_bounds: Bounds<Pixels>,
    scroll_per_pixel: f32,
}

impl<T: ScrollableHandle> Element for ScrollbarElement<T> {
    type RequestLayoutState = ();
    type PrepaintState = Option<ScrollbarLayout>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let viewport_bounds = Bounds::new(bounds.origin + self.origin, bounds.size);
        let max_scroll = self.axis.max_offset(self.handle.max_offset());
        let width = scale::to_pixels(WIDTH, window);
        let inset = scale::to_pixels(INSET, window);
        let track_length = match self.axis {
            ScrollbarAxis::Vertical => (viewport_bounds.size.height - inset * 2.).max(Pixels::ZERO),
            ScrollbarAxis::Horizontal => {
                (viewport_bounds.size.width - inset * 2.).max(Pixels::ZERO)
            }
        };
        let (thumb_length, thumb_position, scroll_per_pixel) = thumb_geometry(
            track_length,
            max_scroll,
            -self.axis.max_offset(self.handle.offset()),
        )?;
        let thumb_position = inset + thumb_position;
        let thumb_bounds = match self.axis {
            ScrollbarAxis::Vertical => Bounds::new(
                point(
                    viewport_bounds.right() - width - inset,
                    viewport_bounds.top() + thumb_position,
                ),
                size(width, thumb_length),
            ),
            ScrollbarAxis::Horizontal => Bounds::new(
                point(
                    viewport_bounds.left() + thumb_position,
                    viewport_bounds.bottom() - width - inset,
                ),
                size(thumb_length, width),
            ),
        };
        // 可见滑块保持紧凑；交互区域扩展到右侧边缘，避免细滑块难以命中。
        let interaction_bounds = match self.axis {
            ScrollbarAxis::Vertical => Bounds::new(
                point(thumb_bounds.left() - inset, thumb_bounds.top()),
                size(
                    thumb_bounds.size.width + inset * 2.,
                    thumb_bounds.size.height,
                ),
            ),
            ScrollbarAxis::Horizontal => Bounds::new(
                point(thumb_bounds.left(), thumb_bounds.top() - inset),
                size(
                    thumb_bounds.size.width,
                    thumb_bounds.size.height + inset * 2.,
                ),
            ),
        };

        Some(ScrollbarLayout {
            hitbox: window
                .insert_hitbox(interaction_bounds, HitboxBehavior::BlockMouseExceptScroll),
            thumb_bounds,
            scroll_per_pixel,
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        layout: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(ScrollbarLayout {
            hitbox,
            thumb_bounds,
            scroll_per_pixel,
        }) = layout.take()
        else {
            // 内容缩短不再需要滚动条时复位交互状态，避免残留悬停或拖动态。
            if self.interaction.state().is_dragging() {
                self.handle.drag_ended();
            }
            self.interaction.0.set(ThumbState::Idle);
            return;
        };
        let state = self.interaction.state();
        let colors = color::current(cx);
        let thumb_color = match state {
            ThumbState::Dragging { .. } => colors.scrollbar_thumb_active_background,
            ThumbState::Hovered => colors.scrollbar_thumb_hover_background,
            ThumbState::Idle => colors.scrollbar_thumb_background,
        };
        window.paint_quad(fill(thumb_bounds, thumb_color).corner_radii(Corners::all(
            thumb_bounds.size.width.min(thumb_bounds.size.height) / 2.,
        )));

        if state.is_dragging() {
            window.set_window_cursor_style(CursorStyle::Arrow);
        } else {
            window.set_cursor_style(CursorStyle::Arrow, &hitbox);
        }

        let interaction = Rc::clone(&self.interaction);
        let handle = self.handle.clone();
        let move_hitbox = hitbox.clone();
        let axis = self.axis;
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            match interaction.state() {
                ThumbState::Dragging {
                    last_mouse_position,
                    drag_scroll_position,
                } if event.dragging() => {
                    let position = axis.coordinate(event.position);
                    let delta = position - last_mouse_position;
                    let max_scroll = axis.max_offset(handle.max_offset());
                    let scroll_position = (drag_scroll_position + delta * scroll_per_pixel)
                        .clamp(Pixels::ZERO, max_scroll);
                    interaction.0.set(ThumbState::Dragging {
                        last_mouse_position: position,
                        drag_scroll_position: scroll_position,
                    });
                    let mut offset = handle.offset();
                    axis.set_offset(&mut offset, -scroll_position);
                    handle.set_offset(offset);
                    window.refresh();
                    cx.stop_propagation();
                }
                ThumbState::Dragging { .. } => {
                    // 兜底：鼠标在窗口外松开后移回时结束拖动态。
                    interaction.finish_drag(move_hitbox.is_hovered(window), &handle, window);
                }
                ThumbState::Idle | ThumbState::Hovered if !event.dragging() => {
                    interaction.sync_hover(move_hitbox.is_hovered(window), window);
                }
                ThumbState::Idle | ThumbState::Hovered => {}
            }
        });

        let interaction = Rc::clone(&self.interaction);
        let scroll_hitbox = hitbox.clone();
        window.on_mouse_event(move |_: &ScrollEvent, phase, window, _| {
            if phase == DispatchPhase::Bubble && !interaction.state().is_dragging() {
                interaction.sync_hover(scroll_hitbox.is_hovered(window), window);
            }
        });

        let interaction = Rc::clone(&self.interaction);
        let handle = self.handle.clone();
        let down_hitbox = hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            // 不能依赖 is_hovered：终端刚接收键盘输入时，框架会暂时关闭悬停状态。
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !down_hitbox.bounds.contains(&event.position)
            {
                return;
            }
            let drag_scroll_position = (-axis.max_offset(handle.offset()))
                .clamp(Pixels::ZERO, axis.max_offset(handle.max_offset()));
            interaction.set_state(
                ThumbState::Dragging {
                    last_mouse_position: axis.coordinate(event.position),
                    drag_scroll_position,
                },
                window,
            );
            handle.drag_started();
            cx.stop_propagation();
        });

        let interaction = Rc::clone(&self.interaction);
        let handle = self.handle.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            if interaction.finish_drag(hitbox.is_hovered(window), &handle, window) {
                cx.stop_propagation();
            }
        });
    }
}

#[cfg(test)]
#[path = "tests/scrollbar_tests.rs"]
mod tests;
