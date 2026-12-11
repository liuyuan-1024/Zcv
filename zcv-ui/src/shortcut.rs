//! 快捷键文本展示原语。
//!
//! 统一菜单、列表项和 Tooltip 等位置的快捷键视觉样式；
//! 组件只消费调用方已解析的快捷键文本，不依赖快捷键注册表。

use gpui::{App, IntoElement, RenderOnce, SharedString, ViewElement, Window, div, prelude::*};
use zcv_theme::color;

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
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = color::current(cx);
        let text_color = if self.disabled {
            colors.text_disabled
        } else {
            colors.text_placeholder
        };
        let mut label = div()
            .flex_shrink_0()
            .text_color(text_color)
            .child(self.text);
        if let Some(selector) = self.debug_selector {
            label = label.debug_selector(move || selector.clone());
        }
        label
    }
}
