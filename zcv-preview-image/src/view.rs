//! 栅格图片预览 Item。
//!
//! 图片内容由 `Project` 拥有的 `ImageDocument` 承担；
//! 本视图只订阅文档重载事件并渲染其内容句柄。

use std::path::{Path, PathBuf};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ObjectFit, Render, SharedString,
    Size, Subscription, Window, div, img, prelude::*,
};
use zcv_project::{ImageDocument, ImageDocumentEvent, Project};
use zcv_theme::color;
use zcv_workspace::{
    Item, ItemEvent, PreviewItem, PreviewItemHandle, PreviewViewport, PreviewViewportOptions,
    SerializedPaneItem,
};

pub(crate) struct ImagePreviewView {
    focus: FocusHandle,
    image: Result<Entity<ImageDocument>, (PathBuf, String)>,
    viewport: PreviewViewport,
    _subscription: Option<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImagePreviewEvent {
    PathChanged,
}

impl ImagePreviewView {
    fn path(&self, cx: &App) -> PathBuf {
        match &self.image {
            Ok(image) => image.read(cx).path().to_path_buf(),
            Err((path, _)) => path.clone(),
        }
    }

    pub(crate) fn new(path: PathBuf, project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        let image = project
            .update(cx, |project, cx| project.open_image(&path, cx))
            .map_err(|error| (path, format!("打开图片失败：{error:#}")));
        let subscription = image.as_ref().ok().map(|image| {
            cx.subscribe(image, |_, _, event: &ImageDocumentEvent, cx| {
                if matches!(event, ImageDocumentEvent::FileChanged) {
                    cx.emit(ImagePreviewEvent::PathChanged);
                }
                cx.notify();
            })
        });
        Self {
            focus: cx.focus_handle(),
            image,
            viewport: PreviewViewport::new(),
            _subscription: subscription,
        }
    }
}

impl EventEmitter<ImagePreviewEvent> for ImagePreviewView {}

impl Focusable for ImagePreviewView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ImagePreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted_text_color = color::current(cx).text_muted;
        let (content_size, image, error) = if let Ok(document) = &self.image {
            let document = document.read(cx);
            match (document.image(), document.error()) {
                (Some(image), _) => (
                    Some(image.size(0).to_pixels(window.scale_factor())),
                    Some(image),
                    None,
                ),
                (None, Some(error)) => (None, None, Some(error.to_owned())),
                (None, None) => (None, None, None),
            }
        } else {
            (
                None,
                None,
                self.image.as_ref().err().map(|(_, error)| error.clone()),
            )
        };

        self.viewport.render(
            content_size,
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
                    .gap_2()
                    .text_color(muted_text_color)
                    .child("无法预览图片")
                    .child(error)
                    .into_any_element(),
                _ => div().size_full().into_any_element(),
            },
            PreviewViewportOptions::new(
                &self.focus,
                "ImagePreview",
                "image-preview-scroll-container",
                color::current(cx).editor_background,
            ),
            window,
            cx,
        )
    }
}

impl Item for ImagePreviewView {
    type Event = ImagePreviewEvent;

    fn tab_content_text(&self, cx: &App) -> SharedString {
        self.path(cx)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "图片预览".to_owned())
            .into()
    }

    fn item_path(&self, cx: &App) -> Option<PathBuf> {
        Some(self.path(cx))
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        Some(SerializedPaneItem::StandalonePreview(self.path(cx)))
    }

    fn breadcrumbs(
        &self,
        relative_path: Option<&Path>,
        cx: &App,
    ) -> Option<(Vec<SharedString>, Option<gpui::Font>)> {
        let path = self.path(cx);
        let path = relative_path.unwrap_or(&path);
        Some((
            path.components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned().into())
                .collect(),
            None,
        ))
    }

    fn tab_icon(&self, _cx: &App) -> Option<SharedString> {
        Some("icons/image.svg".into())
    }

    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        match event {
            ImagePreviewEvent::PathChanged => {
                emit(ItemEvent::PathChanged);
                emit(ItemEvent::UpdateTab);
                emit(ItemEvent::UpdateBreadcrumbs);
            }
        }
    }

    fn as_preview_item(
        &self,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn PreviewItemHandle>> {
        Some(Box::new(self_handle.clone()))
    }
}

impl PreviewItem for ImagePreviewView {}

#[cfg(test)]
#[path = "test/view_tests.rs"]
mod tests;
