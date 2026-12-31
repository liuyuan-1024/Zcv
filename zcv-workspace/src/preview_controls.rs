//! 活动标签的预览操作入口及事件订阅。

use gpui::{
    App, Context, EntityId, EventEmitter, Render, Subscription, WeakEntity, Window, div, prelude::*,
};
use zcv_actions::TogglePreview;
use zcv_ui::{Button, ButtonSize, bar_actions};

use crate::{
    ItemEvent, ItemHandle, PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView,
    Workspace, preview::PreviewAction,
};
use zcv_i18n::{key, t};

/// 跟随活动 Item 呈现源码与预览切换，以及预览的滚动同步操作。
pub struct PreviewControls {
    workspace: WeakEntity<Workspace>,
    active_item: Option<Box<dyn ItemHandle>>,
    _subscription: Option<Subscription>,
}

impl PreviewControls {
    pub fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self {
            workspace,
            active_item: None,
            _subscription: None,
        }
    }

    fn open_button(label: impl Into<String>) -> Button {
        Button::icon("toolbar-preview", "icons/eye.svg", ButtonSize::Compact).label(label)
    }

    fn action(&self, cx: &App) -> Option<(EntityId, PreviewAction)> {
        let item = self.active_item.as_deref()?;
        Some((item.item_id(), PreviewAction::for_item(item, cx)?))
    }

    fn location(&self, cx: &App) -> PaneToolbarItemLocation {
        if self.action(cx).is_some() {
            PaneToolbarItemLocation::PrimaryRight
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }
}

impl EventEmitter<PaneToolbarItemEvent> for PreviewControls {}

impl PaneToolbarItemView for PreviewControls {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        self.active_item = item.map(ItemHandle::boxed_clone);
        self._subscription = item.map(|item| {
            let controls = cx.weak_entity();
            item.subscribe_to_item_events(
                cx,
                Box::new(move |event, cx| {
                    if event != ItemEvent::PathChanged {
                        return;
                    }
                    let controls = controls.clone();
                    cx.defer(move |cx| {
                        let _ = controls.update(cx, |controls, cx| {
                            cx.emit(PaneToolbarItemEvent::ChangeLocation(controls.location(cx)));
                            cx.notify();
                        });
                    });
                }),
            )
        });
        cx.notify();
        self.location(cx)
    }
}

impl Render for PreviewControls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((item_id, action)) = self.action(cx) else {
            return gpui::Empty.into_any_element();
        };
        let (button, preview) = match action {
            PreviewAction::Source(preview) => (
                Button::icon(
                    "preview-toolbar-source",
                    "icons/code.svg",
                    ButtonSize::Compact,
                )
                .label(t(cx, key::workspace::SOURCE)),
                Some(preview),
            ),
            PreviewAction::Tab { .. } => (Self::open_button(t(cx, key::workspace::PREVIEW)), None),
            PreviewAction::External { provider, .. } => {
                (Self::open_button(provider.label(cx)), None)
            }
        };
        let sync_button = preview
            .filter(|preview| preview.supports_scroll_sync(cx))
            .map(|preview| {
                let locked = preview.is_scroll_sync_enabled(cx);
                let entity = cx.weak_entity();
                let icon = if locked {
                    "icons/lock.svg"
                } else {
                    "icons/lock_off.svg"
                };
                let label = if locked {
                    t(cx, key::workspace::UNLOCK_SCROLL_SYNC)
                } else {
                    t(cx, key::workspace::LOCK_SCROLL_SYNC)
                };
                div().debug_selector(|| "preview-scroll-sync".into()).child(
                    Button::icon("preview-toolbar-scroll-sync", icon, ButtonSize::Compact)
                        .label(label)
                        .selected(locked)
                        .on_click(move |_, _, cx| {
                            preview.toggle_scroll_sync(cx);
                            let _ = entity.update(cx, |_, cx| cx.notify());
                        }),
                )
            });

        let workspace = self.workspace.clone();
        bar_actions()
            .debug_selector(|| "document-preview".into())
            .child(button.on_action_click(TogglePreview, move |_, window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.toggle_preview(item_id, window, cx)
                });
            }))
            .children(sync_button)
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "tests/preview_controls_tests.rs"]
mod tests;
