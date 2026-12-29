//! PaneGroup —— 工作区中心的多分屏递归布局树。
//!
//! 单个 Pane 时退化为 `PaneGroupNode::Pane`，无额外布局开销；
//! 分屏后组织为 `PaneGroupNode::Axis(PaneAxis)` 递归树，支持拖拽分割线调整比例、双击重置等分，以及按空间方向定位相邻 Pane。

mod layout;
mod resize;

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui::{
    AnyElement, App, Axis, Bounds, Entity, IntoElement, Pixels, Point, SharedString, WeakEntity,
    Window, prelude::*,
};
use zcv_theme::fixed;
use zcv_ui::{Divider, Surface};

use crate::{Pane, Workspace};

use self::{
    layout::{PaneAxisElement, PaneGroupRootElement},
    resize::SplitOverlayFrame,
};

/// `PaneGroup` 叶节点使用的卡片表面样式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaneSurface {
    /// 中心编辑区主画布卡片（`Surface::canvas`）。
    #[default]
    Canvas,
    /// 停靠面板次级画布卡片（`Surface::canvas_secondary`）。
    Panel,
}

/// 分屏与空间导航方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitDirection {
    Up,
    Down,
    Left,
    Right,
}

impl SplitDirection {
    pub(crate) fn axis(self) -> Axis {
        match self {
            Self::Up | Self::Down => Axis::Vertical,
            Self::Left | Self::Right => Axis::Horizontal,
        }
    }

    /// 新分屏是否插在当前 Pane 之后（右/下为 true，左/上为 false）。
    pub(crate) fn increasing(self) -> bool {
        match self {
            Self::Left | Self::Up => false,
            Self::Right | Self::Down => true,
        }
    }
}

/// 中心编辑区的分屏布局树；单分屏时退化为单个 `PaneGroupNode::Pane`。
#[derive(Clone)]
pub struct PaneGroup {
    pub root: PaneGroupNode,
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

    pub fn panes(&self) -> Vec<Entity<Pane>> {
        let mut panes = Vec::new();
        self.root.collect_panes(&mut panes);
        panes
    }

    pub fn pane_count(&self) -> usize {
        self.root.pane_count()
    }

    pub fn contains(&self, pane: &Entity<Pane>) -> bool {
        self.root.contains(pane)
    }

    pub(crate) fn bounding_box_for_pane(&self, pane: &Entity<Pane>) -> Option<Bounds<Pixels>> {
        match &self.root {
            PaneGroupNode::Pane(_) => None,
            PaneGroupNode::Axis(axis) => axis.bounding_box_for_pane(pane),
        }
    }

    /// 收集当前帧所有多分屏叶节点 `Pane` 的精确窗口边界；单 Pane 未分屏时返回空。
    pub fn leaf_bounds(&self) -> Vec<Bounds<Pixels>> {
        let mut out = Vec::new();
        if let PaneGroupNode::Axis(axis) = &self.root {
            axis.collect_leaf_bounds(&mut out);
        }
        out
    }

    pub(crate) fn pane_at_pixel_position(&self, coordinate: Point<Pixels>) -> Option<Entity<Pane>> {
        match &self.root {
            PaneGroupNode::Pane(pane) => Some(pane.clone()),
            PaneGroupNode::Axis(axis) => axis.pane_at_pixel_position(coordinate),
        }
    }

    /// 根据上一帧记录的 Pane 几何边界，查找指定方向上相邻的 Pane。
    pub(crate) fn find_pane_in_direction(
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
        self.render_with(
            SharedString::from("pane-group-root"),
            PaneSurface::Canvas,
            workspace,
            window,
            cx,
        )
    }

    pub fn render_with(
        &self,
        id: impl Into<SharedString>,
        surface: PaneSurface,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        match &self.root {
            PaneGroupNode::Pane(_) => self.root.render(0, surface, &workspace, None, window, cx),
            PaneGroupNode::Axis(axis) => {
                let overlay = Rc::new(RefCell::new(SplitOverlayFrame::default()));
                let child = axis.render(0, surface, &workspace, overlay.clone(), window, cx);
                PaneGroupRootElement {
                    id: id.into(),
                    child,
                    overlay,
                    workspace,
                }
                .into_any_element()
            }
        }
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
        surface: PaneSurface,
        workspace: &WeakEntity<Workspace>,
        overlay: Option<Rc<RefCell<SplitOverlayFrame>>>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        match self {
            Self::Pane(pane) => {
                let card = match surface {
                    PaneSurface::Canvas => Surface::canvas(cx),
                    PaneSurface::Panel => Surface::canvas_secondary(cx),
                };
                card.size_full().child(pane.clone()).into_any_element()
            }
            Self::Axis(axis) => axis.render(
                basis,
                surface,
                workspace,
                overlay.expect("PaneGroupNode::Axis 必经 PaneGroupRootElement 渲染"),
                window,
                cx,
            ),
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

    pub fn axis(&self) -> Axis {
        self.axis
    }

    pub fn members(&self) -> &[PaneGroupNode] {
        &self.members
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

    fn collect_leaf_bounds(&self, out: &mut Vec<Bounds<Pixels>>) {
        let boxes = self
            .bounding_boxes
            .lock()
            .expect("PaneAxis bounding_boxes 锁中毒")
            .clone();
        for (ix, member) in self.members.iter().enumerate() {
            match member {
                PaneGroupNode::Pane(_) => {
                    if let Some(bounds) = boxes.get(ix).copied().flatten() {
                        out.push(bounds);
                    }
                }
                PaneGroupNode::Axis(axis) => axis.collect_leaf_bounds(out),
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
        surface: PaneSurface,
        workspace: &WeakEntity<Workspace>,
        overlay: Rc<RefCell<SplitOverlayFrame>>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let mut element = PaneAxisElement {
            axis: self.axis,
            basis,
            flexes: self.flexes.clone(),
            bounding_boxes: self.bounding_boxes.clone(),
            children: Vec::with_capacity(self.members.len()),
            leaf_flags: Vec::with_capacity(self.members.len()),
            workspace: workspace.clone(),
            overlay: overlay.clone(),
        };
        for (ix, member) in self.members.iter().enumerate() {
            let child_basis = (basis + ix + 1) * 10;
            element
                .leaf_flags
                .push(matches!(member, PaneGroupNode::Pane(_)));
            element.children.push(member.render(
                child_basis,
                surface,
                workspace,
                Some(overlay.clone()),
                window,
                cx,
            ));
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
