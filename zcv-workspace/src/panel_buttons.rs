//! PanelButtons —— 底栏按钮组。
//!
//! 每个 DockPosition 一个按钮组，持有对应的 Dock Entity 来查询面板激活状态，激活时高亮显示。

use gpui::{
    App, ClickEvent, Context, ElementId, Empty, Entity, Render, Subscription, WeakEntity, Window,
    prelude::*,
};
use zcv_ui::{Button, ButtonSize, bar_actions};

use zcv_actions::FocusOrHidePanel;

use crate::{ItemHandle, Workspace, dock::Dock, status_bar::StatusItemView};

/// 底栏按钮组：绑定一个 Dock Entity，渲染其所有面板。
pub struct PanelButtons {
    dock: Entity<Dock>,
    workspace: WeakEntity<Workspace>,
    _subscription: Subscription,
}

impl PanelButtons {
    pub fn new(
        dock: Entity<Dock>,
        workspace: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Dock 状态变化时自动重绘
        let sub = cx.observe(&dock, |_, _, cx| cx.notify());
        Self {
            dock,
            workspace,
            _subscription: sub,
        }
    }
}

impl StatusItemView for PanelButtons {
    fn set_active_pane_item(&mut self, _item: Option<&dyn ItemHandle>, _cx: &mut Context<Self>) {
        // PanelButtons 不追踪 Editor 状态。
    }
}

impl Render for PanelButtons {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let dock = self.dock.read(cx);
        if dock.panel_count() == 0 {
            return Empty.into_any_element();
        }

        let active_index = dock.active_panel_index();
        let is_open = dock.is_open();
        let area = dock.position();

        let buttons: Vec<_> = dock
            .panels()
            .iter()
            .enumerate()
            .map(|(i, handle)| {
                let icon_path = handle.icon();
                let label = handle.label(cx);
                let is_active = Some(i) == active_index && is_open;
                // tooltip 始终描述 Panel 的键盘命令。
                let shortcut_action = FocusOrHidePanel::new(handle.persistent_name());
                let on_click = {
                    let workspace = self.workspace.clone();
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        workspace
                            .update(cx, |workspace, cx| {
                                workspace.toggle_panel_visibility_from_button(area, i, window, cx);
                            })
                            .ok();
                    }
                };

                Button::icon(
                    ElementId::Name(icon_path.into()),
                    icon_path,
                    ButtonSize::Compact,
                )
                .label(label)
                .selected(is_active)
                .on_action_click(shortcut_action, on_click)
                .into_any_element()
            })
            .collect();

        bar_actions()
            .flex_none()
            .children(buttons)
            .into_any_element()
    }
}
