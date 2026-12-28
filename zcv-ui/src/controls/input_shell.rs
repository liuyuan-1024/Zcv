//! 通用输入框外壳。

use gpui::{
    AnyElement, App, DefiniteLength, IntoElement, ParentElement, RenderOnce, Window, div,
    prelude::*,
};
use zcv_theme::{color, scale};

use crate::{BAR_ACTION_GAP, MICRO_INSET, Surface};

/// 一行 = 一个带边框的输入容器 + 若干个外部插槽(输入容器右侧按钮区);
/// 输入容器内提供可选前置图标、文本输入位与若干个内部插槽(边框内右缘)。
/// 组件本身不含搜索/替换语义:输入、前置图标、内部插槽与外部插槽的内容全部由插入方给定。
#[derive(IntoElement)]
pub struct InputShell {
    input: AnyElement,
    leading: Option<AnyElement>,
    internal: Vec<AnyElement>,
    external: Vec<AnyElement>,
    on_shell: bool,
    error: bool,
}

impl InputShell {
    /// 外壳边框到内部插槽控件上、下、右三边的等距留白；
    /// 内部插槽使用 [`crate::ButtonSize::Inline`]（与单行输入同高 `ui_line`），使单行外壳紧凑保持约 26px。
    pub(crate) const SLOT_INSET: DefiniteLength = MICRO_INSET;

    pub fn new(input: impl Into<AnyElement>) -> Self {
        Self {
            input: input.into(),
            leading: None,
            internal: Vec::new(),
            external: Vec::new(),
            on_shell: false,
            error: false,
        }
    }

    /// 声明该输入框直接置于 L0 `shell` 底座上（如侧边栏搜索框）：
    /// 使用与顶栏快速访问一致的柔和填底，避免透明背景在暖灰底座上缺乏表面层次。
    pub fn on_shell(mut self) -> Self {
        self.on_shell = true;
        self
    }

    /// 标记输入存在错误（如正则表达式无效），边框切换为错误色。
    pub fn error(mut self, error: bool) -> Self {
        self.error = error;
        self
    }

    /// 前置插槽：控件渲染在输入框边框内、文本的左缘（如搜索图标）。
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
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
        let colors = color::current(cx);
        let mut surface = if self.on_shell {
            Surface::inline(cx).bg(colors.element_hover)
        } else {
            Surface::inline(cx).transparent_bg()
        };
        if self.error {
            surface = surface.border_color(colors.status_error);
        }
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(BAR_ACTION_GAP)
            .child(
                // 单行输入位与 ButtonSize::Inline 按钮天然同高（ui_line），配合外壳 SLOT_INSET 留白，
                // 使内部插槽按钮距上/下/右边框等距且与 INNER_RADIUS（6px）外圆角同心，总高约 26px，在 34px 主栏中保有充足呼吸。
                surface
                    .control_box()
                    .px(scale::S6)
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(scale::S6)
                    .when_some(self.leading, |box_, leading| {
                        box_.child(div().flex_none().flex().items_center().child(leading))
                    })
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
