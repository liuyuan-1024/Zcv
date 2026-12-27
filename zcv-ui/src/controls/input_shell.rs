//! 通用输入框外壳。

use gpui::{
    AnyElement, App, DefiniteLength, Div, IntoElement, ParentElement, RenderOnce, Window, div,
    prelude::*,
};
use zcv_theme::{color, scale};

use crate::{Bar, Divider, DividerTone, MICRO_INSET, Surface, content_inset};

/// 一行 = 一个带边框的输入容器 + 若干个外部插槽(输入容器右侧按钮区);
/// 输入容器内提供文本输入位 + 若干个内部插槽(边框内右缘)。
/// 组件本身不含搜索/替换语义:输入、内部插槽与外部插槽的内容全部由插入方给定。
#[derive(IntoElement)]
pub struct InputShell {
    input: AnyElement,
    internal: Vec<AnyElement>,
    external: Vec<AnyElement>,
    error: bool,
}

impl InputShell {
    /// 外壳边框到内部插槽控件上、下、右三边的等距留白；
    /// 内部插槽使用 [`crate::ButtonSize::Inline`]（与单行输入同高 `ui_line`），使单行外壳紧凑保持约 26px。
    pub(crate) const SLOT_INSET: DefiniteLength = MICRO_INSET;

    pub fn new(input: impl Into<AnyElement>) -> Self {
        Self {
            input: input.into(),
            internal: Vec::new(),
            external: Vec::new(),
            error: false,
        }
    }

    /// 标记输入存在错误（如正则表达式无效），边框切换为错误色。
    pub fn error(mut self, error: bool) -> Self {
        self.error = error;
        self
    }

    /// 内部插槽:控件渲染进输入框边框内、文本的右缘。
    pub fn internal(mut self, element: impl IntoElement) -> Self {
        self.internal.push(element.into_any_element());
        self
    }

    /// 外部插槽:控件渲染在输入框右侧`。
    pub fn external(mut self, element: impl IntoElement) -> Self {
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
            .gap(Bar::ACTION_GAP)
            .child(
                // 单行输入位与 ButtonSize::Inline 按钮天然同高（ui_line），配合外壳 SLOT_INSET 留白，
                // 使内部插槽按钮距上/下/右边框等距且与 INNER_RADIUS（6px）外圆角同心，总高约 26px，在 34px 地平线栏中保有充足呼吸。
                surface
                    .control_box()
                    .px(scale::S6)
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

/// 面板顶部搜索行：原始输入内容 + 底部分隔线，不套 [`InputShell`] 的输入框边框。
///
/// 选择器浮层与大纲面板用它保持轻量一致的搜索外观；
/// 需要匹配选项、命中计数与导航按钮时使用 [`InputShell`] 组合。
pub fn search_box(content: impl IntoElement, window: &Window, cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .overflow_hidden()
        .px(content_inset(window, cx))
        .py(scale::S6)
        .border_b_1()
        .border_color(Divider::color(DividerTone::Structural, cx))
        .child(content)
}

#[cfg(test)]
#[path = "tests/input_shell_tests.rs"]
mod tests;
