//! SVG 预览视图：把源码 Item 的 MultiBuffer 内容栅格化为图像展示。
//!
//! 标签元数据（标题、路径、脏状态等）全部转发给源码 Item；
//! [`PreviewItem::source_item`] 让预览编排能在预览与源码之间切换而不依赖具体视图类型。

use std::path::PathBuf;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ObjectFit, Render,
    SharedString, Styled, StyledImage, Subscription, Task, Window, div, img, prelude::*, size,
};
use zcv_multi_buffer::MultiBuffer;
use zcv_project::Project;
use zcv_theme::{color, scale};
use zcv_ui::{CanvasViewport, CanvasViewportOptions, TextSize};
use zcv_workspace::{
    Item, ItemEvent, ItemHandle, PreviewDocument, PreviewItem, PreviewItemHandle,
    SerializedPaneItem,
};

use crate::renderer::{RasterizedSvg, SVG_PREVIEW_MIN_DISPLAY_EDGE, rasterize_svg};

enum SvgPreviewState {
    Loading,
    Ready(RasterizedSvg),
    Error(String),
}

pub(crate) struct SvgPreviewView {
    /// 源码 Item（通常是编辑器），渲染数据源与标签元数据都转发给它。
    source_item: Box<dyn ItemHandle>,
    multi_buffer: Entity<MultiBuffer>,
    focus: FocusHandle,
    state: SvgPreviewState,
    requested_scale: Option<f32>,
    viewport: CanvasViewport,
    render_generation: u64,
    render_task: Option<Task<()>>,
    _document_subscription: Subscription,
    _item_subscription: Subscription,
}

impl SvgPreviewView {
    pub(crate) fn new(document: PreviewDocument, cx: &mut Context<Self>) -> Self {
        let PreviewDocument {
            source_item,
            multi_buffer,
            ..
        } = document;
        let document_subscription = cx.observe(&multi_buffer, |view, _, cx| {
            view.rerender_if_scaled(cx);
        });
        // 源码文件位置变化时重新栅格化；资源目录每次从源码路径实时派生。
        let item_subscription = zcv_workspace::subscribe_to_preview_source(
            source_item.as_ref(),
            cx,
            |view: &mut Self, event, cx| {
                if matches!(event, ItemEvent::PathChanged) {
                    view.rerender_if_scaled(cx);
                }
            },
        );
        Self {
            source_item,
            multi_buffer,
            focus: cx.focus_handle(),
            state: SvgPreviewState::Loading,
            requested_scale: None,
            viewport: CanvasViewport::new(),
            render_generation: 0,
            render_task: None,
            _document_subscription: document_subscription,
            _item_subscription: item_subscription,
        }
    }

    fn rerender_if_scaled(&mut self, cx: &mut Context<Self>) {
        if let Some(content_scale) = self.requested_scale {
            self.start_render(content_scale, cx);
        } else {
            cx.notify();
        }
    }

    fn resources_dir(&self, cx: &App) -> Option<PathBuf> {
        self.source_item
            .item_path(cx)
            .and_then(|path| path.parent().map(PathBuf::from))
    }

    fn start_render(&mut self, content_scale: f32, cx: &mut Context<Self>) {
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        // SVG 光栅化需要整份文档文本；这是只读边界，不进入编辑/显示热路径。
        let bytes = snapshot.text_bytes();
        let version = snapshot.version();
        let resources_dir = self.resources_dir(cx);
        let raster_scale = svg_raster_scale(content_scale);
        self.render_generation = self.render_generation.wrapping_add(1);
        let generation = self.render_generation;
        self.requested_scale = Some(content_scale);
        if !matches!(&self.state, SvgPreviewState::Ready(_)) {
            self.state = SvgPreviewState::Loading;
        }

        let render_task =
            cx.background_spawn(async move { rasterize_svg(&bytes, resources_dir, raster_scale) });
        self.render_task = Some(cx.spawn(async move |this, cx| {
            let rendered = render_task.await;
            let _ = this.update(cx, |view, cx| {
                if view.render_generation != generation
                    || view
                        .multi_buffer
                        .update(cx, |buffer, cx| buffer.snapshot(cx).version())
                        != version
                {
                    return;
                }
                view.render_task = None;
                view.state = match rendered {
                    Ok(rendered) => {
                        view.viewport.invalidate_centering();
                        SvgPreviewState::Ready(rendered)
                    }
                    Err(error) => SvgPreviewState::Error(error),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl EventEmitter<ItemEvent> for SvgPreviewView {}

impl Focusable for SvgPreviewView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SvgPreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content_scale = zcv_workspace::typography_for_window(window, cx).content_scale(cx);
        if self.requested_scale != Some(content_scale) {
            self.start_render(content_scale, cx);
        }
        let (content_size, image, error) = match &self.state {
            SvgPreviewState::Loading => (None, None, None),
            SvgPreviewState::Ready(rendered) => {
                let image_size = rendered.image.size(0).to_pixels(window.scale_factor());
                let display_scale = svg_display_scale(image_size, rendered.raster_scale);
                (
                    Some(size(
                        image_size.width * display_scale,
                        image_size.height * display_scale,
                    )),
                    Some(rendered.image.clone()),
                    None,
                )
            }
            SvgPreviewState::Error(error) => (None, None, Some(error.clone())),
        };
        let muted_text_color = color::current(cx).text_muted;
        let title_color = color::current(cx).text;
        let (detail_size, detail_line) = TextSize::Sm.resolve(window.rem_size(), cx);
        self.viewport.render(
            content_size,
            content_scale,
            move |display_size| match (image, error, display_size) {
                (Some(image), _, Some(size)) => img(image)
                    .w(size.width)
                    .h(size.height)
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
                    .child(div().text_color(title_color).child("无法渲染 SVG"))
                    .child(
                        div()
                            .max_w(scale::structural(360.0))
                            .text_size(detail_size)
                            .line_height(detail_line)
                            .text_color(muted_text_color)
                            .child(error),
                    )
                    .into_any_element(),
                _ => div().size_full().into_any_element(),
            },
            CanvasViewportOptions::new(
                &self.focus,
                "ImageViewer",
                "svg-preview-scroll-container",
                color::current(cx).editor_background,
            ),
        )
    }
}

fn svg_raster_scale(content_scale: f32) -> f32 {
    content_scale.max(1.)
}

fn svg_display_scale(image_size: gpui::Size<gpui::Pixels>, raster_scale: f32) -> f32 {
    let intrinsic_width = f32::from(image_size.width) / raster_scale;
    let intrinsic_height = f32::from(image_size.height) / raster_scale;
    let intrinsic_longest_edge = intrinsic_width.max(intrinsic_height).max(1.);
    let minimum_size_scale = (SVG_PREVIEW_MIN_DISPLAY_EDGE / intrinsic_longest_edge).max(1.);
    minimum_size_scale / raster_scale
}

impl Item for SvgPreviewView {
    type Event = ItemEvent;

    fn tab_content_text(&self, cx: &App) -> SharedString {
        self.source_item
            .item_path(cx)
            .and_then(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "SVG 预览".to_owned())
            .into()
    }

    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        emit(event.clone());
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        self.source_item
            .item_path(cx)
            .map(SerializedPaneItem::Preview)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.source_item.is_dirty(cx)
    }

    fn item_path(&self, cx: &App) -> Option<PathBuf> {
        self.source_item.item_path(cx)
    }

    fn multi_buffer(&self, _cx: &App) -> Option<Entity<MultiBuffer>> {
        Some(self.multi_buffer.clone())
    }

    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        Some(Box::new(self_handle.clone()))
    }

    fn can_save(&self, cx: &App) -> bool {
        self.source_item.can_save(cx)
    }

    fn conflicted_file_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.source_item.conflicted_file_paths(cx)
    }

    fn save(
        &mut self,
        project: Entity<Project>,
        conflict_policy: zcv_project::FileSaveConflictPolicy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.source_item.save(project, conflict_policy, window, cx)
    }

    fn reload_conflicted_files(
        &mut self,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.source_item
            .reload_conflicted_files(project, window, cx)
    }
}

impl PreviewItem for SvgPreviewView {
    fn source_item(&self, _cx: &App) -> Box<dyn ItemHandle> {
        self.source_item.boxed_clone()
    }
}

#[cfg(test)]
#[path = "tests/view_tests.rs"]
mod tests;
