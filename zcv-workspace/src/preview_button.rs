//! 活动标签的预览操作入口及事件订阅。

use gpui::{App, Context, EventEmitter, Render, Subscription, WeakEntity, Window, div, prelude::*};
use zcv_actions::TogglePreview;
use zcv_theme::color;
use zcv_ui::Button;

use crate::{
    ItemEvent, ItemHandle, Pane, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView,
    preview::SourcePreview,
};

/// 在源码和对应预览之间切换，跟随活动 Item 选择按钮语义。
pub struct PreviewButton {
    pane: WeakEntity<Pane>,
    active_item: Option<Box<dyn ItemHandle>>,
    action: Option<PreviewAction>,
    _subscription: Option<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewAction {
    Open(&'static str),
    ReturnToSource,
}

impl PreviewButton {
    pub fn new(pane: WeakEntity<Pane>) -> Self {
        Self {
            pane,
            active_item: None,
            action: None,
            _subscription: None,
        }
    }

    fn action_for(item: &dyn ItemHandle, cx: &App) -> Option<PreviewAction> {
        if item.as_preview_item(cx).is_some() {
            return Some(PreviewAction::ReturnToSource);
        }
        SourcePreview::for_item(item, cx).map(|preview| PreviewAction::Open(preview.label()))
    }

    fn location(&self) -> ToolbarItemLocation {
        if self.action.is_some() {
            ToolbarItemLocation::PrimaryRight
        } else {
            ToolbarItemLocation::Hidden
        }
    }

    fn refresh_action(&mut self, cx: &mut Context<Self>) {
        let action = self
            .active_item
            .as_deref()
            .and_then(|item| Self::action_for(item, cx));
        if self.action != action {
            self.action = action;
            cx.emit(ToolbarItemEvent::ChangeLocation(self.location()));
            cx.notify();
        }
    }
}

impl EventEmitter<ToolbarItemEvent> for PreviewButton {}

impl ToolbarItemView for PreviewButton {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        self.active_item = item.map(ItemHandle::boxed_clone);
        self._subscription = item.map(|item| {
            let button = cx.weak_entity();
            item.subscribe_to_item_events(
                cx,
                Box::new(move |event, cx| {
                    if event == ItemEvent::PathChanged {
                        let button = button.clone();
                        cx.defer(move |cx| {
                            let _ = button.update(cx, |button, cx| button.refresh_action(cx));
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

impl Render for PreviewButton {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = self.pane.clone();
        let button = match self.action {
            Some(PreviewAction::Open(label)) => Button::icon("toolbar-preview", "icons/eye.svg")
                .color(color::current(cx).text_muted)
                .label(label)
                .shortcut(zcv_keymap::display_shortcut(&TogglePreview, cx)),
            Some(PreviewAction::ReturnToSource) => {
                Button::icon("preview-toolbar-source", "icons/eye_off.svg").label("返回源码")
            }
            None => return div(),
        };
        div()
            .debug_selector(|| "document-preview".into())
            .child(button.on_click(move |_, window, cx| {
                let _ = pane.update(cx, |pane, cx| pane.toggle_preview(window, cx));
            }))
    }
}

#[cfg(test)]
#[path = "test/preview_button_tests.rs"]
mod tests;
