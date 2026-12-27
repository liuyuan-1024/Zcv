//! Harness —— 底栏右侧的模式状态标记按钮。
//!
//! 当前仅维护开关状态并高亮显示，具体功能后续接入。

use gpui::{Context, ElementId, Render, Window, div, prelude::*};
use zcv_actions::ToggleHarnessMode;
use zcv_theme::scale;
use zcv_ui::{Button, ButtonSize, Divider};
use zcv_workspace::{ItemHandle, StatusItemView};

pub(crate) struct HarnessButton {
    harness_on: bool,
}

impl HarnessButton {
    pub(crate) fn new() -> Self {
        Self { harness_on: false }
    }

    /// 切换模式标记；键盘与鼠标入口共用同一实现。
    pub(crate) fn toggle(&mut self, cx: &mut Context<Self>) {
        self.harness_on = !self.harness_on;
        cx.notify();
    }
}

impl StatusItemView for HarnessButton {
    fn set_active_pane_item(&mut self, _item: Option<&dyn ItemHandle>, _cx: &mut Context<Self>) {
        // 不追踪编辑器状态。
    }
}

impl Render for HarnessButton {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        // 与右侧面板按钮组同款的前导分隔线，承担与底栏其他状态项的视觉分隔。
        div()
            .flex()
            .items_center()
            .gap(scale::S6)
            .child(Divider::vertical_subtle(cx))
            .child(
                Button::icon(
                    ElementId::Name("harness".into()),
                    "icons/zed_assistant.svg",
                    ButtonSize::Compact,
                )
                .label("Harness 模式")
                .selected(self.harness_on)
                .on_action_click(
                    ToggleHarnessMode,
                    cx.listener(|button, _, _window, cx| button.toggle(cx)),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "tests/harness_tests.rs"]
mod tests;
