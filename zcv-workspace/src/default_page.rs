//! 工作区默认内容：空工作区入口、无法预览的文件及状态提示共用同一呈现与操作边界。

use std::path::PathBuf;

use gpui::{
    Action, App, IntoElement, RenderOnce, SharedString, ViewElement, Window, div, prelude::*,
};
use zcv_actions::{
    DeployProjectSearch, FocusCommands, FocusQuickAccess, OpenLocalDirectory, OpenLocalFile,
    OpenSettings,
};
use zcv_keymap::display_shortcut;
use zcv_theme::{color, radius, scale, typography};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Shortcut};

use crate::typography_for_window;

const SHORTCUT_LIST_WIDTH: gpui::DefiniteLength = scale::structural(240.0);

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
                    .gap(scale::S12)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(scale::S6)
                            .child(
                                Button::text("default-page-open-directory", "打开本地目录")
                                    .size(ButtonSize::Loose)
                                    .style(ButtonStyle::Solid)
                                    .shortcut(display_shortcut(&OpenLocalDirectory, cx))
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(OpenLocalDirectory), cx)
                                    }),
                            )
                            .child(
                                Button::text("default-page-open-file", "打开本地文件")
                                    .size(ButtonSize::Loose)
                                    .style(ButtonStyle::Solid)
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(OpenLocalFile), cx)
                                    }),
                            ),
                    )
                    .child(empty_shortcut_entries(cx)),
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

fn empty_shortcut_entries(cx: &App) -> impl IntoElement {
    div()
        .w(SHORTCUT_LIST_WIDTH)
        .flex()
        .flex_col()
        .gap(scale::S2)
        .child(shortcut_entry(
            "quick-access",
            "快速打开",
            FocusQuickAccess,
            cx,
        ))
        .child(shortcut_entry("commands", "命令面板", FocusCommands, cx))
        .child(shortcut_entry(
            "project-search",
            "搜索项目",
            DeployProjectSearch,
            cx,
        ))
        .child(shortcut_entry("settings", "打开设置", OpenSettings, cx))
}

fn shortcut_entry(
    id: &'static str,
    label: &'static str,
    action: impl Action + Clone + 'static,
    cx: &App,
) -> impl IntoElement {
    let hover_bg = color::current(cx).element_highlight;
    let shortcut = display_shortcut(&action, cx);
    let mut row = div()
        .id(SharedString::from(format!("default-page-entry-{id}")))
        .debug_selector(move || format!("default-page-entry-{id}"))
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(scale::S12)
        .px(scale::S8)
        .py(scale::S4)
        .rounded(radius::R4)
        .cursor_pointer()
        .hover(move |style| style.bg(hover_bg))
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
        .child(label);
    if let Some(shortcut) = shortcut {
        row = row
            .child(Shortcut::new(shortcut).debug_selector(format!("default-page-shortcut-{id}")));
    }
    row
}

#[cfg(test)]
#[path = "tests/default_page_tests.rs"]
mod tests;
