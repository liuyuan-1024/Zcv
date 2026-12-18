//! StatusBar —— 底栏容器（Entity），按 StatusItemView 模式管理状态项。
//!
//! 持有左右两侧的 StatusItemView 列表，在中心 Pane 变化时向每个 item 广播 set_active_pane_item 消息。
//! 每个 item 自行订阅 Item 变化。

use gpui::{
    AbsoluteLength, AnyElement, App, Context, DefiniteLength, Div, Entity, Render, Subscription,
    Window, div, prelude::*,
};
use zcv_theme::{color, radius, scale};
use zcv_ui::{Bar, Divider, DividerTone, TextSize, TextTone};

use crate::{ItemHandle, pane::Pane};

// ═══ StatusItemView trait ═══════════════════════════════════════════

/// StatusItemView trait —— 底栏中一个可渲染的状态项。
///
/// 实现者收到 `set_active_pane_item` 通知后，应自行订阅 Item 变化并更新内部状态。
pub trait StatusItemView: Render + 'static {
    /// 当活跃标签项变化时回调。
    fn set_active_pane_item(&mut self, item: Option<&dyn ItemHandle>, cx: &mut Context<Self>);
}

/// 类型擦除桥接，让 StatusBar 存储异构 item 列表。
pub(crate) trait StatusItemViewHandle: Send {
    fn element(&self) -> AnyElement;
    fn set_active_pane_item(&self, item: Option<&dyn ItemHandle>, cx: &mut App);
}

impl<T: StatusItemView> StatusItemViewHandle for Entity<T> {
    fn element(&self) -> AnyElement {
        self.clone().into_any_element()
    }

    fn set_active_pane_item(&self, item: Option<&dyn ItemHandle>, cx: &mut App) {
        self.update(cx, |this, cx| {
            this.set_active_pane_item(item, cx);
        });
    }
}

// ═══ StatusBar Entity ═══════════════════════════════════════════════

pub struct StatusBar {
    left_items: Vec<Box<dyn StatusItemViewHandle>>,
    right_items: Vec<Box<dyn StatusItemViewHandle>>,
    pane: Entity<Pane>,
    _pane_subscription: Subscription,
}

impl StatusBar {
    const PADDING: DefiniteLength = scale::S6;
    /// 底栏贴边控件的同心圆角：`WINDOW_CORNER - PADDING`。
    pub(crate) const ITEM_RADIUS: AbsoluteLength =
        radius::inner(radius::WINDOW_CORNER, Self::PADDING);

    // ═══ 构造与生命周期 ═══════════════════════════════════════════

    pub fn new(pane: Entity<Pane>, cx: &mut Context<Self>) -> Self {
        let pane_subscription = Self::observe_pane(&pane, cx);
        Self {
            left_items: Vec::new(),
            right_items: Vec::new(),
            pane,
            _pane_subscription: pane_subscription,
        }
    }

    /// 切换状态栏跟随的活跃 Pane，并向全部状态项推送新 Pane 的当前活动标签。
    pub(crate) fn set_active_pane(&mut self, pane: Entity<Pane>, cx: &mut Context<Self>) {
        if self.pane == pane {
            return;
        }
        self._pane_subscription = Self::observe_pane(&pane, cx);
        self.pane = pane;
        let item = self
            .pane
            .read(cx)
            .active_item()
            .map(|item| item.boxed_clone());
        for handle in self.left_items.iter().chain(&self.right_items) {
            handle.set_active_pane_item(item.as_deref(), cx);
        }
        cx.notify();
    }

    fn observe_pane(pane: &Entity<Pane>, cx: &mut Context<Self>) -> Subscription {
        cx.observe(pane, |this, pane, cx| {
            let item = pane.read(cx).active_item().map(|item| item.boxed_clone());
            for handle in this.left_items.iter().chain(&this.right_items) {
                handle.set_active_pane_item(item.as_deref(), cx);
            }
            // 活动标签变化会改变各 item 的内容，必须重绘。
            cx.notify();
        })
    }

    // ═══ 注册 item ════════════════════════════════════════════════

    pub fn add_left_item<T: StatusItemView>(&mut self, item: Entity<T>, cx: &mut Context<Self>) {
        let pane = self.pane.clone();
        let active_item = pane.read(cx).active_item().map(|item| item.boxed_clone());
        item.set_active_pane_item(active_item.as_deref(), cx);
        self.left_items.push(Box::new(item));
        cx.notify();
    }

    pub fn add_right_item<T: StatusItemView>(&mut self, item: Entity<T>, cx: &mut Context<Self>) {
        let pane = self.pane.clone();
        let active_item = pane.read(cx).active_item().map(|item| item.boxed_clone());
        item.set_active_pane_item(active_item.as_deref(), cx);
        self.right_items.push(Box::new(item));
        cx.notify();
    }
}

// ═══ 渲染 ═════════════════════════════════════════════════════════

impl Render for StatusBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let left: Vec<&dyn StatusItemViewHandle> = self
            .left_items
            .iter()
            .map(|handle| handle.as_ref())
            .collect();
        let right: Vec<&dyn StatusItemViewHandle> = self
            .right_items
            .iter()
            .map(|handle| handle.as_ref())
            .collect();
        bar_frame(window, cx)
            .id("status-bar")
            .relative()
            .child(Divider::top_fade(cx))
            .child(region(left, true))
            .child(region(right, false))
    }
}

fn bar_frame(window: &Window, cx: &App) -> Div {
    let (font_size, line_height) = TextSize::Sm.resolve(window.rem_size(), cx);
    Bar::header(window, cx)
        .gap(scale::S6)
        .bg(color::current(cx).status_bar_background)
        .text_size(font_size)
        .line_height(line_height)
        .text_color(TextTone::Muted.color(cx))
        .border_t_1()
        .border_color(Divider::color(DividerTone::Structural, cx))
}

/// 渲染一侧的 item 序列；无内容时 item 自己渲染空元素，分隔线由 item 自己绘制。
fn region(items: Vec<&dyn StatusItemViewHandle>, justify_start: bool) -> Div {
    let wrapper = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(scale::S6);
    let wrapper = if justify_start {
        wrapper.justify_start()
    } else {
        wrapper.justify_end()
    };
    wrapper.children(items.iter().map(|handle| handle.element()))
}
