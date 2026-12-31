//! 宿主提供的底部 Dock 最大化/还原控件，直接观察 `Dock` 自身状态。

use gpui::{Context, Entity, Render, Subscription, WeakEntity, Window, div, prelude::*};
use zcv_ui::{Button, ButtonSize};

use crate::{Dock, Workspace};
use zcv_i18n::{key, t};

pub(crate) struct PanelControls {
    workspace: WeakEntity<Workspace>,
    dock: Entity<Dock>,
    name: &'static str,
    _subscription: Subscription,
}

impl PanelControls {
    pub(crate) fn new(
        workspace: WeakEntity<Workspace>,
        dock: Entity<Dock>,
        name: &'static str,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            workspace,
            _subscription: cx.observe(&dock, |_, _, cx| cx.notify()),
            dock,
            name,
        }
    }
}

impl Render for PanelControls {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let maximized = self.dock.read(cx).is_maximized();
        let name = self.name;
        div()
            .debug_selector(move || {
                format!(
                    "panel-{}-{name}",
                    if maximized { "restore" } else { "maximize" }
                )
            })
            .child(
                Button::icon(
                    "panel-toggle-maximized",
                    if maximized {
                        "icons/minimize.svg"
                    } else {
                        "icons/maximize.svg"
                    },
                    ButtonSize::Compact,
                )
                .label(if maximized {
                    t(cx, key::common::RESTORE)
                } else {
                    t(cx, key::common::MAXIMIZE)
                })
                .on_click(cx.listener(|controls, _, window, cx| {
                    if let Some(workspace) = controls.workspace.upgrade() {
                        workspace.update(cx, |workspace, cx| {
                            workspace.toggle_bottom_maximized(window, cx);
                        });
                    }
                })),
            )
    }
}
