use gpui::{App, ElementId, SharedString, Window, div, prelude::*};
use zcv_theme::{color, scale};

use crate::{
    ButtonStyle, Clickable, ContextMenu, ContextMenuEntry, ContextMenuHost, OverlayAnchor,
    PopoverLayer, SvgIcon, controls::clickable::attach_keyboard_focus,
};

/// 显示当前值并打开锚定菜单。每次打开使用调用方当前提供的条目。
#[derive(IntoElement)]
pub struct DropdownMenu {
    id: ElementId,
    value: SharedString,
    entries: Vec<ContextMenuEntry>,
    layer: PopoverLayer,
}

impl DropdownMenu {
    pub fn new(
        id: impl Into<ElementId>,
        value: impl Into<SharedString>,
        entries: Vec<ContextMenuEntry>,
        layer: PopoverLayer,
    ) -> Self {
        Self {
            id: id.into(),
            value: value.into(),
            entries,
            layer,
        }
    }
}

impl RenderOnce for DropdownMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let owner = window.current_view();
        let session = window.with_id(self.id.clone(), |window| {
            window.use_keyed_state("dropdown-session", cx, |_, cx| {
                ContextMenuHost::in_layer(cx.focus_handle().tab_stop(true), owner, self.layer)
            })
        });
        let focus = session.read(cx).focus_handle();
        let colors = *color::current(cx);
        let click = session.downgrade();
        let trigger = Clickable::new("trigger")
            .style(ButtonStyle::Solid)
            .padding(scale::S6)
            .on_click(move |_, window, cx| {
                click
                    .update(cx, |state, cx| {
                        if state.is_open() {
                            state.dismiss(window, cx);
                            return;
                        }
                        let menu = ContextMenu::build(window, cx, |menu, _, _| {
                            self.entries
                                .iter()
                                .cloned()
                                .fold(menu, ContextMenu::entry)
                                .select_checked_or_first()
                        });
                        // 键盘与鼠标打开时，关闭菜单都将焦点归还给下拉按钮。
                        window.focus(&state.focus_handle(), cx);
                        state.deploy(
                            menu,
                            OverlayAnchor::AtTrigger,
                            |state, window, cx| {
                                state.dismiss(window, cx);
                            },
                            window,
                            cx,
                        );
                    })
                    .ok();
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(scale::S8)
                    .child(div().text_color(colors.text).child(self.value))
                    .child(
                        SvgIcon::new("icons/chevron_up_down.svg")
                            .size(scale::to_pixels(scale::S12, window)),
                    ),
            )
            .render_root(cx)
            .debug_selector(|| "dropdown-trigger".into());
        let trigger = attach_keyboard_focus(&focus, trigger, colors.border_focused);

        div()
            .id(self.id)
            .relative()
            .flex()
            .self_start()
            .child(trigger)
            .children(session.read(cx).render_dropdown(window))
    }
}

#[cfg(test)]
#[path = "tests/dropdown_menu_tests.rs"]
mod tests;
