//! PaneGroup —— 工作区中心的多分屏递归布局树。
//!
//! 单个 Pane 时退化为 `PaneGroupNode::Pane`，无额外布局开销；
//! 分屏后组织为 `PaneGroupNode::Axis(PaneAxis)` 递归树，支持拖拽分割线调整比例、双击重置等分，以及按空间方向定位相邻 Pane。

use std::{
    cell::RefCell,
    iter, mem,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    Along, AnyElement, App, Axis, Bounds, CursorStyle, Element, ElementId, Entity, GlobalElementId,
    Hitbox, HitboxBehavior, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    Size, Style, WeakEntity, Window, prelude::*, px, relative, size,
};
use zcv_theme::{fixed, scale};
use zcv_ui::{Divider, OUTER_INSET, ResizeEdge, Surface, on_hitbox_press};

use crate::{Pane, Workspace};

const HORIZONTAL_MIN_SIZE: f32 = 120.0;
const VERTICAL_MIN_SIZE: f32 = 100.0;

/// 分屏与空间导航方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitDirection {
    Up,
    Down,
    Left,
    Right,
}

impl SplitDirection {
    pub fn axis(self) -> Axis {
        match self {
            Self::Up | Self::Down => Axis::Vertical,
            Self::Left | Self::Right => Axis::Horizontal,
        }
    }

    /// 新分屏是否插在当前 Pane 之后（右/下为 true，左/上为 false）。
    pub fn increasing(self) -> bool {
        match self {
            Self::Left | Self::Up => false,
            Self::Right | Self::Down => true,
        }
    }

    pub fn opposite(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// 中心编辑区的分屏布局树；单分屏时退化为单个 `PaneGroupNode::Pane`。
#[derive(Clone)]
pub struct PaneGroup {
    pub(crate) root: PaneGroupNode,
}

impl PaneGroup {
    pub fn new(pane: Entity<Pane>) -> Self {
        Self {
            root: PaneGroupNode::Pane(pane),
        }
    }

    pub fn with_root(root: PaneGroupNode) -> Self {
        Self { root }
    }

    /// 在 `old_pane` 的指定方向插入 `new_pane`。
    /// 同轴分屏直接加入当前 `PaneAxis`，异轴分屏创建嵌套 `PaneAxis`。
    pub fn split(
        &mut self,
        old_pane: &Entity<Pane>,
        new_pane: &Entity<Pane>,
        direction: SplitDirection,
    ) {
        let found = match &mut self.root {
            PaneGroupNode::Pane(pane) => {
                if pane == old_pane {
                    self.root =
                        PaneGroupNode::new_axis(old_pane.clone(), new_pane.clone(), direction);
                    true
                } else {
                    false
                }
            }
            PaneGroupNode::Axis(axis) => axis.split(old_pane, new_pane, direction),
        };
        if !found {
            let first = self.root.first_pane();
            match &mut self.root {
                PaneGroupNode::Pane(_) => {
                    self.root = PaneGroupNode::new_axis(first, new_pane.clone(), direction);
                }
                PaneGroupNode::Axis(axis) => {
                    axis.split(&first, new_pane, direction);
                }
            }
        }
    }

    /// 从布局树移除指定 Pane；只剩唯一根 Pane 时不移除并返回 `false`。
    /// 父节点只剩 1 个成员时自动折叠上提。
    pub fn remove(&mut self, pane: &Entity<Pane>) -> bool {
        match &mut self.root {
            PaneGroupNode::Pane(_) => false,
            PaneGroupNode::Axis(axis) => match axis.remove(pane) {
                RemoveResult::NotFound => false,
                RemoveResult::Removed => true,
                RemoveResult::Collapsed(last) => {
                    self.root = last;
                    true
                }
            },
        }
    }

    pub fn reset_pane_sizes(&mut self) {
        if let PaneGroupNode::Axis(axis) = &mut self.root {
            axis.reset_pane_sizes();
        }
    }

    pub fn panes(&self) -> Vec<Entity<Pane>> {
        let mut panes = Vec::new();
        self.root.collect_panes(&mut panes);
        panes
    }

    pub fn pane_count(&self) -> usize {
        self.root.pane_count()
    }

    pub fn first_pane(&self) -> Entity<Pane> {
        self.root.first_pane()
    }

    pub fn contains(&self, pane: &Entity<Pane>) -> bool {
        self.root.contains(pane)
    }

    pub fn bounding_box_for_pane(&self, pane: &Entity<Pane>) -> Option<Bounds<Pixels>> {
        match &self.root {
            PaneGroupNode::Pane(_) => None,
            PaneGroupNode::Axis(axis) => axis.bounding_box_for_pane(pane),
        }
    }

    pub fn pane_at_pixel_position(&self, coordinate: Point<Pixels>) -> Option<Entity<Pane>> {
        match &self.root {
            PaneGroupNode::Pane(pane) => Some(pane.clone()),
            PaneGroupNode::Axis(axis) => axis.pane_at_pixel_position(coordinate),
        }
    }

    /// 根据上一帧记录的 Pane 几何边界，查找指定方向上相邻的 Pane。
    pub fn find_pane_in_direction(
        &self,
        active_pane: &Entity<Pane>,
        direction: SplitDirection,
    ) -> Option<Entity<Pane>> {
        let bounds = self.bounding_box_for_pane(active_pane)?;
        let center = bounds.center();
        let step = Divider::RESIZE_HITBOX + fixed::HAIRLINE;
        let target = match direction {
            SplitDirection::Left => Point::new(bounds.left() - step, center.y),
            SplitDirection::Right => Point::new(bounds.right() + step, center.y),
            SplitDirection::Up => Point::new(center.x, bounds.top() - step),
            SplitDirection::Down => Point::new(center.x, bounds.bottom() + step),
        };
        let found = self.pane_at_pixel_position(target)?;
        (found != *active_pane).then_some(found)
    }

    pub fn render(
        &self,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.root.render(0, &workspace, window, cx)
    }
}

/// 布局树节点：叶节点为单个 `Pane`，内部节点为沿某轴排列的 `PaneAxis`。
#[derive(Clone)]
pub enum PaneGroupNode {
    Pane(Entity<Pane>),
    Axis(PaneAxis),
}

impl PaneGroupNode {
    fn new_axis(old_pane: Entity<Pane>, new_pane: Entity<Pane>, direction: SplitDirection) -> Self {
        let members = if direction.increasing() {
            vec![Self::Pane(old_pane), Self::Pane(new_pane)]
        } else {
            vec![Self::Pane(new_pane), Self::Pane(old_pane)]
        };
        Self::Axis(PaneAxis::new(direction.axis(), members))
    }

    fn collect_panes(&self, out: &mut Vec<Entity<Pane>>) {
        match self {
            Self::Pane(pane) => out.push(pane.clone()),
            Self::Axis(axis) => {
                for member in &axis.members {
                    member.collect_panes(out);
                }
            }
        }
    }

    fn pane_count(&self) -> usize {
        match self {
            Self::Pane(_) => 1,
            Self::Axis(axis) => axis.members.iter().map(Self::pane_count).sum(),
        }
    }

    fn first_pane(&self) -> Entity<Pane> {
        match self {
            Self::Pane(pane) => pane.clone(),
            Self::Axis(axis) => axis.members[0].first_pane(),
        }
    }

    fn contains(&self, target: &Entity<Pane>) -> bool {
        match self {
            Self::Pane(pane) => pane == target,
            Self::Axis(axis) => axis.members.iter().any(|member| member.contains(target)),
        }
    }

    fn render(
        &self,
        basis: usize,
        workspace: &WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        match self {
            Self::Pane(pane) => Surface::canvas(cx)
                .size_full()
                .child(pane.clone())
                .into_any_element(),
            Self::Axis(axis) => axis.render(basis, workspace, window, cx),
        }
    }
}

enum RemoveResult {
    NotFound,
    Removed,
    Collapsed(PaneGroupNode),
}

/// 沿水平或垂直轴排列的多个分屏成员，共享归一化的 `flexes`（总和等于成员数）。
#[derive(Clone)]
pub struct PaneAxis {
    pub(crate) axis: Axis,
    pub(crate) members: Vec<PaneGroupNode>,
    pub(crate) flexes: Arc<Mutex<Vec<f32>>>,
    pub(crate) bounding_boxes: Arc<Mutex<Vec<Option<Bounds<Pixels>>>>>,
}

impl PaneAxis {
    pub fn new(axis: Axis, members: Vec<PaneGroupNode>) -> Self {
        let len = members.len();
        Self {
            axis,
            members,
            flexes: Arc::new(Mutex::new(vec![1.0; len])),
            bounding_boxes: Arc::new(Mutex::new(vec![None; len])),
        }
    }

    pub fn load(axis: Axis, members: Vec<PaneGroupNode>, flexes: Option<Vec<f32>>) -> Self {
        let len = members.len();
        let flexes = flexes
            .filter(|values| is_valid_flexes(values, len))
            .unwrap_or_else(|| vec![1.0; len]);
        Self {
            axis,
            members,
            flexes: Arc::new(Mutex::new(flexes)),
            bounding_boxes: Arc::new(Mutex::new(vec![None; len])),
        }
    }

    pub fn flexes(&self) -> Vec<f32> {
        self.flexes.lock().expect("PaneAxis flexes 锁中毒").clone()
    }

    fn split(
        &mut self,
        old_pane: &Entity<Pane>,
        new_pane: &Entity<Pane>,
        direction: SplitDirection,
    ) -> bool {
        for (ix, member) in self.members.iter_mut().enumerate() {
            match member {
                PaneGroupNode::Axis(axis) => {
                    if axis.split(old_pane, new_pane, direction) {
                        return true;
                    }
                }
                PaneGroupNode::Pane(pane) => {
                    if pane == old_pane {
                        if direction.axis() == self.axis {
                            let insert_ix = if direction.increasing() { ix + 1 } else { ix };
                            self.members
                                .insert(insert_ix, PaneGroupNode::Pane(new_pane.clone()));
                            let mut flexes = self.flexes.lock().expect("PaneAxis flexes 锁中毒");
                            *flexes = vec![1.0; self.members.len()];
                        } else {
                            *member = PaneGroupNode::new_axis(
                                old_pane.clone(),
                                new_pane.clone(),
                                direction,
                            );
                        }
                        return true;
                    }
                }
            }
        }
        false
    }

    fn remove(&mut self, target: &Entity<Pane>) -> RemoveResult {
        let mut remove_index = None;
        for (ix, member) in self.members.iter_mut().enumerate() {
            match member {
                PaneGroupNode::Pane(pane) => {
                    if pane == target {
                        remove_index = Some(ix);
                        break;
                    }
                }
                PaneGroupNode::Axis(axis) => match axis.remove(target) {
                    RemoveResult::NotFound => {}
                    RemoveResult::Removed => return RemoveResult::Removed,
                    RemoveResult::Collapsed(last) => {
                        *member = last;
                        return RemoveResult::Removed;
                    }
                },
            }
        }

        let Some(ix) = remove_index else {
            return RemoveResult::NotFound;
        };

        self.members.remove(ix);
        if self.members.len() == 1 {
            return RemoveResult::Collapsed(self.members.remove(0));
        }

        let mut flexes = self.flexes.lock().expect("PaneAxis flexes 锁中毒");
        *flexes = vec![1.0; self.members.len()];
        RemoveResult::Removed
    }

    fn reset_pane_sizes(&mut self) {
        {
            let mut flexes = self.flexes.lock().expect("PaneAxis flexes 锁中毒");
            *flexes = vec![1.0; self.members.len()];
        }
        for member in &mut self.members {
            if let PaneGroupNode::Axis(axis) = member {
                axis.reset_pane_sizes();
            }
        }
    }

    fn bounding_box_for_pane(&self, target: &Entity<Pane>) -> Option<Bounds<Pixels>> {
        let boxes = self
            .bounding_boxes
            .lock()
            .expect("PaneAxis bounding_boxes 锁中毒")
            .clone();
        for (ix, member) in self.members.iter().enumerate() {
            match member {
                PaneGroupNode::Pane(pane) if pane == target => {
                    return boxes.get(ix).copied().flatten();
                }
                PaneGroupNode::Axis(axis) => {
                    if let Some(bounds) = axis.bounding_box_for_pane(target) {
                        return Some(bounds);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn pane_at_pixel_position(&self, coordinate: Point<Pixels>) -> Option<Entity<Pane>> {
        let boxes = self
            .bounding_boxes
            .lock()
            .expect("PaneAxis bounding_boxes 锁中毒")
            .clone();
        for (ix, member) in self.members.iter().enumerate() {
            if let Some(bounds) = boxes.get(ix).copied().flatten()
                && bounds.contains(&coordinate)
            {
                return match member {
                    PaneGroupNode::Pane(pane) => Some(pane.clone()),
                    PaneGroupNode::Axis(axis) => axis.pane_at_pixel_position(coordinate),
                };
            }
        }
        None
    }

    fn render(
        &self,
        basis: usize,
        workspace: &WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let mut element = PaneAxisElement {
            axis: self.axis,
            basis,
            flexes: self.flexes.clone(),
            bounding_boxes: self.bounding_boxes.clone(),
            children: Vec::with_capacity(self.members.len()),
            workspace: workspace.clone(),
        };
        for (ix, member) in self.members.iter().enumerate() {
            let child_basis = (basis + ix + 1) * 10;
            element
                .children
                .push(member.render(child_basis, workspace, window, cx));
        }
        element.into_any_element()
    }
}

fn is_valid_flexes(values: &[f32], expected_len: usize) -> bool {
    if values.len() != expected_len || expected_len == 0 {
        return false;
    }
    if values.iter().any(|v| !v.is_finite() || *v <= 0.0) {
        return false;
    }
    let sum: f32 = values.iter().sum();
    (sum - expected_len as f32).abs() < 0.05
}

// ═══ PaneAxisElement —— 布局、分割线与拖拽调整比例 ══════════════════

struct PaneAxisElement {
    axis: Axis,
    basis: usize,
    flexes: Arc<Mutex<Vec<f32>>>,
    bounding_boxes: Arc<Mutex<Vec<Option<Bounds<Pixels>>>>>,
    children: Vec<AnyElement>,
    workspace: WeakEntity<Workspace>,
}

struct PaneAxisLayout {
    dragged_handle: Rc<RefCell<Option<usize>>>,
    children: Vec<PaneAxisChildLayout>,
}

struct PaneAxisChildLayout {
    bounds: Bounds<Pixels>,
    element: AnyElement,
    handle: Option<PaneAxisHandleLayout>,
}

struct PaneAxisHandleLayout {
    hitbox: Hitbox,
}

struct ResizeContext {
    axis: Axis,
    ix: usize,
    child_start: Point<Pixels>,
    container_size: Size<Pixels>,
    flexes: Arc<Mutex<Vec<f32>>>,
    workspace: WeakEntity<Workspace>,
}

impl PaneAxisElement {
    fn compute_resize(
        ctx: &ResizeContext,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut App,
    ) {
        let axis = ctx.axis;
        let ix = ctx.ix;
        let total_pixels = ctx.container_size.along(axis);
        if total_pixels <= Pixels::ZERO {
            return;
        }
        let min_size = match axis {
            Axis::Horizontal => px(HORIZONTAL_MIN_SIZE),
            Axis::Vertical => px(VERTICAL_MIN_SIZE),
        };
        let mut flexes = ctx.flexes.lock().expect("PaneAxis flexes 锁中毒");
        let len = flexes.len();
        if ix + 1 >= len {
            return;
        }

        let size_of = |index: usize, flexes: &[f32]| total_pixels * (flexes[index] / len as f32);
        if min_size - px(1.0) > size_of(ix, &flexes) {
            return;
        }

        let mut proposed_delta =
            (event.position - ctx.child_start).along(axis) - size_of(ix, &flexes);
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

        while proposed_delta.abs() > px(0.5) {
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

            let flex_delta = (applied_delta / total_pixels) * (len as f32);
            flexes[current_ix] += flex_delta;
            flexes[current_ix + 1] -= flex_delta;
            proposed_delta -= applied_delta;

            if applied_delta.abs() < px(0.01) {
                break;
            }
        }

        let _ = ctx.workspace.update(cx, |workspace, cx| {
            workspace.schedule_layout_save(window, cx);
            cx.notify();
        });
        cx.stop_propagation();
    }

    fn layout_handle(
        axis: Axis,
        child_bounds: Bounds<Pixels>,
        gap: Pixels,
        window: &mut Window,
    ) -> PaneAxisHandleLayout {
        let hit_size = gap.max(Divider::RESIZE_HITBOX);
        let handle_bounds = Bounds {
            origin: child_bounds.origin.apply_along(axis, |origin| {
                origin + child_bounds.size.along(axis) + (gap - hit_size) / 2.0
            }),
            size: child_bounds.size.apply_along(axis, |_| hit_size),
        };
        PaneAxisHandleLayout {
            hitbox: window.insert_hitbox(handle_bounds, HitboxBehavior::BlockMouse),
        }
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
        let style = Style {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: relative(0.0).into(),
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
        _state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> PaneAxisLayout {
        let dragged_handle = window.with_element_state::<Rc<RefCell<Option<usize>>>, _>(
            global_id.unwrap(),
            |state, _| {
                let state = state.unwrap_or_else(|| Rc::new(RefCell::new(None)));
                (state.clone(), state)
            },
        );
        let flexes = self.flexes.lock().expect("PaneAxis flexes 锁中毒").clone();
        let len = self.children.len();
        let gap = scale::to_pixels(OUTER_INSET, window);
        let total_gaps = gap * len.saturating_sub(1) as f32;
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
            dragged_handle,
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

            child.layout_as_root(child_size.into(), window, cx);
            child.prepaint_at(origin, window, cx);

            let handle = if ix + 1 < len {
                Some(Self::layout_handle(self.axis, child_bounds, gap, window))
            } else {
                None
            };

            origin = origin.apply_along(self.axis, |pos| pos + child_size.along(self.axis) + gap);

            layout.children.push(PaneAxisChildLayout {
                bounds: child_bounds,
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
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        layout: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let cursor_style = match self.axis {
            Axis::Horizontal => CursorStyle::ResizeLeftRight,
            Axis::Vertical => CursorStyle::ResizeUpDown,
        };

        for child in &mut layout.children {
            child.element.paint(window, cx);
        }

        let (leading_edge, trailing_edge) = match self.axis {
            Axis::Horizontal => (ResizeEdge::CanvasRight, ResizeEdge::CanvasLeft),
            Axis::Vertical => (ResizeEdge::CanvasBottom, ResizeEdge::CanvasTop),
        };
        let child_bounds: Vec<Bounds<Pixels>> =
            layout.children.iter().map(|child| child.bounds).collect();

        for (ix, child) in layout.children.iter().enumerate() {
            let Some(handle) = child.handle.as_ref() else {
                continue;
            };

            let is_dragged = *layout.dragged_handle.borrow() == Some(ix);
            let is_hovered = handle.hitbox.is_hovered(window);
            if is_dragged || is_hovered {
                let edge_color = Divider::resize_color(is_dragged, cx);
                Divider::paint_resize_edge(leading_edge, child_bounds[ix], edge_color, window);
                if let Some(&next_bounds) = child_bounds.get(ix + 1) {
                    Divider::paint_resize_edge(trailing_edge, next_bounds, edge_color, window);
                }
            }
            window.set_cursor_style(cursor_style, &handle.hitbox);

            // 左键按下开始拖拽；双击重置当前轴比例为等分。
            let hitbox = handle.hitbox.clone();
            let dragged_handle = layout.dragged_handle.clone();
            let flexes_for_down = self.flexes.clone();
            let workspace_for_down = self.workspace.clone();
            on_hitbox_press(hitbox, window, move |event, window, cx| {
                if event.click_count >= 2 {
                    let mut flexes = flexes_for_down.lock().expect("PaneAxis flexes 锁中毒");
                    let len = flexes.len();
                    *flexes = vec![1.0; len];
                    drop(flexes);
                    let _ = workspace_for_down.update(cx, |workspace, cx| {
                        workspace.schedule_layout_save(window, cx);
                        cx.notify();
                    });
                } else {
                    *dragged_handle.borrow_mut() = Some(ix);
                }
            });

            // 鼠标移动时调整比例。
            let dragged_handle = layout.dragged_handle.clone();
            let resize_ctx = ResizeContext {
                axis: self.axis,
                ix,
                child_start: child.bounds.origin,
                container_size: bounds.size,
                flexes: self.flexes.clone(),
                workspace: self.workspace.clone(),
            };
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Bubble {
                    return;
                }
                if *dragged_handle.borrow() == Some(ix) {
                    Self::compute_resize(&resize_ctx, event, window, cx);
                }
            });

            // 释放左键结束拖拽。
            let dragged_handle = layout.dragged_handle.clone();
            let workspace_id = self.workspace.entity_id();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && *dragged_handle.borrow() == Some(ix)
                {
                    *dragged_handle.borrow_mut() = None;
                    cx.notify(workspace_id);
                }
            });
        }
    }
}
