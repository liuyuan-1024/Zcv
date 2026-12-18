//! Tab —— 标签页 UI 组件。
//!
//! 纯视觉组件，不依赖业务类型。
//! 通过 builder 设置图标、关闭按钮、选中状态，调用方通过 [`InteractiveElement`] 方法挂载事件（点击、拖拽等）。

use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    Rgba, Stateful, StatefulInteractiveElement, ViewElement, Window, div, prelude::*,
};
use zcv_theme::{color, scale};

use crate::{bar_height, content_inset, control_inset};

/// 标签页组件。
pub struct Tab {
    div: Stateful<Div>,
    selected: bool,
    italic: bool,
    active_background: Option<Rgba>,
    start_slot: Option<AnyElement>,
    end_slot: Option<AnyElement>,
    children: Vec<AnyElement>,
}

impl Tab {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            div: div().id(id),
            selected: false,
            italic: false,
            active_background: None,
            start_slot: None,
            end_slot: None,
            children: Vec::new(),
        }
    }

    /// 设置选中状态。
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 覆盖选中态背景色，使活动标签与所属容器表面（如停靠面板）无缝衔接。
    pub fn active_background(mut self, background: Rgba) -> Self {
        self.active_background = Some(background);
        self
    }

    /// 设置标签正文是否使用斜体；起止槽位中的图标不受影响。
    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }

    /// 起始槽位（文件图标）。
    pub fn start_slot(mut self, element: impl IntoElement) -> Self {
        self.start_slot = Some(element.into_any_element());
        self
    }

    /// 结束槽位（关闭按钮 / 脏指示器）。
    pub fn end_slot(mut self, element: impl IntoElement) -> Self {
        self.end_slot = Some(element.into_any_element());
        self
    }
}

impl IntoElement for Tab {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl InteractiveElement for Tab {
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.div.interactivity()
    }
}

impl StatefulInteractiveElement for Tab {}

impl ParentElement for Tab {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements)
    }
}

impl RenderOnce for Tab {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *color::current(cx);
        let text_color = if self.selected {
            colors.text
        } else {
            colors.text_muted
        };
        let bg = if self.selected {
            self.active_background
                .unwrap_or(colors.tab_active_background)
        } else {
            gpui::rgba(0)
        };
        let hover_bg = colors.element_hover;

        let left_inset = content_inset(window);
        let right_inset = if self.end_slot.is_some() {
            control_inset(window, cx)
        } else {
            left_inset
        };
        let tab = self
            .div
            .flex()
            .flex_row()
            .items_center()
            .gap(scale::S6)
            .pl(left_inset)
            .pr(right_inset)
            .h(bar_height(window, cx))
            .cursor_pointer()
            .text_color(text_color)
            .bg(bg)
            .when(!self.selected, |tab| {
                tab.hover(move |style| style.bg(hover_bg))
            })
            .border_color(colors.border)
            .border_r_1()
            .children(self.start_slot);
        let tab = if self.italic {
            tab.child(
                div()
                    .text_color(text_color)
                    .italic()
                    .children(self.children),
            )
        } else {
            // 普通标签保持原来的直接子元素结构，避免新增容器改变文字颜色继承。
            tab.children(self.children)
        };
        tab.children(self.end_slot)
    }
}
