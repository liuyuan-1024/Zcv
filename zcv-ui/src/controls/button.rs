//! `Button` —— 通用交互原语：图标 / 文字 / 图标+文字按钮。
//!
//! 按钮交互和背景由 Clickable 提供。
//! 图标部分委托 `SvgIcon` 渲染。

use gpui::{
    Action, AnyElement, App, ClickEvent, ElementId, FocusHandle, IntoElement, Pixels, RenderOnce,
    Rgba, Window, div, prelude::*,
};
use zcv_theme::{color, scale, typography};

use crate::{ButtonSize, ButtonStyle, Clickable, MICRO_RADIUS, SvgIcon};

use super::clickable::keyboard_focus;

enum ButtonContent {
    Icon(&'static str),
    Text(String),
    IconText { icon: &'static str, text: String },
    Custom(AnyElement),
}

/// 可交互的 UI 原语。
#[derive(IntoElement)]
pub struct Button {
    base: Clickable,
    content: ButtonContent,
    size: ButtonSize,
    inline_height: Option<Pixels>,
    micro_radius: bool,
    color: Option<Rgba>,
    selected: bool,
    wrap_text: bool,
    keyboard_focusable: bool,
}

impl Button {
    pub fn icon(id: impl Into<ElementId>, path: &'static str, size: ButtonSize) -> Self {
        Self::new(id, ButtonContent::Icon(path), size)
    }

    pub fn text(id: impl Into<ElementId>, text: impl Into<String>, size: ButtonSize) -> Self {
        Self::new(id, ButtonContent::Text(text.into()), size)
    }

    pub fn icon_text(
        id: impl Into<ElementId>,
        path: &'static str,
        text: impl Into<String>,
        size: ButtonSize,
    ) -> Self {
        Self::new(
            id,
            ButtonContent::IconText {
                icon: path,
                text: text.into(),
            },
            size,
        )
    }

    /// 自定义内容的按钮：复用 `Button` 统一的尺寸、内边距、圆角与状态样式。
    pub fn custom(id: impl Into<ElementId>, content: impl IntoElement, size: ButtonSize) -> Self {
        Self::new(id, ButtonContent::Custom(content.into_any_element()), size)
    }

    fn new(id: impl Into<ElementId>, content: ButtonContent, size: ButtonSize) -> Self {
        Self {
            base: Clickable::new(id),
            content,
            size,
            inline_height: None,
            micro_radius: false,
            color: None,
            selected: false,
            wrap_text: false,
            keyboard_focusable: false,
        }
    }

    /// 在可用宽度内换行，并随文字增加按钮高度。
    pub fn wrap_text(mut self) -> Self {
        self.wrap_text = true;
        self
    }

    /// 设置视觉样式。
    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.base = self.base.style(style);
        self
    }

    /// 使用宿主提供的行内净高，点击区域占满这一高度，文字仅在行盒放不下时缩小。
    pub fn inline_height(mut self, height: Pixels) -> Self {
        self.inline_height = Some(height);
        self
    }

    /// 按钮是否加入所在窗口的键盘焦点顺序。
    pub fn keyboard_focusable(mut self) -> Self {
        self.keyboard_focusable = true;
        self
    }

    /// 设置 tooltip 标签文字（保留已绑定的快捷键动作）。
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.base = self.base.tooltip_lines([label]);
        self
    }

    /// 绑定关联动作并在点击时派发给当前焦点链；同时自动挂载默认标题与实时快捷键提示。
    pub fn on_action(mut self, action: impl Action + 'static) -> Self {
        self.base = self.base.on_action(action);
        self
    }

    /// 绑定关联动作并在点击时精准派发给指定焦点目标（不改变当前焦点）；同时自动挂载默认标题与实时快捷键提示。
    pub fn on_action_in(mut self, focus: &FocusHandle, action: impl Action + 'static) -> Self {
        self.base = self.base.on_action_in(focus, action);
        self
    }

    /// 绑定关联动作与自定义点击回调；同时自动挂载默认标题与实时快捷键提示。
    pub fn on_action_click(
        mut self,
        action: impl Action + 'static,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.base = self.base.on_action_click(action, handler);
        self
    }

    /// L2 复合控件外框（`Surface::control_box`）内的微圆角覆盖（`MICRO_RADIUS = 4px`），仅限 `zcv-ui` 内部组件使用。
    pub(crate) fn micro_radius(mut self) -> Self {
        self.micro_radius = true;
        self
    }

    /// 设置颜色（覆盖默认色与选中态颜色）。
    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }

    /// 标记按钮处于激活/选中/展开态：前景自动高亮为 `colors.icon_accent`。
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 设置点击回调。
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.base = self.base.on_click(handler);
        self
    }

    /// 禁用交互，但保留图形作为可见的操作反馈。
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.base = self.base.disabled(disabled);
        self
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let base = window.rem_size();
        let line = typography::ui_line_at(base, cx);
        let (ui_size, ui_line) = match self.inline_height {
            Some(height) if height < line => (base * (height / line), height),
            _ => (base, line),
        };
        let colors = *color::current(cx);
        let disabled = self.base.is_disabled();
        let icon_only = matches!(&self.content, ButtonContent::Icon(_));
        let (icon_color, text_color) = if disabled {
            (colors.text_disabled, colors.text_disabled)
        } else if let Some(color) = self.color {
            (color, color)
        } else if self.selected {
            (colors.icon_accent, colors.icon_accent)
        } else {
            match self.base.button_style() {
                ButtonStyle::Ghost => (colors.icon_muted, colors.text_muted),
                ButtonStyle::Solid => (colors.icon, colors.text),
                ButtonStyle::Accent => (colors.text_on_accent, colors.text_on_accent),
            }
        };

        // 基础容器：尺寸档位决定高度、内边距与圆角。
        let height = self
            .inline_height
            .unwrap_or_else(|| self.size.height_at(ui_line, window));
        let corner_radius = if self.micro_radius {
            MICRO_RADIUS
        } else {
            self.size.corner_radius()
        };
        let button_id = self.base.id();
        let element = self
            .base
            .padding(self.size.padding())
            .corner_radius(corner_radius)
            .render_root(cx)
            .when(!icon_only, |element| {
                element.px(self.size.horizontal_padding())
            })
            .when_else(
                self.wrap_text && !icon_only,
                |element| element.min_h(height).max_w_full().whitespace_normal(),
                |element| element.h(height),
            )
            .when(icon_only, |element| element.w(height))
            .flex()
            .items_center()
            .justify_center()
            .font(typography::ui_font())
            .text_size(ui_size)
            .line_height(ui_line)
            .text_color(text_color);
        let element = element.when(self.keyboard_focusable && !disabled, |element| {
            keyboard_focus(button_id, element, colors.border_focused, window, cx)
        });
        // 内容形态；图标统一经 SvgIcon 渲染。
        element.child(match self.content {
            ButtonContent::Icon(path) => SvgIcon::new(path)
                .size(ui_size)
                .color(icon_color)
                .into_any_element(),
            ButtonContent::Text(text) => div().child(text).into_any_element(),
            ButtonContent::IconText { icon: path, text } => div()
                .when(self.wrap_text, |element| element.min_w_0())
                .flex()
                .flex_row()
                .items_center()
                .gap(scale::S2)
                .child(SvgIcon::new(path).size(ui_size).color(icon_color))
                .child(
                    div()
                        .when(self.wrap_text, |element| element.min_w_0())
                        .child(text),
                )
                .into_any_element(),
            ButtonContent::Custom(content) => content,
        })
    }
}

#[cfg(test)]
#[path = "tests/button_tests.rs"]
mod tests;
