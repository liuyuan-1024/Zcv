//! 保存操作与窗口自动保存交互；文件事实和落盘继续由 Project 持有。

use gpui::{App, AsyncApp, Context, Entity, EntityId, Focusable as _, Task, WeakEntity, Window};
use std::{collections::HashSet, mem, time::Duration};
use zcv_actions::Save;
use zcv_project::{FileSaveConflictPolicy, Project, ProjectEvent};
use zcv_settings::{AutosaveSetting, SettingsStore};
use zcv_ui::{ToastAction, ToastKind};

use super::Workspace;
use crate::{ItemHandle, Pane};

/// 保存操作只描述意图，提示与关闭决策由调用方的生命周期拥有者负责。
#[derive(Clone, Copy)]
pub(crate) enum SaveIntent {
    Manual(FileSaveConflictPolicy),
    Automatic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveOutcome {
    Completed,
    NeedsAttention,
}

pub(crate) fn save_item(
    item: &dyn ItemHandle,
    project: Entity<Project>,
    intent: SaveIntent,
    window: &mut Window,
    cx: &mut App,
) -> Task<anyhow::Result<SaveOutcome>> {
    match intent {
        SaveIntent::Automatic => {
            let buffers = item.file_buffers(cx);
            let saved =
                project.update(cx, |project, cx| project.autosave_file_buffers(buffers, cx));
            Task::ready(Ok(if saved {
                SaveOutcome::Completed
            } else {
                SaveOutcome::NeedsAttention
            }))
        }
        SaveIntent::Manual(policy) => {
            let task = if item.can_save(cx) {
                item.save(project, policy, window, cx)
            } else {
                return Task::ready(Err(anyhow::anyhow!(
                    "该标签无法保存：{}",
                    item.tab_content_text(cx)
                )));
            };
            cx.spawn(async move |_| {
                task.await?;
                Ok(SaveOutcome::Completed)
            })
        }
    }
}

impl Workspace {
    pub(super) fn observe_autosave_item(
        &mut self,
        pane: &Entity<Pane>,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = pane.read(cx).tabs().find(|item| item.item_id() == id) else {
            return;
        };
        let focus = item.item_focus_handle(cx);
        let entered = cx.on_focus_in(&focus, window, |workspace, window, cx| {
            workspace.defer_autosave_focus(window, cx);
        });
        let left = cx.on_focus_out(&focus, window, move |workspace, _, window, cx| {
            if SettingsStore::autosave(cx) == AutosaveSetting::OnFocusChange {
                workspace.pending_focus_saves.insert(id);
                workspace.defer_autosave_focus(window, cx);
            }
        });
        self.autosave_focus_subscriptions
            .insert(id, [entered, left]);
    }

    pub(super) fn remove_autosave_item(&mut self, id: EntityId) {
        self.autosave_focus_subscriptions.remove(&id);
        self.pending_focus_saves.remove(&id);
    }

    pub(super) fn defer_autosave_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.flush_autosave_focus(window, cx)
                })
                .ok();
        });
    }

    fn flush_autosave_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        if SettingsStore::autosave(cx) != AutosaveSetting::OnFocusChange {
            self.pending_focus_saves.clear();
            return;
        }
        if self.pending_focus_saves.is_empty() {
            return;
        }
        let panes = self.center.panes();
        let focused_item = window
            .is_window_active()
            .then(|| self.focused_pane_item(window, cx))
            .flatten();
        let any_pane_focused = panes
            .iter()
            .any(|pane| pane.read(cx).focus_handle().is_focused(window));
        let in_dock = [&self.left_dock, &self.right_dock, &self.bottom_dock]
            .iter()
            .any(|dock| dock.read(cx).focus_handle(cx).contains_focused(window, cx));
        if window.is_window_active() && focused_item.is_none() && !any_pane_focused && !in_dock {
            return;
        }
        let mut visited: HashSet<_> = focused_item
            .into_iter()
            .flat_map(|item| item.file_buffers(cx))
            .map(|(source, _)| source.entity_id())
            .collect();
        let blurred_items = mem::take(&mut self.pending_focus_saves);
        let buffers = panes
            .iter()
            .flat_map(|pane| {
                pane.read(cx)
                    .tabs()
                    .filter(|item| blurred_items.contains(&item.item_id()))
                    .flat_map(|item| item.file_buffers(cx))
                    .collect::<Vec<_>>()
            })
            .filter(|(buffer, _)| visited.insert(buffer.entity_id()))
            .collect();
        self.project
            .update(cx, |project, cx| project.autosave_file_buffers(buffers, cx));
    }

    fn focused_pane_item(&self, window: &Window, cx: &App) -> Option<Box<dyn ItemHandle>> {
        self.center.panes().into_iter().find_map(|pane| {
            pane.read(cx)
                .tabs()
                .find(|item| item.item_focus_handle(cx).contains_focused(window, cx))
                .map(|item| item.boxed_clone())
        })
    }

    pub(super) fn autosave_window_activation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.is_window_active() {
            return;
        }
        match SettingsStore::autosave(cx) {
            AutosaveSetting::OnWindowChange => {
                self.project
                    .update(cx, |project, cx| project.autosave_open_buffers(cx));
            }
            AutosaveSetting::OnFocusChange => {
                if let Some(id) = self
                    .focused_pane_item(window, cx)
                    .map(|item| item.item_id())
                {
                    self.pending_focus_saves.insert(id);
                }
                self.flush_autosave_focus(window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn report_autosave_failure(&mut self, event: &ProjectEvent, cx: &mut Context<Self>) {
        let ProjectEvent::AutosaveFailed {
            buffer_id,
            path,
            conflict,
            error,
        } = event
        else {
            return;
        };
        if *conflict {
            let item = self.center.panes().into_iter().find_map(|pane| {
                pane.read(cx)
                    .tabs()
                    .find(|item| item.can_save(cx) && item.conflicted_file_paths(cx).contains(path))
                    .map(|item| item.boxed_clone())
            });
            if let Some(item) = item {
                self.show_save_conflict(item.as_ref(), cx);
                return;
            }
        }
        self.autosave_error_toasts
            .retain(|_, id| self.toast_layer.read(cx).contains(*id));
        if !self.autosave_error_toasts.contains_key(buffer_id) {
            let id = self.show_toast(
                ToastKind::Error,
                format!("自动保存失败：{}：{error}", path.display()),
                vec![],
                Some(Duration::from_secs(8)),
                cx,
            );
            self.autosave_error_toasts.insert(*buffer_id, id);
        }
    }

    pub(super) fn handle_save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.active_pane.clone();
        let Some(item) = pane.read(cx).active_item().map(ItemHandle::boxed_clone) else {
            return;
        };
        if !item.can_save(cx) {
            return;
        }
        if !self.show_save_conflict(item.as_ref(), cx) {
            self.save_item(item, FileSaveConflictPolicy::Reject, window, cx);
        }
    }

    fn show_save_conflict(&mut self, item: &dyn ItemHandle, cx: &mut Context<Self>) -> bool {
        let conflicted_paths = item.conflicted_file_paths(cx);
        if !conflicted_paths.is_empty() {
            if let Some(id) = self.conflict_toasts.get(&item.item_id()).copied()
                && self.toast_layer.read(cx).contains(id)
            {
                return true;
            }
            let message = if conflicted_paths.len() == 1 {
                format!(
                    "文件已在磁盘上改动：{}。覆盖将保存编辑器内容；还原将放弃未保存编辑。",
                    conflicted_paths[0].display()
                )
            } else {
                format!(
                    "有 {} 个文件已在磁盘上改动。覆盖将保存编辑器内容；还原将放弃这些文件的未保存编辑。",
                    conflicted_paths.len()
                )
            };
            let workspace = cx.entity().downgrade();
            let overwrite_item = item.boxed_clone();
            let overwrite = ToastAction::new("覆盖", move |window, cx| {
                if let Some(workspace) = workspace.upgrade() {
                    workspace.update(cx, |workspace, cx| {
                        workspace.save_item(
                            overwrite_item.boxed_clone(),
                            FileSaveConflictPolicy::Overwrite,
                            window,
                            cx,
                        );
                    });
                }
            });
            let workspace = cx.entity().downgrade();
            let restore_item = item.boxed_clone();
            let restore = ToastAction::new("还原", move |window, cx| {
                if let Some(workspace) = workspace.upgrade() {
                    workspace.update(cx, |workspace, cx| {
                        workspace.restore_item(restore_item.boxed_clone(), window, cx);
                    });
                }
            });
            let id = self.show_toast(
                ToastKind::Warning,
                message,
                vec![overwrite, restore],
                None,
                cx,
            );
            self.conflict_toasts.insert(item.item_id(), id);
            return true;
        }
        false
    }

    fn save_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        conflict_policy: FileSaveConflictPolicy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.contains_item(item.item_id(), cx) {
            return;
        }
        let task = save_item(
            item.as_ref(),
            self.project.clone(),
            SaveIntent::Manual(conflict_policy),
            window,
            cx,
        );
        self.report_file_task(task, "保存文件失败", cx);
    }

    fn restore_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.contains_item(item.item_id(), cx) {
            return;
        }
        let task = item.reload_conflicted_files(self.project.clone(), window, cx);
        self.report_file_task(task, "还原文件失败", cx);
    }

    fn contains_item(&self, item_id: EntityId, cx: &App) -> bool {
        self.center
            .panes()
            .into_iter()
            .any(|pane| pane.read(cx).tabs().any(|tab| tab.item_id() == item_id))
    }

    fn report_file_task<T: 'static>(
        &mut self,
        task: Task<anyhow::Result<T>>,
        title: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(move |this: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                if let Err(error) = task.await
                    && let Some(this) = this.upgrade()
                {
                    this.update(&mut cx, |workspace, cx| {
                        workspace.show_toast(
                            ToastKind::Error,
                            format!("{title}：{error:#}"),
                            vec![],
                            Some(Duration::from_secs(5)),
                            cx,
                        );
                    });
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
#[path = "tests/saving_tests.rs"]
mod tests;
