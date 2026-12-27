//! 快捷键文本展示原语。
//!
//! 统一菜单、列表项和 Tooltip 等位置的快捷键视觉样式；
//! 业务层通过 [`Shortcut::for_action`] 按 Action 实时解析，不手拼快捷键文本。

use gpui::{Action, App, IntoElement, RenderOnce, SharedString, Window, div, prelude::*, px};
use zcv_theme::{color, fixed, scale, typography};

use crate::{MICRO_RADIUS, TextTone};

/// 快捷键展示文本。
#[derive(IntoElement)]
pub struct Shortcut {
    text: SharedString,
    disabled: bool,
    debug_selector: Option<String>,
}

impl Shortcut {
    pub(crate) fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            disabled: false,
            debug_selector: None,
        }
    }

    /// 按 action 从当前 keymap 解析快捷键键帽；无绑定时返回 `None`。
    pub fn for_action(action: &dyn Action, cx: &App) -> Option<Self> {
        zcv_keymap::display_shortcut(action, cx).map(Self::new)
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 键帽在当前窗口字号下的实际高度（含上下 1px 边框），供宿主容器精确推导同心右边距。
    pub fn height(window: &Window) -> gpui::Pixels {
        let font_size = typography::ui_xs(window.rem_size());
        px((f32::from(font_size) * 1.25).round()) + fixed::HAIRLINE * 2.0
    }

    pub fn debug_selector(mut self, selector: impl Into<String>) -> Self {
        self.debug_selector = Some(selector.into());
        self
    }
}

impl RenderOnce for Shortcut {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = color::current(cx);
        let tone = if self.disabled {
            TextTone::Disabled
        } else {
            TextTone::Muted
        };
        let font_size = typography::ui_xs(window.rem_size());
        // 快捷键只含大写字母、数字与修饰符，使用紧凑键帽行高而非 CJK 墨迹行高，避免在紧凑栏内上下贴边。
        let line_height = px((f32::from(font_size) * 1.25).round());
        let mut label = div()
            .flex_shrink_0()
            .text_size(font_size)
            .line_height(line_height)
            .text_color(tone.color(cx))
            .px(scale::S4)
            .rounded(MICRO_RADIUS)
            .bg(colors.element_hover)
            .border_1()
            .border_color(colors.border_variant)
            .child(self.text);
        if let Some(selector) = self.debug_selector {
            label = label.debug_selector(move || selector.clone());
        }
        label
    }
}
