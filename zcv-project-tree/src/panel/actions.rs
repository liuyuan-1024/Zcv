//! 项目树键盘导航与行操作动作：选中移动、展开/折叠、删除。行级鼠标交互见 render.rs。

use gpui::{Context, Task, Window};
use std::collections::HashSet;

use zcv_actions::{
    Redo, TreeCollapse, TreeExpand, TreeOpenInFileManager, TreeRemoveFromProject, TreeSelectNext,
    TreeSelectNextExtend, TreeSelectPrev, TreeSelectPrevExtend, TreeTrash, Undo,
};

use super::{ProjectTreePanel, ProjectTreeRow, undo::Change};

impl ProjectTreePanel {
    pub(super) fn handle_tree_open_in_file_manager(
        &mut self,
        _: &TreeOpenInFileManager,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.state.borrow().selected().cloned() else {
            return;
        };
        if let Err(error) = zcv_workspace::open_in_file_manager(path.as_path(), cx) {
            self.report_error(format!("在系统文件管理器中打开失败：{error:#}"), cx);
        }
    }

    pub(super) fn handle_tree_select_prev(
        &mut self,
        _: &TreeSelectPrev,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.borrow_mut().select_up();
        self.scroll_to_selection(cx);
        window.refresh();
    }

    pub(super) fn handle_tree_select_next(
        &mut self,
        _: &TreeSelectNext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.borrow_mut().select_down();
        self.scroll_to_selection(cx);
        window.refresh();
    }

    pub(super) fn handle_tree_select_prev_extend(
        &mut self,
        _: &TreeSelectPrevExtend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.borrow_mut().extend_up() {
            self.scroll_to_selection(cx);
            window.refresh();
        }
    }

    pub(super) fn handle_tree_select_next_extend(
        &mut self,
        _: &TreeSelectNextExtend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.borrow_mut().extend_down() {
            self.scroll_to_selection(cx);
            window.refresh();
        }
    }

    pub(super) fn handle_tree_collapse(
        &mut self,
        _: &TreeCollapse,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rebuild = self.state.borrow_mut().collapse_selection();
        if rebuild {
            self.rebuild_rows(cx);
        }
        self.scroll_to_selection(cx);
        window.refresh();
    }

    pub(super) fn handle_tree_expand(
        &mut self,
        _: &TreeExpand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rebuild = self.state.borrow_mut().expand_selection();
        if rebuild {
            self.rebuild_rows(cx);
        }
        self.scroll_to_selection(cx);
        window.refresh();
    }

    /// 把选中根行对应的目录从项目移除（文件保留在磁盘上）。
    ///
    /// 入口只在根行菜单开放；移除后由 Project 事件驱动面板同步根集合。
    pub(super) fn handle_tree_remove_from_project(
        &mut self,
        _: &TreeRemoveFromProject,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            self.report_error(format!("从项目移除失败：{error:#}"), cx);
        }
    }

    pub(super) fn handle_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.edit_state.is_some() || self.conflict.is_some() || self.active_transfer.is_some() {
            return;
        }
        if let Err(error) = self.undo_manager.undo() {
            self.report_error(format!("项目树撤销失败：{error:#}"), cx);
        }
    }

    pub(super) fn handle_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.edit_state.is_some() || self.conflict.is_some() || self.active_transfer.is_some() {
            return;
        }
        if let Err(error) = self.undo_manager.redo() {
            self.report_error(format!("项目树重做失败：{error:#}"), cx);
        }
    }

    pub(super) fn handle_tree_trash(
        &mut self,
        _: &TreeTrash,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = self.trash_selected(cx);
        cx.spawn(async move |this, cx| {
            if let Err(error) = task.await {
                let _ = this.update(cx, |tree, cx| {
                    tree.report_error(format!("项目树删除失败：{error:#}"), cx)
                });
            }
        })
        .detach();
    }

    pub(super) fn trash_selected(&mut self, cx: &mut Context<Self>) -> Task<anyhow::Result<()>> {
        if self.roots.is_empty() {
            return Task::ready(Ok(()));
        }
        let targets = self.sanitized_selection();
        if targets.is_empty() {
            return Task::ready(Ok(()));
        }
        let neighbor_path = {
            let state = self.state.borrow();
            let target_set: HashSet<_> = targets.iter().collect();
            let first_index = state
                .rows()
                .iter()
                .position(|row| target_set.contains(&row.path));
            first_index.and_then(|index| {
                let survivors: Vec<&ProjectTreeRow> = state
                    .rows()
                    .iter()
                    .filter(|row| !target_set.contains(&row.path))
                    .collect();
                survivors
                    .get(index)
                    .or_else(|| survivors.last())
                    .map(|row| row.path.clone())
            })
        };
        let tasks = targets
            .iter()
            .map(|path| {
                self.project
                    .update(cx, |project, cx| project.trash_path(path.as_path(), cx))
            })
            .collect::<Vec<_>>();
        if let Some(neighbor) = neighbor_path {
            self.state.borrow_mut().move_cursor(neighbor);
        }
        self.rebuild_rows(cx);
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
