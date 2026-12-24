//! 窗口内应用菜单由应用装配层安装的 `ApplicationMenuSpec` 直接呈现。

use std::rc::Rc;

use gpui::{
    Action, AnyElement, App, Context, Entity, Render, SharedString, Window, div, prelude::*,
};
use zcv_theme::color;
use zcv_title_bar::TitleBar;
use zcv_ui::{
    Button, ContextMenu, ContextMenuEntry, ContextMenuHost, ContextMenuSubmenu, OverlayAnchor,
    PopoverLayer, SubmenuItem,
};

use super::super::super::TopBar;
use super::super::{AppMenuItem, AppSubmenuItem, ApplicationMenuSpec};

pub(in crate::top_bar) struct ApplicationMenu {
    view: Entity<ApplicationMenuView>,
}

impl ApplicationMenu {
    pub(in crate::top_bar) fn new(layer: PopoverLayer, cx: &mut Context<TopBar>) -> Self {
        Self {
            view: cx.new(|cx| ApplicationMenuView::new(layer, cx)),
        }
    }

    pub(in crate::top_bar) fn leading_slot(&self) -> Option<AnyElement> {
        Some(self.view.clone().into_any_element())
    }
}

struct ApplicationMenuView {
    items: Rc<[AppMenuItem]>,
    host: ContextMenuHost,
}

fn build_action_entry(
    label: &SharedString,
    action: &dyn Action,
    checked: bool,
    disabled: bool,
    cx: &App,
) -> ContextMenuEntry {
    let mut entry = ContextMenuEntry::action(label.clone(), action.boxed_clone())
        .checked(checked)
        .disabled(disabled);
    if let Some(shortcut) = zcv_keymap::display_shortcut(action, cx) {
        entry = entry.end_slot_text(shortcut);
    }
    entry
}

impl ApplicationMenuView {
    fn new(layer: PopoverLayer, cx: &mut Context<Self>) -> Self {
        let items = cx
            .try_global::<ApplicationMenuSpec>()
            .expect("应用菜单必须先于工作区安装")
            .items
            .clone();
        assert!(!items.is_empty(), "应用菜单至少需要一个顶层条目");
        Self {
            items,
            host: ContextMenuHost::in_layer(cx.focus_handle(), cx.entity_id(), layer),
        }
    }

    fn toggle_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.is_open() {
            self.host.dismiss(window, cx);
            return;
        }
        let items = Rc::clone(&self.items);
        let menu = ContextMenu::build(window, cx, |mut panel, window, cx| {
            if let Some(context) = window.focused(cx) {
                panel = panel.context(context);
            }
            for item in items.iter() {
                match item {
                    AppMenuItem::Item(AppSubmenuItem::Separator) => panel = panel.separator(),
                    AppMenuItem::Item(AppSubmenuItem::Info(text)) => {
                        panel = panel.info(text.clone())
                    }
                    AppMenuItem::Item(AppSubmenuItem::Action {
                        label,
                        action,
                        checked,
                        disabled,
                    }) => {
                        panel = panel.entry(build_action_entry(
                            label, &**action, *checked, *disabled, cx,
                        ))
                    }
                    AppMenuItem::Submenu {
                        label,
                        disabled,
                        items,
                    } => {
                        let submenu_items = items
                            .iter()
                            .map(|sub| match sub {
                                AppSubmenuItem::Separator => SubmenuItem::Separator,
                                AppSubmenuItem::Info(text) => SubmenuItem::Info(text.clone()),
                                AppSubmenuItem::Action {
                                    label,
                                    action,
                                    checked,
                                    disabled: item_disabled,
                                } => build_action_entry(
                                    label,
                                    &**action,
                                    *checked,
                                    *item_disabled || *disabled,
                                    cx,
                                )
                                .into(),
                            })
                            .collect();
                        panel = panel.submenu(
                            ContextMenuSubmenu::new(label.clone(), submenu_items)
                                .disabled(*disabled),
                        );
                    }
                }
            }
            panel.select_checked_or_first()
        });
        self.host.deploy(
            menu,
            OverlayAnchor::AtTrigger,
            |this, window, cx| this.host.dismiss(window, cx),
            window,
            cx,
        );
    }
}

impl Render for ApplicationMenuView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.host.is_open();
        div()
            .id("application-menu")
            .relative()
            .flex()
            .items_center()
            .debug_selector(|| "application-menu-trigger".into())
            .track_focus(&self.host.focus_handle())
            .rounded(TitleBar::ITEM_RADIUS)
            .when(open, |slot| slot.bg(color::current(cx).element_selected))
            .child(
                Button::icon("application-menu-trigger", "icons/zcv_mark.svg")
                    .corner_radius(TitleBar::ITEM_RADIUS)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_menu(window, cx))),
            )
            .children(self.host.render_right_click(window))
    }
}

#[cfg(test)]
#[path = "tests/application_menu_tests.rs"]
mod tests;
