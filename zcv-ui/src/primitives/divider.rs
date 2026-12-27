//! 声明式 `1px` 发丝分隔线原语：统一区分「结构骨架线」与「面板内弱分割线」。

use gpui::{
    AbsoluteLength, App, Axis, BorderStyle, Bounds, Corners, Deferred, Div, Edges, ElementId,
    Pixels, Rgba, SharedString, Stateful, Window, deferred, div, linear_color_stop,
    linear_gradient, point, prelude::*, px, quad, size, transparent_black,
};
use zcv_theme::{color, fixed, shadow};

use crate::CANVAS_RADIUS;

/// 分隔线语义强度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DividerTone {
    /// 结构骨架分隔线（`colors.border`）：窗口、面板、标签栏与停靠容器边界。
    Structural,
    /// 面板内弱分隔线（`colors.border_variant`）：区块间、工具栏底线与按钮组间。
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

/// 可拖拽边界的视觉形态：吸附在圆角画布边缘，或容器内部无圆角直线分隔（如表格列宽）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    /// 吸附在右侧画布的左边缘（如左 Dock 右侧、左右分屏右侧画布）。
    CanvasLeft,
    /// 吸附在左侧画布的右边缘（如右 Dock 左侧、左右分屏左侧画布）。
    CanvasRight,
    /// 吸附在下方画布的上边缘（如底 Dock 顶部、上下分屏下方画布）。
    CanvasTop,
    /// 吸附在上方画布的下边缘（如上下分屏上方画布）。
    CanvasBottom,
    /// 容器内部无圆角的直线分隔（如表格列宽拖拽）。
    Straight(Axis),
}

/// 声明式 `1px` 发丝分隔线原语。
pub struct Divider;

impl Divider {
    /// 全应用统一的可拖拽分隔线热区尺寸（居中覆盖在目标画布边缘两侧）。
    pub const RESIZE_HITBOX: Pixels = px(6.0);

    /// 拖拽边缘高亮的圆角弧边线宽。
    const RESIZE_STROKE: Pixels = px(1.5);

    /// 结构栏与滚动内容区边界的极轻渐变过渡高度。
    const EDGE_FADE_HEIGHT: Pixels = px(6.0);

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

    /// 垂直弱分隔线（`1px` × 交叉轴自适应高度，`colors.border_variant`）：用于按钮组间与行内弱分隔。
    pub fn vertical_subtle(cx: &App) -> Div {
        div()
            .w(fixed::HAIRLINE)
            .self_stretch()
            .flex_shrink_0()
            .bg(DividerTone::Subtle.color(cx))
    }

    /// 不占布局高度的底部覆盖弱发丝线（用于滚动吸顶作用域等需要弱边界提示的浮层）。
    pub fn bottom_overlay_subtle(cx: &App) -> Div {
        div()
            .absolute()
            .inset_0()
            .border_b_1()
            .border_color(DividerTone::Subtle.color(cx))
    }

    /// 贴在容器底边外侧、向下淡出的极轻渐变过渡（用于面包屑工具栏下方柔和滚动裁切边缘）。
    pub fn bottom_fade(cx: &App) -> Deferred {
        Self::edge_fade(180.0, false, cx)
    }

    /// 贴在容器顶边外侧、向上淡出的极轻渐变过渡（用于底部停靠面板与底栏上方建立层次）。
    pub fn top_fade(cx: &App) -> Deferred {
        Self::edge_fade(0.0, true, cx)
    }

    fn edge_fade(angle_deg: f32, above_top: bool, cx: &App) -> Deferred {
        let fade = div()
            .absolute()
            .left_0()
            .right_0()
            .h(Self::EDGE_FADE_HEIGHT)
            .bg(linear_gradient(
                angle_deg,
                linear_color_stop(shadow::edge_fade_color(cx), 0.0),
                linear_color_stop(transparent_black(), 1.0),
            ));
        deferred(if above_top {
            fade.bottom_full()
        } else {
            fade.top_full()
        })
    }

    /// 按语义强度返回对应边线色，供容器直接绘制单边 `border_*_1()` 使用。
    pub fn color(tone: DividerTone, cx: &App) -> Rgba {
        tone.color(cx)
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
        edge: ResizeEdge,
        canvas_bounds: Bounds<Pixels>,
        color: Rgba,
        window: &mut Window,
    ) {
        let radius = CANVAS_RADIUS.to_pixels(window.rem_size());
        let span = radius * 2.0;
        let stroke = Self::RESIZE_STROKE;
        let (bounds, corner_radii, border_widths) = match edge {
            ResizeEdge::CanvasLeft => (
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
            ResizeEdge::CanvasRight => (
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
            ResizeEdge::CanvasTop => (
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
            ResizeEdge::CanvasBottom => (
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
            ResizeEdge::Straight(_) => return,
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

    /// 完整的可拖拽边界热区原语（`6px` 居中热区 + 对应缩放光标 + 贴合画布圆角的高亮弧边）。
    ///
    /// 调用方将热区中心对准目标画布边缘；高亮弧边从热区中线起笔并顺着 `CANVAS_RADIUS` 弯曲贴合。
    /// 仅在手柄内完成双击时复位，拖拽与内容尺寸由容器管理。
    pub fn resize_handle(
        id: impl Into<ElementId>,
        edge: ResizeEdge,
        active: bool,
        on_reset: impl Fn(&mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let id = id.into();
        let group = SharedString::from(format!("resize-handle-{id:?}"));
        let hover_color = Self::resize_color(false, cx);
        let active_color = Self::resize_color(true, cx);
        let half = Self::RESIZE_HITBOX * 0.5;
        // 法线方向跨度必须 ≥ 2 × CANVAS_RADIUS，否则 GPUI 会把圆角半径截断为 min(w, h) / 2。
        let arc_span = match CANVAS_RADIUS {
            AbsoluteLength::Pixels(value) => AbsoluteLength::Pixels(value * 2.0),
            AbsoluteLength::Rems(value) => AbsoluteLength::Rems(value * 2.0),
        };
        let (handle, highlight) = match edge {
            ResizeEdge::CanvasLeft => (
                div()
                    .id(id)
                    .w(Self::RESIZE_HITBOX)
                    .h_full()
                    .cursor_col_resize(),
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(half)
                    .w(arc_span)
                    .rounded_tl(CANVAS_RADIUS)
                    .rounded_bl(CANVAS_RADIUS)
                    .border_l(Self::RESIZE_STROKE),
            ),
            ResizeEdge::CanvasRight => (
                div()
                    .id(id)
                    .w(Self::RESIZE_HITBOX)
                    .h_full()
                    .cursor_col_resize(),
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(half)
                    .w(arc_span)
                    .rounded_tr(CANVAS_RADIUS)
                    .rounded_br(CANVAS_RADIUS)
                    .border_r(Self::RESIZE_STROKE),
            ),
            ResizeEdge::CanvasTop => (
                div()
                    .id(id)
                    .h(Self::RESIZE_HITBOX)
                    .w_full()
                    .cursor_row_resize(),
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(half)
                    .h(arc_span)
                    .rounded_tl(CANVAS_RADIUS)
                    .rounded_tr(CANVAS_RADIUS)
                    .border_t(Self::RESIZE_STROKE),
            ),
            ResizeEdge::CanvasBottom => (
                div()
                    .id(id)
                    .h(Self::RESIZE_HITBOX)
                    .w_full()
                    .cursor_row_resize(),
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(half)
                    .h(arc_span)
                    .rounded_bl(CANVAS_RADIUS)
                    .rounded_br(CANVAS_RADIUS)
                    .border_b(Self::RESIZE_STROKE),
            ),
            ResizeEdge::Straight(Axis::Vertical) => (
                div()
                    .id(id)
                    .w(Self::RESIZE_HITBOX)
                    .h_full()
                    .cursor_col_resize(),
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(half)
                    .border_l(Self::RESIZE_STROKE),
            ),
            ResizeEdge::Straight(Axis::Horizontal) => (
                div()
                    .id(id)
                    .h(Self::RESIZE_HITBOX)
                    .w_full()
                    .cursor_row_resize(),
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(half)
                    .border_t(Self::RESIZE_STROKE),
            ),
        };
        handle
            .occlude()
            .on_click(move |event, _, cx| {
                cx.stop_propagation();
                if event.click_count() >= 2 {
                    on_reset(cx);
                }
            })
            .group(group.clone())
            .absolute()
            .child(
                highlight
                    .border_color(if active {
                        active_color
                    } else {
                        transparent_black().into()
                    })
                    .group_hover(group, move |style| style.border_color(hover_color)),
            )
    }
}

#[cfg(test)]
#[path = "tests/divider_tests.rs"]
mod tests;
