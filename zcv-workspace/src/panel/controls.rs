//! 宿主提供的面板布局控件，不依赖具体面板或停靠位置。

use gpui::{Context, Entity, EntityId, Render, Subscription, WeakEntity, Window, div, prelude::*};
use zcv_ui::{Button, ButtonSize};

use super::{Panel, PanelMaximization};
use crate::Workspace;

pub(crate) struct PanelControls {
    workspace: WeakEntity<Workspace>,
    panel_id: EntityId,
    name: &'static str,
    maximization: Entity<PanelMaximization>,
    _subscription: Subscription,
}

impl PanelControls {
    pub(crate) fn new<P: Panel>(
        workspace: WeakEntity<Workspace>,
        panel: &Entity<P>,
        maximization: Entity<PanelMaximization>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            workspace,
            panel_id: panel.entity_id(),
            name: P::persistent_name(),
            _subscription: cx.observe(&maximization, |_, _, cx| cx.notify()),
            maximization,
        }
    }
}

impl Render for PanelControls {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let maximized = self.maximization.read(cx).is_maximized();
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
                .label(if maximized { "还原" } else { "最大化" })
                .on_click(cx.listener(|controls, _, window, cx| {
                    if let Some(workspace) = controls.workspace.upgrade() {
                        workspace.update(cx, |workspace, cx| {
                            workspace.toggle_panel_maximized(controls.panel_id, window, cx);
                        });
                    }
                })),
            )
    }
}
