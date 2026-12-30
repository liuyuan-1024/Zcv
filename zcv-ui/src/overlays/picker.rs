//! 通用搜索选择器与浮层会话。
//!
//! 通过 `EditorFactory` 消费单行输入框，供项目选择、最近项目、分支与编码切换等宿主场景复用。

mod picker_view;

use gpui::{
    App, Context, DismissEvent, Div, ElementId, Entity, FocusHandle, IntoElement, MouseDownEvent,
    Pixels, Subscription, Window, div, prelude::*, px,
};
pub use picker_view::{Picker, PickerDelegate};
use zcv_theme::{color, scale};

use crate::{IconFrame, OverlayAnchor, PopoverHost, PopoverLayer, Surface, SvgIcon, overlay};

/// 选择器浮层会话：统一拥有 PopoverHost、Picker 实体与关闭订阅。
///
/// 宿主不再各自拼装 `PopoverHost` + `DismissEvent` 订阅 + `overlay` 外壳。
pub struct PickerPopover<D: PickerDelegate> {
    host: PopoverHost,
    picker: Entity<Picker<D>>,
    _dismiss: Subscription,
}

impl<D: PickerDelegate> PickerPopover<D> {
    /// 创建带自动关闭订阅的选择器浮层；收到 `DismissEvent` 时自动归还焦点并通知宿主重绘。
    pub fn new<V: 'static>(
        picker: Entity<Picker<D>>,
        layer: PopoverLayer,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let host = PopoverHost::new(cx.focus_handle(), cx.entity_id(), layer);
        let dismiss_host = host.dismiss_on_mouse_down();
        Self::from_parts(
            host,
            picker,
            move |_, window, cx| {
                dismiss_host(&MouseDownEvent::default(), window, cx);
            },
            window,
            cx,
        )
    }

    /// 创建带自定义关闭回调的选择器浮层（用于按需创建、关闭即释放的临时选择器）。
    pub fn with_on_dismiss<V: 'static>(
        picker: Entity<Picker<D>>,
        layer: PopoverLayer,
        on_dismiss: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let host = PopoverHost::new(cx.focus_handle(), cx.entity_id(), layer);
        Self::from_parts(host, picker, on_dismiss, window, cx)
    }

    fn from_parts<V: 'static>(
        host: PopoverHost,
        picker: Entity<Picker<D>>,
        on_dismiss: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Self {
        let dismiss = cx.subscribe_in(
            &picker,
            window,
            move |view, _, _: &DismissEvent, window, cx| on_dismiss(view, window, cx),
        );
        Self {
            host,
            picker,
            _dismiss: dismiss,
        }
    }

    pub fn is_open(&self) -> bool {
        self.host.is_open()
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.host.focus_handle()
    }

    pub fn picker(&self) -> &Entity<Picker<D>> {
        &self.picker
    }

    /// 打开时聚焦搜索输入，关闭时把焦点归还发起位置。
    pub fn toggle(&self, window: &mut Window, cx: &mut App) {
        let picker = self.picker.read(cx);
        self.host.toggle(
            picker.focus_handle(),
            picker.search_input().focus_handle(cx),
            window,
            cx,
        );
    }

    pub fn dismiss(&self, window: &mut Window, cx: &mut App) {
        self.host.dismiss(window, cx);
    }

    /// 以相对定位容器包裹触发器并挂载选择器浮层，供宿主一行完成渲染。
    pub fn render_anchored(&self, trigger: impl IntoElement, window: &Window, cx: &App) -> Div {
        div()
            .relative()
            .min_w_0()
            .max_w_full()
            .child(trigger)
            .children(self.render(window, cx))
    }

    /// 绑定浮层焦点域并以弹性容器包裹锚定触发器（供独立选择器按钮组件共用）。
    pub fn render_focused_trigger(
        &self,
        trigger: impl IntoElement,
        window: &Window,
        cx: &App,
    ) -> Div {
        div()
            .flex()
            .items_start()
            .min_w_0()
            .max_w_full()
            .track_focus(&self.host.focus_handle())
            .child(self.render_anchored(trigger, window, cx))
    }

    /// 挂载带搜索输入、可滚动列表与可选固定底栏的选择器面板。
    /// 挂在 `.relative()` 触发器容器内，下方空间不足时自动在上方展开。
    pub fn render(&self, window: &Window, cx: &App) -> Option<Div> {
        if !self.host.is_open() {
            return None;
        }
        let max_height = window.viewport_size().height - scale::to_pixels(scale::S6, window) * 2.0;
        Some(
            overlay(window)
                .anchor(OverlayAnchor::AtTrigger)
                .on_dismiss(self.host.dismiss_on_mouse_down())
                .child(
                    Surface::floating(cx)
                        .panel_shell()
                        .flex()
                        .flex_col()
                        .max_h(max_height)
                        .child(self.picker.clone()),
                ),
        )
    }
}

/// 浮层默认宽度，宿主不指定时统一取此值。
pub const PICKER_WIDTH: Pixels = px(360.0);

/// 浮层高度上限（内容超出时列表滚动）。
pub(crate) const PICKER_MAX_HEIGHT: Pixels = px(420.0);

/// 选择器当前活动项的统一右侧勾选图标（供分支、仓库、最近项目等选择器共用）。
pub fn active_check_icon(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    cx: &App,
) -> IconFrame {
    IconFrame::new(
        SvgIcon::new("icons/check.svg")
            .id(id)
            .label(label)
            .color(color::current(cx).icon_accent),
    )
}
