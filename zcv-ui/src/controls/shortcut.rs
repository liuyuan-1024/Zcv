//! 快捷键文本展示原语。
//!
//! 统一菜单、列表项和 Tooltip 等位置的快捷键视觉样式；
//! 组件只消费调用方已解析的快捷键文本，不依赖快捷键注册表。

use gpui::{App, IntoElement, RenderOnce, SharedString, ViewElement, Window, div, prelude::*, px};
use zcv_theme::{color, radius, scale, typography};

use crate::TextTone;

/// 快捷键展示文本。
pub struct Shortcut {
    text: SharedString,
    disabled: bool,
    debug_selector: Option<String>,
}

impl Shortcut {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            disabled: false,
            debug_selector: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn debug_selector(mut self, selector: impl Into<String>) -> Self {
        self.debug_selector = Some(selector.into());
        self
    }
}

impl IntoElement for Shortcut {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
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
            .rounded(radius::R4)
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
