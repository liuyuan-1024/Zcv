//! Checkbox —— 复选方框组件。
//!
//! 构建在 [`Clickable`] 交互底座之上：外层使用统一的紧凑正方形热区承载点击、遮蔽与悬停反馈，内层视觉方框保持 `window.rem_size()`，使视觉尺寸与图标体系一致而交互热区易于命中。

use gpui::{App, ElementId, IntoElement, RenderOnce, ViewElement, Window, div, prelude::*};
use zcv_theme::{color, radius};

use crate::{Clickable, SvgIcon, TooltipSpec};

use super::clickable::keyboard_focus;

const CHECKBOX_HIT_GROUP: &str = "checkbox-hit-target";
/// 未勾选边框使用弱化前景色的半透明值，使空心框在深浅主题与选中行上均保持一致对比度。
const BORDER_OPACITY: f32 = 0.45;

pub struct Checkbox {
    id: ElementId,
    base: Clickable,
    checked: bool,
    keyboard_focusable: bool,
}

impl Checkbox {
    /// 构造复选框。`id` 需在所在作用域内唯一；`checked` 决定勾选状态。
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        let id = id.into();
        Self {
            base: Clickable::new(id.clone()).without_hover_fill(),
            id,
            checked,
            keyboard_focusable: false,
        }
    }

    /// 复选框是否加入所在作用域的键盘焦点顺序。
    pub fn keyboard_focusable(mut self) -> Self {
        self.keyboard_focusable = true;
        self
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
        let hover_border = if self.checked {
            colors.icon_accent
        } else {
            colors.icon_muted
        };
        let hover_bg = (!self.checked).then_some(colors.element_hover);
        let active_bg = colors.element_active;

        let target = self
            .base
            .render_compact_target(window, cx)
            .when(self.keyboard_focusable, |element| {
                keyboard_focus(self.id.clone(), element, colors.border_focused, window, cx)
            });
        target.group(CHECKBOX_HIT_GROUP).child(
            div()
                .id((self.id, "box"))
                .debug_selector(|| "checkbox-box".into())
                .size(ui_size)
                .rounded(radius::R2)
                .when_else(
                    self.checked,
                    |el| el.bg(colors.element_selected),
                    |el| {
                        el.border_1()
                            .border_color(colors.icon_muted.opacity(BORDER_OPACITY))
                    },
                )
                .group_hover(CHECKBOX_HIT_GROUP, move |el| {
                    let el = el.border_1().border_color(hover_border);
                    if let Some(bg) = hover_bg {
                        el.bg(bg)
                    } else {
                        el
                    }
                })
                .active(move |el| el.border_1().border_color(hover_border).bg(active_bg))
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
