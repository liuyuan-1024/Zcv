//! 行名称编辑态：重命名与新建条目（名称编辑器、确认/取消、错误提示）。

use std::{ops::Range, path::Path};

use gpui::{Context, Window};

use zcv_actions::project_tree;
use zcv_path::AbsolutePathBuf;
use zcv_project::{new_entry_destination, rename_destination};

use super::{ProjectTreePanel, RevealTarget, undo::Change};
use zcv_i18n::{key, t};

#[derive(Clone, Debug)]
pub(super) struct EditState {
    pub(super) operation: EditOperation,
    pub(super) validation_error: Option<String>,
}

impl EditState {
    pub(super) fn matches_row(&self, row: &super::ProjectTreeRow) -> bool {
        match &self.operation {
            EditOperation::Rename { source, is_dir } => {
                !row.is_new && row.path == *source && row.is_dir == *is_dir
            }
            EditOperation::Create { parent, .. } => row.is_new && row.path == *parent,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum EditOperation {
    Rename {
        source: AbsolutePathBuf,
        is_dir: bool,
    },
    Create {
        parent: AbsolutePathBuf,
        is_dir: bool,
    },
}

impl ProjectTreePanel {
    pub(super) fn handle_tree_rename(
        &mut self,
        _: &project_tree::Rename,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_state.is_some() {
            return;
        }
        let row = {
            let state = self.state.borrow();
            state
                .selected_idx()
                .map(|index| state.rows()[index].clone())
        };
        let Some(row) = row else {
            return;
        };

        let selection_end = if row.is_dir {
            row.name.len()
        } else {
            Path::new(&row.name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .map_or(row.name.len(), str::len)
        };
        self.begin_edit(
            EditOperation::Rename {
                source: row.path,
                is_dir: row.is_dir,
            },
            &row.name,
            0..selection_end,
            window,
            cx,
        );
    }

    pub(super) fn handle_tree_new_entry(
        &mut self,
        _: &project_tree::NewEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.begin_create(false, window, cx);
    }

    pub(super) fn begin_create(
        &mut self,
        is_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_state.is_some() {
            return;
        }
        // 父目录：选中目录→自身（折叠时需展开）、文件→其父目录；
        // 无选中回退项目根（空白点击清空后新建仍可用，根行始终可见且已展开）。
        let (parent, needs_expand) = {
            let state = self.state.borrow();
            match state
                .selected_idx()
                .map(|index| state.rows()[index].clone())
            {
                Some(row) if row.is_dir => {
                    let needs_expand = !state.expanded().contains(&row.path);
                    (row.path, needs_expand)
                }
                Some(row) => {
                    let Some(parent) = row.path.parent() else {
                        return;
                    };
                    let parent = AbsolutePathBuf::new(parent.to_path_buf())
                        .expect("新建条目父目录必须是绝对路径");
                    (parent, false)
                }
                // 无选中时回退到主根（首个根）。
                None => match self.roots.first() {
                    Some(root) => (root.clone(), false),
                    None => return,
                },
            }
        };
        if needs_expand {
            self.state.borrow_mut().expand(parent.clone());
        }
        self.begin_edit(
            EditOperation::Create { parent, is_dir },
            "",
            0..0,
            window,
            cx,
        );
        if needs_expand {
            // 展开父目录后重建行模型；完成时再次按显示行定位输入框。
            self.pending_reveal = Some(RevealTarget::NewEntry);
            self.rebuild_rows(cx);
        }
    }

    pub(super) fn begin_edit(
        &mut self,
        operation: EditOperation,
        name: &str,
        selection: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.entry_name_editor.update(cx, |editor, cx| {
            let placeholder = match &operation {
                EditOperation::Rename { .. } => "",
                EditOperation::Create { is_dir: true, .. } => {
                    t(cx, key::project_tree::FOLDER_NAME_PLACEHOLDER)
                }
                EditOperation::Create { is_dir: false, .. } => {
                    t(cx, key::project_tree::FILE_NAME_PLACEHOLDER)
                }
            };
            editor.set_placeholder_text(placeholder, cx);
            editor.set_text(name, cx);
            editor.select_byte_range(selection, cx);
        });
        let reveal_target = match &operation {
            EditOperation::Rename { source, .. } => RevealTarget::Path(source.clone()),
            EditOperation::Create { .. } => RevealTarget::NewEntry,
        };
        self.edit_state = Some(EditState {
            operation,
            validation_error: None,
        });
        self.pending_reveal = Some(reveal_target);
        self.try_scroll_pending_reveal(cx);
        let focus = self.entry_name_editor.read(cx).focus_handle();
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn handle_tree_confirm_edit(
        &mut self,
        _: &project_tree::ConfirmEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit_state) = self.edit_state.clone() else {
            return;
        };
        let name = self.entry_name_editor.read(cx).text(cx);
        match edit_state.operation {
            EditOperation::Rename { source, .. } => {
                let destination = match rename_destination(&source, &name) {
                    Ok(destination) => destination,
                    Err(error) => return self.set_edit_error(error, cx),
                };
                if destination.as_path() == source.as_path() {
                    self.clear_edit_state(cx);
                    if self
                        .entry_name_editor
                        .read(cx)
                        .focus_handle()
                        .is_focused(window)
                    {
                        window.focus(&self.focus, cx);
                    }
                    return;
                }
                if let Err(error) = self.project.update(cx, |project, cx| {
                    project.rename_path(source.as_path(), &destination, cx)
                }) {
                    return self.set_edit_error(error, cx);
                }
                let destination =
                    AbsolutePathBuf::new(destination).expect("重命名目标路径必须是绝对路径");
                self.undo_manager.record([Change::Renamed {
                    from: source,
                    to: destination,
                }]);
            }
            EditOperation::Create { parent, is_dir } => {
                let effective_name = if is_dir && !name.trim().is_empty() && !name.ends_with('/') {
                    format!("{name}/")
                } else {
                    name
                };
                let new_entry = match new_entry_destination(&parent, &effective_name) {
                    Ok(destination) => destination,
                    Err(error) => return self.set_edit_error(error, cx),
                };
                let missing_dirs = self.project.read(cx).missing_parent_dirs(&new_entry.path);
                if let Err(error) = self.project.update(cx, |project, cx| {
                    project.create_path(&new_entry.path, new_entry.is_dir, cx)
                }) {
                    return self.set_edit_error(error, cx);
                }
                let created_path = AbsolutePathBuf::new(new_entry.path.clone())
                    .expect("新建条目路径必须是绝对路径");
                let mut changes: Vec<Change> =
                    missing_dirs.into_iter().map(Change::DirCreated).collect();
                changes.push(Change::Created(created_path.clone()));
                self.undo_manager.record(changes);
                let mut state = self.state.borrow_mut();
                let mut ancestor = new_entry.path.parent();
                while let Some(directory) = ancestor.filter(|path| path.starts_with(&parent)) {
                    state.expand(
                        AbsolutePathBuf::new(directory.to_path_buf())
                            .expect("新建条目祖先目录必须是绝对路径"),
                    );
                    if directory == parent.as_path() {
                        break;
                    }
                    ancestor = directory.parent();
                }
                drop(state);
                self.rebuild_rows(cx);
                self.state.borrow_mut().move_cursor(created_path);
                if !new_entry.is_dir {
                    self.clear_edit_state(cx);
                    self.open_path(
                        new_entry.path,
                        zcv_workspace::OpenOptions {
                            focus: true,
                            transient: false,
                        },
                        window,
                        cx,
                    );
                    return;
                }
            }
        }
        self.clear_edit_state(cx);
        if self
            .entry_name_editor
            .read(cx)
            .focus_handle()
            .is_focused(window)
        {
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn handle_tree_cancel_edit(
        &mut self,
        _: &project_tree::CancelEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edit_state.is_some() {
            let input_focused = self
                .entry_name_editor
                .read(cx)
                .focus_handle()
                .is_focused(window);
            self.clear_edit_state(cx);
            if input_focused {
                window.focus(&self.focus, cx);
            }
        }
    }

    pub(super) fn set_edit_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.report_error(
            zcv_i18n::fmt::project_tree::rename_failed(cx, format_args!("{error:#}")),
            cx,
        );
        if let Some(edit_state) = &mut self.edit_state {
            edit_state.validation_error = Some(error.to_string());
        }
        cx.notify();
    }

    pub(super) fn clear_edit_state(&mut self, cx: &mut Context<Self>) {
        if self.edit_state.take().is_some() {
            if matches!(self.pending_reveal, Some(RevealTarget::NewEntry)) {
                self.pending_reveal = None;
            }
            cx.notify();
        }
    }
}
