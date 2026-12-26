//! 工作区各文件视图共用的路径解析、系统文件管理器操作与路径上下文菜单原语。
//!
//! 本模块不拥有菜单或选择状态；部署时机、浮层生命周期与错误提示策略由各调用方控制。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use gpui::{Action, App, ClipboardItem};
use zcv_actions::{CopyPath, CopyRelativePath};
use zcv_project::Project;
use zcv_ui::{ContextMenu, ContextMenuEntry};

use crate::Workspace;

/// 经项目上下文或显示元数据解析后的文件路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedFilePath {
    pub absolute: PathBuf,
    pub relative: Option<PathBuf>,
}

impl ResolvedFilePath {
    /// 基于项目 worktree 解析绝对路径与可选的项目相对路径。
    ///
    /// 单根项目的根本身没有有效相对路径（`relative` 为 `None`）；
    /// 多根项目前置消歧后的根标签（根本身返回根标签）；
    /// 项目外的绝对路径返回 `relative: None`。
    pub fn from_project(path: &Path, project: &Project) -> Option<Self> {
        if let Some(display_path) = project.display_path_for_path(path) {
            let relative_path = display_path.relative().as_path();
            let absolute = display_path.root().full_path.as_path().join(relative_path);
            let relative = display_path.project_relative_path(project.has_multiple_roots());
            return Some(Self { absolute, relative });
        }
        path.is_absolute().then(|| Self {
            absolute: path.to_path_buf(),
            relative: None,
        })
    }

    /// 由已知的源路径和显示路径构造解析结果（供组合文档文件头等不持有 `Project` 的视图使用）。
    pub fn from_parts(path: &Path, display_path: &Path) -> Option<Self> {
        if path.as_os_str().is_empty() {
            return None;
        }
        let relative = (display_path.is_relative() && !display_path.as_os_str().is_empty())
            .then(|| display_path.to_path_buf());
        Some(Self {
            absolute: path.to_path_buf(),
            relative,
        })
    }
}

/// 将路径文本写入系统剪贴板。
pub fn copy_path_to_clipboard(path: &Path, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(
        path.to_string_lossy().into_owned(),
    ));
}

/// 目录直接打开，文件定位并选中；具体系统调用交给 GPUI。
/// GPUI 不返回系统打开结果，此结果只覆盖目标检查与请求提交前的失败。
pub fn open_in_file_manager(path: &Path, cx: &App) -> Result<()> {
    let metadata = path
        .metadata()
        .with_context(|| format!("无法访问文件管理器目标：{}", path.display()))?;
    if metadata.is_dir() {
        cx.open_with_system(path);
    } else {
        cx.reveal_path(path);
    }
    Ok(())
}

/// 在系统文件管理器中定位目标；若目标已被删除，则向上回溯到最近存在的父目录。
pub fn reveal_existing_in_file_manager(path: &Path, cx: &App) -> Result<()> {
    let mut target = path.to_path_buf();
    while !target.exists() {
        let Some(parent) = target.parent() else {
            bail!("定位文件失败：没有可访问的父目录");
        };
        target = parent.to_path_buf();
    }
    open_in_file_manager(&target, cx)
}

/// 构造带快捷键尾注的 action 菜单项；action 无键位绑定时省略尾注。
pub fn shortcut_menu_entry(
    label: &str,
    action: impl Action + Clone + 'static,
    cx: &App,
) -> ContextMenuEntry {
    let shortcut = zcv_keymap::display_shortcut(&action, cx);
    let entry = ContextMenuEntry::action(label, Box::new(action));
    match shortcut {
        Some(shortcut) => entry.end_slot_text(shortcut),
        None => entry,
    }
}

/// 构造带快捷键尾注但由自定义回调执行的菜单项；action 仅用于查询当前键位提示。
pub fn shortcut_label_entry(
    label: &str,
    shortcut_action: &dyn Action,
    cx: &App,
) -> ContextMenuEntry {
    let entry = ContextMenuEntry::new(label);
    match zcv_keymap::display_shortcut(shortcut_action, cx) {
        Some(shortcut) => entry.end_slot_text(shortcut),
        None => entry,
    }
}

const COPY_ABSOLUTE: &str = "复制绝对路径";
const COPY_RELATIVE: &str = "复制相对路径";
const REVEAL: &str = "在系统文件管理器中打开";

fn path_group(
    menu: ContextMenu,
    absolute: ContextMenuEntry,
    relative: ContextMenuEntry,
    reveal: ContextMenuEntry,
) -> ContextMenu {
    menu.entry(absolute)
        .entry(relative)
        .separator()
        .entry(reveal)
}

/// 选择集由焦点所在的面板解析，菜单与键盘走相同的 Action。
pub fn append_selection_path_menu_entries(
    menu: ContextMenu,
    can_copy_relative: bool,
    reveal: impl Action + Clone + 'static,
    cx: &App,
) -> ContextMenu {
    path_group(
        menu,
        shortcut_menu_entry(COPY_ABSOLUTE, CopyPath, cx),
        shortcut_menu_entry(COPY_RELATIVE, CopyRelativePath, cx).disabled(!can_copy_relative),
        shortcut_menu_entry(REVEAL, reveal, cx),
    )
}

/// 向右键菜单追加统一的路径操作分组：
/// 复制绝对路径、复制相对路径、分隔线、在系统文件管理器中打开。
pub fn append_path_menu_entries(
    menu: ContextMenu,
    target: ResolvedFilePath,
    cx: &App,
) -> ContextMenu {
    let absolute_for_copy = target.absolute.clone();
    let absolute_for_reveal = target.absolute;
    let relative = target.relative;
    let relative_disabled = relative.is_none();

    let copy_absolute =
        shortcut_label_entry(COPY_ABSOLUTE, &CopyPath, cx).handler(move |_, _, cx| {
            copy_path_to_clipboard(&absolute_for_copy, cx);
        });

    let copy_relative = shortcut_label_entry(COPY_RELATIVE, &CopyRelativePath, cx)
        .disabled(relative_disabled)
        .handler(move |_, _, cx| {
            if let Some(relative) = relative.as_deref() {
                copy_path_to_clipboard(relative, cx);
            }
        });

    let reveal = ContextMenuEntry::new(REVEAL).handler(move |_, window, cx| {
        if let Err(error) = reveal_existing_in_file_manager(&absolute_for_reveal, cx)
            && !Workspace::show_error_toast_in_window(
                format!("在系统文件管理器中打开失败：{error:#}"),
                window,
                cx,
            )
        {
            log::warn!("event=系统文件管理器打开失败 error={error:#}");
        }
    });

    path_group(menu, copy_absolute, copy_relative, reveal)
}
