//! 工作区默认内容：空工作区入口、无法预览的文件及状态提示共用同一呈现与操作边界。

use std::path::{Path, PathBuf};

use gpui::{
    Action, App, Div, ElementId, Entity, IntoElement, RenderOnce, SharedString, Stateful,
    ViewElement, Window, div, prelude::*,
};
use zcv_actions::{
    AddDirectoryToProject, DeployProjectFind, FocusQuickAccess, OpenLocalDirectory, OpenLocalFile,
    OpenSettings,
};
use zcv_keymap::display_shortcut;
use zcv_theme::{color, radius, scale, typography};
use zcv_ui::{
    Button, ButtonSize, ButtonStyle, Divider, Shortcut, SvgIcon, Text, TextSize, TextTone,
};

use crate::{Workspace, recent_projects::valid_project_paths, typography_for_window};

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
                DefaultPageKind::UnsupportedFile(path) => content
                    .debug_selector(|| "unsupported-file-content".into())
                    .gap(scale::S8)
                    .map(|content| {
                        let name = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string());
                        if path.is_file() {
                            content
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(scale::S2)
                                        .child(
                                            Text::styled(
                                                TextSize::Base,
                                                TextTone::Primary,
                                                window,
                                                cx,
                                            )
                                            .child(name),
                                        )
                                        .child(
                                            Text::sm_muted(window, cx)
                                                .child("暂不支持在编辑器中预览此文件"),
                                        ),
                                )
                                .child(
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
                            content.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap(scale::S2)
                                    .child(
                                        Text::styled(TextSize::Base, TextTone::Primary, window, cx)
                                            .child(name),
                                    )
                                    .child(
                                        Text::sm_muted(window, cx)
                                            .child("文件已删除，无法用本机默认应用打开"),
                                    ),
                            )
                        }
                    }),
                DefaultPageKind::Message(message) => content.child(message),
            })
    }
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
        .child(action_entry(
            "open-file",
            "icons/file.svg",
            "打开本地文件",
            OpenLocalFile,
            cx,
        ))
        .child(action_entry(
            "open-directory",
            "icons/folder_open.svg",
            "打开本地目录",
            OpenLocalDirectory,
            cx,
        ))
        .child(action_entry(
            "add-directory-to-project",
            "icons/plus.svg",
            "添加目录到项目",
            AddDirectoryToProject,
            cx,
        ))
        .child(div().py(scale::S4).child(Divider::horizontal_subtle(cx)))
        .child(action_entry(
            "quick-access",
            "icons/command.svg",
            "快速访问",
            FocusQuickAccess,
            cx,
        ))
        .child(action_entry(
            "project-find",
            "icons/magnifying_glass.svg",
            "在项目中查找",
            DeployProjectFind,
            cx,
        ))
        .child(action_entry(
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
                .map(|path| compact_path(path))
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

fn home_list_row(id: impl Into<ElementId>, selector: String, cx: &App) -> Stateful<Div> {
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
    home_list_row(
        ("default-page-recent-project", ix),
        format!("default-page-recent-project-{ix}"),
        cx,
    )
    .on_click(move |_, window, cx| {
        if let Some(open_project) = workspace.read(cx).project_opener() {
            open_project(
                paths.clone(),
                window
                    .window_handle()
                    .downcast::<Workspace>()
                    .expect("首页必须属于工作区窗口"),
                cx,
            )
            .detach();
        }
    })
    .child(
        div()
            .flex()
            .items_center()
            .gap(scale::S6)
            .min_w_0()
            .child(SvgIcon::new("icons/folder.svg"))
            .child(div().min_w_0().truncate().child(label)),
    )
    .child(
        Text::sm_muted(window, cx)
            .min_w_0()
            .truncate()
            .child(path_text),
    )
}

fn compact_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        if let Ok(rest) = path.strip_prefix(&home) {
            return format!("~/{}", rest.display());
        }
    }
    path.display().to_string()
}

fn action_entry(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    action: impl Action + Clone + 'static,
    cx: &App,
) -> impl IntoElement {
    let shortcut = display_shortcut(&action, cx);
    home_list_row(
        SharedString::from(format!("default-page-entry-{id}")),
        format!("default-page-entry-{id}"),
        cx,
    )
    .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
    .child(
        div()
            .flex()
            .items_center()
            .gap(scale::S6)
            .min_w_0()
            .child(SvgIcon::new(icon))
            .child(div().min_w_0().truncate().child(label)),
    )
    .when_some(shortcut, |row, shortcut| {
        row.child(Shortcut::new(shortcut).debug_selector(format!("default-page-shortcut-{id}")))
    })
}

#[cfg(test)]
#[path = "tests/default_page_tests.rs"]
mod tests;
