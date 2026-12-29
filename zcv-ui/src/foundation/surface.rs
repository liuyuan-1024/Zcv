//! 语义容器表面：将容器层级（背景、边框、阴影）与三阶同心几何正交组合。
//!
//! 调用方按层级初始化 [`Surface`]，按需覆写背景或边框色，再通过语义几何终结方法
//! （[`Surface::panel_box`] / [`Surface::panel_shell`] / [`Surface::control_box`] / [`Surface::control_shell`] / [`Surface::micro_shell`]）
//! 一次性生成 [`Div`]，把三阶同心圆角不变量收敛在单一入口内。
//!
//! 悬浮内容画布（[`Surface::canvas`] / [`Surface::canvas_secondary`]）返回 [`CanvasSurface`]，
//! 在所有子元素绘制完成后于四角补绘 `colors.shell` 外切圆弧遮罩与顶层 `1px` 圆角边框，
//! 弥补 GPUI `overflow_hidden()` 仅做直角裁剪的限制，防止编辑器 diff 色条、行背景或预览内容压过画布圆角。

use core::panic::Location;

use gpui::{
    AbsoluteLength, AnyElement, App, BorderStyle, Bounds, BoxShadow, Corners, Div, Edges, Element,
    ElementId, GlobalElementId, InspectorElementId, InteractiveElement, Interactivity, LayoutId,
    ParentElement, PathBuilder, Pixels, Rgba, StyleRefinement, Styled, Window, div, point, px,
    quad, rgba, transparent_black,
};
use zcv_theme::{color, fixed, shadow};

use super::layout::{CANVAS_RADIUS, INNER_INSET, INNER_RADIUS, MICRO_INSET, MICRO_RADIUS};

/// 悬浮内容画布容器：保留与 [`Div`] 一致的链式布局接口，并在所有子元素之后绘制四角圆角遮罩与顶层描边。
///
/// 仅限直接挂载在 L0 `colors.shell` 底座上的顶层悬浮画布使用（四角遮罩使用 `colors.shell`）；
/// 画布内部的卡片或分区容器应使用 [`Surface::inline`] 配合 `panel_shell` / `control_shell`。
pub struct CanvasSurface {
    inner: Div,
    shell_color: Rgba,
    border_color: Rgba,
}

impl CanvasSurface {
    fn new(bg: Rgba, cx: &App) -> Self {
        let colors = color::current(cx);
        // 内层保留 1px 透明边框以维持盒模型内缩，可见描边延后到所有子元素之后绘制，避免被子元素盖住或双重叠加。
        let inner = div()
            .bg(bg)
            .border_1()
            .border_color(rgba(0))
            .rounded(CANVAS_RADIUS)
            .overflow_hidden();
        Self {
            inner,
            shell_color: colors.shell,
            border_color: colors.border,
        }
    }
}

impl Styled for CanvasSurface {
    fn style(&mut self) -> &mut StyleRefinement {
        self.inner.style()
    }
}

impl ParentElement for CanvasSurface {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.inner.extend(elements);
    }
}

impl InteractiveElement for CanvasSurface {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}

impl Element for CanvasSurface {
    type RequestLayoutState = <Div as Element>::RequestLayoutState;
    type PrepaintState = <Div as Element>::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.inner)
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        Element::source_location(&self.inner)
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.inner.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.inner
            .prepaint(id, inspector_id, bounds, request_layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner.paint(
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        );
        paint_canvas_corner_mask(bounds, self.shell_color, self.border_color, window);
    }
}

/// 在画布四角外侧补绘 `shell_color` 精确 1/4 圆弧遮罩，并叠加顶层 `1px` 圆角描边。
fn paint_canvas_corner_mask(
    bounds: Bounds<Pixels>,
    shell_color: Rgba,
    border_color: Rgba,
    window: &mut Window,
) {
    let radius = CANVAS_RADIUS
        .to_pixels(window.rem_size())
        .min(bounds.size.width / 2.0)
        .min(bounds.size.height / 2.0);
    if radius <= Pixels::ZERO {
        return;
    }

    let left = bounds.left();
    let top = bounds.top();
    let right = bounds.right();
    let bottom = bounds.bottom();
    let radii = point(radius, radius);

    let corners = [
        (
            point(left, top),
            point(left, top + radius),
            point(left + radius, top),
        ),
        (
            point(right, top),
            point(right - radius, top),
            point(right, top + radius),
        ),
        (
            point(right, bottom),
            point(right, bottom - radius),
            point(right - radius, bottom),
        ),
        (
            point(left, bottom),
            point(left + radius, bottom),
            point(left, bottom - radius),
        ),
    ];

    for (corner, arc_start, arc_end) in corners {
        let mut path = PathBuilder::fill();
        path.move_to(corner);
        path.line_to(arc_start);
        path.arc_to(radii, px(0.0), false, true, arc_end);
        path.close();
        if let Ok(built) = path.build() {
            window.paint_path(built, shell_color);
        }
    }

    window.paint_quad(quad(
        bounds,
        Corners::all(radius),
        transparent_black(),
        Edges::all(fixed::HAIRLINE),
        border_color,
        BorderStyle::Solid,
    ));
}

/// 语义容器构建器。
pub struct Surface {
    bg: Rgba,
    border_color: Rgba,
    shadow: Option<Vec<BoxShadow>>,
}

impl Surface {
    /// 主悬浮内容画布（L0 壳）：中心编辑区与活动主面板的统一圆角画布壳子（`CANVAS_RADIUS`）。
    pub fn canvas(cx: &App) -> CanvasSurface {
        CanvasSurface::new(color::current(cx).canvas, cx)
    }

    /// 次级悬浮内容画布（L0 壳）：终端、提交卡片、最大化面板等直接置于 `colors.shell` 底座上的次级画布壳子（`CANVAS_RADIUS`）。
    pub fn canvas_secondary(cx: &App) -> CanvasSurface {
        CanvasSurface::new(color::current(cx).canvas_secondary, cx)
    }

    /// 内联容器（L1）：`InputShell`、`Stepper`、`SegmentedControl`、内联操作条等无阴影容器。
    pub fn inline(cx: &App) -> Self {
        let colors = color::current(cx);
        Self {
            bg: colors.element_background,
            border_color: colors.border,
            shadow: None,
        }
    }

    /// 轻提示浮层（L2）：`Tooltip`、`Toast` 等轻浮层。
    pub fn tooltip(cx: &App) -> Self {
        let colors = color::current(cx);
        Self {
            bg: colors.elevated,
            border_color: colors.border,
            shadow: Some(shadow::light(cx)),
        }
    }

    /// 交互浮层（L3）：菜单、选择器面板等交互浮层。
    pub fn floating(cx: &App) -> Self {
        let colors = color::current(cx);
        Self {
            bg: colors.elevated,
            border_color: colors.border,
            shadow: Some(shadow::medium(cx)),
        }
    }

    /// 模态与高优先级浮层（L4）：`QuickAccess`、`ConfirmOverlay` 等。
    pub fn modal(cx: &App) -> Self {
        let colors = color::current(cx);
        Self {
            bg: colors.elevated,
            border_color: colors.border,
            shadow: Some(shadow::heavy(cx)),
        }
    }

    /// 覆盖默认背景色（如编辑区内的内联工具条采用编辑区底色）。
    pub fn bg(mut self, bg: Rgba) -> Self {
        self.bg = bg;
        self
    }

    /// 使用透明背景（复用宿主背景，仅绘制同心边框与圆角）。
    pub fn transparent_bg(mut self) -> Self {
        self.bg = rgba(0);
        self
    }

    /// 覆盖默认边框色（如 `Toast` 按消息级别着色）。
    pub fn border_color(mut self, border_color: Rgba) -> Self {
        self.border_color = border_color;
        self
    }

    /// L0/浮层标准内容盒：应用 `CANVAS_RADIUS`（默认 `10px`）与 `INNER_INSET`（默认 `4px`）统一内边距。
    ///
    /// 适用于内部直接容纳 L1 控件（`INNER_RADIUS = 6px`）的浮层，如 `ContextMenu`、`Toast`。
    pub(crate) fn panel_box(self) -> Div {
        self.finish().p(INNER_INSET).rounded(CANVAS_RADIUS)
    }

    /// L0/浮层多分区裁剪壳：应用 `CANVAS_RADIUS`（默认 `10px`）并裁剪溢出，不预设内边距。
    ///
    /// 适用于多分区容器或需自定义内容留白的弹窗，如 `Picker`、`QuickAccess`、`ConfirmOverlay`。
    pub fn panel_shell(self) -> Div {
        self.shell_with(CANVAS_RADIUS)
    }

    /// L1 复合控件外框：应用 `INNER_RADIUS`（默认 `6px`）与 `MICRO_INSET`（默认 `2px`）统一内边距。
    ///
    /// 适用于内部直接容纳 L2 微控件（`MICRO_RADIUS = 4px`）的控件壳，如 `Stepper`、`SegmentedControl`、`InputShell`。
    pub fn control_box(self) -> Div {
        self.finish().p(MICRO_INSET).rounded(INNER_RADIUS)
    }

    /// L1 控件/卡片裁剪壳：应用 `INNER_RADIUS`（默认 `6px`）并裁剪溢出，不预设内边距。
    ///
    /// 适用于 `FileHeader`、`Tooltip`、拖拽预览与行内卡片。
    pub fn control_shell(self) -> Div {
        self.shell_with(INNER_RADIUS)
    }

    /// L2 微型裁剪壳：应用 `MICRO_RADIUS`（默认 `4px`）并裁剪溢出。
    ///
    /// 适用于与代码行同高的内联操作条、`Badge` 等微型容器。
    pub fn micro_shell(self) -> Div {
        self.shell_with(MICRO_RADIUS)
    }

    fn shell_with(self, outer_radius: AbsoluteLength) -> Div {
        self.finish().rounded(outer_radius).overflow_hidden()
    }

    fn finish(self) -> Div {
        let mut element = div().bg(self.bg).border_1().border_color(self.border_color);
        if let Some(shadow) = self.shadow {
            element = element.shadow(shadow);
        }
        element
    }
}
