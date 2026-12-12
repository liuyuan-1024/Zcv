//! `IconFrame` —— 与图标按钮同源尺寸的纯展示图标框。
//!
//! 当展示图标或状态指示器需要与 [`Button::icon`]、[`Checkbox`]、[`TreeDisclosure`] 同栏并排或同列对齐时，用本组件包裹展示内容，使其共享 [`ButtonSize`] 正方形尺寸与居中圆心；
//! 紧贴文字的行内图标仍直接使用 [`SvgIcon`]。

use gpui::{
    AnyElement, App, ElementId, IntoElement, RenderOnce, ViewElement, Window, div, prelude::*,
};

use crate::{ButtonSize, TooltipSpec};

/// 与 [`ButtonSize::Compact`] 图标按钮严格等宽等高的纯展示图标框。
pub struct IconFrame {
    id: Option<ElementId>,
    tooltip: TooltipSpec,
    child: AnyElement,
}

impl IconFrame {
    /// 创建与 [`ButtonSize::Compact`] 图标按钮同源尺寸的展示图标框。
    pub fn new(child: impl IntoElement) -> Self {
        Self {
            id: None,
            tooltip: TooltipSpec::default(),
            child: child.into_any_element(),
        }
    }

    /// 设置元素标识；需要整格悬停提示时先设置 `id`。
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// 设置悬停提示文字（整个图标框区域均可触发，与图标按钮手感一致）。
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.tooltip = TooltipSpec::from_lines([label]);
        self
    }
}

impl IntoElement for IconFrame {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for IconFrame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let frame_size = ButtonSize::Compact.square_size(window, cx);
        let base = div()
            .flex_none()
            .size(frame_size)
            .flex()
            .items_center()
            .justify_center()
            .child(self.child);

        match self.id {
            Some(id) => {
                let mut stateful = base.id(id);
                if let Some(build) = self.tooltip.build() {
                    stateful = stateful.tooltip(build);
                }
                stateful.into_any_element()
            }
            None => base.into_any_element(),
        }
    }
}

#[cfg(test)]
#[path = "tests/icon_frame_tests.rs"]
mod tests;
