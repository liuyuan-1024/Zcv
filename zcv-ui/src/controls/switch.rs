use gpui::{App, ElementId, Window, div, prelude::*};
use zcv_theme::{color, radius, scale};

use crate::Clickable;

use super::clickable::keyboard_focus;

const SWITCH_HIT_GROUP: &str = "switch-hit-target";

/// 用于即时生效的布尔设置，通过滑块位置和主题色显示开关状态。
///
/// 支持鼠标点击，以及聚焦后的空格和 Enter 操作。
/// 当前状态由调用方持有，状态变更或保存成功后由调用方传入新的值重新渲染。
#[derive(IntoElement)]
pub struct Switch {
    base: Clickable,
    checked: bool,
}

impl Switch {
    /// 创建开关。为每个开关提供在所在作用域内唯一的 `id`。
    ///
    /// 用户激活开关时，`on_change` 收到 `checked` 的反值。
    pub fn new(
        id: impl Into<ElementId>,
        checked: bool,
        on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            base: Clickable::new(id)
                .padding(scale::S2)
                .occlude(true)
                .without_hover_fill()
                .on_click(move |_, window, cx| on_change(!checked, window, cx)),
            checked,
        }
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *color::current(cx);
        let (track, border, hover_track, hover_border, thumb) = if self.checked {
            (
                colors.accent,
                colors.accent,
                colors.accent_hover,
                colors.accent_hover,
                colors.text_on_accent,
            )
        } else {
            (
                colors.element_background,
                colors.border,
                colors.element_background,
                colors.icon_muted,
                colors.icon_muted,
            )
        };

        let switch_id = self.base.id();
        keyboard_focus(
            switch_id,
            self.base.render_root(cx).rounded(radius::FULL),
            colors.border_focused,
            window,
            cx,
        )
        .group(SWITCH_HIT_GROUP)
        .child(
            div()
                .debug_selector(|| "switch-track".into())
                .flex()
                .items_center()
                .when(self.checked, |track| track.justify_end())
                .w(scale::S32)
                .h(scale::structural(18.0))
                .px(scale::S2)
                .rounded(radius::FULL)
                .border_1()
                .border_color(border)
                .bg(track)
                .group_hover(SWITCH_HIT_GROUP, move |style| {
                    style.bg(hover_track).border_color(hover_border)
                })
                .child(div().size(scale::S12).rounded(radius::FULL).bg(thumb)),
        )
    }
}

#[cfg(test)]
#[path = "tests/switch_tests.rs"]
mod tests;
