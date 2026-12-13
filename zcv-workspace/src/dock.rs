//! 停靠容器：拥有面板集合、活动关系、开合与普通尺寸。
//!
//! 放大偏好由具体 Panel 持有；工作区负责区域组合与跨 Dock 尺寸约束。

use std::sync::Arc;

use gpui::{
    App, Context, Div, EventEmitter, FocusHandle, Focusable, MouseButton, Pixels, Render,
    Subscription, Window, deferred, div, prelude::*, px,
};
use serde::{Deserialize, Serialize};
use zcv_theme::{color, scale};

use crate::panel::PanelHandle;

/// Dock 对外发出的事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DockEvent {
    /// 开合状态实际变化（折叠/展开）。
    OpenChanged,
    /// 请求宿主按工作区可用空间重置尺寸。
    ResetSizeRequested,
    /// 尺寸被重置/调整（双击手柄重置、程序化调整）。
    SizeChanged,
}

impl EventEmitter<DockEvent> for Dock {}

// ═══ 类型定义 ═══════════════════════════════════════════════════

/// Dock 位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockPosition {
    Left,
    Bottom,
    Right,
}

/// 可持久化的单个 Dock 状态。panel 使用稳定名称，不依赖注册顺序。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DockData {
    pub visible: bool,
    pub active_panel: Option<String>,
    pub size: Option<f32>,
}

/// 工作区三个 Dock 的持久化快照。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct DockStructure {
    pub left: DockData,
    pub right: DockData,
    pub bottom: DockData,
}

/// 未恢复持久化状态时采用的 Dock 默认尺寸：侧向按宽度、底部按高度。
const DEFAULT_SIDE_SIZE: Pixels = px(245.0);
const DEFAULT_BOTTOM_SIZE: Pixels = px(241.0);

impl DockPosition {
    /// 未恢复持久化状态时采用的 Dock 单一默认尺寸。
    pub(crate) fn default_size(self) -> Pixels {
        match self {
            Self::Left | Self::Right => DEFAULT_SIDE_SIZE,
            Self::Bottom => DEFAULT_BOTTOM_SIZE,
        }
    }
}

/// dock 和编辑区的最小尺寸，防止 dock 拖拽完全挤占编辑区；随窗口 UI 字号缩放。
pub(crate) fn min_size(window: &Window) -> Pixels {
    scale::to_pixels(scale::S16, window)
}

/// 拖拽调整尺寸的浮层实体；gpui 拖拽系统经它携带 dock 位置信息，
/// Workspace 根节点在 `on_drag_move` 中按位置驱动对应 dock 的尺寸。
pub(crate) struct DraggedDock(pub(crate) DockPosition);

impl Render for DraggedDock {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

// ═══ Dock Entity ═════════════════════════════════════════════════

/// Dock 容器：相邻窗口边缘，可折叠，同一时间只显示一个 panel。
pub struct Dock {
    position: DockPosition,
    is_open: bool,
    size: Pixels,
    active_panel_index: Option<usize>,
    panels: Vec<Arc<dyn PanelHandle>>,
    /// 允许布局先于具体 panel 注册载入；每次 add_panel 后重试恢复。
    serialized_dock: Option<DockData>,
    focus: FocusHandle,
    _focus_subscription: Subscription,
}

impl Dock {
    /// 创建一个新 Dock，默认折叠。
    pub fn new(
        position: DockPosition,
        panels: Vec<Arc<dyn PanelHandle>>,
        initial_size: Pixels,
        serialized_dock: Option<DockData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active_panel_index = if panels.is_empty() { None } else { Some(0) };
        let focus = cx.focus_handle();
        let focus_subscription = cx.on_focus(&focus, window, |dock, window, cx| {
            if let Some(panel) = dock.visible_panel() {
                window.focus(&panel.activation_focus_handle(cx), cx);
            }
        });
        Self {
            position,
            is_open: false,
            size: initial_size,
            active_panel_index,
            panels,
            serialized_dock,
            focus,
            _focus_subscription: focus_subscription,
        }
    }

    /// 追加面板；空 dock 自动激活第一个面板。
    pub(crate) fn add_panel(
        &mut self,
        handle: Arc<dyn PanelHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_panel_index.is_none() {
            self.active_panel_index = Some(0);
        }
        self.panels.push(handle);
        self.restore_state(window, cx);
        cx.notify();
    }

    // ── 状态查询 ─────────────────────────────────────────────────

    /// Dock 所在位置。
    pub fn position(&self) -> DockPosition {
        self.position
    }

    /// 面板总数。
    pub fn panel_count(&self) -> usize {
        self.panels.len()
    }

    /// 按持久化名称查找面板 index。
    pub(crate) fn panel_index_for_persistent_name(&self, name: &str) -> Option<usize> {
        self.panels
            .iter()
            .position(|panel| panel.persistent_name() == name)
    }

    /// 指定 index 面板的焦点句柄。
    pub(crate) fn panel_focus_handle(&self, panel_index: usize, cx: &App) -> Option<FocusHandle> {
        self.panels
            .get(panel_index)
            .map(|panel| panel.focus_handle(cx))
    }

    /// 指定面板激活时应接收焦点的目标。
    pub(crate) fn panel_activation_focus_handle(
        &self,
        panel_index: usize,
        cx: &App,
    ) -> Option<FocusHandle> {
        self.panels
            .get(panel_index)
            .map(|panel| panel.activation_focus_handle(cx))
    }

    /// 全部面板（只读）。
    pub fn panels(&self) -> &[Arc<dyn PanelHandle>] {
        &self.panels
    }

    pub fn is_open(&self) -> bool {
        self.is_open && self.active_panel_index.is_some()
    }

    /// 当前可见面板。
    pub(crate) fn visible_panel(&self) -> Option<&Arc<dyn PanelHandle>> {
        if self.is_open() {
            self.active_panel_index.and_then(|i| self.panels.get(i))
        } else {
            None
        }
    }

    /// 当前选中的 panel；Dock 关闭时仍返回，供恢复与 action 使用。
    pub(crate) fn active_panel(&self) -> Option<&Arc<dyn PanelHandle>> {
        self.active_panel_index.and_then(|i| self.panels.get(i))
    }

    /// 当前激活面板的 index。
    pub(crate) fn active_panel_index(&self) -> Option<usize> {
        self.active_panel_index
    }

    /// 指定 index 的面板是否激活（展开且为当前面板）。
    pub(crate) fn is_panel_active(&self, panel_index: usize) -> bool {
        self.is_open && Some(panel_index) == self.active_panel_index
    }

    /// 设置开关状态，并统一触发 panel 生命周期回调；状态实际变化时发出事件（宿主据此保存布局）。
    pub(crate) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open == open {
            return;
        }
        self.is_open = open;
        if let Some(panel) = self.active_panel().cloned() {
            panel.set_active(open, window, cx);
        }
        cx.emit(DockEvent::OpenChanged);
        cx.notify();
    }

    /// Dock 自身或其激活面板是否持有焦点（决定折叠时是否归还焦点）。
    pub(crate) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window)
            || self
                .active_panel()
                .is_some_and(|panel| panel.focus_handle(cx).contains_focused(window, cx))
    }

    /// 切换当前 panel，并统一停用旧 panel、激活新 panel。
    pub(crate) fn activate_panel(
        &mut self,
        panel_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if panel_index >= self.panels.len() || self.active_panel_index == Some(panel_index) {
            return false;
        }
        if self.is_open
            && let Some(old_panel) = self.active_panel().cloned()
        {
            old_panel.set_active(false, window, cx);
        }
        self.active_panel_index = Some(panel_index);
        if self.is_open
            && let Some(new_panel) = self.active_panel().cloned()
        {
            new_panel.set_active(true, window, cx);
        }
        cx.notify();
        true
    }

    /// 根据当前已注册 panel 尝试恢复状态。
    pub fn restore_state(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.serialized_dock.clone() else {
            return false;
        };
        let min_size = min_size(window);
        if let Some(size) = state.size.filter(|size| size.is_finite() && *size > 0.0) {
            let window_size = window.bounds().size;
            let max_size = match self.position {
                DockPosition::Left | DockPosition::Right => window_size.width - min_size,
                DockPosition::Bottom => window_size.height - min_size,
            }
            .max(min_size);
            self.size = px(size).clamp(min_size, max_size);
        }

        let restored_index = state.active_panel.as_deref().and_then(|name| {
            self.panels
                .iter()
                .position(|panel| panel.persistent_name() == name)
        });
        if let Some(index) = restored_index {
            self.activate_panel(index, window, cx);
        }

        let active_panel_available = state.active_panel.is_none() || restored_index.is_some();
        self.set_open(state.visible && active_panel_available, window, cx);
        active_panel_available
    }

    /// 捕获当前 Dock 的可持久化快照。
    pub(crate) fn capture_state(&self) -> DockData {
        DockData {
            visible: self.is_open(),
            active_panel: self
                .active_panel()
                .map(|panel| panel.persistent_name().to_owned()),
            size: Some(f32::from(self.size)),
        }
    }

    pub(crate) fn size(&self) -> Pixels {
        self.size
    }

    /// 尺寸约束由 Workspace 计算，Dock 只提交自身的普通尺寸。
    pub(crate) fn set_size(&mut self, size: Pixels, cx: &mut Context<Self>) {
        if self.size != size {
            self.size = size;
            cx.emit(DockEvent::SizeChanged);
            cx.notify();
        }
    }
}

impl Render for Dock {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.position == DockPosition::Bottom
            && self
                .visible_panel()
                .and_then(|panel| panel.maximization(cx))
                .is_some_and(|state| state.read(cx).is_maximized());
        let is_open = self.is_open() && !expanded;
        let panel_view: gpui::AnyElement = match self.visible_panel().filter(|_| is_open) {
            Some(handle) => handle.to_any().into_any_element(),
            None => placeholder_div(cx).into_any_element(),
        };

        let position = self.position;
        let frame = div()
            .debug_selector(move || format!("workspace-dock-{position:?}"))
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(color::current(cx).panel_background)
            .text_color(color::current(cx).text)
            .track_focus(&self.focus)
            .when_some(self.active_panel(), |this, panel| {
                this.key_context(panel.persistent_name())
            });

        let frame = match self.position {
            DockPosition::Left => frame
                .w(if is_open { self.size } else { Pixels::ZERO })
                .h_full()
                .when(is_open, |this| this.border_r_1())
                .border_color(color::current(cx).border),
            DockPosition::Right => frame
                .w(if is_open { self.size } else { Pixels::ZERO })
                .h_full()
                .when(is_open, |this| this.border_l_1())
                .border_color(color::current(cx).border),
            DockPosition::Bottom => frame
                .h(if is_open { self.size } else { Pixels::ZERO })
                .w_full()
                .when(is_open, |this| this.border_t_1())
                .border_color(color::current(cx).border),
        };

        let frame = frame.child(div().size_full().child(panel_view));

        // 拖拽调整大小的热区；手势由 gpui 拖拽系统承载，位置信息随 DraggedDock 传递，Workspace 根节点经 on_drag_move 驱动尺寸。
        // 手柄中心压在 dock 边界线上，两侧各占一半宽度，从 dock 内侧或编辑区一侧都能拖拽；deferred 提升渲染层，避免负偏移部分被 frame 溢出裁剪。
        const HIT: Pixels = px(6.0);
        let dock_entity = cx.entity().clone();
        let area = self.position;

        let handle = div()
            .id("resize-handle")
            .absolute()
            .on_drag(DraggedDock(area), move |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| DraggedDock(area))
            })
            // 按住手柄时阻断事件穿透，编辑区内容不响应落在手柄外伸区域的点击。
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_up(MouseButton::Left, {
                let dock_entity = dock_entity.clone();
                move |event, _window, cx| {
                    if event.click_count >= 2 {
                        dock_entity.update(cx, |_, cx| cx.emit(DockEvent::ResetSizeRequested));
                    }
                    cx.stop_propagation();
                }
            })
            .occlude();

        let handle = match self.position {
            DockPosition::Left => {
                deferred(handle.right(HIT * -0.5).w(HIT).h_full().cursor_col_resize())
            }
            DockPosition::Right => {
                deferred(handle.left(HIT * -0.5).w(HIT).h_full().cursor_col_resize())
            }
            DockPosition::Bottom => {
                deferred(handle.top(HIT * -0.5).w_full().h(HIT).cursor_row_resize())
            }
        };

        frame.when(is_open, |frame| frame.child(handle))
    }
}

impl Focusable for Dock {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn placeholder_div(cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_color(color::current(cx).text_placeholder)
        .child("")
}

#[cfg(test)]
#[path = "tests/dock_tests.rs"]
mod tests;
