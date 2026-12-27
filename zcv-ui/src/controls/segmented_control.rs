//! 分段单选控件：在 L1 复合控件外框（`INNER_RADIUS`）内并排容纳若干 L2 微按钮（`MICRO_RADIUS`）。
//!
//! 选中项使用无边框 `element_selected` 底色与强调文字，避免与外框形成双重边框。

use std::rc::Rc;

use gpui::{
    App, ClickEvent, ElementId, IntoElement, RenderOnce, SharedString, Window, div, prelude::*,
};
use zcv_theme::color;

use crate::{Button, ButtonSize, MICRO_INSET, MICRO_RADIUS, Surface};

type SelectHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

struct SegmentOption {
    id: ElementId,
    label: SharedString,
    selected: bool,
    on_select: SelectHandler,
}

/// 分段单选控件。
#[derive(IntoElement)]
pub struct SegmentedControl {
    disabled: bool,
    options: Vec<SegmentOption>,
}

impl Default for SegmentedControl {
    fn default() -> Self {
        Self::new()
    }
}

impl SegmentedControl {
    pub fn new() -> Self {
        Self {
            disabled: false,
            options: Vec::new(),
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 添加一个分段选项。
    pub fn option(
        mut self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        selected: bool,
        on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.options.push(SegmentOption {
            id: id.into(),
            label: label.into(),
            selected,
            on_select: Rc::new(on_select),
        });
        self
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *color::current(cx);
        let disabled = self.disabled;
        Surface::inline(cx)
            .control_box()
            .flex()
            .flex_none()
            .items_center()
            .gap(MICRO_INSET)
            .children(self.options.into_iter().map(|option| {
                let on_select = option.on_select;
                div()
                    .rounded(MICRO_RADIUS)
                    .when(option.selected, |el| el.bg(colors.element_selected))
                    .child(
                        Button::text(option.id, option.label, ButtonSize::Compact)
                            .micro_radius()
                            .selected(option.selected)
                            .disabled(disabled)
                            .keyboard_focusable()
                            .on_click(move |event, window, cx| on_select(event, window, cx)),
                    )
            }))
    }
}
