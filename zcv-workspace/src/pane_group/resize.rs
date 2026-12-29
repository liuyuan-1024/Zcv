//! 分屏拖拽协调：磁吸对齐、共线联动、十字交点检测与叶画布分段高亮。

use std::{
    cell::RefCell,
    iter,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{Along, App, Axis, Bounds, Pixels, Point, Rgba, Size, WeakEntity, Window, point, px};
use zcv_ui::{CanvasEdge, Divider, ResizeDragEvent, ResizeDragPhase};

use crate::Workspace;

const HORIZONTAL_MIN_SIZE: f32 = 120.0;
const VERTICAL_MIN_SIZE: f32 = 100.0;
/// 拖动分割线接近磁吸目标时触发吸附的阈值。
const SNAP_ENTER_DISTANCE: Pixels = px(6.0);
/// 已处于磁吸态时，需要拉出更大距离才脱离，避免临界抖动。
const SNAP_EXIT_DISTANCE: Pixels = px(9.0);
/// 两条同向分割线中心误差不超过该值时视为共线对齐（联动拖动与十字交点判定共用）。
const COLLINEAR_TOLERANCE: Pixels = px(1.5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct DividerId {
    pub(super) basis: usize,
    pub(super) ix: usize,
}

#[derive(Clone)]
pub(super) struct ResizeContext {
    pub(super) axis: Axis,
    pub(super) ix: usize,
    pub(super) child_start: Point<Pixels>,
    pub(super) container_origin: Point<Pixels>,
    pub(super) container_size: Size<Pixels>,
    pub(super) gap: Pixels,
    pub(super) flexes: Arc<Mutex<Vec<f32>>>,
    pub(super) workspace: WeakEntity<Workspace>,
}

/// 单帧内登记的一条分割线完整几何与调整上下文。
#[derive(Clone)]
pub(super) struct SplitDividerRecord {
    pub(super) id: DividerId,
    pub(super) axis: Axis,
    /// 分割线中心沿主轴的坐标（Horizontal 分屏的竖线取 x；Vertical 分屏的横线取 y）。
    pub(super) position: Pixels,
    /// 分割线沿垂直方向的起止范围（用于判定是否与正交线汇聚成十字交点）。
    pub(super) span_start: Pixels,
    pub(super) span_end: Pixels,
    pub(super) gap: Pixels,
    pub(super) resize: ResizeContext,
}

/// 横纵分割线汇聚形成的十字交点。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SplitIntersection {
    pub(super) center: Point<Pixels>,
    /// 穿过交点的竖向分割线（`Axis::Horizontal` 分屏）。
    pub(super) vertical_ids: Vec<DividerId>,
    /// 穿过交点的横向分割线（`Axis::Vertical` 分屏）。
    pub(super) horizontal_ids: Vec<DividerId>,
}

/// 一次单轴拖拽起始时锁定的共线联动集合。
pub(super) struct LinkedDragSession {
    pub(super) anchor_id: DividerId,
    start_position: Point<Pixels>,
    pub(super) linked_ids: Vec<DividerId>,
}

/// 跨帧持久化的分屏交互状态（由根 `PaneGroupRootElement` 经 element state 持有）。
#[derive(Default)]
pub(super) struct SplitInteractionState {
    pub(super) dividers: Vec<SplitDividerRecord>,
    pub(super) leaf_panes: Vec<Bounds<Pixels>>,
    snap_lock_x: Option<Pixels>,
    snap_lock_y: Option<Pixels>,
    pub(super) active_guide_x: Option<Pixels>,
    pub(super) active_guide_y: Option<Pixels>,
    pub(super) linked_session: Option<LinkedDragSession>,
    pub(super) hovered_divider: Option<DividerId>,
    pub(super) dragged_divider: Option<DividerId>,
    pub(super) hovered_intersection: Option<usize>,
    pub(super) dragged_intersection: Option<usize>,
}

impl SplitInteractionState {
    fn clear_active_drag(&mut self) -> bool {
        let had_visual = self.active_guide_x.is_some()
            || self.active_guide_y.is_some()
            || self.dragged_divider.is_some()
            || self.dragged_intersection.is_some();
        self.snap_lock_x = None;
        self.snap_lock_y = None;
        self.active_guide_x = None;
        self.active_guide_y = None;
        self.linked_session = None;
        self.dragged_divider = None;
        self.dragged_intersection = None;
        had_visual
    }
}

/// 单帧渲染期用于从子 `PaneAxisElement` 向根 `PaneGroupRootElement` 汇总分割线与叶画布信息。
#[derive(Default)]
pub(super) struct SplitOverlayFrame {
    pub(super) interaction: Option<Rc<RefCell<SplitInteractionState>>>,
    pub(super) dividers: Vec<SplitDividerRecord>,
    pub(super) leaf_panes: Vec<Bounds<Pixels>>,
}

/// 带迟滞的磁吸决策：进入 `±SNAP_ENTER_DISTANCE` 吸住，拉出 `±SNAP_EXIT_DISTANCE` 脱离；
/// 按住 `Option/Alt`（`disabled = true`）时临时关闭磁吸。
fn resolve_snap(
    raw: Pixels,
    lock: &mut Option<Pixels>,
    targets: &[Pixels],
    disabled: bool,
) -> (Pixels, Option<Pixels>) {
    if disabled {
        *lock = None;
        return (raw, None);
    }
    if let Some(locked) = *lock {
        if (raw - locked).abs() <= SNAP_EXIT_DISTANCE {
            return (locked, Some(locked));
        }
        *lock = None;
    }
    let nearest = targets
        .iter()
        .copied()
        .filter(|target| (raw - *target).abs() <= SNAP_ENTER_DISTANCE)
        .min_by(|a, b| {
            (raw - *a)
                .abs()
                .partial_cmp(&(raw - *b).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    if let Some(target) = nearest {
        *lock = Some(target);
        (target, Some(target))
    } else {
        (raw, None)
    }
}

/// 为当前轴收集等分磁吸目标（相邻两格均分点，以及 2~3 分屏时的容器等分点）。
fn collect_equal_snap_targets(ctx: &ResizeContext) -> Vec<Pixels> {
    let flexes = ctx.flexes.lock().expect("PaneAxis flexes 锁中毒");
    let len = flexes.len();
    if ctx.ix + 1 >= len || len == 0 {
        return Vec::new();
    }
    let available =
        (ctx.container_size.along(ctx.axis) - ctx.gap * (len - 1) as f32).max(Pixels::ZERO);
    let size_of = |index: usize| available * (flexes[index] / len as f32);
    let pair_total = size_of(ctx.ix) + size_of(ctx.ix + 1);
    let pair_mid = ctx.child_start.along(ctx.axis) + pair_total * 0.5 + ctx.gap * 0.5;
    let mut targets = vec![pair_mid];
    let origin = ctx.container_origin.along(ctx.axis);
    let total = ctx.container_size.along(ctx.axis);
    targets.push(origin + total * 0.5);
    if len == 3 {
        targets.push(origin + (available / 3.0) + ctx.gap * 0.5);
        targets.push(origin + (available * (2.0 / 3.0)) + ctx.gap * 1.5);
    }
    targets
}

/// 收集指定轴向的磁吸目标：排除本次参与拖动的分割线，合并其余同向分割线与当前轴等分点。
fn collect_snap_targets(
    dividers: &[SplitDividerRecord],
    axis: Axis,
    excluded_ids: &[DividerId],
    anchor: Option<&ResizeContext>,
) -> Vec<Pixels> {
    let mut targets: Vec<Pixels> = dividers
        .iter()
        .filter(|r| r.axis == axis && !excluded_ids.contains(&r.id))
        .map(|r| r.position)
        .collect();
    if let Some(ctx) = anchor {
        targets.extend(collect_equal_snap_targets(ctx));
    }
    targets
}

/// 从整棵 `PaneGroup` 登记的分割线中识别真正汇聚成十字的交叉点。
pub(super) fn detect_intersections(dividers: &[SplitDividerRecord]) -> Vec<SplitIntersection> {
    let verticals: Vec<&SplitDividerRecord> = dividers
        .iter()
        .filter(|record| record.axis == Axis::Horizontal)
        .collect();
    let horizontals: Vec<&SplitDividerRecord> = dividers
        .iter()
        .filter(|record| record.axis == Axis::Vertical)
        .collect();
    if verticals.is_empty() || horizontals.is_empty() {
        return Vec::new();
    }

    let mut intersections: Vec<SplitIntersection> = Vec::new();
    for h in &horizontals {
        let h_min_x = h.span_start;
        let h_max_x = h.span_end;
        let reach = h.gap + px(2.0);
        let touching_v: Vec<&SplitDividerRecord> = verticals
            .iter()
            .copied()
            .filter(|v| {
                v.position >= h_min_x - reach
                    && v.position <= h_max_x + reach
                    && v.span_start <= h.position + reach
                    && v.span_end >= h.position - reach
            })
            .collect();
        for v in &touching_v {
            let collinear_v: Vec<&SplitDividerRecord> = touching_v
                .iter()
                .copied()
                .filter(|other| (other.position - v.position).abs() <= COLLINEAR_TOLERANCE)
                .collect();
            let has_above = collinear_v
                .iter()
                .any(|seg| seg.span_start < h.position - reach);
            let has_below = collinear_v
                .iter()
                .any(|seg| seg.span_end > h.position + reach);
            if !has_above || !has_below {
                continue;
            }
            let collinear_h: Vec<&SplitDividerRecord> = horizontals
                .iter()
                .copied()
                .filter(|other| {
                    (other.position - h.position).abs() <= COLLINEAR_TOLERANCE
                        && other.span_start <= v.position + reach
                        && other.span_end >= v.position - reach
                })
                .collect();
            let has_left = collinear_h
                .iter()
                .any(|seg| seg.span_start < v.position - reach);
            let has_right = collinear_h
                .iter()
                .any(|seg| seg.span_end > v.position + reach);
            if !has_left || !has_right {
                continue;
            }

            let center = point(v.position, h.position);
            if intersections.iter().any(|existing| {
                (existing.center.x - center.x).abs() <= COLLINEAR_TOLERANCE
                    && (existing.center.y - center.y).abs() <= COLLINEAR_TOLERANCE
            }) {
                continue;
            }
            intersections.push(SplitIntersection {
                center,
                vertical_ids: collinear_v.iter().map(|seg| seg.id).collect(),
                horizontal_ids: collinear_h.iter().map(|seg| seg.id).collect(),
            });
        }
    }
    intersections
}

/// 将指定分割线调整到目标中心坐标 `target_center`。
fn apply_resize_to_target(ctx: &ResizeContext, target_center: Pixels) -> bool {
    let axis = ctx.axis;
    let ix = ctx.ix;
    let mut flexes = ctx.flexes.lock().expect("PaneAxis flexes 锁中毒");
    let len = flexes.len();
    if ix + 1 >= len || len == 0 {
        return false;
    }
    let available = (ctx.container_size.along(axis) - ctx.gap * (len - 1) as f32).max(Pixels::ZERO);
    if available <= Pixels::ZERO {
        return false;
    }
    let min_size = match axis {
        Axis::Horizontal => px(HORIZONTAL_MIN_SIZE),
        Axis::Vertical => px(VERTICAL_MIN_SIZE),
    };

    let size_of = |index: usize, flexes: &[f32]| available * (flexes[index] / len as f32);
    if min_size - px(1.0) > size_of(ix, &flexes) {
        return false;
    }

    let current_center = ctx.child_start.along(axis) + size_of(ix, &flexes) + ctx.gap * 0.5;
    let mut proposed_delta = target_center - current_center;
    let forward = proposed_delta > Pixels::ZERO;
    let mut successors = iter::from_fn({
        let mut offset = 0usize;
        move || {
            let result = if forward {
                (ix + 1 + offset < len).then_some(ix + offset)
            } else {
                (ix as isize - offset as isize >= 0).then(|| ix - offset)
            };
            offset += 1;
            result
        }
    });

    let mut changed = false;
    while proposed_delta.abs() > px(0.25) {
        let Some(current_ix) = successors.next() else {
            break;
        };
        if current_ix + 1 >= len {
            break;
        }
        let current_size = size_of(current_ix, &flexes);
        let next_size = size_of(current_ix + 1, &flexes);
        let pair_total = current_size + next_size;

        let next_target = (next_size - proposed_delta).max(min_size);
        let current_target = (pair_total - next_target).max(min_size);
        let applied_delta = current_target - current_size;

        let flex_delta = (applied_delta / available) * (len as f32);
        flexes[current_ix] += flex_delta;
        flexes[current_ix + 1] -= flex_delta;
        proposed_delta -= applied_delta;
        changed = true;

        if applied_delta.abs() < px(0.01) {
            break;
        }
    }
    changed
}

/// 只均分指定分割线紧邻的两格，保留同轴其余成员比例不变。
pub(super) fn equalize_adjacent_pair(flexes: &Arc<Mutex<Vec<f32>>>, ix: usize) {
    let mut guard = flexes.lock().expect("PaneAxis flexes 锁中毒");
    if ix + 1 < guard.len() {
        let avg = (guard[ix] + guard[ix + 1]) * 0.5;
        guard[ix] = avg;
        guard[ix + 1] = avg;
    }
}

/// 驱动单轴分割线拖拽（默认只拖自身；按住 `Shift` 共线联动；按住 `Option/Alt` 临时关闭磁吸）。
pub(super) fn handle_axis_divider_resize(
    id: DividerId,
    axis: Axis,
    event: ResizeDragEvent,
    interaction: &Rc<RefCell<SplitInteractionState>>,
    window: &mut Window,
    cx: &mut App,
) {
    match event.phase {
        ResizeDragPhase::Start => {
            interaction.borrow_mut().dragged_divider = Some(id);
            window.refresh();
            return;
        }
        ResizeDragPhase::End => {
            if interaction.borrow_mut().clear_active_drag() {
                window.refresh();
            }
            return;
        }
        ResizeDragPhase::Move => {}
    }
    let disable_snap = event.modifiers.alt;
    let link_collinear = event.modifiers.shift;
    let (contexts, workspace) = {
        let mut state = interaction.borrow_mut();
        state.dragged_divider = Some(id);
        let Some(anchor_record) = state.dividers.iter().find(|r| r.id == id).cloned() else {
            return;
        };

        let linked_ids: Vec<DividerId> = if !link_collinear {
            vec![id]
        } else {
            let need_new_session = state.linked_session.as_ref().is_none_or(|session| {
                session.anchor_id != id || session.start_position != event.start_position
            });
            if need_new_session {
                let ids: Vec<DividerId> = state
                    .dividers
                    .iter()
                    .filter(|r| {
                        r.axis == axis
                            && (r.position - anchor_record.position).abs() <= COLLINEAR_TOLERANCE
                    })
                    .map(|r| r.id)
                    .collect();
                state.linked_session = Some(LinkedDragSession {
                    anchor_id: id,
                    start_position: event.start_position,
                    linked_ids: ids.clone(),
                });
                ids
            } else {
                state
                    .linked_session
                    .as_ref()
                    .map(|s| s.linked_ids.clone())
                    .unwrap_or_else(|| vec![id])
            }
        };

        let targets = collect_snap_targets(
            &state.dividers,
            axis,
            &linked_ids,
            Some(&anchor_record.resize),
        );

        let raw_pos = event.position.along(axis);
        let target_pos = match axis {
            Axis::Horizontal => {
                let (pos, guide) =
                    resolve_snap(raw_pos, &mut state.snap_lock_x, &targets, disable_snap);
                state.active_guide_x = guide;
                state.active_guide_y = None;
                pos
            }
            Axis::Vertical => {
                let (pos, guide) =
                    resolve_snap(raw_pos, &mut state.snap_lock_y, &targets, disable_snap);
                state.active_guide_y = guide;
                state.active_guide_x = None;
                pos
            }
        };

        let contexts: Vec<(ResizeContext, Pixels)> = state
            .dividers
            .iter()
            .filter(|r| linked_ids.contains(&r.id))
            .map(|r| (r.resize.clone(), target_pos))
            .collect();
        (contexts, anchor_record.resize.workspace)
    };

    for (ctx, target_pos) in contexts {
        apply_resize_to_target(&ctx, target_pos);
    }
    let _ = workspace.update(cx, |workspace, cx| {
        workspace.schedule_layout_save(window, cx);
        cx.notify();
    });
}

/// 驱动十字交点四向拖拽（同时按 X/Y 轴磁吸并调整关联的竖线与横线）。
pub(super) fn handle_intersection_resize(
    intersection_ix: usize,
    intersection: &SplitIntersection,
    event: ResizeDragEvent,
    interaction: &Rc<RefCell<SplitInteractionState>>,
    workspace: &WeakEntity<Workspace>,
    window: &mut Window,
    cx: &mut App,
) {
    match event.phase {
        ResizeDragPhase::Start => {
            interaction.borrow_mut().dragged_intersection = Some(intersection_ix);
            window.refresh();
            return;
        }
        ResizeDragPhase::End => {
            if interaction.borrow_mut().clear_active_drag() {
                window.refresh();
            }
            return;
        }
        ResizeDragPhase::Move => {}
    }
    let vertical_ids = &intersection.vertical_ids;
    let horizontal_ids = &intersection.horizontal_ids;
    let disable_snap = event.modifiers.alt;
    let (v_contexts, h_contexts, target_x, target_y) = {
        let mut state = interaction.borrow_mut();
        state.dragged_intersection = Some(intersection_ix);

        let first_v = state
            .dividers
            .iter()
            .find(|r| vertical_ids.contains(&r.id))
            .map(|r| &r.resize);
        let x_targets =
            collect_snap_targets(&state.dividers, Axis::Horizontal, vertical_ids, first_v);

        let first_h = state
            .dividers
            .iter()
            .find(|r| horizontal_ids.contains(&r.id))
            .map(|r| &r.resize);
        let y_targets =
            collect_snap_targets(&state.dividers, Axis::Vertical, horizontal_ids, first_h);

        let (target_x, guide_x) = resolve_snap(
            event.position.x,
            &mut state.snap_lock_x,
            &x_targets,
            disable_snap,
        );
        let (target_y, guide_y) = resolve_snap(
            event.position.y,
            &mut state.snap_lock_y,
            &y_targets,
            disable_snap,
        );
        state.active_guide_x = guide_x;
        state.active_guide_y = guide_y;

        let v_contexts: Vec<ResizeContext> = state
            .dividers
            .iter()
            .filter(|r| vertical_ids.contains(&r.id))
            .map(|r| r.resize.clone())
            .collect();
        let h_contexts: Vec<ResizeContext> = state
            .dividers
            .iter()
            .filter(|r| horizontal_ids.contains(&r.id))
            .map(|r| r.resize.clone())
            .collect();
        (v_contexts, h_contexts, target_x, target_y)
    };

    for ctx in v_contexts {
        apply_resize_to_target(&ctx, target_x);
    }
    for ctx in h_contexts {
        apply_resize_to_target(&ctx, target_y);
    }
    let _ = workspace.update(cx, |workspace, cx| {
        workspace.schedule_layout_save(window, cx);
        cx.notify();
    });
}

/// 找出紧贴指定分割线两侧的叶节点画布（按真实卡片边界分段，不横穿卡片之间的空白通道）。
fn adjacent_leaf_edges(
    record: &SplitDividerRecord,
    leaf_panes: &[Bounds<Pixels>],
) -> Vec<(CanvasEdge, Bounds<Pixels>)> {
    let half_gap = record.gap * 0.5;
    let edge_tolerance = px(2.5);
    let mut edges = Vec::new();
    match record.axis {
        Axis::Horizontal => {
            let left_edge = record.position - half_gap;
            let right_edge = record.position + half_gap;
            for &pane in leaf_panes {
                if pane.bottom() <= record.span_start + px(1.0)
                    || pane.top() >= record.span_end - px(1.0)
                {
                    continue;
                }
                if (pane.right() - left_edge).abs() <= edge_tolerance {
                    edges.push((CanvasEdge::Right, pane));
                } else if (pane.left() - right_edge).abs() <= edge_tolerance {
                    edges.push((CanvasEdge::Left, pane));
                }
            }
        }
        Axis::Vertical => {
            let top_edge = record.position - half_gap;
            let bottom_edge = record.position + half_gap;
            for &pane in leaf_panes {
                if pane.right() <= record.span_start + px(1.0)
                    || pane.left() >= record.span_end - px(1.0)
                {
                    continue;
                }
                if (pane.bottom() - top_edge).abs() <= edge_tolerance {
                    edges.push((CanvasEdge::Bottom, pane));
                } else if (pane.top() - bottom_edge).abs() <= edge_tolerance {
                    edges.push((CanvasEdge::Top, pane));
                }
            }
        }
    }
    edges
}

/// 为指定分割线紧贴的每一张叶节点圆角画布绘制独立高亮弧边，避免高亮线横穿相邻卡片间的空白。
pub(super) fn paint_divider_edges(
    record: &SplitDividerRecord,
    leaf_panes: &[Bounds<Pixels>],
    edge_color: Rgba,
    window: &mut Window,
) {
    for (edge, pane_bounds) in adjacent_leaf_edges(record, leaf_panes) {
        Divider::paint_resize_edge(edge, pane_bounds, edge_color, window);
    }
}

#[cfg(test)]
#[path = "tests/resize_tests.rs"]
mod tests;
