//! 树行的折叠控件；展开状态由所在面板提供。
//!
//! 构建在 [`Clickable`] 之上：外层使用紧凑热区提供点击容错与下层遮蔽，内层折叠图标保持 `window.rem_size()`，与树形图标体系对齐。

use gpui::{App, ElementId, IntoElement, RenderOnce, Role, ViewElement, Window, prelude::*};
use zcv_theme::color;

use crate::{Clickable, SvgIcon, TooltipSpec};

pub struct TreeDisclosure {
    base: Clickable,
    expanded: bool,
}

impl TreeDisclosure {
    pub fn new(
        id: impl Into<ElementId>,
        expanded: bool,
        on_toggle: impl Fn(&mut App) + 'static,
    ) -> Self {
        Self {
            base: Clickable::new(id).on_click(move |_, _, cx| on_toggle(cx)),
            expanded,
        }
    }
}

impl IntoElement for TreeDisclosure {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for TreeDisclosure {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (label, icon) = if self.expanded {
            ("折叠", "icons/chevron_down.svg")
        } else {
            ("展开", "icons/chevron_right.svg")
        };
        let colors = *color::current(cx);

        self.base
            .tooltip(TooltipSpec::from_lines([label]))
            .render_compact_target(window, cx)
            .role(Role::Button)
            .aria_label(label)
            .aria_expanded(self.expanded)
            .child(SvgIcon::new(icon).color(colors.icon_muted))
    }
}
