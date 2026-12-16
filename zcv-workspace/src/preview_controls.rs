//! 活动标签的预览操作入口及事件订阅。

use gpui::{App, Context, EventEmitter, Render, Subscription, Window, div, prelude::*};
use zcv_actions::TogglePreview;
use zcv_theme::scale;
use zcv_ui::Button;

use crate::{
    ItemEvent, ItemHandle, PaneToolbarItemEvent, PaneToolbarItemLocation, PaneToolbarItemView,
    preview::SourcePreview,
};

/// 跟随活动 Item 呈现源码与预览切换，以及预览的滚动同步操作。
#[derive(Default)]
pub struct PreviewControls {
    active_item: Option<Box<dyn ItemHandle>>,
    action: Option<PreviewAction>,
    _subscription: Option<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewAction {
    Open(&'static str),
    ReturnToSource,
}

impl PreviewControls {
    fn action_for(item: &dyn ItemHandle, cx: &App) -> Option<PreviewAction> {
        if item.as_preview_item(cx).is_some() {
            return Some(PreviewAction::ReturnToSource);
        }
        SourcePreview::for_item(item, cx).map(|preview| PreviewAction::Open(preview.label()))
    }

    fn location(&self) -> PaneToolbarItemLocation {
        if self.action.is_some() {
            PaneToolbarItemLocation::PrimaryRight
        } else {
            PaneToolbarItemLocation::Hidden
        }
    }

    fn refresh_action(&mut self, cx: &mut Context<Self>) {
        let action = self
            .active_item
            .as_deref()
            .and_then(|item| Self::action_for(item, cx));
        if self.action != action {
            self.action = action;
            cx.emit(PaneToolbarItemEvent::ChangeLocation(self.location()));
            cx.notify();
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
                    if event == ItemEvent::PathChanged {
                        let controls = controls.clone();
                        cx.defer(move |cx| {
                            let _ = controls.update(cx, |controls, cx| controls.refresh_action(cx));
                        });
                    }
                }),
            )
        });
        let action = item.and_then(|item| Self::action_for(item, cx));
        if self.action != action {
            self.action = action;
            cx.notify();
        }
        self.location()
    }
}

impl Render for PreviewControls {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sync_button = self
            .active_item
            .as_deref()
            .and_then(|item| item.as_preview_item(cx))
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
                    "解除同步滚动"
                } else {
                    "锁定同步滚动"
                };
                div().debug_selector(|| "preview-scroll-sync".into()).child(
                    Button::icon("preview-toolbar-scroll-sync", icon)
                        .label(label)
                        .selected(locked)
                        .on_click(move |_, _, cx| {
                            preview.toggle_scroll_sync(cx);
                            let _ = entity.update(cx, |_, cx| cx.notify());
                        }),
                )
            });

        let button = match self.action {
            Some(PreviewAction::Open(label)) => Button::icon("toolbar-preview", "icons/eye.svg")
                .label(label)
                .shortcut(zcv_keymap::display_shortcut(&TogglePreview, cx)),
            Some(PreviewAction::ReturnToSource) => {
                Button::icon("preview-toolbar-source", "icons/eye_off.svg").label("返回源码")
            }
            None => return div(),
        };
        div()
            .debug_selector(|| "document-preview".into())
            .flex()
            .items_center()
            .gap(scale::S2)
            .children(sync_button)
            .child(button.on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(TogglePreview), cx);
            }))
    }
}

#[cfg(test)]
#[path = "tests/preview_controls_tests.rs"]
mod tests;
