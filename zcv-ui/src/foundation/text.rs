//! 声明式 UI 文本容器原语：统一打包「字号档位 + 墨迹安全行高 + 语义色」。
//!
//! 返回 [`Div`] 以便调用方继续叠加布局约束（如 `.truncate()`、`.flex_1()`、`.whitespace_normal()`），消除业务层重复拼装 `text_size` / `line_height` / `text_color` 的样板。

use gpui::{App, Div, Pixels, Rgba, Window, div, prelude::*};
use zcv_theme::{color, typography};

/// UI 文本字号档位（对应 `zcv_theme::typography` 四档整像素 UI 排版阶梯）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextSize {
    /// 极小 UI 字号（默认 11px）：快捷键键帽与微元信息。
    Xs,
    /// 次级 UI 字号（默认 12px）：状态栏、面包屑、Tooltip、描述与列表副标题。
    Sm,
    /// 标准 UI 字号（默认 14px）：正文与标准控件。
    Base,
    /// 标题 UI 字号（默认 16px）：弹窗主标题与大分区标题。
    Lg,
}

impl TextSize {
    /// 按窗口当前基准字号解析 `(字号, 墨迹安全行高)`。
    pub fn resolve(self, base: Pixels, cx: &App) -> (Pixels, Pixels) {
        let size = match self {
            Self::Xs => typography::ui_xs(base),
            Self::Sm => typography::ui_sm(base),
            Self::Base => base,
            Self::Lg => typography::ui_lg(base),
        };
        (size, typography::ui_line_at(size, cx))
    }
}

/// UI 文本语义色阶。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextTone {
    /// 主文本（`colors.text`）。
    Primary,
    /// 次级静默文本（`colors.text_muted`）。
    Muted,
    /// 占位或忽略文本（`colors.text_placeholder`）。
    Placeholder,
    /// 禁用文本（`colors.text_disabled`）。
    Disabled,
}

impl TextTone {
    /// 读取当前主题下该语义色阶对应的前景色。
    pub fn color(self, cx: &App) -> Rgba {
        let colors = color::current(cx);
        match self {
            Self::Primary => colors.text,
            Self::Muted => colors.text_muted,
            Self::Placeholder => colors.text_placeholder,
            Self::Disabled => colors.text_disabled,
        }
    }
}

/// 声明式 UI 文本容器原语。
pub struct Text;

impl Text {
    /// 按指定基准字号、字号档位与语义色阶创建文本容器 [`Div`]。
    ///
    /// 用于未直接持有 [`Window`] 但已有基准字号（如 `ui_size`）的渲染上下文。
    pub fn at(size: TextSize, tone: TextTone, base: Pixels, cx: &App) -> Div {
        let (font_size, line_height) = size.resolve(base, cx);
        div()
            .text_size(font_size)
            .line_height(line_height)
            .text_color(tone.color(cx))
    }

    /// 按窗口当前基准字号、字号档位与语义色阶创建文本容器 [`Div`]。
    pub fn styled(size: TextSize, tone: TextTone, window: &Window, cx: &App) -> Div {
        Self::at(size, tone, window.rem_size(), cx)
    }

    /// 标题字号主文本（`Lg` + `Primary`）：用于弹窗主标题与大分区标题。
    pub(crate) fn lg(window: &Window, cx: &App) -> Div {
        Self::styled(TextSize::Lg, TextTone::Primary, window, cx)
    }

    /// 次级字号静默文本（`Sm` + `Muted`）：用于描述、状态栏、面包屑与列表副标题。
    pub fn sm_muted(window: &Window, cx: &App) -> Div {
        Self::styled(TextSize::Sm, TextTone::Muted, window, cx)
    }

    /// 极小字号静默文本（`Xs` + `Muted`）：用于微元信息与辅助计数。
    pub fn xs_muted(window: &Window, cx: &App) -> Div {
        Self::styled(TextSize::Xs, TextTone::Muted, window, cx)
    }
}
