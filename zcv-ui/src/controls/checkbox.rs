//! Checkbox —— 复选方框组件。
//!
//! 构建在 [`Clickable`] 交互底座之上：外层使用统一的紧凑正方形热区承载点击、遮蔽与悬停反馈，内层视觉方框保持 `window.rem_size()`，使视觉尺寸与图标体系一致而交互热区易于命中。

use gpui::{App, ElementId, IntoElement, RenderOnce, ViewElement, Window, div, prelude::*};
use zcv_theme::{color, radius};

use crate::{Clickable, SvgIcon, TooltipSpec};

const CHECKBOX_HIT_GROUP: &str = "checkbox-hit-target";

pub struct Checkbox {
    base: Clickable,
    checked: bool,
}

impl Checkbox {
    /// 构造复选框。`id` 需在所在作用域内唯一；`checked` 决定勾选状态。
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            base: Clickable::new(id).without_hover_fill(),
            checked,
        }
    }

    /// 设置悬停提示文字。
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.base = self.base.tooltip(TooltipSpec::from_lines([text]));
        self
    }

    /// 设置调用方已解析的快捷键文本；`None` 表示该 action 无绑定。
    pub fn shortcut(mut self, shortcut: Option<impl Into<String>>) -> Self {
        self.base = self.base.shortcut(shortcut);
        self
    }

    /// 设置单击回调。
    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.base = self.base.on_click(move |_, window, cx| handler(window, cx));
        self
    }
}

impl IntoElement for Checkbox {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ui_size = window.rem_size();
        let colors = *color::current(cx);
        let (bg, border, hover_border) = if self.checked {
            (
                colors.element_selected,
                colors.border_variant,
                colors.icon_accent,
            )
        } else {
            (
                colors.panel_background,
                colors.border_variant,
                colors.icon_muted,
            )
        };

        self.base
            .render_compact_target(window, cx)
            .group(CHECKBOX_HIT_GROUP)
            .child(
                div()
                    .debug_selector(|| "checkbox-box".into())
                    .size(ui_size)
                    .rounded(radius::R2)
                    .border_1()
                    .bg(bg)
                    .border_color(border)
                    .group_hover(CHECKBOX_HIT_GROUP, move |style| {
                        style.border_color(hover_border)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .when(self.checked, |el| {
                        el.child(SvgIcon::new("icons/check.svg").color(colors.icon_accent))
                    }),
            )
    }
}

#[cfg(test)]
#[path = "tests/checkbox_tests.rs"]
mod tests;
