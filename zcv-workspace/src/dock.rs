//! 停靠容器：拥有面板集合、活动关系、开合、最大化偏好与普通尺寸。
//!
//! 放大偏好由底部 `Dock` 自身持有，不写入布局文件；工作区负责区域组合与跨 Dock 尺寸约束。

use std::sync::Arc;

use gpui::{
    App, Axis, Context, Div, EventEmitter, FocusHandle, Focusable, Pixels, Point, Render,
    Subscription, Window, deferred, div, prelude::*, px,
};
use serde::{Deserialize, Serialize};
use zcv_theme::{color, scale};
use zcv_ui::{Divider, OUTER_INSET, ResizeDragPhase, ResizeHandleKind, Surface};

use crate::panel::PanelHandle;

/// Dock 对外发出的事件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DockEvent {
    /// 开合状态实际变化（折叠/展开）。
    OpenChanged,
    /// 拖拽手柄移动，请求宿主按当前指针坐标更新尺寸并执行跨 Dock 约束。
    ResizeRequested(Point<Pixels>),
    /// 拖拽手柄的悬停/拖拽高亮态变化，请求宿主重绘边界高亮覆盖层。
    ResizeVisualChanged,
    /// 请求宿主按工作区可用空间重置尺寸。
    ResetSizeRequested,
    /// 尺寸被重置/调整（双击手柄重置、程序化调整）。
    SizeChanged,
}

/// Dock 拖拽手柄的视觉状态（悬停由 GPUI 原生 `on_hover` 驱动，拖拽由 `on_resize` 激活）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DockResizeVisual {
    #[default]
    Idle,
    Hovered,
    Dragged,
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
pub struct SerializedDockState {
    pub(crate) visible: bool,
    pub(crate) active_panel: Option<String>,
    /// 仅保存显式尺寸，空值表示按窗口布局计算。
    pub size: Option<f32>,
}

/// 工作区三个 Dock 的持久化快照。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct DockStructure {
    pub left: SerializedDockState,
    pub right: SerializedDockState,
    pub bottom: SerializedDockState,
}

impl DockPosition {
    pub(crate) fn constrain(
        self,
        size: Pixels,
        bounds: gpui::Size<Pixels>,
        window: &Window,
    ) -> Pixels {
        let minimum = min_size(window);
        let maximum = match self {
            Self::Left | Self::Right => bounds.width - minimum * 2.,
            Self::Bottom => bounds.height - minimum,
        };
        size.clamp(minimum, maximum.max(minimum))
    }
}

/// dock 和编辑区的最小尺寸，防止 dock 拖拽完全挤占编辑区；随窗口 UI 字号缩放。
pub(crate) fn min_size(window: &Window) -> Pixels {
    scale::to_pixels(scale::S16, window)
}

// ═══ Dock Entity ═════════════════════════════════════════════════

/// Dock 容器：相邻窗口边缘，可折叠，同一时间只显示一个 panel。
pub struct Dock {
    position: DockPosition,
    is_open: bool,
    /// 仅底部 Dock 消费的会话级放大偏好，不随折叠重置，不写入布局文件。
    maximized: bool,
    size_override: Option<Pixels>,
    active_panel_index: Option<usize>,
    panels: Vec<Arc<dyn PanelHandle>>,
    /// 允许布局先于具体 panel 注册载入；每次 add_panel 后重试恢复。
    serialized_dock: Option<SerializedDockState>,
    rendered_size: Pixels,
    resize_hovered: bool,
    resize_dragged: bool,
    focus: FocusHandle,
    _focus_subscription: Subscription,
}

impl Dock {
    /// 创建一个新 Dock，默认折叠。
    pub fn new(
        position: DockPosition,
        panels: Vec<Arc<dyn PanelHandle>>,
        mut serialized_dock: Option<SerializedDockState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 尺寸只恢复一次，后续面板注册只需匹配活动面板。
        let size_override = serialized_dock
            .as_mut()
            .and_then(|state| state.size.take())
            .filter(|size| size.is_finite() && *size > 0.0)
            .map(px);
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
            maximized: false,
            size_override,
            active_panel_index,
            panels,
            serialized_dock,
            rendered_size: Pixels::ZERO,
            resize_hovered: false,
            resize_dragged: false,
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

    pub fn is_maximized(&self) -> bool {
        self.maximized
    }

    pub(crate) fn toggle_maximized(&mut self, cx: &mut Context<Self>) {
        self.maximized = !self.maximized;
        cx.notify();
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

    /// 最近一帧渲染实际占用的主轴尺寸（关闭或最大化时为 0），供宿主覆盖层只读消费。
    pub(crate) fn rendered_size(&self) -> Pixels {
        self.rendered_size
    }

    /// 当前拖拽手柄的视觉高亮态。
    pub(crate) fn resize_visual(&self) -> DockResizeVisual {
        if !self.is_open() {
            return DockResizeVisual::Idle;
        }
        if self.resize_dragged {
            DockResizeVisual::Dragged
        } else if self.resize_hovered {
            DockResizeVisual::Hovered
        } else {
            DockResizeVisual::Idle
        }
    }

    fn set_resize_dragged(&mut self, dragged: bool, cx: &mut Context<Self>) {
        if self.resize_dragged != dragged {
            self.resize_dragged = dragged;
            cx.emit(DockEvent::ResizeVisualChanged);
        }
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
    pub(crate) fn restore_state(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.serialized_dock.clone() else {
            return false;
        };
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
    pub(crate) fn capture_state(&self) -> SerializedDockState {
        SerializedDockState {
            visible: self.is_open(),
            active_panel: self
                .active_panel()
                .map(|panel| panel.persistent_name().to_owned()),
            size: self.size_override.map(f32::from),
        }
    }

    pub fn size(&self, window: &mut Window, cx: &mut App) -> Pixels {
        let requested = match (self.size_override, self.active_panel()) {
            (Some(size), _) => size,
            (None, Some(panel)) => panel.default_size(window, cx),
            (None, None) => return Pixels::ZERO,
        };
        self.position
            .constrain(requested, window.bounds().size, window)
    }

    /// 只保存显式调整值，窗口临时变小不改写用户偏好。
    pub(crate) fn set_size(&mut self, size: Option<Pixels>, cx: &mut Context<Self>) {
        if self.size_override != size {
            self.size_override = size;
            cx.emit(DockEvent::SizeChanged);
            cx.notify();
        }
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.position == DockPosition::Bottom && self.maximized;
        let is_open = self.is_open() && !expanded;
        let panel_view: gpui::AnyElement = match self.visible_panel().filter(|_| is_open) {
            Some(handle) => handle.to_any().into_any_element(),
            None => placeholder_div(cx).into_any_element(),
        };

        let colors = *color::current(cx);
        let position = self.position;
        let size = if is_open {
            self.size(window, cx)
        } else {
            Pixels::ZERO
        };
        self.rendered_size = size;
        let bottom_gap = window.pixel_snap(scale::to_pixels(OUTER_INSET, window));
        let panel_renders_own_surface = self
            .visible_panel()
            .filter(|_| is_open)
            .is_some_and(|panel| panel.renders_own_surface(cx));
        let frame = div()
            .debug_selector(move || format!("workspace-dock-{position:?}"))
            .relative()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(colors.shell)
            .text_color(colors.text)
            .track_focus(&self.focus)
            .when_some(self.active_panel(), |this, panel| {
                this.key_context(panel.persistent_name())
            });
        let frame = match position {
            DockPosition::Left | DockPosition::Right => frame
                .w(size)
                .h_full()
                .child(div().size_full().child(panel_view)),
            DockPosition::Bottom => frame
                .h(size)
                .w_full()
                .when(is_open, |this| this.pt(bottom_gap))
                .child(if panel_renders_own_surface {
                    div().size_full().child(panel_view).into_any_element()
                } else {
                    Surface::canvas_secondary(cx)
                        .size_full()
                        .child(panel_view)
                        .into_any_element()
                }),
        };

        // 拖拽调整大小的热区：高亮弧边由 Workspace 覆盖层按实际叶画布分段绘制，
        // 避免横穿多分屏卡片之间的空白通道；deferred 提升层级确保探出边界的热区不被裁剪。
        let resize_entity = cx.entity().clone();
        let hover_entity = cx.entity().clone();
        let reset_entity = cx.entity().clone();
        let axis = match position {
            DockPosition::Left | DockPosition::Right => Axis::Horizontal,
            DockPosition::Bottom => Axis::Vertical,
        };
        let handle = Divider::resize_handle(
            "resize-handle",
            ResizeHandleKind::Overlay(axis),
            move |event, _, cx| {
                resize_entity.update(cx, |dock, cx| match event.phase {
                    ResizeDragPhase::Start => dock.set_resize_dragged(true, cx),
                    ResizeDragPhase::Move => cx.emit(DockEvent::ResizeRequested(event.position)),
                    ResizeDragPhase::End => dock.set_resize_dragged(false, cx),
                });
            },
            move |_, cx| {
                reset_entity.update(cx, |_, cx| cx.emit(DockEvent::ResetSizeRequested));
            },
            cx,
        )
        .on_hover(move |&hovered, _, cx| {
            hover_entity.update(cx, |dock, cx| {
                if dock.resize_hovered != hovered {
                    dock.resize_hovered = hovered;
                    cx.emit(DockEvent::ResizeVisualChanged);
                }
            });
        });

        let half = Divider::RESIZE_HITBOX * 0.5;
        let handle = match position {
            DockPosition::Left => deferred(handle.right(-half)),
            DockPosition::Right => deferred(handle.left(-half)),
            DockPosition::Bottom => deferred(handle.top_0().h(bottom_gap)),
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
    zcv_ui::centered_empty_state(cx)
}

#[cfg(test)]
#[path = "tests/dock_tests.rs"]
mod tests;
