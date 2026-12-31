//! 项目树键盘导航与行操作动作：选中移动、展开/折叠、删除。行级鼠标交互见 render.rs。

use gpui::{Context, ScrollStrategy, Task, Window};
use std::collections::HashSet;

use zcv_actions::{Redo, Undo, project_tree};

use super::{ProjectTreePanel, undo::Change};

impl ProjectTreePanel {
    pub(super) fn open_selected_in_file_manager(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.state.borrow().selected().cloned() else {
            return;
        };
        if let Err(error) = zcv_workspace::open_in_file_manager(path.as_path(), cx) {
            self.report_error(
                zcv_i18n::fmt::workspace::reveal_in_file_manager_failed(
                    cx,
                    format_args!("{error:#}"),
                ),
                cx,
            );
        }
    }

    pub(super) fn handle_tree_select_prev(
        &mut self,
        _: &project_tree::SelectPrev,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.borrow_mut().select_up();
        self.scroll_to_selection(cx);
        cx.notify();
    }

    pub(super) fn handle_tree_select_next(
        &mut self,
        _: &project_tree::SelectNext,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.borrow_mut().select_down();
        self.scroll_to_selection(cx);
        cx.notify();
    }

    pub(super) fn handle_tree_select_prev_extend(
        &mut self,
        _: &project_tree::SelectPrevExtend,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.borrow_mut().extend_up() {
            self.scroll_to_selection(cx);
            cx.notify();
        }
    }

    pub(super) fn handle_tree_select_next_extend(
        &mut self,
        _: &project_tree::SelectNextExtend,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.borrow_mut().extend_down() {
            self.scroll_to_selection(cx);
            cx.notify();
        }
    }

    pub(super) fn handle_tree_collapse(
        &mut self,
        _: &project_tree::Collapse,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rebuild = self.state.borrow_mut().collapse_selection();
        if rebuild {
            self.rebuild_rows(cx);
        }
        self.scroll_to_selection(cx);
        cx.notify();
    }

    pub(super) fn handle_tree_expand(
        &mut self,
        _: &project_tree::Expand,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rebuild = self.state.borrow_mut().expand_selection();
        if rebuild {
            self.rebuild_rows(cx);
        }
        self.scroll_to_selection(cx);
        cx.notify();
    }

    /// 把选中根行对应的目录从项目移除（文件保留在磁盘上）。
    ///
    /// 入口只在根行菜单开放；移除后由 Project 事件驱动面板同步根集合。
    pub(super) fn remove_selected_root_from_project(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.state.borrow().selected().cloned() else {
            return;
        };
        if !self.roots.contains(&root) {
            return;
        }
        let result = self.project.update(cx, |project, cx| {
            project.remove_worktree(root.as_path(), cx)
        });
        if let Err(error) = result {
            self.report_error(
                zcv_i18n::fmt::project_tree::remove_from_project_failed(
                    cx,
                    format_args!("{error:#}"),
                ),
                cx,
            );
        }
    }

    pub(super) fn handle_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.edit_state.is_some() || self.conflict.is_some() || self.active_transfer.is_some() {
            return;
        }
        if let Err(error) = self.undo_manager.undo() {
            self.report_error(
                zcv_i18n::fmt::project_tree::undo_failed(cx, format_args!("{error:#}")),
                cx,
            );
        }
    }

    pub(super) fn handle_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.edit_state.is_some() || self.conflict.is_some() || self.active_transfer.is_some() {
            return;
        }
        if let Err(error) = self.undo_manager.redo() {
            self.report_error(
                zcv_i18n::fmt::project_tree::redo_failed(cx, format_args!("{error:#}")),
                cx,
            );
        }
    }

    pub(super) fn handle_tree_trash(
        &mut self,
        _: &project_tree::Trash,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = self.trash_selected(cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = task.await {
                let _ = this.update(cx, |tree, cx| {
                    tree.report_error(
                        zcv_i18n::fmt::project_tree::delete_failed(cx, format_args!("{error:#}")),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    pub(super) fn trash_selected(&mut self, cx: &mut Context<Self>) -> Task<anyhow::Result<()>> {
        let targets = self.sanitized_selection();
        if targets.is_empty() {
            return Task::ready(Ok(()));
        }
        let neighbor = {
            let state = self.state.borrow();
            let rows = state.rows();
            let target_set: HashSet<_> = targets.iter().collect();
            state
                .selected_idx()
                .and_then(|cursor| {
                    // 父子同选时，净化后的删除目标只保留最外层目录。
                    let active = &rows[cursor].path;
                    let Some(target) = targets
                        .iter()
                        .find(|path| active.starts_with(path.as_path()))
                    else {
                        // 取消标记后游标仍可停在保留行。
                        return Some(cursor);
                    };
                    let index = (0..=cursor).rev().find(|&i| &rows[i].path == target)?;
                    let depth = rows[index].depth;
                    let retained = |i: usize| !target_set.contains(&rows[i].path);
                    (index + 1..rows.len())
                        .take_while(|&i| rows[i].depth >= depth)
                        .find(|&i| rows[i].depth == depth && retained(i))
                        .or_else(|| {
                            // 向前跳过其他待删同级项和展开的子树，最先遇到的浅层行就是父目录。
                            (0..index)
                                .rev()
                                .find(|&i| rows[i].depth <= depth && retained(i))
                        })
                })
                .map(|index| (index, rows[index].path.clone()))
        };
        let tasks = targets
            .iter()
            .map(|path| {
                self.project
                    .update(cx, |project, cx| project.trash_path(path.as_path(), cx))
            })
            .collect::<Vec<_>>();
        if let Some((index, path)) = neighbor {
            self.state.borrow_mut().select(path);
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        } else if self.state.borrow().rows().is_empty() {
            self.state.borrow_mut().clear_selection();
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut trashed = Vec::new();
            let mut errors = Vec::new();
            for task in tasks {
                let result = match task {
                    Ok(task) => task.await,
                    Err(error) => Err(error),
                };
                match result {
                    Ok(trash_id) => trashed.push(Change::Trashed(trash_id)),
                    Err(error) => errors.push(format!("{error:#}")),
                }
            }
            let _ = this.update(cx, |tree, _| {
                tree.undo_manager.record(trashed);
            });
            anyhow::ensure!(errors.is_empty(), "{}", errors.join("；"));
            Ok(())
        })
    }
}
