//! 图标展示组件。
//!
//! 统一 size 和默认 color，外部可通过 builder 方法覆盖；
//! 需要悬停提示时设置 id 与 label，其余场景无需 id。

use gpui::{
    AnyElement, App, ElementId, IntoElement, Pixels, RenderOnce, Rgba, SharedString, Window, div,
    prelude::*, svg,
};
use zcv_theme::color;

use crate::{ButtonSize, TooltipSpec};

/// 图标，自带统一默认样式（主题色 + UI 字型尺寸）。
#[derive(IntoElement)]
pub struct SvgIcon {
    id: Option<ElementId>,
    path: SharedString,
    color: Option<Rgba>,
    size: Option<Pixels>,
    tooltip: TooltipSpec,
}

impl SvgIcon {
    pub fn new(path: impl Into<SharedString>) -> Self {
        Self {
            id: None,
            path: path.into(),
            // 默认色延迟到 render（有 cx）解析
            color: None,
            size: None,
            tooltip: TooltipSpec::default(),
        }
    }

    /// 设置元素标识；悬停提示依赖 stateful 元素，设置 tooltip 前必须提供。
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn color(mut self, color: Rgba) -> Self {
        self.color = Some(color);
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = Some(size);
        self
    }

    /// 设置 tooltip 标签文字。
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.tooltip = TooltipSpec::from_lines([label]);
        self
    }
}

impl RenderOnce for SvgIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // 默认色依赖主题，只能在有 cx 的 render 中解析
        let color = self.color.unwrap_or_else(|| color::current(cx).icon_muted);
        let size = self.size.unwrap_or_else(|| window.rem_size());
        let icon = svg()
            .path(self.path)
            .size(size)
            .text_color(color)
            .flex_none();

        match self.id {
            Some(id) => {
                let mut element = div().id(id).child(icon);
                if let Some(build) = self.tooltip.build(cx) {
                    element = element.tooltip(build);
                }
                element.into_any_element()
            }
            None => div().child(icon).into_any_element(),
        }
    }
}

/// 与 [`ButtonSize::Compact`] 图标按钮严格等宽等高的纯展示图标框。
///
/// 当展示图标或状态指示器需要与 [`Button::icon`]、[`Checkbox`]、[`TreeDisclosure`] 同栏并排或同列对齐时，用本组件包裹展示内容，使其共享 [`ButtonSize`] 正方形尺寸与居中圆心；
/// 紧贴文字的行内图标仍直接使用 [`SvgIcon`]。
#[derive(IntoElement)]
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
                if let Some(build) = self.tooltip.build(cx) {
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
