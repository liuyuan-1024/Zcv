//! Pane 常驻查找工具项。目标由 Item::as_searchable 提供，会话归宿主所有。

use gpui::{
    AnyElement, App, Context, Empty, Entity, EventEmitter, Render, Subscription, Window, div,
    prelude::*,
};
use zcv_theme::scale;
use zcv_workspace::{
    Item, ItemHandle, PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView,
};

use crate::{FindBar, FindBarBinding};

pub trait FindToolbarHost: Item {
    const OBSERVE_CHANGES: bool = false;

    fn find_bar(&self) -> &Entity<FindBar>;

    fn find_location(&self) -> PaneToolbarItemLocation {
        PaneToolbarItemLocation::PrimaryLeft
    }

    /// 集合工具组的调试选择器与查找框之前的控件。
    fn leading_control(&self, _cx: &App) -> Option<(&'static str, AnyElement)> {
        None
    }
}

pub struct FindToolbar<V: FindToolbarHost> {
    active_view: Option<Entity<V>>,
    binding: FindBarBinding,
    subscription: Option<Subscription>,
}

impl<V: FindToolbarHost> FindToolbar<V> {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|toolbar, cx| toolbar.binding.clear(cx))
            .detach();
        Self {
            active_view: None,
            binding: FindBarBinding::default(),
            subscription: None,
        }
    }

    fn sync_binding(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        let Some((location, bar, target)) = self.active_view.as_ref().and_then(|view| {
            let host = view.read(cx);
            let location = host.find_location();
            if location == PaneToolbarItemLocation::Hidden {
                return None;
            }
            Some((
                location,
                host.find_bar().clone(),
                host.as_searchable(view, cx)?.downgrade(),
            ))
        }) else {
            self.binding.clear(cx);
            return PaneToolbarItemLocation::Hidden;
        };
        self.binding.bind(bar, target, window, cx);
        location
    }
}

impl<V: FindToolbarHost> EventEmitter<PaneToolbarItemEvent> for FindToolbar<V> {}

impl<V: FindToolbarHost> PaneToolbarItemView for FindToolbar<V> {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        self.active_view = item.and_then(|item| item.act_as::<V>(cx));
        self.subscription = self
            .active_view
            .as_ref()
            .filter(|_| V::OBSERVE_CHANGES)
            .map(|view| {
                cx.observe_in(view, window, |toolbar, _, window, cx| {
                    let location = toolbar.sync_binding(window, cx);
                    cx.emit(PaneToolbarItemEvent::ChangeLocation(location));
                    cx.notify();
                })
            });
        self.sync_binding(window, cx)
    }
}

impl<V: FindToolbarHost> Render for FindToolbar<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (Some(view), Some(bar)) = (&self.active_view, self.binding.active_bar()) else {
            return Empty.into_any_element();
        };
        let leading = view.read(cx).leading_control(cx);
        let bar = bar.update(cx, |bar, cx| bar.render(window, cx));
        let Some((selector, control)) = leading else {
            return bar;
        };
        div()
            .debug_selector(move || selector.into())
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .gap(scale::S6)
            .child(control)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "collection-find-region".into())
                    .child(bar),
            )
            .into_any_element()
    }
}
