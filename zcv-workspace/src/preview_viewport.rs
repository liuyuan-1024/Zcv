//! 画布内容的缩放、居中与二维滚动，状态由具体视图持有。

use std::{cell::Cell, panic::Location, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Rgba, ScrollHandle, Size, Style, Window, div, point, prelude::*,
    relative, size,
};

/// 预览视口的宿主配置。
///
/// 视口拥有滚动状态，调用方只提供焦点、语义标识和背景等展示配置。
pub struct PreviewViewportOptions {
    focus: FocusHandle,
    key_context: &'static str,
    scroll_id: &'static str,
    background: Rgba,
}

impl PreviewViewportOptions {
    pub fn new(
        focus: &FocusHandle,
        key_context: &'static str,
        scroll_id: &'static str,
        background: Rgba,
    ) -> Self {
        Self {
            focus: focus.clone(),
            key_context,
            scroll_id,
            background,
        }
    }
}

/// 预览视口：统一处理非文本预览的内容缩放、适应窗口、居中与滚动。
///
/// 视口不拥有预览内容；格式 crate 只提供内容的逻辑尺寸和构造闭包。
/// 工作区内容缩放由视口读取并应用到构造闭包收到的显示尺寸中，格式 crate 不需要直接读取排版状态。
/// 滚动状态属于具体预览 Item，由该 Item 持有一个视口实例。
pub struct PreviewViewport {
    scroll_handle: ScrollHandle,
    centered_layout_scale: Rc<Cell<Option<f32>>>,
    centered_viewport: Rc<Cell<Option<Size<Pixels>>>>,
    center_after_layout: Rc<Cell<bool>>,
}

impl Default for PreviewViewport {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewViewport {
    pub fn new() -> Self {
        Self {
            scroll_handle: ScrollHandle::new(),
            centered_layout_scale: Rc::new(Cell::new(None)),
            centered_viewport: Rc::new(Cell::new(None)),
            center_after_layout: Rc::new(Cell::new(true)),
        }
    }

    /// 返回当前工作区生效的内容缩放。
    ///
    /// 仅供格式实现需要按缩放比例准备资源时使用；最终显示尺寸仍由 [`Self::render`] 统一计算。
    pub fn content_scale(window: &Window, cx: &App) -> f32 {
        crate::typography_for_window(window, cx).content_scale(cx)
    }

    /// 内容尺寸或资源变化后请求重新居中。
    pub fn invalidate_centering(&mut self) {
        self.center_after_layout.set(true);
    }

    /// 渲染一个统一的双向滚动预览视口。
    ///
    /// `content_size` 是未应用工作区内容缩放前的逻辑尺寸。
    /// 容器会先按当前视口计算适应窗口比例，再应用工作区内容缩放，并把最终显示尺寸传给 `content`。
    /// 这样每个格式实现都必须通过这个容器展示内容，不会遗漏内容缩放、适应窗口或居中滚动。
    pub fn render(
        &mut self,
        content_size: Option<Size<Pixels>>,
        content: impl FnOnce(Option<Size<Pixels>>) -> AnyElement + 'static,
        options: PreviewViewportOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let content_scale = content_size
            .map(|_| Self::content_scale(window, cx))
            .unwrap_or(1.);
        PreviewViewportElement {
            content_size,
            content: Some(Box::new(content)),
            content_scale,
            options,
            scroll_handle: self.scroll_handle.clone(),
            centered_layout_scale: self.centered_layout_scale.clone(),
            centered_viewport: self.centered_viewport.clone(),
            center_after_layout: self.center_after_layout.clone(),
        }
        .into_any_element()
    }
}

type PreviewContent = Box<dyn FnOnce(Option<Size<Pixels>>) -> AnyElement>;

struct PreviewViewportElement {
    content_size: Option<Size<Pixels>>,
    content: Option<PreviewContent>,
    content_scale: f32,
    options: PreviewViewportOptions,
    scroll_handle: ScrollHandle,
    centered_layout_scale: Rc<Cell<Option<f32>>>,
    centered_viewport: Rc<Cell<Option<Size<Pixels>>>>,
    center_after_layout: Rc<Cell<bool>>,
}

impl IntoElement for PreviewViewportElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for PreviewViewportElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (
            window.request_layout(
                Style {
                    size: size(relative(1.).into(), relative(1.).into()),
                    ..Default::default()
                },
                [],
                cx,
            ),
            (),
        )
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let content_size = self.content_size;
        let display_size = content_size.map(|content_size| {
            let fit_scale = fit_scale(bounds.size, content_size);
            Size {
                width: content_size.width * (fit_scale * self.content_scale),
                height: content_size.height * (fit_scale * self.content_scale),
            }
        });
        let content = (self.content.take()?)(display_size);
        let layout_scale = self.content_scale.max(1.);
        let viewport_changed = self.centered_viewport.get() != Some(bounds.size);
        let scale_changed = self.centered_layout_scale.get() != Some(layout_scale);
        if viewport_changed || scale_changed {
            self.centered_viewport.set(Some(bounds.size));
            self.centered_layout_scale.set(Some(layout_scale));
            self.center_after_layout.set(true);
        }
        if self.center_after_layout.get() && content_size.is_some() {
            center_scroll_handle_for_viewport(&self.scroll_handle, bounds.size, layout_scale);
            self.center_after_layout.set(false);
        }

        let mut scaled_content = div()
            .min_w_full()
            .min_h_full()
            .flex()
            .items_center()
            .justify_center()
            .child(content);
        scaled_content.style().size.width = Some(relative(layout_scale).into());
        scaled_content.style().size.height = Some(relative(layout_scale).into());

        let mut scroll = div()
            .id(self.options.scroll_id)
            .track_focus(&self.options.focus)
            .key_context(self.options.key_context)
            .tab_index(0)
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll_handle)
            .bg(self.options.background)
            .child(scaled_content);
        scroll.style().allow_concurrent_scroll = Some(true);
        scroll.style().restrict_scroll_to_axis = Some(false);
        let mut element = scroll.into_any_element();
        element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
        Some(element)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(element) = prepaint {
            element.paint(window, cx);
        }
    }
}

fn fit_scale(viewport: Size<Pixels>, content_size: Size<Pixels>) -> f32 {
    let width = f32::from(content_size.width);
    let height = f32::from(content_size.height);
    if width <= 0.
        || height <= 0.
        || f32::from(viewport.width) <= 0.
        || f32::from(viewport.height) <= 0.
    {
        return 1.;
    }
    let scale_x = f32::from(viewport.width) / width;
    let scale_y = f32::from(viewport.height) / height;
    scale_x.min(scale_y).min(1.)
}

fn center_scroll_handle_for_viewport(
    scroll_handle: &ScrollHandle,
    viewport: Size<Pixels>,
    layout_scale: f32,
) {
    if f32::from(viewport.height) <= 0. || f32::from(viewport.width) <= 0. {
        return;
    }

    scroll_handle.set_offset(point(
        centered_scroll_offset(viewport.width, layout_scale),
        centered_scroll_offset(viewport.height, layout_scale),
    ));
}

fn centered_scroll_offset(viewport: Pixels, layout_scale: f32) -> Pixels {
    viewport * -((layout_scale - 1.).max(0.) / 2.)
}

#[cfg(test)]
#[path = "test/preview_viewport_tests.rs"]
mod tests;
