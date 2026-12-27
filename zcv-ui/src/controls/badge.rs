//! 紧凑徽章与标签原语（L2 微圆角 `MICRO_RADIUS`）。
//!
//! 统一计数徽章、Git 分支/Tag 标签等轻量信息胶囊的圆角、边框与排版规格。

use gpui::{App, DefiniteLength, IntoElement, RenderOnce, Rgba, SharedString, Window, prelude::*};
use zcv_theme::scale;

use crate::{Surface, TextSize, TextTone};

/// 紧凑徽章 / 标签。
#[derive(IntoElement)]
pub struct Badge {
    label: SharedString,
    bg: Option<Rgba>,
    border_color: Option<Rgba>,
    text_color: Option<Rgba>,
    padding_y: Option<DefiniteLength>,
}

impl Badge {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            bg: None,
            border_color: None,
            text_color: None,
            padding_y: None,
        }
    }

    pub fn bg(mut self, bg: Rgba) -> Self {
        self.bg = Some(bg);
        self
    }

    pub fn border_color(mut self, border_color: Rgba) -> Self {
        self.border_color = Some(border_color);
        self
    }

    pub fn text_color(mut self, text_color: Rgba) -> Self {
        self.text_color = Some(text_color);
        self
    }

    pub fn py(mut self, padding_y: DefiniteLength) -> Self {
        self.padding_y = Some(padding_y);
        self
    }
}

impl RenderOnce for Badge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut surface = Surface::inline(cx);
        if let Some(bg) = self.bg {
            surface = surface.bg(bg);
        }
        if let Some(border_color) = self.border_color {
            surface = surface.border_color(border_color);
        }
        let (font_size, line_height) = TextSize::Xs.resolve(window.rem_size(), cx);
        let text_color = self.text_color.unwrap_or_else(|| TextTone::Muted.color(cx));
        surface
            .micro_shell()
            .flex_none()
            .whitespace_nowrap()
            .px(scale::S4)
            .when_some(self.padding_y, |el, py| el.py(py))
            .text_size(font_size)
            .line_height(line_height)
            .text_color(text_color)
            .child(self.label)
    }
}
