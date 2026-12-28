//! 文件内容宿主共用的文件头。路径展示与布局归本组件，操作与状态归调用方。

use std::{path::PathBuf, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, MouseDownEvent, Pixels, Window, div, prelude::*, px,
};
use zcv_theme::{
    color, scale,
    typography::{self, FILE_HEADER_LINES, Typography},
};
use zcv_ui::{BAR_ACTION_GAP, MouseInteraction, Surface, SvgIcon, content_inset, control_inset};

type RightClickHandler = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// 文本组合文档与非文本说明页共享同一个文件头，不依赖 Buffer 或 Editor。
pub(super) struct FileHeader {
    id: ElementId,
    path: PathBuf,
    typography: Typography,
    start_slots: Vec<AnyElement>,
    end_slot: Option<AnyElement>,
    on_right_click: Option<RightClickHandler>,
    elevated: bool,
}

impl FileHeader {
    pub(super) fn new(
        id: impl Into<ElementId>,
        path: impl Into<PathBuf>,
        typography: Typography,
    ) -> Self {
        Self {
            id: id.into(),
            path: path.into(),
            typography,
            start_slots: Vec::new(),
            end_slot: None,
            on_right_click: None,
            elevated: false,
        }
    }

    /// 吸顶悬浮态：为文件头卡片叠加轻量阴影，使滚动内容可从四周留白自然流过。
    pub(super) fn elevated(mut self, elevated: bool) -> Self {
        self.elevated = elevated;
        self
    }

    pub(super) fn start_slot(mut self, slot: impl IntoElement) -> Self {
        self.start_slots.push(slot.into_any_element());
        self
    }

    pub(super) fn end_slot(mut self, slot: impl IntoElement) -> Self {
        self.end_slot = Some(slot.into_any_element());
        self
    }

    pub(super) fn on_right_click(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_right_click = Some(Rc::new(handler));
        self
    }

    /// 跟随窗口 UI 字号；仅在极端 UI 缩放超出固定 `FILE_HEADER_LINES` 外框时按可用高度保底。
    fn effective_rem_size(&self, window: &Window, cx: &App) -> Pixels {
        let ui_size = window.rem_size();
        let header_height = self.typography.content_line() * FILE_HEADER_LINES as f32;
        let line_ratio =
            (f32::from(typography::ui_line_at(ui_size, cx)) / f32::from(ui_size).max(1.0)).max(1.0);
        let max_rem = ((header_height - px(8.0)) / (line_ratio + 0.45)).max(px(8.0));
        ui_size.min(max_rem)
    }
}

fn with_rem_size<R>(window: &mut Window, rem_size: Pixels, f: impl FnOnce(&mut Window) -> R) -> R {
    let previous = window.rem_size();
    window.set_rem_size(rem_size);
    let result = f(window);
    window.set_rem_size(previous);
    result
}

impl Element for FileHeader {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // 跟随窗口 UI 字号；极端缩放时保底，确保内嵌按钮、图标和复选框不溢出 FILE_HEADER_LINES 外框。
        let rem_size = self.effective_rem_size(window, cx);
        with_rem_size(window, rem_size, |window| {
            let mut element = self.render_inner(window, cx).into_any_element();
            let layout_id = element.request_layout(window, cx);
            (layout_id, element)
        })
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        element: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let rem_size = self.effective_rem_size(window, cx);
        with_rem_size(window, rem_size, |window| {
            element.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        element: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let rem_size = self.effective_rem_size(window, cx);
        with_rem_size(window, rem_size, |window| {
            element.paint(window, cx);
        });
    }
}

impl FileHeader {
    fn render_inner(&mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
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
                content_inset(window, cx)
            }
        };
        let start_slots = std::mem::take(&mut self.start_slots);
        let end_slot = self.end_slot.take();
        let on_right_click = self.on_right_click.take();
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
        let rem_size = window.rem_size();
        let ui_line = typography::ui_line_at(rem_size, cx);
        let slot_height = self.typography.content_line() * FILE_HEADER_LINES as f32;
        let surface = if self.elevated {
            Surface::tooltip(cx)
        } else {
            Surface::inline(cx)
        };
        div()
            .debug_selector(|| "file-header".into())
            .w_full()
            .h(slot_height)
            .flex_shrink_0()
            .px(BAR_ACTION_GAP)
            .py(scale::S2)
            .cursor_default()
            .font(typography::ui_font())
            .text_size(rem_size)
            .line_height(ui_line)
            .child(
                surface
                    .bg(colors.canvas_secondary)
                    .control_shell()
                    .id(self.id.clone())
                    .debug_selector(move || path_selector.clone())
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(scale::S6)
                    .pl(edge_inset(!start_slots.is_empty()))
                    .pr(edge_inset(end_slot.is_some()))
                    .when_some(on_right_click, |header, handler| {
                        header.on_context_press(move |event, window, cx| {
                            handler(event, window, cx);
                        })
                    })
                    .children(start_slots)
                    .child(path_element)
                    .children(end_slot),
            )
    }
}

#[cfg(test)]
#[path = "tests/file_header_tests.rs"]
mod tests;
