//! 最近项目功能：列表界面、共享本地打开动作与持久化。

use std::path::{Path, PathBuf};

use gpui::{Action, App, Window};
use zcv_actions::{AddDirectoryToProject, OpenLocalDirectory, OpenLocalFile};
use zcv_keymap::display_shortcut;

use crate::{ProjectOpener, Workspace};

mod storage;
mod view;

pub(crate) use storage::{
    ProjectEntry, load_recent_projects, replace_recent_project, valid_project_paths,
};
pub use storage::{add_to_recent, most_recent_valid_project, remove_from_recent};
pub use view::RecentProjects;

/// 本地文件/目录打开入口的静态元数据（供默认页与最近项目浮层共享单一数据源）。
#[derive(Clone, Copy)]
pub(crate) struct LocalActionSpec {
    pub(crate) id: &'static str,
    pub(crate) default_page_id: &'static str,
    pub(crate) footer_selector: &'static str,
    pub(crate) label: &'static str,
    pub(crate) icon: &'static str,
}

/// 本地打开操作：最近项目浮层底栏与默认首页共用同一套顺序、文案、图标与动作派发。
#[derive(Clone, Copy)]
pub(crate) enum LocalAction {
    OpenFile,
    OpenDirectory,
    AddDirectory,
}

impl LocalAction {
    pub(crate) const ALL: [Self; 3] = [Self::OpenFile, Self::OpenDirectory, Self::AddDirectory];

    pub(crate) const fn spec(self) -> LocalActionSpec {
        match self {
            Self::OpenFile => LocalActionSpec {
                id: "open-local-file",
                default_page_id: "open-file",
                footer_selector: "open-local-file-footer",
                label: "打开本地文件",
                icon: "icons/file.svg",
            },
            Self::OpenDirectory => LocalActionSpec {
                id: "open-local-directory",
                default_page_id: "open-directory",
                footer_selector: "open-local-directory-footer",
                label: "打开本地目录",
                icon: "icons/folder_open.svg",
            },
            Self::AddDirectory => LocalActionSpec {
                id: "add-directory-to-project",
                default_page_id: "add-directory-to-project",
                footer_selector: "add-directory-to-project-footer",
                label: "添加目录到项目",
                icon: "icons/plus.svg",
            },
        }
    }

    pub(crate) fn shortcut(self, cx: &App) -> Option<String> {
        match self {
            Self::OpenFile => display_shortcut(&OpenLocalFile, cx),
            Self::OpenDirectory => display_shortcut(&OpenLocalDirectory, cx),
            Self::AddDirectory => display_shortcut(&AddDirectoryToProject, cx),
        }
    }

    pub(crate) fn footer_shortcut(self, cx: &App) -> Option<String> {
        matches!(self, Self::OpenDirectory)
            .then(|| self.shortcut(cx))
            .flatten()
    }

    pub(crate) fn dispatch(self, window: &mut Window, cx: &mut App) {
        let action: Box<dyn Action> = match self {
            Self::OpenFile => OpenLocalFile.boxed_clone(),
            Self::OpenDirectory => OpenLocalDirectory.boxed_clone(),
            Self::AddDirectory => AddDirectoryToProject.boxed_clone(),
        };
        window.dispatch_action(action, cx);
    }
}

/// 在当前工作区窗口中通过项目打开器切换项目。
pub(crate) fn open_project_with(
    opener: &ProjectOpener,
    paths: Vec<PathBuf>,
    window: &Window,
    cx: &mut App,
) {
    opener(
        paths,
        window
            .window_handle()
            .downcast::<Workspace>()
            .expect("项目入口必须属于工作区窗口"),
        cx,
    )
    .detach();
}

/// 将用户家目录前缀缩写为 `~`，兼容 Unix `HOME` 与 Windows `USERPROFILE`。
pub(crate) fn compact_home_path(path: &Path) -> String {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(home) = home {
        let home = PathBuf::from(home);
        if let Ok(rest) = path.strip_prefix(&home) {
            return if rest.as_os_str().is_empty() {
                "~".to_owned()
            } else {
                format!("~/{}", rest.display())
            };
        }
    }
    path.display().to_string()
}
