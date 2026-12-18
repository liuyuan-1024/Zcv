//! 画布内容的缩放、居中与二维滚动，状态由具体视图持有。

use std::{cell::Cell, panic::Location, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, ObjectFit, Pixels, RenderImage, Rgba, ScrollHandle, Size, Style, Window,
    div, img, point, prelude::*, relative, size,
};
use zcv_theme::{color, scale};

use crate::TextSize;

/// 画布视口的宿主配置。
///
/// 视口拥有滚动状态，调用方只提供焦点、语义标识和背景等展示配置。
pub struct CanvasViewportOptions {
    focus: FocusHandle,
    key_context: &'static str,
    scroll_id: &'static str,
    background: Rgba,
}

impl CanvasViewportOptions {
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

/// 画布视口：统一处理画布内容的内容缩放、适应窗口、居中与滚动。
///
/// 视口不拥有预览内容；宿主 只提供内容的逻辑尺寸和构造闭包。
/// 内容缩放由宿主显式传入，并应用到构造闭包收到的显示尺寸中。
/// 滚动状态属于具体视图，由该 Item 持有一个视口实例。
pub struct CanvasViewport {
    scroll_handle: ScrollHandle,
    centered_layout_scale: Rc<Cell<Option<f32>>>,
    centered_viewport: Rc<Cell<Option<Size<Pixels>>>>,
    center_after_layout: Rc<Cell<bool>>,
}

impl Default for CanvasViewport {
    fn default() -> Self {
        Self::new()
    }
}

/// 图像预览视口的渲染输入：图片句柄、错误态与缩放参数。
pub struct CanvasImageContent {
    pub image: Option<Arc<RenderImage>>,
    pub error: Option<String>,
    pub error_title: &'static str,
    pub content_size: Option<Size<Pixels>>,
    pub content_scale: f32,
}

impl CanvasViewport {
    pub fn new() -> Self {
        Self {
            scroll_handle: ScrollHandle::new(),
            centered_layout_scale: Rc::new(Cell::new(None)),
            centered_viewport: Rc::new(Cell::new(None)),
            center_after_layout: Rc::new(Cell::new(true)),
        }
    }

    /// 内容尺寸或资源变化后请求重新居中。
    pub fn invalidate_centering(&mut self) {
        self.center_after_layout.set(true);
    }

    /// 渲染栅格/矢量图像或居中错误态：供图片预览与 SVG 预览共享同一缩放与错误排版。
    pub fn render_image_or_error(
        &mut self,
        content: CanvasImageContent,
        options: CanvasViewportOptions,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let colors = color::current(cx);
        let title_color = colors.text;
        let muted_color = colors.text_muted;
        let (detail_size, detail_line) = TextSize::Sm.resolve(window.rem_size(), cx);
        let CanvasImageContent {
            image,
            error,
            error_title,
            content_size,
            content_scale,
        } = content;
        self.render(
            content_size,
            content_scale,
            move |display_size| match (image, error, display_size) {
                (Some(image), _, Some(Size { width, height })) => img(image)
                    .w(width)
                    .h(height)
                    .object_fit(ObjectFit::Contain)
                    .flex_none()
                    .into_any_element(),
                (_, Some(error), _) => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(scale::S4)
                    .p(scale::S16)
                    .text_center()
                    .child(div().text_color(title_color).child(error_title))
                    .child(
                        div()
                            .max_w(scale::structural(360.0))
                            .text_size(detail_size)
                            .line_height(detail_line)
                            .text_color(muted_color)
                            .child(error),
                    )
                    .into_any_element(),
                _ => div().size_full().into_any_element(),
            },
            options,
        )
    }

    /// 渲染一个统一的双向滚动画布视口。
    ///
    /// `content_size` 是未应用内容缩放前的逻辑尺寸。
    /// 容器会先按当前视口计算适应窗口比例，再应用显式内容缩放，并把最终显示尺寸传给 `content`。
    /// 这样宿主都必须通过这个容器展示内容，不会遗漏内容缩放、适应窗口或居中滚动。
    pub fn render(
        &mut self,
        content_size: Option<Size<Pixels>>,
        content_scale: f32,
        content: impl FnOnce(Option<Size<Pixels>>) -> AnyElement + 'static,
        options: CanvasViewportOptions,
    ) -> AnyElement {
        let content_scale = if content_size.is_some() {
            content_scale
        } else {
            1.
        };
        CanvasViewportElement {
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

type CanvasContent = Box<dyn FnOnce(Option<Size<Pixels>>) -> AnyElement>;

struct CanvasViewportElement {
    content_size: Option<Size<Pixels>>,
    content: Option<CanvasContent>,
    content_scale: f32,
    options: CanvasViewportOptions,
    scroll_handle: ScrollHandle,
    centered_layout_scale: Rc<Cell<Option<f32>>>,
    centered_viewport: Rc<Cell<Option<Size<Pixels>>>>,
    center_after_layout: Rc<Cell<bool>>,
}

impl Element for CanvasViewportElement {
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
#[path = "tests/canvas_viewport_tests.rs"]
mod tests;
