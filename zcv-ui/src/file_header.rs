//! 文件内容宿主共用的文件头。路径展示与布局归本组件，操作与状态归调用方。

use std::{path::PathBuf, rc::Rc};

use gpui::{
    AnyElement, App, ElementId, IntoElement, MouseButton, MouseDownEvent, RenderOnce, ViewElement,
    Window, div, prelude::*,
};
use zcv_theme::{
    color, radius, scale,
    typography::{self, FILE_HEADER_LINES, Typography},
};

use crate::{SvgIcon, content_inset, control_inset};

type RightClickHandler = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// 文本组合文档与非文本说明页共享同一个文件头，不依赖 Buffer 或 Editor。
pub struct FileHeader {
    id: ElementId,
    path: PathBuf,
    typography: Typography,
    start_slots: Vec<AnyElement>,
    end_slot: Option<AnyElement>,
    on_right_click: Option<RightClickHandler>,
}

impl FileHeader {
    pub fn new(id: impl Into<ElementId>, path: impl Into<PathBuf>, typography: Typography) -> Self {
        Self {
            id: id.into(),
            path: path.into(),
            typography,
            start_slots: Vec::new(),
            end_slot: None,
            on_right_click: None,
        }
    }

    pub fn start_slot(mut self, slot: impl IntoElement) -> Self {
        self.start_slots.push(slot.into_any_element());
        self
    }

    pub fn end_slot(mut self, slot: impl IntoElement) -> Self {
        self.end_slot = Some(slot.into_any_element());
        self
    }

    pub fn on_right_click(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_right_click = Some(Rc::new(handler));
        self
    }
}

impl IntoElement for FileHeader {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for FileHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *color::current(cx);
        let filename = self
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string());
        let parent = self
            .path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(|parent| format!(" {}/", parent.display()));
        let path_selector = format!("file-header-{}", self.path.display());
        let edge_inset = |has_control: bool| {
            if has_control {
                control_inset(window, cx)
            } else {
                content_inset(window)
            }
        };
        let path_element = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(scale::S4)
            .child(SvgIcon::new("icons/file.svg"))
            .child(
                div()
                    .text_color(colors.text)
                    .whitespace_nowrap()
                    .child(filename),
            )
            .when_some(parent, |path, parent| {
                path.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(colors.text_muted)
                        .child(parent),
                )
            });
        div()
            .debug_selector(|| "file-header".into())
            .w_full()
            .h(self.typography.content_line() * FILE_HEADER_LINES as f32)
            .flex_shrink_0()
            .p(scale::S2)
            .cursor_default()
            .font(typography::content_font())
            .text_size(self.typography.content_size())
            .line_height(self.typography.content_line())
            .child(
                div()
                    .id(self.id)
                    .debug_selector(move || path_selector.clone())
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(scale::S6)
                    .pl(edge_inset(!self.start_slots.is_empty()))
                    .pr(edge_inset(self.end_slot.is_some()))
                    .rounded(radius::R4)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.editor_subheader_background)
                    .when_some(self.on_right_click, |header, handler| {
                        header.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            handler(event, window, cx);
                        })
                    })
                    .children(self.start_slots)
                    .child(path_element)
                    .children(self.end_slot),
            )
    }
}
