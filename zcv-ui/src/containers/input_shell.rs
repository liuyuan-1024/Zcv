//! 通用输入框外壳。

use gpui::{
    AbsoluteLength, AnyElement, App, DefiniteLength, IntoElement, ParentElement, Pixels,
    RenderOnce, Window, div, prelude::*,
};
use zcv_theme::{color, fixed, radius, scale, typography};

use crate::Surface;

/// 一行 = 一个带边框的输入容器 + 若干个外部插槽(输入容器右侧按钮区);
/// 输入容器内提供文本输入位 + 若干个内部插槽(边框内右缘)。
/// 组件本身不含搜索/替换语义:输入、内部插槽与外部插槽的内容全部由插入方给定。
#[derive(IntoElement)]
pub(crate) struct InputShell {
    input: AnyElement,
    internal: Vec<AnyElement>,
    external: Vec<AnyElement>,
    error: bool,
}

impl InputShell {
    /// 内部插槽控件的圆角基准，与外壳内槽边距共同推导同心外圆角（`R4 + S2 = R6`）。
    pub(crate) const INNER_RADIUS: AbsoluteLength = radius::R4;
    /// 外壳边框到内部插槽控件上、下、右三边的等距留白；
    /// 内部插槽使用 [`crate::ButtonSize::Inline`]（与单行输入同高 `ui_line`），使单行外壳紧凑保持约 26px。
    const SLOT_INSET: DefiniteLength = scale::S2;

    /// 单行输入框外壳的总高度（`ui_line + SLOT_INSET * 2 + HAIRLINE * 2`，默认 14px 字号下约为 26px）。
    ///
    /// 作为地平线主栏高度 [`crate::bar_height`] 的单一高度数据源，避免栏高与输入框各自硬编码导致失配。
    pub(crate) fn single_line_height(window: &Window, cx: &App) -> Pixels {
        typography::ui_line_at(window.rem_size(), cx)
            + scale::to_pixels(Self::SLOT_INSET, window) * 2.0
            + fixed::HAIRLINE * 2.0
    }

    pub(crate) fn new(input: impl Into<AnyElement>) -> Self {
        Self {
            input: input.into(),
            internal: Vec::new(),
            external: Vec::new(),
            error: false,
        }
    }

    /// 标记输入存在错误（如正则表达式无效），边框切换为错误色。
    pub(crate) fn error(mut self, error: bool) -> Self {
        self.error = error;
        self
    }

    /// 内部插槽:控件渲染进输入框边框内、文本的右缘。
    pub(crate) fn internal(mut self, element: impl IntoElement) -> Self {
        self.internal.push(element.into_any_element());
        self
    }

    /// 外部插槽:控件渲染在输入框右侧`。
    pub(crate) fn external(mut self, element: impl IntoElement) -> Self {
        self.external.push(element.into_any_element());
        self
    }
}

impl RenderOnce for InputShell {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut surface = Surface::inline(cx).transparent_bg();
        if self.error {
            surface = surface.border_color(color::current(cx).status_error);
        }
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(scale::S6)
            .child(
                // 单行输入位与 ButtonSize::Inline 按钮天然同高（ui_line），配合外壳 SLOT_INSET 留白，
                // 使内部插槽按钮距上/下/右边框等距且与 R6 外圆角同心，总高约 26px，在 34px 地平线栏中保有充足呼吸。
                surface
                    .nested_xy(Self::INNER_RADIUS, scale::S6, Self::SLOT_INSET)
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(scale::S6)
                    .child(div().flex_1().min_w_0().child(self.input))
                    .when(!self.internal.is_empty(), |box_| {
                        box_.pr(Self::SLOT_INSET).child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(scale::S4)
                                .children(self.internal),
                        )
                    }),
            )
            .children(self.external)
    }
}

#[cfg(test)]
#[path = "tests/input_shell_tests.rs"]
mod tests;
