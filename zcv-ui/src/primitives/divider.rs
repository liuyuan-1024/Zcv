//! 声明式 `1px` 发丝分隔线原语：统一区分「结构骨架线」与「面板内弱分割线」。

use gpui::{App, Div, Rgba, div, prelude::*};
use zcv_theme::{color, fixed};

/// 分隔线语义强度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DividerTone {
    /// 结构骨架分隔线（`colors.border`）：窗口、面板、标签栏与停靠容器边界。
    Structural,
    /// 面板内弱分隔线（`colors.border_variant`）：区块间、工具栏底线与按钮组间。
    Subtle,
}

impl DividerTone {
    /// 读取当前主题下该强度对应的边线颜色。
    pub fn color(self, cx: &App) -> Rgba {
        let colors = color::current(cx);
        match self {
            Self::Structural => colors.border,
            Self::Subtle => colors.border_variant,
        }
    }
}

/// 声明式 `1px` 发丝分隔线原语。
pub struct Divider;

impl Divider {
    /// 水平结构分隔线（全宽 × `1px`，`colors.border`）。
    pub fn horizontal(cx: &App) -> Div {
        div()
            .w_full()
            .h(fixed::HAIRLINE)
            .flex_shrink_0()
            .bg(DividerTone::Structural.color(cx))
    }

    /// 垂直弱分隔线（`1px` × 全高，`colors.border_variant`）。
    pub fn vertical_subtle(cx: &App) -> Div {
        div()
            .w(fixed::HAIRLINE)
            .h_full()
            .flex_shrink_0()
            .bg(DividerTone::Subtle.color(cx))
    }

    /// 不占布局高度的底部覆盖发丝线（用于 `TitleBar` / `TabBar` 等结构栏）。
    pub fn bottom_overlay(cx: &App) -> Div {
        div()
            .absolute()
            .inset_0()
            .border_b_1()
            .border_color(DividerTone::Structural.color(cx))
    }

    /// 不占布局高度的底部覆盖弱发丝线（用于 `Toolbar` 等面板内次级栏）。
    pub fn bottom_overlay_subtle(cx: &App) -> Div {
        div()
            .absolute()
            .inset_0()
            .border_b_1()
            .border_color(DividerTone::Subtle.color(cx))
    }

    /// 按语义强度返回对应边线色，供容器直接绘制单边 `border_*_1()` 使用。
    pub fn color(tone: DividerTone, cx: &App) -> Rgba {
        tone.color(cx)
    }
}
