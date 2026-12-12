//! 通用输入框外壳。

use gpui::{
    AbsoluteLength, AnyElement, App, DefiniteLength, IntoElement, ParentElement, RenderOnce,
    ViewElement, Window, div, prelude::*,
};
use zcv_theme::{radius, scale};

use crate::Surface;

/// 一行 = 一个带边框的输入容器 + 若干个外部插槽(输入容器右侧按钮区);
/// 输入容器内提供文本输入位 + 若干个内部插槽(边框内右缘)。
/// 组件本身不含搜索/替换语义:输入、内部插槽与外部插槽的内容全部由插入方给定。
pub(crate) struct InputShell {
    input: AnyElement,
    internal: Vec<AnyElement>,
    external: Vec<AnyElement>,
}

impl InputShell {
    /// 内部插槽控件的圆角基准，与外壳内槽边距共同推导同心外圆角（`R4 + S2 = R6`）。
    pub(crate) const INNER_RADIUS: AbsoluteLength = radius::R4;
    /// 外壳边框到内部插槽控件上、下、右三边的等距留白；同时作为输入位的纵向内边距，使单行输入与紧凑按钮等高。
    const SLOT_INSET: DefiniteLength = scale::S2;

    pub(crate) fn new(input: impl Into<AnyElement>) -> Self {
        Self {
            input: input.into(),
            internal: Vec::new(),
            external: Vec::new(),
        }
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

impl IntoElement for InputShell {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for InputShell {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(scale::S6)
            .child(
                // 单行输入位叠加 SLOT_INSET 纵向内边距后与紧凑按钮等高，配合外壳 SLOT_INSET 留白，使内部插槽按钮距上/下/右边框保持等距且与 R6 外圆角同心，总高与 30px 输入框规范对齐。
                Surface::inline(cx)
                    .transparent_bg()
                    .nested_xy(Self::INNER_RADIUS, scale::S6, Self::SLOT_INSET)
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(scale::S6)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .py(Self::SLOT_INSET)
                            .child(self.input),
                    )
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
