//! 声明式 `1px` 发丝分隔线原语：统一区分「结构骨架线」与「面板内弱分割线」。

use std::{cell::RefCell, rc::Rc};

use gpui::{
    App, Axis, BorderStyle, Bounds, Corners, CursorStyle, Deferred, DispatchPhase, Div, Edges,
    Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, IntoElement, Modifiers,
    MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, Rgba, ScrollHandle, SharedString,
    Stateful, Style, Window, canvas, deferred, div, linear_color_stop, linear_gradient, point,
    prelude::*, px, quad, relative, size, transparent_black,
};
use zcv_theme::{color, fixed};

use crate::{CANVAS_RADIUS, ScrollableHandle, on_hitbox_press};

/// 分隔线语义强度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DividerTone {
    /// 结构骨架分隔线（`colors.border`）：窗口、面板、标签栏与停靠容器边界。
    Structural,
    /// 面板内弱分隔线（`colors.border_variant`）：表格/提交图列线、面板次级行与区块分组。
    Subtle,
}

impl DividerTone {
    /// 读取当前主题下该强度对应的边线颜色。
    pub fn color(self, cx: &App) -> Rgba {
        let colors = color::current(cx);
        match self {
            Self::Structural => colors.border,
            Self::Subtle => colors.border_variant,
        }
    }
}

/// 圆角画布的单侧边缘，供 [`Divider::paint_resize_edge`] 绘制贴合 `CANVAS_RADIUS` 的高亮弧边。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasEdge {
    Left,
    Right,
    Top,
    Bottom,
}

/// 可拖拽边界手柄的交互形态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeHandleKind {
    /// 仅提供热区、缩放光标与拖拽/双击交互；高亮弧边由外层按实际相邻圆角画布分段绘制（Dock / 分屏单轴）。
    Overlay(Axis),
    /// 横纵分屏线汇聚形成的十字交叉点，支持一次拖拽同时调整宽高。
    Intersection,
    /// 容器内部无圆角的直线分隔（如表格/提交图列宽拖拽）。
    Straight(Axis),
}

impl ResizeHandleKind {
    /// 对应拖拽方向的缩放光标。
    pub fn cursor_style(self) -> CursorStyle {
        match self {
            Self::Overlay(Axis::Horizontal) | Self::Straight(Axis::Vertical) => {
                CursorStyle::ResizeLeftRight
            }
            Self::Overlay(Axis::Vertical) | Self::Straight(Axis::Horizontal) => {
                CursorStyle::ResizeUpDown
            }
            Self::Intersection => CursorStyle::Crosshair,
        }
    }
}

/// 拖拽边界的生命周期阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeDragPhase {
    /// 左键在热区内按下，进入拖拽态。
    Start,
    /// 拖拽期间指针发生位移。
    Move,
    /// 左键释放或窗口外异常失焦兜底结束拖拽态。
    End,
}

/// 拖拽边界事件传递给容器的指针几何快照。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResizeDragEvent {
    /// 当前拖拽生命周期阶段。
    pub phase: ResizeDragPhase,
    /// 指针当前在窗口坐标系中的位置。
    pub position: Point<Pixels>,
    /// 相对上一次移动事件（或按下起点）的位移增量；`Start` / `End` 阶段为零。
    pub delta: Point<Pixels>,
    /// 本次拖拽按下的起始位置。
    pub start_position: Point<Pixels>,
    /// 当前按下的键盘修饰键（例如按住 Option/Alt 临时禁用磁吸）。
    pub modifiers: Modifiers,
}

/// 单个可拖拽边界的拖拽态锚点（仅在左键按下至释放期间存在）。
#[derive(Clone, Copy)]
struct ResizeDragAnchor {
    start_position: Point<Pixels>,
    last_position: Point<Pixels>,
    moved: bool,
}

/// 声明式 `1px` 发丝分隔线原语。
pub struct Divider;

impl Divider {
    /// 全应用统一的可拖拽分隔线热区尺寸（居中覆盖在目标画布边缘两侧）。
    pub const RESIZE_HITBOX: Pixels = px(6.0);

    /// 横纵分屏线十字交叉点的四向拖拽热区尺寸。
    pub const INTERSECTION_HITBOX: Pixels = px(14.0);

    /// 拖拽边缘高亮的圆角弧边线宽。
    const RESIZE_STROKE: Pixels = px(1.5);

    /// 结构栏与滚动内容区边界的柔和背景色渐隐高度。
    const EDGE_FADE_HEIGHT: Pixels = px(6.0);

    /// 滚动溢出检测阈值：屏蔽子像素舍入抖动。
    const SCROLL_OVERFLOW_EPSILON: Pixels = px(0.5);

    /// 水平结构分隔线（全宽 × `1px`，`colors.border`）：用于浮层内部（`elevated_surface` 底色上）与结构边界分隔。
    pub fn horizontal(cx: &App) -> Div {
        div()
            .w_full()
            .h(fixed::HAIRLINE)
            .flex_shrink_0()
            .bg(DividerTone::Structural.color(cx))
    }

    /// 水平弱分隔线（全宽 × `1px`，`colors.border_variant`）：用于面板与编辑区内部区块分隔。
    pub fn horizontal_subtle(cx: &App) -> Div {
        div()
            .w_full()
            .h(fixed::HAIRLINE)
            .flex_shrink_0()
            .bg(DividerTone::Subtle.color(cx))
    }

    /// 贴在容器底边外侧、由画布背景色向下淡出的渐隐遮罩（用于代码吸顶作用域底部柔和滚动裁切边缘）。
    pub fn bottom_fade(cx: &App) -> Deferred {
        let fade_bg = color::current(cx).canvas;
        deferred(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_full()
                .h(Self::EDGE_FADE_HEIGHT)
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(fade_bg, 0.0),
                    linear_color_stop(fade_bg.opacity(0.0), 1.0),
                )),
        )
    }

    /// 在竖向滚动视口顶缘绘制由画布背景色向下淡出的渐隐遮罩（仅在滚离顶部时由调用方绘制）。
    pub fn paint_top_fade(bounds: Bounds<Pixels>, fade_bg: Rgba, window: &mut Window) {
        let fade_height = Self::EDGE_FADE_HEIGHT.min(bounds.size.height);
        if fade_height <= px(0.0) {
            return;
        }
        paint_fade_quad(
            Bounds::new(bounds.origin, size(bounds.size.width, fade_height)),
            180.0,
            fade_bg,
            fade_bg.opacity(0.0),
            window,
        );
    }

    /// 叠加在 `.relative()` 竖向滚动容器顶缘的渐隐遮罩层：仅在滚离顶部时绘制，不拦截鼠标事件。
    pub fn vertical_scroll_top_fade_overlay<T: ScrollableHandle>(
        scroll_handle: T,
        fade_bg: Rgba,
    ) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                if -scroll_handle.offset(cx).y > Self::SCROLL_OVERFLOW_EPSILON {
                    Self::paint_top_fade(bounds, fade_bg, window);
                }
            },
        )
        .absolute()
        .inset_0()
    }

    /// 在横向滚动视口的左右溢出边缘绘制背景色渐隐遮罩（无溢出时不绘制）。
    ///
    /// 用于 `TabBar`、`Breadcrumbs` 等横向滚动区，避免被相邻固定按钮一刀切截断。
    pub(crate) fn paint_horizontal_scroll_fades(
        bounds: Bounds<Pixels>,
        scroll_handle: &ScrollHandle,
        fade_bg: Rgba,
        window: &mut Window,
    ) {
        let (has_left, has_right) =
            horizontal_scroll_overflow(scroll_handle.offset().x, scroll_handle.max_offset().x);
        if !has_left && !has_right {
            return;
        }
        let fade_width = (window.rem_size() * 1.5).min(bounds.size.width / 4.0);
        if fade_width <= px(0.0) {
            return;
        }
        let transparent = fade_bg.opacity(0.0);
        if has_left {
            paint_fade_quad(
                Bounds::new(bounds.origin, size(fade_width, bounds.size.height)),
                90.0,
                fade_bg,
                transparent,
                window,
            );
        }
        if has_right {
            paint_fade_quad(
                Bounds::new(
                    point(bounds.right() - fade_width, bounds.origin.y),
                    size(fade_width, bounds.size.height),
                ),
                90.0,
                transparent,
                fade_bg,
                window,
            );
        }
    }

    /// 叠加在 `.relative()` 横向滚动容器上的渐隐遮罩层（不拦截鼠标事件）。
    pub fn horizontal_scroll_fade_overlay(
        scroll_handle: ScrollHandle,
        fade_bg: Rgba,
    ) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                Self::paint_horizontal_scroll_fades(bounds, &scroll_handle, fade_bg, window);
            },
        )
        .absolute()
        .inset_0()
    }

    /// 可拖拽边界高亮色：使用主题强调色 `colors.accent`，悬停态适度柔和、拖拽态全饱和。
    pub fn resize_color(dragging: bool, cx: &App) -> Rgba {
        let accent = color::current(cx).accent;
        if dragging {
            accent
        } else {
            accent.opacity(0.65)
        }
    }

    /// 在目标画布的指定边缘绘制与 `Surface::canvas` 圆角自然贴合的单侧高亮弧边。
    ///
    /// `canvas_bounds` 为目标画布的完整边界（只需高度/宽度与目标边对齐即可）。
    /// 亮边 quad 在法线方向取 `radius * 2` 跨度，避免 GPUI 按 `min(width, height) / 2` 截断圆角半径。
    pub fn paint_resize_edge(
        edge: CanvasEdge,
        canvas_bounds: Bounds<Pixels>,
        color: Rgba,
        window: &mut Window,
    ) {
        let radius = CANVAS_RADIUS.to_pixels(window.rem_size());
        let span = radius * 2.0;
        let stroke = Self::RESIZE_STROKE;
        let (bounds, corner_radii, border_widths) = match edge {
            CanvasEdge::Left => (
                Bounds::new(canvas_bounds.origin, size(span, canvas_bounds.size.height)),
                Corners {
                    top_left: radius,
                    bottom_left: radius,
                    ..Corners::default()
                },
                Edges {
                    left: stroke,
                    ..Edges::default()
                },
            ),
            CanvasEdge::Right => (
                Bounds::new(
                    point(canvas_bounds.right() - span, canvas_bounds.top()),
                    size(span, canvas_bounds.size.height),
                ),
                Corners {
                    top_right: radius,
                    bottom_right: radius,
                    ..Corners::default()
                },
                Edges {
                    right: stroke,
                    ..Edges::default()
                },
            ),
            CanvasEdge::Top => (
                Bounds::new(canvas_bounds.origin, size(canvas_bounds.size.width, span)),
                Corners {
                    top_left: radius,
                    top_right: radius,
                    ..Corners::default()
                },
                Edges {
                    top: stroke,
                    ..Edges::default()
                },
            ),
            CanvasEdge::Bottom => (
                Bounds::new(
                    point(canvas_bounds.left(), canvas_bounds.bottom() - span),
                    size(canvas_bounds.size.width, span),
                ),
                Corners {
                    bottom_left: radius,
                    bottom_right: radius,
                    ..Corners::default()
                },
                Edges {
                    bottom: stroke,
                    ..Edges::default()
                },
            ),
        };
        window.paint_quad(quad(
            bounds,
            corner_radii,
            transparent_black(),
            border_widths,
            color,
            BorderStyle::Solid,
        ));
    }

    /// 完整的可拖拽边界热区原语（居中热区 + 缩放光标 + 悬停/拖拽交互）。
    ///
    /// - 悬停态交由 GPUI 原生 `Div`（`group_hover` / `on_hover`）驱动；
    /// - 拖拽态由内部透明覆盖层接管（锁定全窗口缩放光标、在窗口外异常失焦后自动收口，
    ///   并保证仅在手柄内完成未拖动双击时触发 `on_reset`）。
    pub fn resize_handle(
        id: impl Into<ElementId>,
        kind: ResizeHandleKind,
        on_resize: impl Fn(ResizeDragEvent, &mut Window, &mut App) + 'static,
        on_reset: impl Fn(&mut Window, &mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let id = id.into();
        let drag_id = ElementId::Name(SharedString::from(format!("resize-drag-{id:?}")));
        let group = SharedString::from(format!("resize-handle-{id:?}"));
        let hover_color = Self::resize_color(false, cx);
        let half = Self::RESIZE_HITBOX * 0.5;

        let frame = match kind {
            ResizeHandleKind::Overlay(Axis::Horizontal)
            | ResizeHandleKind::Straight(Axis::Vertical) => div()
                .id(id)
                .w(Self::RESIZE_HITBOX)
                .h_full()
                .cursor_col_resize(),
            ResizeHandleKind::Overlay(Axis::Vertical)
            | ResizeHandleKind::Straight(Axis::Horizontal) => div()
                .id(id)
                .h(Self::RESIZE_HITBOX)
                .w_full()
                .cursor_row_resize(),
            ResizeHandleKind::Intersection => div()
                .id(id)
                .w(Self::INTERSECTION_HITBOX)
                .h(Self::INTERSECTION_HITBOX)
                .cursor(CursorStyle::Crosshair),
        };

        let frame = frame.occlude().group(group.clone()).absolute();
        let frame = match kind {
            ResizeHandleKind::Overlay(_) => frame,
            ResizeHandleKind::Intersection => {
                let arm = Self::INTERSECTION_HITBOX;
                let center = (arm - Self::RESIZE_STROKE) * 0.5;
                frame
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left(center)
                            .w(Self::RESIZE_STROKE)
                            .rounded_full()
                            .bg(transparent_black())
                            .group_hover(group.clone(), move |style| style.bg(hover_color)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(center)
                            .h(Self::RESIZE_STROKE)
                            .rounded_full()
                            .bg(transparent_black())
                            .group_hover(group, move |style| style.bg(hover_color)),
                    )
            }
            ResizeHandleKind::Straight(Axis::Vertical) => frame.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(half)
                    .border_l(Self::RESIZE_STROKE)
                    .border_color(transparent_black())
                    .group_hover(group, move |style| style.border_color(hover_color)),
            ),
            ResizeHandleKind::Straight(Axis::Horizontal) => frame.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(half)
                    .border_t(Self::RESIZE_STROKE)
                    .border_color(transparent_black())
                    .group_hover(group, move |style| style.border_color(hover_color)),
            ),
        };

        frame.child(ResizeDragOverlay {
            id: drag_id,
            kind,
            on_resize: Some(Box::new(on_resize)),
            on_reset: Some(Box::new(on_reset)),
        })
    }
}

type ResizeCallback = Box<dyn Fn(ResizeDragEvent, &mut Window, &mut App)>;
type ResetCallback = Box<dyn Fn(&mut Window, &mut App)>;

/// 仅负责拖拽激活期（按下到释放）的覆盖层：不拦截悬停穿透，非拖拽态零绘制。
struct ResizeDragOverlay {
    id: ElementId,
    kind: ResizeHandleKind,
    on_resize: Option<ResizeCallback>,
    on_reset: Option<ResetCallback>,
}

impl ResizeDragOverlay {
    /// 超过该位移即认定发生了有效拖拽，释放左键时不再误触发双击复位。
    const DRAG_THRESHOLD: Pixels = px(0.5);
}

struct ResizeDragPrepaint {
    hitbox: Hitbox,
    dragging: Rc<RefCell<Option<ResizeDragAnchor>>>,
}

impl Element for ResizeDragOverlay {
    type RequestLayoutState = ();
    type PrepaintState = ResizeDragPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, Self::RequestLayoutState) {
        let style = Style {
            size: size(relative(1.0).into(), relative(1.0).into()),
            ..Style::default()
        };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> ResizeDragPrepaint {
        let dragging = window.with_element_state::<Rc<RefCell<Option<ResizeDragAnchor>>>, _>(
            global_id.unwrap(),
            |state, _| {
                let state = state.unwrap_or_default();
                (state.clone(), state)
            },
        );
        // Normal 行为保证悬停事件穿透至外层 Div，由 GPUI 原生 group_hover 与 occlude 接管悬停与遮挡。
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        ResizeDragPrepaint { hitbox, dragging }
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if prepaint.dragging.borrow().is_some() {
            let color = Divider::resize_color(true, cx);
            paint_resize_handle_highlight(self.kind, bounds, color, window);
            window.set_window_cursor_style(self.kind.cursor_style());
        }

        let on_resize: Rc<ResizeCallback> =
            Rc::from(self.on_resize.take().expect("ResizeDragOverlay 仅绘制一次"));
        let on_reset = self.on_reset.take().expect("ResizeDragOverlay 仅绘制一次");

        let dragging_for_down = prepaint.dragging.clone();
        let on_resize_for_down = on_resize.clone();
        on_hitbox_press(prepaint.hitbox.clone(), window, move |event, window, cx| {
            *dragging_for_down.borrow_mut() = Some(ResizeDragAnchor {
                start_position: event.position,
                last_position: event.position,
                moved: false,
            });
            on_resize_for_down(
                ResizeDragEvent {
                    phase: ResizeDragPhase::Start,
                    position: event.position,
                    delta: Point::default(),
                    start_position: event.position,
                    modifiers: event.modifiers,
                },
                window,
                cx,
            );
            window.refresh();
        });

        let dragging_for_move = prepaint.dragging.clone();
        let on_resize_for_move = on_resize.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let drag_event = {
                let mut guard = dragging_for_move.borrow_mut();
                let Some(anchor) = guard.as_mut() else {
                    return;
                };
                if !event.dragging() {
                    // 兜底：左键在窗口外松开且系统未派发 MouseUp 时，指针移回窗口立即收口。
                    let start_position = anchor.start_position;
                    *guard = None;
                    window.refresh();
                    ResizeDragEvent {
                        phase: ResizeDragPhase::End,
                        position: event.position,
                        delta: Point::default(),
                        start_position,
                        modifiers: event.modifiers,
                    }
                } else {
                    let delta = event.position - anchor.last_position;
                    if delta == Point::default() {
                        return;
                    }
                    let total = event.position - anchor.start_position;
                    if total.x.abs() > Self::DRAG_THRESHOLD || total.y.abs() > Self::DRAG_THRESHOLD
                    {
                        anchor.moved = true;
                    }
                    anchor.last_position = event.position;
                    ResizeDragEvent {
                        phase: ResizeDragPhase::Move,
                        position: event.position,
                        delta,
                        start_position: anchor.start_position,
                        modifiers: event.modifiers,
                    }
                }
            };
            let is_move = drag_event.phase == ResizeDragPhase::Move;
            on_resize_for_move(drag_event, window, cx);
            if is_move {
                cx.stop_propagation();
            }
        });

        let dragging_for_up = prepaint.dragging.clone();
        let hitbox_for_up = prepaint.hitbox.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            let Some(anchor) = dragging_for_up.borrow_mut().take() else {
                return;
            };
            cx.stop_propagation();
            window.refresh();
            on_resize(
                ResizeDragEvent {
                    phase: ResizeDragPhase::End,
                    position: event.position,
                    delta: Point::default(),
                    start_position: anchor.start_position,
                    modifiers: event.modifiers,
                },
                window,
                cx,
            );
            if !anchor.moved
                && event.click_count >= 2
                && hitbox_for_up.is_hovered_at(event.position, window)
            {
                on_reset(window, cx);
            }
        });
    }
}

/// 拖拽激活期绘制全饱和高亮指示（十字交点或直线）。
fn paint_resize_handle_highlight(
    kind: ResizeHandleKind,
    bounds: Bounds<Pixels>,
    color: Rgba,
    window: &mut Window,
) {
    let half = Divider::RESIZE_HITBOX * 0.5;
    match kind {
        ResizeHandleKind::Overlay(_) => {}
        ResizeHandleKind::Intersection => {
            let center_x = bounds.left() + (bounds.size.width - Divider::RESIZE_STROKE) * 0.5;
            let center_y = bounds.top() + (bounds.size.height - Divider::RESIZE_STROKE) * 0.5;
            let radius = Corners::all(Divider::RESIZE_STROKE * 0.5);
            window.paint_quad(quad(
                Bounds::new(
                    point(center_x, bounds.top()),
                    size(Divider::RESIZE_STROKE, bounds.size.height),
                ),
                radius,
                color,
                Edges::default(),
                transparent_black(),
                BorderStyle::Solid,
            ));
            window.paint_quad(quad(
                Bounds::new(
                    point(bounds.left(), center_y),
                    size(bounds.size.width, Divider::RESIZE_STROKE),
                ),
                radius,
                color,
                Edges::default(),
                transparent_black(),
                BorderStyle::Solid,
            ));
        }
        ResizeHandleKind::Straight(Axis::Vertical) => {
            window.paint_quad(quad(
                Bounds::new(
                    point(bounds.left() + half, bounds.top()),
                    size(Divider::RESIZE_STROKE, bounds.size.height),
                ),
                Corners::default(),
                color,
                Edges::default(),
                transparent_black(),
                BorderStyle::Solid,
            ));
        }
        ResizeHandleKind::Straight(Axis::Horizontal) => {
            window.paint_quad(quad(
                Bounds::new(
                    point(bounds.left(), bounds.top() + half),
                    size(bounds.size.width, Divider::RESIZE_STROKE),
                ),
                Corners::default(),
                color,
                Edges::default(),
                transparent_black(),
                BorderStyle::Solid,
            ));
        }
    }
}

fn paint_fade_quad(bounds: Bounds<Pixels>, angle: f32, from: Rgba, to: Rgba, window: &mut Window) {
    window.paint_quad(quad(
        bounds,
        Corners::default(),
        linear_gradient(
            angle,
            linear_color_stop(from, 0.0),
            linear_color_stop(to, 1.0),
        ),
        Edges::default(),
        transparent_black(),
        BorderStyle::Solid,
    ));
}

/// 判断横向滚动区左右两侧是否存在未显示的溢出内容。
///
/// GPUI 横向滚动偏移 `offset_x <= 0`（向左滚动内容时为负值），`max_offset_x >= 0`。
pub(crate) fn horizontal_scroll_overflow(offset_x: Pixels, max_offset_x: Pixels) -> (bool, bool) {
    let scrolled = -offset_x;
    let has_left = scrolled > Divider::SCROLL_OVERFLOW_EPSILON;
    let has_right = max_offset_x > Divider::SCROLL_OVERFLOW_EPSILON
        && scrolled < max_offset_x - Divider::SCROLL_OVERFLOW_EPSILON;
    (has_left, has_right)
}

#[cfg(test)]
#[path = "tests/divider_tests.rs"]
mod tests;
