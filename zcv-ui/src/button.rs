//! `Button` —— 通用交互原语：图标 / 文字 / 图标+文字按钮。
//!
//! 按钮交互和背景由 ButtonLike 提供。
//! 图标部分委托 `SvgIcon` 渲染。

use gpui::{
    App, ClickEvent, DefiniteLength, ElementId, IntoElement, Pixels, RenderOnce, Rgba, ViewElement,
    Window, div, prelude::*,
};
use zcv_theme::{color, scale, typography};

use crate::{ButtonLike, ButtonStyle, SvgIcon, TooltipSpec, button_like::keyboard_focus};

/// 按钮尺寸：内边距与圆角随尺寸档位缩放，高度 = UI 字号 + 上下内边距。
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ButtonSize {
    /// 紧凑：小内边距、小圆角，用于工具栏/状态栏等高频轻量操作（默认）。
    #[default]
    Compact,
    /// 中等：中等内边距，用于编辑器内容上的悬浮操作。
    Medium,
    /// 宽松：大内边距、大圆角，用于主操作按钮。
    Loose,
}

impl ButtonSize {
    /// 内边距：紧凑 scale::S2，中等 scale::S4，宽松 scale::S6。
    fn padding(self) -> DefiniteLength {
        match self {
            ButtonSize::Compact => scale::S2,
            ButtonSize::Medium => scale::S4,
            ButtonSize::Loose => scale::S6,
        }
    }

    /// 按当前窗口的 UI 行高计算整体按钮高度。
    fn height_at(self, ui_line: Pixels, window: &Window) -> Pixels {
        ui_line + scale::to_pixels(self.padding(), window) * 2.0
    }

    /// 按尺寸档位设置圆角。
    fn round<D: Styled>(self, element: D) -> D {
        match self {
            ButtonSize::Compact | ButtonSize::Medium => element.rounded_sm(),
            ButtonSize::Loose => element.rounded_md(),
        }
    }
}

#[derive(Clone)]
enum ButtonContent {
    Icon(&'static str),
    Text(String),
    IconText { icon: &'static str, text: String },
}

/// 可交互的 UI 原语。
pub struct Button {
    base: ButtonLike,
    content: ButtonContent,
    size: ButtonSize,
    color: Option<Rgba>,
    wrap_text: bool,
    keyboard_focusable: bool,
}

impl Button {
    pub fn icon(id: impl Into<ElementId>, path: &'static str) -> Self {
        Self::new(id, ButtonContent::Icon(path))
    }

    pub fn text(id: impl Into<ElementId>, text: impl Into<String>) -> Self {
        Self::new(id, ButtonContent::Text(text.into()))
    }

    pub fn icon_text(
        id: impl Into<ElementId>,
        path: &'static str,
        text: impl Into<String>,
    ) -> Self {
        Self::new(
            id,
            ButtonContent::IconText {
                icon: path,
                text: text.into(),
            },
        )
    }

    fn new(id: impl Into<ElementId>, content: ButtonContent) -> Self {
        Self {
            base: ButtonLike::new(id).occlude(true),
            content,
            size: ButtonSize::Compact,
            color: None,
            wrap_text: false,
            keyboard_focusable: false,
        }
    }

    /// 关闭 hitbox 遮蔽：按钮位于浮层内时避免遮蔽外层元素的 hover 命中。
    pub fn no_occlude(mut self) -> Self {
        self.base = self.base.occlude(false);
        self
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

    /// 设置尺寸（默认紧凑）。
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// 按钮是否加入所在窗口的键盘焦点顺序。
    pub fn keyboard_focusable(mut self) -> Self {
        self.keyboard_focusable = true;
        self
    }

    /// 设置 tooltip 标签文字。
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.base = self.base.tooltip(TooltipSpec::from_lines([label]));
        self
    }

    /// 设置调用方已解析的快捷键文本；`None` 表示该 action 无绑定。
    pub fn shortcut(mut self, shortcut: Option<impl Into<String>>) -> Self {
        self.base = self.base.shortcut(shortcut);
        self
    }

    /// 设置颜色（覆盖默认色）。
    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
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

impl IntoElement for Button {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ui_size = window.rem_size();
        let ui_line = typography::ui_line_at(ui_size, cx);
        let colors = *color::current(cx);
        let disabled = self.base.is_disabled();
        let color = if disabled {
            colors.text_disabled
        } else {
            self.color.unwrap_or(colors.text)
        };
        let icon_only = matches!(&self.content, ButtonContent::Icon(_));

        // 基础容器：尺寸档位决定高度、内边距与圆角。
        let height = self.size.height_at(ui_line, window);
        let element = self.size.round(
            self.base
                .padding(self.size.padding())
                .render_root(cx)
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
                .line_height(ui_line),
        );
        let element = element.when(self.keyboard_focusable && !disabled, |element| {
            keyboard_focus(element, colors.border_focused)
        });
        // 内容形态；图标统一经 SvgIcon 渲染。
        element.child(match self.content {
            ButtonContent::Icon(path) => SvgIcon::new(path)
                .size(ui_size)
                .color(color)
                .into_any_element(),
            ButtonContent::Text(text) => div().text_color(color).child(text).into_any_element(),
            ButtonContent::IconText { icon: path, text } => div()
                .when(self.wrap_text, |element| element.min_w_0())
                .flex()
                .flex_row()
                .items_center()
                .gap(scale::S2)
                .child(SvgIcon::new(path).size(ui_size).color(color))
                .child(
                    div()
                        .when(self.wrap_text, |element| element.min_w_0())
                        .text_color(color)
                        .child(text),
                )
                .into_any_element(),
        })
    }
}

#[cfg(test)]
#[path = "tests/button_tests.rs"]
mod tests;
