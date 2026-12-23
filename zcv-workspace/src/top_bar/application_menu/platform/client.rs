//! 窗口内应用菜单由 GPUI 的应用菜单定义派生。

use gpui::{
    AnyElement, Context, Entity, OwnedMenu, OwnedMenuItem, Render, Window, div, prelude::*,
};
use zcv_actions::CheckForUpdates;
use zcv_theme::color;
use zcv_title_bar::TitleBar;
use zcv_ui::{
    Button, ContextMenu, ContextMenuEntry, ContextMenuHost, ContextMenuItem, OverlayAnchor,
    PopoverLayer,
};

use super::super::super::TopBar;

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
    menus: Vec<OwnedMenu>,
    host: ContextMenuHost,
}

impl ApplicationMenuView {
    fn new(layer: PopoverLayer, cx: &mut Context<Self>) -> Self {
        let menus = cx.get_menus().expect("应用菜单必须先于工作区安装");
        assert!(!menus.is_empty(), "应用菜单至少需要一个顶层菜单");
        Self {
            menus,
            host: ContextMenuHost::in_layer(cx.focus_handle(), layer),
        }
    }

    fn toggle_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.is_open() {
            self.host.dismiss(window, cx);
            return;
        }
        let menu = ContextMenu::build(window, cx, |mut panel, window, cx| {
            if let Some(context) = window.focused(cx) {
                panel = panel.context(context);
            }
            let mut update = None;
            for menu in &self.menus {
                let mut items = Vec::new();
                for item in &menu.items {
                    match item {
                        OwnedMenuItem::Separator => items.push(ContextMenuItem::Separator),
                        OwnedMenuItem::Action {
                            name,
                            action,
                            checked,
                            disabled,
                            ..
                        } => {
                            let mut entry =
                                ContextMenuEntry::action(name.clone(), action.boxed_clone())
                                    .checked(*checked)
                                    .disabled(*disabled || menu.disabled);
                            if let Some(shortcut) = zcv_keymap::display_shortcut(&**action, cx) {
                                entry = entry.end_slot_text(shortcut);
                            }
                            if action.as_any().is::<CheckForUpdates>() {
                                update = Some(entry);
                            } else {
                                items.push(entry.into());
                            }
                        }
                        _ => panic!("窗口内应用菜单只支持操作与分隔线"),
                    }
                }
                // GPUI 使用 Window 标识 AppKit 窗口菜单。
                let label = if menu.name.as_ref() == "Window" {
                    "窗口"
                } else {
                    menu.name.as_ref()
                };
                panel = panel.entry(
                    ContextMenuEntry::submenu(label.to_owned(), items).disabled(menu.disabled),
                );
            }
            panel = panel.separator().entry(
                ContextMenuEntry::new(concat!("版本 ", env!("CARGO_PKG_VERSION"))).disabled(true),
            );
            if let Some(update) = update {
                panel = panel.entry(update);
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
