//! Pane 顶部工具区的组合与生命周期。
//!
//! [`PaneToolbar`] 是 Pane 持有的持久实体；
//! 每个工具项实现 [`PaneToolbarItemView`]，在活动 Item 变化时返回自己的 [`PaneToolbarItemLocation`]。
//! 工具项由装配层注册，不经过 Item 协议，也不由具体视图返回一次性视图。

use gpui::{
    AnyView, App, Context, Entity, EntityId, EventEmitter, Render, Window, div, prelude::*,
};
use zcv_theme::scale;
use zcv_ui::{Divider, bar_height, control_inset};

use crate::ItemHandle;

/// 工具项依据当前活动 Item 选择的位置。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PaneToolbarItemLocation {
    /// 不显示。
    Hidden,
    /// 主行左侧。
    PrimaryLeft,
    /// 主行右侧，多个工具项按注册顺序从左向右排列。
    PrimaryRight,
    /// 主行下方的独立行。
    Secondary,
}

/// 工具项在活动 Item 不变的情况下改变自身位置时发出的事件。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PaneToolbarItemEvent {
    ChangeLocation(PaneToolbarItemLocation),
}

/// Pane 工具区的单个工具项。
///
/// 工具项是持久实体：它依据当前活动 Item 决定自身位置与显隐，而不是为某次渲染返回视图。
pub trait PaneToolbarItemView: Render + EventEmitter<PaneToolbarItemEvent> {
    fn set_active_pane_item(
        &mut self,
        active_pane_item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation;
}

trait PaneToolbarItemViewHandle: Send {
    fn id(&self) -> EntityId;
    fn to_any(&self) -> AnyView;
    fn set_active_pane_item(
        &self,
        active_pane_item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> PaneToolbarItemLocation;
}

/// Pane 顶部工具区：持有全部工具项及其当前位置。
pub struct PaneToolbar {
    active_item: Option<Box<dyn ItemHandle>>,
    hidden: bool,
    items: Vec<(Box<dyn PaneToolbarItemViewHandle>, PaneToolbarItemLocation)>,
}

impl PaneToolbar {
    pub fn new() -> Self {
        Self {
            active_item: None,
            hidden: false,
            items: Vec::new(),
        }
    }

    /// 注册一个工具项，并立即按当前活动 Item 求出初始位置。
    pub fn add_item<T>(&mut self, item: Entity<T>, window: &mut Window, cx: &mut Context<Self>)
    where
        T: PaneToolbarItemView,
    {
        let location = item.set_active_pane_item(self.active_item.as_deref(), window, cx);
        cx.subscribe(&item, |this, item, event, cx| {
            if let Some((_, current_location)) = this
                .items
                .iter_mut()
                .find(|(candidate, _)| candidate.id() == item.entity_id())
            {
                match event {
                    PaneToolbarItemEvent::ChangeLocation(new_location) => {
                        if *new_location != *current_location {
                            *current_location = *new_location;
                            cx.notify();
                        }
                    }
                }
            }
        })
        .detach();
        self.items.push((Box::new(item), location));
        cx.notify();
    }

    /// 活动 Item 变化：刷新整体显隐，并让每个工具项重新选择位置。
    pub fn set_active_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_item = item.map(ItemHandle::boxed_clone);
        self.hidden = self
            .active_item
            .as_ref()
            .is_some_and(|item| !item.show_pane_toolbar(cx));
        for (toolbar_item, current_location) in self.items.iter_mut() {
            let new_location = toolbar_item.set_active_pane_item(item, window, cx);
            if new_location != *current_location {
                *current_location = new_location;
                cx.notify();
            }
        }
    }

    fn has_any_visible_items(&self) -> bool {
        self.items
            .iter()
            .any(|(_, location)| *location != PaneToolbarItemLocation::Hidden)
    }

    fn items_with_location(
        &self,
        location: PaneToolbarItemLocation,
    ) -> impl Iterator<Item = AnyView> + '_ {
        self.items
            .iter()
            .filter(move |(_, current)| *current == location)
            .map(|(item, _)| item.to_any())
    }
}

impl Default for PaneToolbar {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for PaneToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.hidden || !self.has_any_visible_items() {
            return gpui::Empty.into_any_element();
        }

        let mut left = self
            .items_with_location(PaneToolbarItemLocation::PrimaryLeft)
            .peekable();
        let mut right = self
            .items_with_location(PaneToolbarItemLocation::PrimaryRight)
            .peekable();
        let secondary: Vec<_> = self
            .items_with_location(PaneToolbarItemLocation::Secondary)
            .collect();

        let mut container = div()
            .debug_selector(|| "pane-toolbar".into())
            .relative()
            .w_full()
            .px(control_inset(window, cx))
            .when(!secondary.is_empty(), |this| this.pb(scale::S4))
            .flex()
            .flex_col()
            .gap(scale::S4);

        let has_left = left.peek().is_some();
        let has_right = right.peek().is_some();
        if has_left || has_right {
            // 与 TitleBar / TabBar 统一使用绝对定位底线，主行直接对齐 bar_height 地平线，
            // 无需手动扣除 1px 边框；展开 Secondary 次行时主行位置不变，次行向下抽屉式展开。
            let mut row = div()
                .w_full()
                .min_h(bar_height(window, cx))
                .flex()
                .items_center()
                .justify_between()
                .gap(scale::S6);
            if has_left {
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(scale::S6)
                        .min_w_0()
                        .flex_1()
                        .children(left),
                );
            }
            if has_right {
                let mut actions = zcv_ui::Bar::actions()
                    .justify_end()
                    .when(has_left, |this| this.flex_none())
                    .when(!has_left, |this| this.flex_1());
                for (index, item) in right.enumerate() {
                    if index > 0 {
                        actions = actions.child(
                            Divider::vertical_subtle(cx)
                                .debug_selector(|| "pane-toolbar-group-divider".into()),
                        );
                    }
                    actions = actions.child(item);
                }
                row = row.child(actions);
            }
            container = container.child(row);
        }

        container
            .children(secondary)
            .child(Divider::bottom_overlay_subtle(cx))
            .child(Divider::bottom_fade(cx))
            .into_any_element()
    }
}

impl<T: PaneToolbarItemView> PaneToolbarItemViewHandle for Entity<T> {
    fn id(&self) -> EntityId {
        self.entity_id()
    }

    fn to_any(&self) -> AnyView {
        self.clone().into()
    }

    fn set_active_pane_item(
        &self,
        active_pane_item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> PaneToolbarItemLocation {
        self.update(cx, |this, cx| {
            this.set_active_pane_item(active_pane_item, window, cx)
        })
    }
}

#[cfg(test)]
#[path = "tests/pane_toolbar_tests.rs"]
mod tests;
