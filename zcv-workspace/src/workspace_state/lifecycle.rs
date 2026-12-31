//! 工作区关闭准备：等待恢复、处理未保存内容，再提交窗口与布局状态。

use anyhow::Context as _;
use zcv_ui::ConfirmAnswer;

use super::{
    saving::{SaveIntent, SaveOutcome, format_conflict_detail, item_display_name, save_item},
    *,
};
use zcv_i18n::{fmt, t};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseIntent {
    CloseWindow,
    ReplaceWorkspace,
    Quit,
}

impl CloseIntent {
    fn description(self, cx: &App) -> &'static str {
        let key = match self {
            Self::CloseWindow => zcv_i18n::key::workspace::CLOSE_WINDOW_ACTION,
            Self::ReplaceWorkspace => zcv_i18n::key::workspace::SWITCH_PROJECT_ACTION,
            Self::Quit => zcv_i18n::key::workspace::QUIT_APP_ACTION,
        };
        t(cx, key)
    }
}

impl Workspace {
    /// 准备销毁当前工作区；取消、保存失败及并发关闭请求均不允许销毁。
    pub fn prepare_to_close(
        &mut self,
        intent: CloseIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if self.preparing_to_close {
            return Task::ready(false);
        }
        self.preparing_to_close = true;
        let restoration = match &self.restoration {
            Restoration::Assembling => panic!("工作区装配期间不能请求关闭"),
            Restoration::Running(task) => Some(task.clone()),
            Restoration::Complete { .. } => None,
        };
        cx.spawn_in(window, async move |workspace, cx| {
            if let Some(restoration) = restoration {
                restoration.await;
            }
            let result: anyhow::Result<bool> = async {
                workspace.update(cx, |workspace, cx| {
                    workspace
                        .project
                        .update(cx, |project, cx| project.autosave_open_buffers(cx));
                })?;
                loop {
                    let dirty = workspace.update(cx, |workspace, cx| {
                        let mut seen = HashSet::new();
                        workspace
                            .center
                            .panes()
                            .into_iter()
                            .flat_map(|pane| {
                                pane.read(cx)
                                    .tabs()
                                    .filter(|item| item.is_dirty(cx))
                                    .map(|item| item.boxed_clone())
                                    .collect::<Vec<_>>()
                            })
                            .filter(|item| {
                                let key = item
                                    .item_path(cx)
                                    .map(|path| path.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| format!("{:?}", item.item_id()));
                                seen.insert(key)
                            })
                            .collect::<Vec<_>>()
                    })?;
                    if dirty.is_empty() {
                        break;
                    }
                    let summary =
                        workspace.update(cx, |_, cx| format_dirty_summary(&dirty, intent, cx))?;
                    let answer = workspace
                        .update_in(cx, |workspace, window, cx| {
                            window.activate_window();
                            workspace.request_confirm(
                                t(cx, zcv_i18n::key::workspace::UNSAVED_FILES_TITLE),
                                Some(summary),
                                ConfirmButtons {
                                    confirm: t(cx, zcv_i18n::key::common::SAVE_ALL)
                                        .into(),
                                    skip: Some(
                                        t(cx, zcv_i18n::key::common::DISCARD_CHANGES)
                                            .into(),
                                    ),
                                    cancel: t(cx, zcv_i18n::key::common::CANCEL).into(),
                                },
                                window,
                                cx,
                            )
                        })?
                        .await?;
                    match answer {
                        ConfirmAnswer::Skip | ConfirmAnswer::SkipAll => break,
                        ConfirmAnswer::Confirm | ConfirmAnswer::ConfirmAll => {
                            for item in dirty {
                                let save_result = workspace
                                    .update_in(cx, |workspace, window, cx| {
                                        if !item.is_dirty(cx) {
                                            return Task::ready(Ok(SaveOutcome::Completed));
                                        }
                                        save_item(
                                            item.as_ref(),
                                            workspace.project.clone(),
                                            SaveIntent::Manual(FileSaveConflictPolicy::Reject),
                                            window,
                                            cx,
                                        )
                                    })?
                                    .await;
                                if let Err(error) = save_result {
                                    let conflicted = workspace.update(cx, |workspace, cx| {
                                        let paths = item.conflicted_file_paths(cx);
                                        if !paths.is_empty() {
                                            for pane in workspace.center.panes() {
                                                if pane
                                                    .read(cx)
                                                    .tabs()
                                                    .any(|tab| tab.item_id() == item.item_id())
                                                {
                                                    return Some((pane, paths));
                                                }
                                            }
                                        }
                                        None
                                    })?;
                                    if let Some((pane, paths)) = conflicted {
                                        let resolution = workspace
                                            .update_in(cx, |workspace, window, cx| {
                                                let detail = format_conflict_detail(
                                                    &paths,
                                                    t(
                                                        cx,
                                                        zcv_i18n::key::workspace::CONFLICT_HINT_CONTINUE,
                                                    ),
                                                    cx,
                                                );
                                                pane.update(cx, |pane, cx| {
                                                    pane.activate_tab(item.item_id(), window, cx);
                                                });
                                                workspace.request_confirm(
                                                    t(
                                                        cx,
                                                        zcv_i18n::key::workspace::FILE_MODIFIED_EXTERNALLY,
                                                    ),
                                                    Some(detail),
                                                    ConfirmButtons {
                                                        confirm: t(
                                                            cx,
                                                            zcv_i18n::key::workspace::OVERWRITE_AND_CONTINUE,
                                                        )
                                                        .into(),
                                                        skip: Some(
                                                            t(
                                                                cx,
                                                                zcv_i18n::key::workspace::REVERT_TO_DISK,
                                                            )
                                                            .into(),
                                                        ),
                                                        cancel: t(
                                                            cx,
                                                            zcv_i18n::key::common::CANCEL,
                                                        )
                                                        .into(),
                                                    },
                                                    window,
                                                    cx,
                                                )
                                            })?
                                            .await?;
                                        match resolution {
                                            ConfirmAnswer::Confirm | ConfirmAnswer::ConfirmAll => {
                                                workspace
                                                    .update_in(cx, |workspace, window, cx| {
                                                        save_item(
                                                            item.as_ref(),
                                                            workspace.project.clone(),
                                                            SaveIntent::Manual(
                                                                FileSaveConflictPolicy::Overwrite,
                                                            ),
                                                            window,
                                                            cx,
                                                        )
                                                    })?
                                                    .await
                                                    .context("覆盖保存文件失败")?;
                                            }
                                            ConfirmAnswer::Skip | ConfirmAnswer::SkipAll => {
                                                workspace
                                                    .update_in(cx, |workspace, window, cx| {
                                                        item.reload_conflicted_files(
                                                            workspace.project.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    })?
                                                    .await
                                                    .context("还原文件失败")?;
                                            }
                                            ConfirmAnswer::Cancel => return Ok(false),
                                        }
                                    } else {
                                        return Err(error).context("保存文件失败");
                                    }
                                }
                            }
                        }
                        ConfirmAnswer::Cancel => return Ok(false),
                    }
                }
                workspace.update_in(cx, |workspace, window, cx| {
                    let roots = workspace
                        .project
                        .read(cx)
                        .roots()
                        .map(Path::to_path_buf)
                        .collect::<Vec<_>>();
                    workspace._window_bounds_save_task.take();
                    window_bounds::save_window_bounds(
                        &workspace.window_bounds_path,
                        &roots,
                        window,
                        cx,
                    )
                    .context("保存窗口边界失败")?;
                    workspace.flush_layout(cx).context("保存工作区布局失败")
                })??;
                Ok(true)
            }
            .await;
            workspace
                .update(cx, |workspace, cx| {
                    workspace.preparing_to_close = false;
                    match result {
                        Ok(ready) => ready,
                        Err(error) => {
                            log::error!("event=工作区关闭准备失败");
                            workspace.show_toast(
                                ToastKind::Error,
                                fmt::workspace::close_intent_failed(
                                    cx,
                                    intent.description(cx),
                                    format_args!("{error:#}"),
                                ),
                                vec![],
                                Some(Duration::from_secs(8)),
                                cx,
                            );
                            false
                        }
                    }
                })
                .unwrap_or(false)
        })
    }

    /// 原生关闭按钮与工作区命令共用异步关闭流程。
    pub fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preparing_to_close {
            return;
        }
        let prepare = self.prepare_to_close(CloseIntent::CloseWindow, window, cx);
        self.close_task = Some(cx.spawn_in(window, async move |workspace, cx| {
            if prepare.await {
                let _ = workspace.update_in(cx, |_, window, _| window.remove_window());
            }
        }));
    }

    /// 应用退出与更新重启共同检查全部工作区，任一取消都会阻止退出。
    pub fn prepare_to_quit(cx: &mut App) -> Task<bool> {
        let windows = cx
            .windows()
            .into_iter()
            .filter_map(|window| window.downcast::<Self>())
            .collect::<Vec<_>>();
        cx.spawn(async move |cx| {
            for window in windows {
                let Ok(task) = window.update(cx, |workspace, window, cx| {
                    workspace.prepare_to_close(CloseIntent::Quit, window, cx)
                }) else {
                    continue;
                };
                if !task.await {
                    return false;
                }
            }
            true
        })
    }

    /// 应用级退出入口：等待全部工作区完成未保存确认后退出整个应用。
    pub fn request_quit(cx: &mut App) {
        let prepare = Self::prepare_to_quit(cx);
        // 退出请求属于应用生命周期，等待各窗口后才结束应用。
        cx.spawn(async move |cx| {
            if prepare.await {
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    }
}

fn format_dirty_summary(dirty: &[Box<dyn ItemHandle>], intent: CloseIntent, cx: &App) -> String {
    const MAX_LISTED: usize = 5;
    let total = dirty.len();
    let names = dirty
        .iter()
        .take(MAX_LISTED)
        .map(|item| item_display_name(item.as_ref(), cx))
        .collect::<Vec<_>>()
        .join(t(cx, zcv_i18n::key::workspace::LIST_SEPARATOR));
    let action = intent.description(cx);
    if total == 1 {
        fmt::workspace::dirty_summary_one(cx, names, action)
    } else if total > MAX_LISTED {
        fmt::workspace::dirty_summary_truncated(cx, total, names, action)
    } else {
        fmt::workspace::dirty_summary_many(cx, total, names, action)
    }
}

#[cfg(test)]
#[path = "tests/lifecycle_tests.rs"]
mod tests;
