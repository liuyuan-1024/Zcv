//! `PaneGroup` 的 GPUI 布局与渲染元素：顶层协调宿主与递归轴布局。

use std::{
    cell::RefCell,
    mem,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    Along, AnyElement, App, Axis, BorderStyle, Bounds, Corners, Edges, Element, ElementId,
    GlobalElementId, IntoElement, Pixels, SharedString, Style, WeakEntity, Window, point,
    prelude::*, quad, relative, size, transparent_black,
};
use zcv_theme::{color, fixed, scale};
use zcv_ui::{Divider, OUTER_INSET, ResizeHandleKind};

use crate::Workspace;

use super::resize::{
    DividerId, ResizeContext, SplitDividerRecord, SplitInteractionState, SplitIntersection,
    SplitOverlayFrame, detect_intersections, equalize_adjacent_pair, handle_axis_divider_resize,
    handle_intersection_resize, paint_divider_edges,
};

/// 贯穿磁吸参考线透明度。
const SNAP_GUIDE_OPACITY: f32 = 0.55;

fn full_flex_layout(window: &mut Window, cx: &mut App) -> (gpui::LayoutId, ()) {
    let style = Style {
        flex_grow: 1.0,
        flex_shrink: 1.0,
        flex_basis: relative(0.0).into(),
        size: size(relative(1.0).into(), relative(1.0).into()),
        ..Style::default()
    };
    (window.request_layout(style, None, cx), ())
}

// ═══ PaneGroupRootElement —— 贯穿参考线与十字交点顶层宿主 ═══════════

pub(super) struct PaneGroupRootElement {
    pub(super) id: SharedString,
    pub(super) child: AnyElement,
    pub(super) overlay: Rc<RefCell<SplitOverlayFrame>>,
    pub(super) workspace: WeakEntity<Workspace>,
}

pub(super) struct PaneGroupRootLayout {
    interaction: Rc<RefCell<SplitInteractionState>>,
    intersections: Vec<SplitIntersection>,
    intersection_handles: Vec<AnyElement>,
}

impl Element for PaneGroupRootElement {
    type RequestLayoutState = ();
    type PrepaintState = PaneGroupRootLayout;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name(self.id.clone()))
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
        full_flex_layout(window, cx)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> PaneGroupRootLayout {
        let interaction = window.with_element_state::<Rc<RefCell<SplitInteractionState>>, _>(
            global_id.unwrap(),
            |state, _| {
                let state = state.unwrap_or_default();
                (state.clone(), state)
            },
        );
        {
            let mut frame = self.overlay.borrow_mut();
            frame.interaction = Some(interaction.clone());
            frame.dividers.clear();
            frame.leaf_panes.clear();
        }

        self.child.layout_as_root(bounds.size.into(), window, cx);
        self.child.prepaint_at(bounds.origin, window, cx);

        let (dividers, leaf_panes) = {
            let mut frame = self.overlay.borrow_mut();
            (
                mem::take(&mut frame.dividers),
                mem::take(&mut frame.leaf_panes),
            )
        };
        let intersections = detect_intersections(&dividers);
        {
            let mut state = interaction.borrow_mut();
            state.dividers = dividers;
            state.leaf_panes = leaf_panes;
        }

        let half = Divider::INTERSECTION_HITBOX * 0.5;
        let mut intersection_handles = Vec::with_capacity(intersections.len());
        for (ix, intersection) in intersections.iter().enumerate() {
            let intersection_for_drag = intersection.clone();
            let interaction_for_drag = interaction.clone();
            let workspace_for_drag = self.workspace.clone();

            let v_ids_reset = intersection.vertical_ids.clone();
            let h_ids_reset = intersection.horizontal_ids.clone();
            let interaction_for_reset = interaction.clone();
            let workspace_for_reset = self.workspace.clone();

            let interaction_for_hover = interaction.clone();

            let mut handle = Divider::resize_handle(
                ("pane-intersection-resize", ix),
                ResizeHandleKind::Intersection,
                move |event, window, cx| {
                    handle_intersection_resize(
                        ix,
                        &intersection_for_drag,
                        event,
                        &interaction_for_drag,
                        &workspace_for_drag,
                        window,
                        cx,
                    );
                },
                move |window, cx| {
                    let targets: Vec<ResizeContext> = interaction_for_reset
                        .borrow()
                        .dividers
                        .iter()
                        .filter(|r| v_ids_reset.contains(&r.id) || h_ids_reset.contains(&r.id))
                        .map(|r| r.resize.clone())
                        .collect();
                    for ctx in targets {
                        equalize_adjacent_pair(&ctx.flexes, ctx.ix);
                    }
                    let _ = workspace_for_reset.update(cx, |workspace, cx| {
                        workspace.schedule_layout_save(window, cx);
                        cx.notify();
                    });
                },
                cx,
            )
            .on_hover(move |&hovered, window, _| {
                let mut state = interaction_for_hover.borrow_mut();
                if hovered {
                    if state.hovered_intersection != Some(ix) {
                        state.hovered_intersection = Some(ix);
                        window.refresh();
                    }
                } else if state.hovered_intersection == Some(ix) {
                    state.hovered_intersection = None;
                    window.refresh();
                }
            })
            .into_any_element();
            let handle_size = size(Divider::INTERSECTION_HITBOX, Divider::INTERSECTION_HITBOX);
            let handle_origin = point(intersection.center.x - half, intersection.center.y - half);
            handle.layout_as_root(handle_size.into(), window, cx);
            handle.prepaint_at(handle_origin, window, cx);
            intersection_handles.push(handle);
        }

        PaneGroupRootLayout {
            interaction,
            intersections,
            intersection_handles,
        }
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        layout: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);

        // 按实际相邻叶画布分段绘制高亮弧边（十字交点优先于单轴分割线）。
        let (guide_x, guide_y, active_intersection, active_divider) = {
            let state = layout.interaction.borrow();
            let intersection = state
                .dragged_intersection
                .map(|ix| (ix, true))
                .or_else(|| state.hovered_intersection.map(|ix| (ix, false)));
            let divider = state
                .dragged_divider
                .map(|id| (id, true))
                .or_else(|| state.hovered_divider.map(|id| (id, false)));
            (
                state.active_guide_x,
                state.active_guide_y,
                intersection,
                divider,
            )
        };
        if let Some((ix, is_dragging)) = active_intersection
            && let Some(intersection) = layout.intersections.get(ix)
        {
            let edge_color = Divider::resize_color(is_dragging, cx);
            let state = layout.interaction.borrow();
            for record in &state.dividers {
                if intersection.vertical_ids.contains(&record.id)
                    || intersection.horizontal_ids.contains(&record.id)
                {
                    paint_divider_edges(record, &state.leaf_panes, edge_color, window);
                }
            }
        } else if let Some((id, is_dragging)) = active_divider {
            let edge_color = Divider::resize_color(is_dragging, cx);
            let state = layout.interaction.borrow();
            let linked_ids: Option<&[DividerId]> = if is_dragging {
                state
                    .linked_session
                    .as_ref()
                    .filter(|session| session.anchor_id == id)
                    .map(|session| session.linked_ids.as_slice())
            } else {
                None
            };
            for record in &state.dividers {
                let matched = match linked_ids {
                    Some(ids) => ids.contains(&record.id),
                    None => record.id == id,
                };
                if matched {
                    paint_divider_edges(record, &state.leaf_panes, edge_color, window);
                }
            }
        }

        // 命中磁吸时沿整棵 PaneGroup 绘制贯穿细参考线。
        if guide_x.is_some() || guide_y.is_some() {
            let guide_color = color::current(cx).accent.opacity(SNAP_GUIDE_OPACITY);
            let line = fixed::HAIRLINE;
            if let Some(x) = guide_x {
                window.paint_quad(quad(
                    Bounds::new(
                        point(x - line * 0.5, bounds.top()),
                        size(line, bounds.size.height),
                    ),
                    Corners::default(),
                    guide_color,
                    Edges::default(),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
            }
            if let Some(y) = guide_y {
                window.paint_quad(quad(
                    Bounds::new(
                        point(bounds.left(), y - line * 0.5),
                        size(bounds.size.width, line),
                    ),
                    Corners::default(),
                    guide_color,
                    Edges::default(),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
            }
        }

        // 十字交点四向热区绘于最顶层，确保交点优先响应。
        for handle in &mut layout.intersection_handles {
            handle.paint(window, cx);
        }
    }
}

// ═══ PaneAxisElement —— 递归轴布局与单轴分割线 ══════════════════════

pub(super) struct PaneAxisElement {
    pub(super) axis: Axis,
    pub(super) basis: usize,
    pub(super) flexes: Arc<Mutex<Vec<f32>>>,
    pub(super) bounding_boxes: Arc<Mutex<Vec<Option<Bounds<Pixels>>>>>,
    pub(super) children: Vec<AnyElement>,
    pub(super) leaf_flags: Vec<bool>,
    pub(super) workspace: WeakEntity<Workspace>,
    pub(super) overlay: Rc<RefCell<SplitOverlayFrame>>,
}

pub(super) struct PaneAxisLayout {
    children: Vec<PaneAxisChildLayout>,
}

struct PaneAxisChildLayout {
    element: AnyElement,
    handle: Option<AnyElement>,
}

impl PaneAxisElement {
    fn build_handle(
        &self,
        ix: usize,
        child_bounds: Bounds<Pixels>,
        container_bounds: Bounds<Pixels>,
        gap: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let hit_size = gap.max(Divider::RESIZE_HITBOX);
        let handle_bounds = Bounds {
            origin: child_bounds.origin.apply_along(self.axis, |origin| {
                origin + child_bounds.size.along(self.axis) + (gap - hit_size) / 2.0
            }),
            size: child_bounds.size.apply_along(self.axis, |_| hit_size),
        };
        let id = DividerId {
            basis: self.basis,
            ix,
        };
        let resize_ctx = ResizeContext {
            axis: self.axis,
            ix,
            child_start: child_bounds.origin,
            container_origin: container_bounds.origin,
            container_size: container_bounds.size,
            gap,
            flexes: self.flexes.clone(),
            workspace: self.workspace.clone(),
        };

        let interaction = {
            let mut frame = self.overlay.borrow_mut();
            let center_pos = child_bounds.origin.along(self.axis)
                + child_bounds.size.along(self.axis)
                + gap * 0.5;
            let cross_axis = self.axis.invert();
            let span_start = child_bounds.origin.along(cross_axis);
            let span_end = span_start + child_bounds.size.along(cross_axis);
            frame.dividers.push(SplitDividerRecord {
                id,
                axis: self.axis,
                position: center_pos,
                span_start,
                span_end,
                gap,
                resize: resize_ctx,
            });
            frame
                .interaction
                .clone()
                .expect("PaneGroupRootElement 在 prepaint 子树前必先初始化 interaction")
        };

        let axis = self.axis;
        let interaction_for_hover = interaction.clone();
        let flexes_for_reset = self.flexes.clone();
        let workspace_for_reset = self.workspace.clone();
        let mut handle = Divider::resize_handle(
            ("pane-axis-resize", self.basis + ix),
            ResizeHandleKind::Overlay(self.axis),
            move |event, window, cx| {
                handle_axis_divider_resize(id, axis, event, &interaction, window, cx);
            },
            move |window, cx| {
                equalize_adjacent_pair(&flexes_for_reset, ix);
                let _ = workspace_for_reset.update(cx, |workspace, cx| {
                    workspace.schedule_layout_save(window, cx);
                    cx.notify();
                });
            },
            cx,
        )
        .on_hover(move |&hovered, window, _| {
            let mut state = interaction_for_hover.borrow_mut();
            if hovered {
                if state.hovered_divider != Some(id) {
                    state.hovered_divider = Some(id);
                    window.refresh();
                }
            } else if state.hovered_divider == Some(id) {
                state.hovered_divider = None;
                window.refresh();
            }
        })
        .w(handle_bounds.size.width)
        .h(handle_bounds.size.height)
        .into_any_element();
        handle.layout_as_root(handle_bounds.size.into(), window, cx);
        handle.prepaint_at(handle_bounds.origin, window, cx);
        handle
    }
}

impl Element for PaneAxisElement {
    type RequestLayoutState = ();
    type PrepaintState = PaneAxisLayout;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Integer(self.basis as u64))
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
        full_flex_layout(window, cx)
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> PaneAxisLayout {
        let flexes = self.flexes.lock().expect("PaneAxis flexes 锁中毒").clone();
        let len = self.children.len();
        let handle_count = len.saturating_sub(1);
        let gap = scale::to_pixels(OUTER_INSET, window);
        let total_gaps = gap * handle_count as f32;
        let available_along = (bounds.size.along(self.axis) - total_gaps).max(Pixels::ZERO);
        let space_per_flex = if len > 0 {
            available_along / len as f32
        } else {
            Pixels::ZERO
        };

        let mut origin = bounds.origin;
        let mut bounding_boxes = self
            .bounding_boxes
            .lock()
            .expect("PaneAxis bounding_boxes 锁中毒");
        bounding_boxes.clear();

        let mut layout = PaneAxisLayout {
            children: Vec::with_capacity(len),
        };

        for (ix, mut child) in mem::take(&mut self.children).into_iter().enumerate() {
            let child_flex = flexes.get(ix).copied().unwrap_or(1.0);
            let child_size = bounds
                .size
                .apply_along(self.axis, |_| (space_per_flex * child_flex).round());
            let child_bounds = Bounds {
                origin,
                size: child_size,
            };
            bounding_boxes.push(Some(child_bounds));
            if self.leaf_flags.get(ix).copied().unwrap_or(false) {
                self.overlay.borrow_mut().leaf_panes.push(child_bounds);
            }

            child.layout_as_root(child_size.into(), window, cx);
            child.prepaint_at(origin, window, cx);

            let handle = if ix + 1 < len {
                Some(self.build_handle(ix, child_bounds, bounds, gap, window, cx))
            } else {
                None
            };

            origin = origin.apply_along(self.axis, |pos| pos + child_size.along(self.axis) + gap);

            layout.children.push(PaneAxisChildLayout {
                element: child,
                handle,
            });
        }

        layout
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        layout: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        for child in &mut layout.children {
            child.element.paint(window, cx);
        }
        for child in &mut layout.children {
            if let Some(handle) = child.handle.as_mut() {
                handle.paint(window, cx);
            }
        }
    }
}
