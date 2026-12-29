//! 工作区区域组合与跨 Dock 尺寸约束；不持有面板展示状态的副本。

use gpui::{Bounds, Context, Div, Pixels, Point, Window, canvas, div, point, prelude::*, px};
use zcv_theme::scale;
use zcv_ui::{CanvasEdge, Divider, OUTER_INSET, Surface};

use super::Workspace;
use crate::dock::{self, DockPosition, DockResizeVisual};

impl Workspace {
    pub(super) fn render_body(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let left_open = self.left_dock.read(cx).is_open();
        let right_open = self.right_dock.read(cx).is_open();
        let maximized = self.maximized_panel(cx);
        let is_maximized = maximized.is_some();
        let center_element = self.center.render(cx.weak_entity(), window, cx);
        let center = div()
            .debug_selector(|| "workspace-center-pane".into())
            .overflow_hidden()
            .when_else(
                maximized.is_some(),
                |frame| frame.h(Pixels::ZERO).flex_shrink_0(),
                |frame| frame.flex_1().min_h(scale::S16),
            )
            .child(center_element);
        let expanded = maximized.map(|panel| {
            let content = if panel.renders_own_surface(cx) {
                panel.to_any().into_any_element()
            } else {
                Surface::canvas_secondary(cx)
                    .size_full()
                    .child(panel.to_any())
                    .into_any_element()
            };
            div()
                .debug_selector(|| "workspace-maximized-panel".into())
                .key_context(panel.persistent_name())
                .flex_1()
                .min_h_0()
                .w_full()
                .child(content)
        });
        let center_column = div()
            .flex_1()
            .flex()
            .flex_col()
            .size_full()
            .min_w(scale::S16)
            .when(!left_open, |this| this.pl(OUTER_INSET))
            .when(!right_open, |this| this.pr(OUTER_INSET))
            .overflow_hidden()
            .relative()
            // 中心 Pane 保留焦点子树，明确的中心导航仍由 Workspace 揭示。
            .child(center)
            .child(
                div()
                    .when(expanded.is_some(), |frame| {
                        frame.h(Pixels::ZERO).overflow_hidden()
                    })
                    .child(self.bottom_dock.clone()),
            )
            .children(expanded);
        let dock_highlight_overlay =
            self.render_dock_resize_overlay(left_open, right_open, is_maximized, window);
        div()
            .flex_1()
            .flex()
            .flex_row()
            .size_full()
            .overflow_hidden()
            .relative()
            .child(self.left_dock.clone())
            .child(center_column)
            .child(self.right_dock.clone())
            .child(dock_highlight_overlay)
    }

    /// 按中心区实际叶画布分段绘制 Dock 拖拽高亮弧边，避免横穿多分屏卡片之间的空白通道。
    fn render_dock_resize_overlay(
        &self,
        left_open: bool,
        right_open: bool,
        maximized: bool,
        window: &mut Window,
    ) -> impl IntoElement {
        let left_dock = self.left_dock.clone();
        let right_dock = self.right_dock.clone();
        let bottom_dock = self.bottom_dock.clone();
        let outer_inset = window.pixel_snap(scale::to_pixels(OUTER_INSET, window));
        let center = self.center.clone();

        canvas(
            |_, _, _| {},
            move |body_bounds, _, window, cx| {
                let left_visual = left_dock.read(cx).resize_visual();
                let right_visual = right_dock.read(cx).resize_visual();
                let bottom_visual = if maximized {
                    DockResizeVisual::Idle
                } else {
                    bottom_dock.read(cx).resize_visual()
                };
                let left_width = if left_open {
                    left_dock.read(cx).rendered_size()
                } else {
                    Pixels::ZERO
                };
                let right_width = if right_open {
                    right_dock.read(cx).rendered_size()
                } else {
                    Pixels::ZERO
                };
                let bottom_height = if maximized {
                    Pixels::ZERO
                } else {
                    bottom_dock.read(cx).rendered_size()
                };

                let left_x = body_bounds.left() + if left_open { left_width } else { outer_inset };
                let right_x =
                    body_bounds.right() - if right_open { right_width } else { outer_inset };
                let center_bottom = body_bounds.bottom() - bottom_height;
                let center_rect = Bounds::from_corners(
                    point(left_x, body_bounds.top()),
                    point(right_x, center_bottom),
                );
                let leaf_panes = if maximized {
                    Vec::new()
                } else {
                    center.leaf_bounds()
                };
                let bottom_leaf_panes = if maximized {
                    Vec::new()
                } else {
                    bottom_dock
                        .read(cx)
                        .visible_panel()
                        .map(|panel| panel.leaf_bounds(cx))
                        .unwrap_or_default()
                };
                let bottom_canvas = (bottom_height > outer_inset).then(|| {
                    Bounds::from_corners(
                        point(left_x, center_bottom + outer_inset),
                        point(right_x, body_bounds.bottom()),
                    )
                });

                for (center_edge, visual, bottom_edge) in [
                    (CanvasEdge::Left, left_visual, CanvasEdge::Left),
                    (CanvasEdge::Right, right_visual, CanvasEdge::Right),
                    (CanvasEdge::Bottom, bottom_visual, CanvasEdge::Top),
                ] {
                    if visual == DockResizeVisual::Idle {
                        continue;
                    }
                    let color = Divider::resize_color(visual == DockResizeVisual::Dragged, cx);
                    paint_edge_on_leaf_panes(center_edge, center_rect, &leaf_panes, color, window);
                    if let Some(bottom_canvas) = bottom_canvas {
                        paint_edge_on_leaf_panes(
                            bottom_edge,
                            bottom_canvas,
                            &bottom_leaf_panes,
                            color,
                            window,
                        );
                    }
                }
            },
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn resize_dock_to(
        &mut self,
        position: DockPosition,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let requested = match position {
            DockPosition::Left => cursor.x - bounds.left(),
            DockPosition::Right => bounds.right() - cursor.x,
            DockPosition::Bottom => bounds.bottom() - cursor.y,
        };
        self.resize_dock(position, Some(requested), bounds, window, cx);
    }

    pub(super) fn reset_dock_size(
        &mut self,
        position: DockPosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_dock(position, None, window.bounds(), window, cx);
    }

    fn resize_dock(
        &mut self,
        position: DockPosition,
        requested: Option<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = requested.map(|size| position.constrain(size, bounds.size, window));
        self.dock(position)
            .clone()
            .update(cx, |dock, cx| dock.set_size(size, cx));
        let opposite = match position {
            DockPosition::Left => Some(self.right_dock.clone()),
            DockPosition::Right => Some(self.left_dock.clone()),
            DockPosition::Bottom => None,
        };
        if let Some(opposite) = opposite {
            let minimum = dock::min_size(window);
            let width = self
                .dock(position)
                .clone()
                .update(cx, |dock, cx| dock.size(window, cx));
            let maximum = (bounds.size.width - width - minimum).max(minimum);
            opposite.update(cx, |dock, cx| {
                if dock.size(window, cx) > maximum {
                    dock.set_size(Some(maximum), cx);
                }
            });
        }
    }
}

/// 仅对紧贴指定边缘的叶画布分别绘制圆角弧边，避免横穿多分屏卡片之间的空白通道。
fn paint_edge_on_leaf_panes(
    edge: CanvasEdge,
    container_rect: Bounds<Pixels>,
    leaf_panes: &[Bounds<Pixels>],
    color: gpui::Rgba,
    window: &mut Window,
) {
    let edge_tolerance = px(2.5);
    let mut painted = false;
    for &pane in leaf_panes {
        let touches = match edge {
            CanvasEdge::Left => (pane.left() - container_rect.left()).abs() <= edge_tolerance,
            CanvasEdge::Right => (pane.right() - container_rect.right()).abs() <= edge_tolerance,
            CanvasEdge::Top => (pane.top() - container_rect.top()).abs() <= edge_tolerance,
            CanvasEdge::Bottom => (pane.bottom() - container_rect.bottom()).abs() <= edge_tolerance,
        };
        if touches {
            Divider::paint_resize_edge(edge, pane, color, window);
            painted = true;
        }
    }
    if !painted {
        Divider::paint_resize_edge(edge, container_rect, color, window);
    }
}
