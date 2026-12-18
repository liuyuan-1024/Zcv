//! 工作区默认内容：空工作区入口、无法预览的文件及状态提示共用同一呈现与操作边界。

use std::path::{Path, PathBuf};

use gpui::{
    Action, AnyElement, App, Div, ElementId, Entity, IntoElement, RenderOnce, SharedString,
    Stateful, ViewElement, Window, div, prelude::*,
};
use zcv_actions::{DeployProjectFind, FocusQuickAccess, OpenSettings};
use zcv_keymap::display_shortcut;
use zcv_theme::{color, radius, scale, typography};
use zcv_ui::{
    Button, ButtonSize, ButtonStyle, Divider, Shortcut, SvgIcon, Text, TextSize, TextTone,
};

use crate::{
    Workspace,
    recent_projects::{LocalAction, compact_home_path, valid_project_paths},
    typography_for_window,
};

const EMPTY_LIST_WIDTH: gpui::DefiniteLength = scale::structural(340.0);
const MAX_RECENT_PROJECTS: usize = 5;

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
                    .child(empty_home_list(window, cx)),
                DefaultPageKind::UnsupportedFile(path) => {
                    render_unsupported_file(content, path, window, cx)
                }
                DefaultPageKind::Message(message) => content.child(message),
            })
    }
}

fn render_unsupported_file(content: Div, path: PathBuf, window: &Window, cx: &App) -> Div {
    let exists = path.is_file();
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let detail = if exists {
        "暂不支持在编辑器中预览此文件"
    } else {
        "文件已删除，无法用本机默认应用打开"
    };
    content
        .debug_selector(|| "unsupported-file-content".into())
        .gap(scale::S8)
        .child(centered_notice(name, detail, window, cx))
        .when(exists, |content| {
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
        })
}

fn centered_notice(title: String, detail: &'static str, window: &Window, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(scale::S2)
        .child(Text::styled(TextSize::Base, TextTone::Primary, window, cx).child(title))
        .child(Text::sm_muted(window, cx).child(detail))
}

fn empty_home_list(window: &Window, cx: &App) -> impl IntoElement {
    let recent = recent_project_entries(window, cx);
    let has_recent = recent.is_some();

    div()
        .w(EMPTY_LIST_WIDTH)
        .max_w_full()
        .flex()
        .flex_col()
        .gap(scale::S2)
        .children(recent)
        .when(has_recent, |list| {
            list.child(div().py(scale::S4).child(Divider::horizontal_subtle(cx)))
        })
        .children(LocalAction::ALL.map(|action| local_action_row(action, cx)))
        .child(div().py(scale::S4).child(Divider::horizontal_subtle(cx)))
        .child(action_row(
            "quick-access",
            "icons/command.svg",
            "快速访问",
            FocusQuickAccess,
            cx,
        ))
        .child(action_row(
            "project-find",
            "icons/magnifying_glass.svg",
            "在项目中查找",
            DeployProjectFind,
            cx,
        ))
        .child(action_row(
            "settings",
            "icons/settings.svg",
            "打开设置",
            OpenSettings,
            cx,
        ))
}

fn recent_project_entries(window: &Window, cx: &App) -> Option<impl IntoElement> {
    let workspace = window.root::<Workspace>().flatten()?;
    let current_roots: Vec<PathBuf> = workspace
        .read(cx)
        .project()
        .read(cx)
        .roots()
        .map(Path::to_path_buf)
        .collect();
    let entries: Vec<(String, String, Vec<PathBuf>)> = workspace
        .read(cx)
        .recent_projects()
        .iter()
        .filter_map(|entry| {
            let paths = valid_project_paths(entry)?;
            if !current_roots.is_empty() && paths == current_roots {
                return None;
            }
            let display_path = paths
                .first()
                .map(|path| compact_home_path(path))
                .unwrap_or_default();
            Some((entry.label(), display_path, paths))
        })
        .take(MAX_RECENT_PROJECTS)
        .collect();

    if entries.is_empty() {
        return None;
    }

    Some(
        div()
            .debug_selector(|| "default-page-recent-projects".into())
            .w_full()
            .flex()
            .flex_col()
            .gap(scale::S2)
            .child(
                div()
                    .px(scale::S8)
                    .pb(scale::S2)
                    .child(Text::sm_muted(window, cx).child("最近项目")),
            )
            .children(
                entries
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (label, path_text, paths))| {
                        recent_project_row(
                            ix,
                            label,
                            path_text,
                            paths,
                            workspace.clone(),
                            window,
                            cx,
                        )
                    }),
            ),
    )
}

fn home_row(
    id: impl Into<ElementId>,
    selector: String,
    icon: &'static str,
    label: impl Into<SharedString>,
    trailing: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    let colors = *color::current(cx);
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(scale::S8)
        .px(scale::S8)
        .py(scale::S4)
        .rounded(radius::R4)
        .cursor_pointer()
        .hover(move |style| style.bg(colors.element_hover).text_color(colors.text))
        .active(move |style| style.bg(colors.element_active).text_color(colors.text))
        .child(
            div()
                .flex()
                .items_center()
                .gap(scale::S6)
                .min_w_0()
                .child(SvgIcon::new(icon))
                .child(div().min_w_0().truncate().child(label.into())),
        )
        .children(trailing)
}

fn recent_project_row(
    ix: usize,
    label: String,
    path_text: String,
    paths: Vec<PathBuf>,
    workspace: Entity<Workspace>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let trailing = Text::sm_muted(window, cx)
        .min_w_0()
        .truncate()
        .child(path_text)
        .into_any_element();
    home_row(
        ("default-page-recent-project", ix),
        format!("default-page-recent-project-{ix}"),
        "icons/folder.svg",
        label,
        Some(trailing),
        cx,
    )
    .on_click(move |_, window, cx| {
        Workspace::open_project_paths(&workspace, paths.clone(), window, cx);
    })
}

fn local_action_row(action: LocalAction, cx: &App) -> impl IntoElement {
    let spec = action.spec();
    let id = spec.default_page_id;
    let trailing = action.shortcut(cx).map(|shortcut| {
        Shortcut::new(shortcut)
            .debug_selector(format!("default-page-shortcut-{id}"))
            .into_any_element()
    });
    home_row(
        SharedString::from(format!("default-page-entry-{id}")),
        format!("default-page-entry-{id}"),
        spec.icon,
        spec.label,
        trailing,
        cx,
    )
    .on_click(move |_, window, cx| action.dispatch(window, cx))
}

fn action_row(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    action: impl Action + Clone + 'static,
    cx: &App,
) -> impl IntoElement {
    let trailing = display_shortcut(&action, cx).map(|shortcut| {
        Shortcut::new(shortcut)
            .debug_selector(format!("default-page-shortcut-{id}"))
            .into_any_element()
    });
    home_row(
        SharedString::from(format!("default-page-entry-{id}")),
        format!("default-page-entry-{id}"),
        icon,
        label,
        trailing,
        cx,
    )
    .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

#[cfg(test)]
#[path = "tests/default_page_tests.rs"]
mod tests;
