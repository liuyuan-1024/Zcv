//! `ConfirmOverlay` —— 确认浮层：半透明遮罩 + 居中卡片 + 多键选择（确认/全部确认/跳过/全部跳过/取消）。
//!
//! 数据型交互组件（回调直连，不走 action 分发）：宿主通过 `on_answer` 接收用户选择，键盘路径（如 escape 取消）由宿主的按键绑定承担，浮层自身不做焦点管理与键盘导航。

use std::rc::Rc;

use gpui::{
    App, DefiniteLength, ElementId, FocusHandle, FontWeight, IntoElement, RenderOnce, SharedString,
    Window, div, prelude::*,
};
use zcv_theme::{color, scale};

use crate::{Button, ButtonSize, ButtonStyle, FocusTrap, Surface, Text};
use zcv_i18n::{key, t};

/// 确认浮层按钮的答案。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAnswer {
    /// 确认：执行当前项（如覆盖目标）。
    Confirm,
    /// 全部确认：对所有剩余项执行确认。
    ConfirmAll,
    /// 跳过：不执行当前项，继续下一项。
    Skip,
    /// 全部跳过：对所有剩余项执行跳过。
    SkipAll,
    /// 取消：整体中止，不执行任何剩余项。
    Cancel,
}

type AnswerHandler = Rc<dyn Fn(ConfirmAnswer, &mut Window, &mut App)>;

/// 卡片宽度上限：防止长确认文案把浮层拉得过宽，随 UI 字号等比缩放。
const CARD_MAX_WIDTH: DefiniteLength = scale::structural(360.0);
/// 含批量操作按钮（全部确认/全部跳过）时的卡片宽度上限。
const BATCH_CARD_MAX_WIDTH: DefiniteLength = scale::structural(520.0);

/// 确认浮层（Builder 模式）。
///
/// 按钮点击为数据型交互：直接回调 `on_answer`，不依赖焦点链分发；
/// 默认文案为 确认/跳过/取消，可按场景覆盖（如 覆盖/跳过/取消）。
#[derive(IntoElement)]
pub struct ConfirmOverlay {
    id: ElementId,
    message: SharedString,
    detail: Option<SharedString>,
    confirm_label: Option<SharedString>,
    confirm_all_label: Option<SharedString>,
    skip_enabled: bool,
    skip_label: Option<SharedString>,
    skip_all_label: Option<SharedString>,
    cancel_label: Option<SharedString>,
    focus: Option<FocusHandle>,
    on_answer: AnswerHandler,
}

impl ConfirmOverlay {
    /// 以主文案构造浮层；副文案与按钮文案随后续 builder 链覆盖。
    pub fn new(id: impl Into<ElementId>, message: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            message: message.into(),
            detail: None,
            confirm_label: None,
            confirm_all_label: None,
            skip_enabled: true,
            skip_label: None,
            skip_all_label: None,
            cancel_label: None,
            focus: None,
            // 默认空回调：未接线时点击静默，保证渲染与交互安全。
            on_answer: Rc::new(|_, _, _| {}),
        }
    }

    /// 设置副文案（如「第 2/5 项」）。
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// 设置确认按钮文案（如「覆盖」）。
    pub fn confirm_label(mut self, label: impl Into<SharedString>) -> Self {
        self.confirm_label = Some(label.into());
        self
    }

    /// 启用并设置「全部确认」按钮文案（如「全部覆盖」）。
    pub fn confirm_all_label(mut self, label: impl Into<SharedString>) -> Self {
        self.confirm_all_label = Some(label.into());
        self
    }

    /// 设置跳过按钮文案。
    pub fn skip_label(mut self, label: impl Into<SharedString>) -> Self {
        self.skip_enabled = true;
        self.skip_label = Some(label.into());
        self
    }

    /// 启用并设置「全部跳过」按钮文案（如「全部跳过」）。
    pub fn skip_all_label(mut self, label: impl Into<SharedString>) -> Self {
        self.skip_all_label = Some(label.into());
        self
    }

    /// 隐藏中间的跳过按钮，切换为两键确认模式（确认 / 取消）。
    pub fn without_skip(mut self) -> Self {
        self.skip_enabled = false;
        self.skip_label = None;
        self
    }

    /// 设置取消按钮文案。
    pub fn cancel_label(mut self, label: impl Into<SharedString>) -> Self {
        self.cancel_label = Some(label.into());
        self
    }

    /// 绑定焦点句柄以启用浮层内键盘快捷路径（Enter 确认、Escape 取消）。
    pub fn focus_handle(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }

    /// 设置答案回调（按钮点击直连，不走 action 分发）。
    pub fn on_answer(mut self, handler: AnswerHandler) -> Self {
        self.on_answer = handler;
        self
    }
}

impl RenderOnce for ConfirmOverlay {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *color::current(cx);
        let on_answer = self.on_answer;

        // 按钮使用统一的 keyboard_focusable 焦点与键盘激活契约；
        // 焦点循环由 FocusTrap 统一封闭管理。
        let action_button = |selector: &'static str,
                             suffix: &'static str,
                             label: &SharedString,
                             style: ButtonStyle,
                             answer: ConfirmAnswer| {
            let on_answer = Rc::clone(&on_answer);
            div().debug_selector(move || selector.into()).child(
                Button::text(
                    ElementId::from((self.id.clone(), suffix)),
                    label.to_string(),
                    ButtonSize::Medium,
                )
                .style(style)
                .keyboard_focusable()
                .on_click(move |_, window, cx| on_answer(answer, window, cx)),
            )
        };
        let optional_button = |selector: &'static str,
                               suffix: &'static str,
                               label: Option<&SharedString>,
                               answer: ConfirmAnswer| {
            label.map(|label| action_button(selector, suffix, label, ButtonStyle::Solid, answer))
        };
        let confirm_label = self
            .confirm_label
            .unwrap_or_else(|| t(cx, key::common::CONFIRM).into());
        let skip_label = self.skip_enabled.then(|| {
            self.skip_label
                .unwrap_or_else(|| t(cx, key::common::SKIP).into())
        });
        let cancel_label = self
            .cancel_label
            .unwrap_or_else(|| t(cx, key::common::CANCEL).into());
        let confirm = action_button(
            "confirm-overlay-confirm",
            "confirm",
            &confirm_label,
            ButtonStyle::Accent,
            ConfirmAnswer::Confirm,
        );
        let confirm_all = optional_button(
            "confirm-overlay-confirm-all",
            "confirm-all",
            self.confirm_all_label.as_ref(),
            ConfirmAnswer::ConfirmAll,
        );
        let skip = optional_button(
            "confirm-overlay-skip",
            "skip",
            skip_label.as_ref(),
            ConfirmAnswer::Skip,
        );
        let skip_all = optional_button(
            "confirm-overlay-skip-all",
            "skip-all",
            self.skip_all_label.as_ref(),
            ConfirmAnswer::SkipAll,
        );
        let cancel = action_button(
            "confirm-overlay-cancel",
            "cancel",
            &cancel_label,
            ButtonStyle::Solid,
            ConfirmAnswer::Cancel,
        );

        let has_batch_buttons = confirm_all.is_some() || skip_all.is_some();
        let card = Surface::modal(cx)
            .panel_shell()
            .p(scale::S10)
            .debug_selector(|| "confirm-overlay-card".into())
            .flex()
            .flex_col()
            .gap(scale::S8)
            .max_w(if has_batch_buttons {
                BATCH_CARD_MAX_WIDTH
            } else {
                CARD_MAX_WIDTH
            })
            .child(
                Text::lg(window, cx)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.message.to_string()),
            )
            .when_some(self.detail, |element, detail| {
                element.child(Text::sm_muted(window, cx).child(detail.to_string()))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(scale::S6)
                    .child(confirm)
                    .when_some(confirm_all, |row, button| row.child(button))
                    .when_some(skip, |row, skip| row.child(skip))
                    .when_some(skip_all, |row, button| row.child(button))
                    .child(cancel),
            );

        let content = if let Some(focus) = self.focus {
            FocusTrap::new((self.id, "focus-trap"), focus, card)
                .arrow_navigation(true)
                .auto_focus_first(true)
                .into_any_element()
        } else {
            card.into_any_element()
        };

        // 遮罩：绝对定位铺满宿主容器并居中承载卡片，使用主题定义的语义暗色遮罩。
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(colors.backdrop_background)
            .on_action(move |_: &zcv_actions::Cancel, window, cx| {
                on_answer(ConfirmAnswer::Cancel, window, cx);
            })
            .child(content)
    }
}

#[cfg(test)]
#[path = "tests/confirm_tests.rs"]
mod tests;
