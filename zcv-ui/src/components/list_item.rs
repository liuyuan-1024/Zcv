//! `ListItem` —— 通用列表项组件。
//!
//! 列表行的选中样式和内容布局。

use gpui::{
    AnyElement, App, CursorStyle, Div, ElementId, IntoElement, RenderOnce, Stateful, Window, div,
    prelude::*,
};
use zcv_theme::{color, scale};

use crate::{INNER_RADIUS, Text, TextSize, TextTone, row_height};

/// 行内光标：禁用行显示禁用光标，其余行提示可点击。
fn cursor_for_state(disabled: bool) -> CursorStyle {
    if disabled {
        CursorStyle::OperationNotAllowed
    } else {
        CursorStyle::PointingHand
    }
}

/// 通用列表项。
#[derive(IntoElement)]
pub struct ListItem {
    id: ElementId,
    disabled: bool,
    selected: bool,
    start_slot: Option<AnyElement>,
    child: Option<AnyElement>,
    subtitle: Option<AnyElement>,
    end_slot: Option<AnyElement>,
}

impl ListItem {
    /// 自行布局内容的常规交互行（默认带 L1 同心圆角 `INNER_RADIUS`）。
    /// 菜单与选择器由键盘和指针共同维护选中项，使用 `new` 渲染。
    pub fn interactive(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
        Self::interactive_row(id, selected, cx).rounded(INNER_RADIUS)
    }

    /// 贴边铺满宽度的表格行（无圆角），用于提交历史表等整行列表。
    pub fn table_row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
        Self::interactive_row(id, selected, cx)
    }

    fn interactive_row(id: impl Into<ElementId>, selected: bool, cx: &App) -> Stateful<Div> {
        apply_interactive_row_state(div().id(id).flex().items_center(), selected, true, cx)
    }

    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            disabled: false,
            selected: false,
            start_slot: None,
            child: None,
            subtitle: None,
            end_slot: None,
        }
    }

    /// 禁用时显示禁用光标并置灰文本。
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 首部插槽。
    pub fn start_slot(mut self, slot: impl IntoElement) -> Self {
        self.start_slot = Some(slot.into_any_element());
        self
    }

    /// 由所在列表决定当前项，并据此绘制行高亮。
    pub fn toggle_state(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 主内容。
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.child = Some(child.into_any_element());
        self
    }

    /// 次行内容（主内容下方，灰色小字）。
    pub fn subtitle(mut self, subtitle: impl IntoElement) -> Self {
        self.subtitle = Some(subtitle.into_any_element());
        self
    }

    /// 尾部插槽。
    pub fn end_slot(mut self, slot: impl IntoElement) -> Self {
        self.end_slot = Some(slot.into_any_element());
        self
    }
}

impl RenderOnce for ListItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *color::current(cx);
        let disabled = self.disabled;
        let has_subtitle = self.subtitle.is_some();
        let mut row = div()
            .id(self.id)
            .w_full()
            .min_h(row_height(window, cx))
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(scale::S6)
            .px(scale::S6)
            .py(if has_subtitle { scale::S4 } else { scale::S2 })
            .text_color(if disabled {
                colors.text_disabled
            } else if self.selected {
                colors.text
            } else {
                colors.text_muted
            })
            .when(!disabled && !self.selected, |row| {
                row.hover(move |style| style.text_color(colors.text))
            })
            .rounded(INNER_RADIUS)
            .cursor(cursor_for_state(disabled))
            // test cfg 下注册 debug bounds，供行高断言使用。
            .debug_selector(|| "list-item".into());
        if self.selected {
            row = row.bg(colors.element_selected);
        }

        // 首部插槽
        if let Some(slot) = self.start_slot {
            row = row.child(slot);
        }

        // 主内容（含次行时两行排列）。文本允许自动换行，行高由内容决定。
        if let Some(child) = self.child {
            let mut content = div().flex_1().min_w_0().child(child);
            if let Some(subtitle) = self.subtitle {
                let tone = if disabled {
                    TextTone::Disabled
                } else {
                    TextTone::Muted
                };
                content =
                    content.child(Text::styled(TextSize::Sm, tone, window, cx).child(subtitle));
            }
            row = row.child(content);
        }

        // 尾部插槽
        if let Some(slot) = self.end_slot {
            row = row.child(slot);
        }

        row.into_any_element()
    }
}

/// 为列表行与树行统一施加选中、悬停与（可选）按下背景及文字色交互样式。
pub(crate) fn apply_interactive_row_state(
    row: Stateful<Div>,
    selected: bool,
    with_active: bool,
    cx: &App,
) -> Stateful<Div> {
    let colors = *color::current(cx);
    row.cursor_pointer().when_else(
        selected,
        |row| row.bg(colors.element_selected).text_color(colors.text),
        |row| {
            row.text_color(colors.text_muted)
                .hover(move |style| style.bg(colors.element_hover).text_color(colors.text))
                .when(with_active, |row| {
                    row.active(move |style| style.bg(colors.element_active).text_color(colors.text))
                })
        },
    )
}

#[cfg(test)]
#[path = "tests/list_item_tests.rs"]
mod tests;
