//! 工作区默认内容：空工作区入口、无法预览的文件及状态提示共用同一呈现与操作边界。

use std::path::PathBuf;

use gpui::{App, IntoElement, RenderOnce, SharedString, ViewElement, Window, div, prelude::*};
use zcv_actions::{OpenLocalDirectory, OpenLocalFile};
use zcv_theme::{color, scale, typography};
use zcv_ui::{Button, ButtonSize, ButtonStyle};

use crate::typography_for_window;

#[derive(Clone, Debug, PartialEq, Eq)]
enum DefaultPageKind {
    Empty,
    UnsupportedFile(PathBuf),
    Message(SharedString),
}

/// 只描述默认页面，不创建 Item、Editor 或 Buffer；宿主决定所在标签和文件条目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultPage {
    kind: DefaultPageKind,
}

impl DefaultPage {
    pub fn empty() -> Self {
        Self {
            kind: DefaultPageKind::Empty,
        }
    }
    pub fn unsupported_file(path: impl Into<PathBuf>) -> Self {
        Self {
            kind: DefaultPageKind::UnsupportedFile(path.into()),
        }
    }
    /// 文件身份变化时只重绑资源，默认页面的情况和文案保持原义。
    pub fn with_file_path(&self, path: PathBuf) -> Self {
        match &self.kind {
            DefaultPageKind::UnsupportedFile(_) => Self::unsupported_file(path),
            DefaultPageKind::Empty | DefaultPageKind::Message(_) => self.clone(),
        }
    }

    pub fn message(message: impl Into<SharedString>) -> Self {
        Self {
            kind: DefaultPageKind::Message(message.into()),
        }
    }
}

impl IntoElement for DefaultPage {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for DefaultPage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let typography = typography_for_window(window, cx);
        div()
            .debug_selector(|| "default-page".into())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(scale::S4)
            .p(scale::S6)
            .font(typography::ui_font())
            .text_size(typography.ui_size())
            .line_height(typography.ui_line())
            .text_color(color::current(cx).text_muted)
            .map(|content| match self.kind {
                DefaultPageKind::Empty => content
                    .debug_selector(|| "default-page-empty".into())
                    .child("Zcv")
                    .child(
                        Button::text("default-page-open-file", "打开本地文件")
                            .size(ButtonSize::Loose)
                            .style(ButtonStyle::Solid)
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(OpenLocalFile), cx)
                            }),
                    )
                    .child(
                        Button::text("default-page-open-directory", "打开本地目录")
                            .size(ButtonSize::Loose)
                            .style(ButtonStyle::Solid)
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(OpenLocalDirectory), cx)
                            }),
                    ),
                DefaultPageKind::UnsupportedFile(path) => content
                    .debug_selector(|| "unsupported-file-content".into())
                    .map(|content| {
                        if path.is_file() {
                            content.child(
                                Button::icon_text(
                                    "open-with-system",
                                    "icons/arrow_up_right.svg",
                                    "使用本机默认应用打开",
                                )
                                .size(ButtonSize::Loose)
                                .style(ButtonStyle::Solid)
                                .on_click(move |_, _, cx| cx.open_with_system(&path)),
                            )
                        } else {
                            content.child("文件已删除，无法用本机默认应用打开")
                        }
                    }),
                DefaultPageKind::Message(message) => content.child(message),
            })
    }
}
