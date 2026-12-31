//! 工作区各文件视图共用的路径解析、系统文件管理器操作与路径上下文菜单原语。
//!
//! 本模块不拥有菜单或选择状态；部署时机、浮层生命周期与错误提示策略由各调用方控制。

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use gpui::{App, ClipboardItem, Window};
use zcv_actions::{CopyPath, CopyRelativePath};
use zcv_path::{AbsolutePathBuf, RelativePathBuf};
use zcv_project::Project;
use zcv_ui::{ContextMenu, ContextMenuEntry};

use crate::Workspace;

/// 经项目上下文或显示元数据解析后的文件路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedFilePath {
    pub absolute: AbsolutePathBuf,
    pub relative: Option<String>,
}

impl ResolvedFilePath {
    /// 基于项目 worktree 解析原生绝对路径与可选的项目相对路径文本。
    ///
    /// 单根项目的根本身没有有效相对路径（`relative` 为 `None`）；
    /// 多根项目前置消歧后的根标签（根本身返回根标签）；
    /// 项目外的绝对路径返回 `relative: None`。
    pub(crate) fn from_project(path: &Path, project: &Project) -> Option<Self> {
        if let Some(display_path) = project.display_path_for_path(path) {
            return Some(Self {
                absolute: display_path.full_path(),
                relative: display_path.project_relative_path(project.has_multiple_roots()),
            });
        }
        AbsolutePathBuf::new(path.to_path_buf())
            .ok()
            .map(|absolute| Self {
                absolute,
                relative: None,
            })
    }

    /// 由已知的源路径和显示路径构造解析结果（供组合文档文件头等不持有 `Project` 的视图使用）。
    pub fn from_parts(path: &Path, display_path: &Path) -> Option<Self> {
        let absolute = AbsolutePathBuf::new(path.to_path_buf()).ok()?;
        let relative =
            (display_path.is_relative() && !display_path.as_os_str().is_empty()).then(|| {
                RelativePathBuf::from_path(display_path)
                    .map(|normalized| normalized.as_str().to_owned())
                    .unwrap_or_else(|_| display_path.to_string_lossy().into_owned())
            });
        Some(Self { absolute, relative })
    }
}

/// 将文本写入系统剪贴板。
pub fn copy_text_to_clipboard(text: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
}

/// 将路径文本写入系统剪贴板。
pub fn copy_path_to_clipboard(path: &Path, cx: &mut App) {
    copy_text_to_clipboard(&path.to_string_lossy(), cx);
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

/// 选择集由焦点所在的面板解析，路径复制走共享 Action，文件管理器打开直接回调。
pub fn append_selection_path_menu_entries(
    menu: ContextMenu,
    can_copy_relative: bool,
    on_reveal: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> ContextMenu {
    path_group(
        menu,
        ContextMenuEntry::action(
            zcv_i18n::t(cx, zcv_i18n::key::workspace::COPY_PATH),
            CopyPath,
        ),
        ContextMenuEntry::action(
            zcv_i18n::t(cx, zcv_i18n::key::workspace::COPY_RELATIVE_PATH),
            CopyRelativePath,
        )
        .disabled(!can_copy_relative),
        ContextMenuEntry::new(zcv_i18n::t(
            cx,
            zcv_i18n::key::workspace::REVEAL_IN_FILE_MANAGER,
        ))
        .handler(move |_, window, cx| on_reveal(window, cx)),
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

    let copy_absolute = ContextMenuEntry::action_handler(
        zcv_i18n::t(cx, zcv_i18n::key::workspace::COPY_PATH),
        CopyPath,
        move |_, _, cx| {
            copy_path_to_clipboard(absolute_for_copy.as_path(), cx);
        },
    );

    let copy_relative = ContextMenuEntry::action_handler(
        zcv_i18n::t(cx, zcv_i18n::key::workspace::COPY_RELATIVE_PATH),
        CopyRelativePath,
        move |_, _, cx| {
            if let Some(relative) = relative.as_deref() {
                copy_text_to_clipboard(relative, cx);
            }
        },
    )
    .disabled(relative_disabled);

    let reveal = ContextMenuEntry::new(zcv_i18n::t(
        cx,
        zcv_i18n::key::workspace::REVEAL_IN_FILE_MANAGER,
    ))
    .handler(move |_, window, cx| {
        if let Err(error) = reveal_existing_in_file_manager(absolute_for_reveal.as_path(), cx)
            && !Workspace::show_error_toast_in_window(
                zcv_i18n::fmt::workspace::reveal_in_file_manager_failed(
                    cx,
                    format_args!("{error:#}"),
                ),
                window,
                cx,
            )
        {
            log::warn!("event=系统文件管理器打开失败 error={error:#}");
        }
    });

    path_group(menu, copy_absolute, copy_relative, reveal)
}
