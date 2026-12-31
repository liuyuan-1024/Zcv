//! 剪贴板与传输执行：复制/剪切/粘贴、拖拽放置、冲突确认会话与批量移动/复制。

use std::{collections::HashSet, path::Path};

use gpui::{ClipboardEntry, ClipboardItem, Context, ExternalPaths, Window};

use zcv_actions::{Cancel, CopyPath, CopyRelativePath, project_tree};
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_ui::ConfirmAnswer;

use super::{
    ProjectTreePanel,
    drag::{TreeDrag, resolve_internal_drop},
    transfer::{
        ConflictDecision, ConflictSession, TransferMode, TransferOrigin, TransferRequest,
        TreeClipboard, copyable_path_selection, paste_target_dir, sanitize_selection,
    },
    undo::Change,
};
use zcv_i18n::fmt;

impl ProjectTreePanel {
    pub(super) fn handle_tree_copy(
        &mut self,
        _: &project_tree::Copy,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_clipboard(TreeClipboard::Copied, cx);
    }

    pub(super) fn handle_tree_copy_absolute_path(
        &mut self,
        _: &CopyPath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copy_paths_as_text(|path, _| Some(path.to_string_lossy().into_owned()), cx);
    }

    pub(super) fn handle_tree_copy_relative_path(
        &mut self,
        _: &CopyRelativePath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copy_paths_as_text(|path, project| project.project_relative_path(path), cx);
    }

    /// 把选中路径文本写入系统剪贴板，每行一条；无有效输出时不改动系统剪贴板。
    ///
    /// 只写文本，不进入文件复制/剪切会话（面板剪贴板状态不变）。
    fn copy_paths_as_text(
        &mut self,
        render: impl Fn(&Path, &Project) -> Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.edit_state.is_some() || self.conflict.is_some() || self.roots.is_empty() {
            return;
        }
        let paths = copyable_path_selection(self.state.borrow().effective_selection(), &self.roots);
        let lines: Vec<String> = {
            let project = self.project.read(cx);
            paths
                .iter()
                .filter_map(|path| render(path.as_path(), project))
                .collect()
        };
        if lines.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
    }

    pub(super) fn handle_tree_cut(
        &mut self,
        _: &project_tree::Cut,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_clipboard(TreeClipboard::Cut, cx);
    }

    pub(super) fn set_clipboard(
        &mut self,
        kind: fn(Vec<AbsolutePathBuf>) -> TreeClipboard,
        cx: &mut Context<Self>,
    ) {
        if self.edit_state.is_some() || self.conflict.is_some() {
            return;
        }
        let paths = self.sanitized_selection();
        if paths.is_empty() {
            return;
        }
        self.clipboard = Some(kind(paths));
        if let Some(clipboard) = &self.clipboard {
            let paths = clipboard
                .paths()
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\n")));
        }
        cx.notify();
    }

    pub(super) fn handle_cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if self.edit_state.is_some() || self.conflict.is_some() {
            return;
        }
        if self.clipboard.take().is_some() {
            cx.notify();
            return;
        }
        let collapsed = {
            let mut state = self.state.borrow_mut();
            if state.selected_set().len() > 1
                && let Some(active) = state.selected().cloned()
            {
                state.select(active);
                true
            } else {
                false
            }
        };
        if collapsed {
            cx.notify();
            return;
        }
        cx.propagate();
    }

    pub(super) fn handle_tree_paste(
        &mut self,
        _: &project_tree::Paste,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 异步复制进行中禁止再次粘贴：双任务会并发写同一目标并产生进度竞态。
        if self.active_transfer.is_some() {
            return;
        }
        if self.edit_state.is_some() || self.conflict.is_some() {
            return;
        }
        let external = cx.read_from_clipboard().and_then(|item| {
            item.entries().iter().find_map(|entry| match entry {
                ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => {
                    Some(paths.clone())
                }
                _ => None,
            })
        });
        // 目标目录：选中目录→自身、文件→父目录（is_dir 从行模型解析）。
        let (selected, selected_is_dir) = {
            let state = self.state.borrow();
            let is_dir = state
                .selected_idx()
                .map(|index| state.rows()[index].is_dir)
                .unwrap_or(false);
            (state.selected().cloned(), is_dir)
        };
        // 无选中时回退到主根（首个根）。
        let Some(target_dir) = paste_target_dir(selected.as_ref(), selected_is_dir)
            .or_else(|| self.roots.first().cloned())
        else {
            return;
        };
        if external.is_some() || self.clipboard.is_some() {
            // 粘贴主动展示结果；拖拽与传输层不修改用户的目录展开意图。
            if self.state.borrow_mut().expand(target_dir.clone()) {
                self.rebuild_rows(cx);
            }
        }
        if let Some(paths) = external {
            self.import_external_paths(&paths, target_dir, TransferOrigin::Paste, cx);
        } else if let Some(clipboard) = self.clipboard.clone() {
            let mode = match &clipboard {
                TreeClipboard::Copied(_) => TransferMode::Copy,
                TreeClipboard::Cut(_) => TransferMode::Move,
            };
            self.begin_transfer(
                TransferRequest {
                    mode,
                    origin: TransferOrigin::Paste,
                    target_dir,
                    sources: clipboard.paths().to_vec(),
                },
                cx,
            );
        }
    }

    pub(super) fn import_external_paths(
        &mut self,
        paths: &ExternalPaths,
        target_dir: AbsolutePathBuf,
        origin: TransferOrigin,
        cx: &mut Context<Self>,
    ) {
        if self.edit_state.is_some() || self.conflict.is_some() || self.active_transfer.is_some() {
            return;
        }
        let sources: anyhow::Result<Vec<_>> = paths
            .paths()
            .iter()
            .map(|path| {
                AbsolutePathBuf::new(path.clone())
                    .map_err(|error| anyhow::anyhow!("{}：{error}", path.display()))
            })
            .collect();
        let sources = match sources {
            Ok(sources) => sources,
            Err(error) => {
                self.report_error(
                    fmt::project_tree::import_failed(cx, format_args!("{error:#}")),
                    cx,
                );
                return;
            }
        };
        self.begin_transfer(
            TransferRequest {
                mode: TransferMode::CopyExternal,
                origin,
                target_dir,
                sources,
            },
            cx,
        );
    }

    pub(super) fn begin_transfer(&mut self, request: TransferRequest, cx: &mut Context<Self>) {
        // 双保险：拖拽放下与冲突决策完成后也经此入口，传输进行中一律拒绝，避免双任务并发写同一目标与进度竞态。
        if self.active_transfer.is_some() {
            return;
        }
        // 目标与源相同（落回原目录）的项为无操作，静默剔除。
        let plan = request.prepare();
        if plan.items.is_empty() {
            return;
        }
        // 冲突预检：目标已存在的项进入会话，其余为非冲突项。
        let (conflicts, clean): (Vec<_>, Vec<_>) =
            plan.items.into_iter().partition(|(_, dest)| dest.exists());
        if conflicts.is_empty() {
            self.execute_transfer(plan.mode, plan.origin, clean, &HashSet::new(), cx);
        } else {
            self.conflict = Some(ConflictSession::new(
                plan.mode,
                plan.origin,
                clean,
                conflicts,
            ));
            cx.notify();
        }
    }

    pub(super) fn handle_row_drop(
        &mut self,
        dragged: &TreeDrag,
        row_path: &AbsolutePathBuf,
        row_is_dir: bool,
        cx: &mut Context<Self>,
    ) {
        self.finish_drag_session(cx);
        if self.edit_state.is_some() || self.conflict.is_some() {
            return;
        }
        let Some(candidate) = resolve_internal_drop(dragged, row_path, row_is_dir, &self.roots)
        else {
            return;
        };
        self.begin_transfer(
            TransferRequest {
                mode: TransferMode::Move,
                origin: TransferOrigin::InternalDrag,
                target_dir: candidate.target_dir,
                sources: candidate.sources,
            },
            cx,
        );
    }

    pub(super) fn handle_tree_cancel_conflict(
        &mut self,
        _: &project_tree::CancelConflict,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.conflict.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn sanitized_selection(&self) -> Vec<AbsolutePathBuf> {
        if self.roots.is_empty() {
            return Vec::new();
        }
        let state = self.state.borrow();
        sanitize_selection(state.effective_selection(), &self.roots)
    }

    pub(super) fn resolve_conflict(&mut self, answer: ConfirmAnswer, cx: &mut Context<Self>) {
        let Some(mut session) = self.conflict.take() else {
            return;
        };
        match answer {
            ConfirmAnswer::Confirm => session.record_decision(ConflictDecision::Overwrite),
            ConfirmAnswer::ConfirmAll => session.record_remaining(ConflictDecision::Overwrite),
            ConfirmAnswer::Skip => session.record_decision(ConflictDecision::Skip),
            ConfirmAnswer::SkipAll => session.record_remaining(ConflictDecision::Skip),
            ConfirmAnswer::Cancel => {
                cx.notify();
                return;
            }
        }
        if session.is_resolved() {
            let mode = session.mode;
            let origin = session.origin;
            let decisions = session.decisions().to_vec();
            let mut items = session.clean_items;
            let mut overwrite_set: HashSet<AbsolutePathBuf> = HashSet::new();
            for ((source, dest), decision) in session.items.into_iter().zip(decisions) {
                if decision == ConflictDecision::Overwrite {
                    overwrite_set.insert(source.clone());
                    items.push((source, dest));
                }
            }
            self.execute_transfer(mode, origin, items, &overwrite_set, cx);
        } else {
            self.conflict = Some(session);
            cx.notify();
        }
    }

    pub(super) fn execute_transfer(
        &mut self,
        mode: TransferMode,
        origin: TransferOrigin,
        items: Vec<(AbsolutePathBuf, AbsolutePathBuf)>,
        overwrite_set: &HashSet<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        match mode {
            TransferMode::Move => self.execute_move(origin, items, overwrite_set, cx),
            TransferMode::Copy | TransferMode::CopyExternal => {
                self.execute_copy(mode, origin, items, overwrite_set, cx)
            }
        }
    }

    pub(super) fn execute_move(
        &mut self,
        origin: TransferOrigin,
        items: Vec<(AbsolutePathBuf, AbsolutePathBuf)>,
        overwrite_set: &HashSet<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) {
        let mut moved_destinations: Vec<AbsolutePathBuf> = Vec::new();
        let mut undo_changes: Vec<Change> = Vec::new();
        for (source, dest) in items {
            // 剪贴板过期（源已被移动/删除）或无操作项：静默跳过。
            if !source.exists() || source == dest {
                continue;
            }
            let overwrite = overwrite_set.contains(&source);
            match self.project.update(cx, |project, cx| {
                project.move_path(source.as_path(), dest.as_path(), overwrite, cx)
            }) {
                Ok(()) => {
                    // 覆盖移动已替换原目标，不录入可逆历史，避免撤销时误以为目标原本为空。
                    if !overwrite {
                        undo_changes.push(Change::Renamed {
                            from: source,
                            to: dest.clone(),
                        });
                    }
                    moved_destinations.push(dest);
                }
                Err(error) => self.report_error(
                    fmt::project_tree::move_failed(cx, format_args!("{error:#}")),
                    cx,
                ),
            }
        }
        self.undo_manager.record(undo_changes);
        if !moved_destinations.is_empty() {
            // 剪切降级为复制（首次粘贴后剪贴板项可再次粘贴）；
            // 全部失败时保持剪切可重试。
            if origin == TransferOrigin::Paste {
                self.clipboard = self.clipboard.take().map(TreeClipboard::into_copied);
            }
        }
        self.present_transfer_result(origin, &moved_destinations);
        cx.notify();
    }

    fn present_transfer_result(
        &mut self,
        origin: TransferOrigin,
        destinations: &[AbsolutePathBuf],
    ) {
        let Some(first) = destinations.first() else {
            return;
        };
        if origin == TransferOrigin::ExternalDrop {
            return;
        }
        let mut state = self.state.borrow_mut();
        let selected = if origin == TransferOrigin::InternalDrag {
            state
                .selected()
                .filter(|selected| {
                    destinations
                        .iter()
                        .any(|dest| selected.starts_with(dest.as_path()))
                })
                .cloned()
                .unwrap_or_else(|| first.clone())
        } else {
            first.clone()
        };
        let target = selected.parent().map(|parent| {
            AbsolutePathBuf::new(parent.to_path_buf()).expect("目标目录必须为绝对路径")
        });
        let selected = match target {
            Some(parent) if !state.expanded().contains(&parent) => parent,
            _ => selected,
        };
        state.select(selected);
    }

    pub(super) fn execute_copy(
        &mut self,
        mode: TransferMode,
        origin: TransferOrigin,
        items: Vec<(AbsolutePathBuf, AbsolutePathBuf)>,
        overwrite_set: &HashSet<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) {
        let total = items.len();
        self.active_transfer = Some((0, total));
        cx.notify();
        let overwrite_set = overwrite_set.clone();
        cx.spawn(async move |this, cx| {
            let mut succeeded: Vec<AbsolutePathBuf> = Vec::new();
            let mut undo_changes: Vec<Change> = Vec::new();
            for (done, (source, dest)) in items.into_iter().enumerate() {
                let overwrite = overwrite_set.contains(&source);
                // UI 线程创建复制任务（同步校验 + 后台复制），await 驱动完成。
                let created = this.update(cx, |tree, cx| {
                    tree.project.update(cx, |project, cx| match mode {
                        TransferMode::Copy => project.copy_path(&source, &dest, overwrite, cx),
                        TransferMode::CopyExternal => {
                            project.copy_external_path(&source, &dest, overwrite, cx)
                        }
                        TransferMode::Move => unreachable!("移动不进入复制执行路径"),
                    })
                });
                match created {
                    Ok(Ok(task)) => {
                        // 复制本体失败已在数据层记录：这里只收集成功项。
                        match task.await {
                            Ok(()) => {
                                if !overwrite {
                                    undo_changes.push(Change::Created(dest.clone()));
                                }
                                succeeded.push(dest);
                            }
                            Err(error) => {
                                let _ = this.update(cx, |tree, cx| {
                                    tree.report_error(
                                        fmt::project_tree::copy_failed(
                                            cx,
                                            format_args!("{error:#}"),
                                        ),
                                        cx,
                                    );
                                });
                            }
                        }
                    }
                    // 同步校验失败（如源已消失）：数据层未记录，面板侧补日志。
                    Ok(Err(error)) => {
                        let _ = this.update(cx, |tree, cx| {
                            tree.report_error(
                                fmt::project_tree::copy_failed(cx, format_args!("{error:#}")),
                                cx,
                            );
                        });
                    }
                    Err(error) => {
                        // 面板实体已释放：进度无处更新，直接终止。
                        let _ = this.update(cx, |tree, cx| {
                            tree.report_error(
                                fmt::project_tree::copy_failed(cx, format_args!("{error:#}")),
                                cx,
                            );
                        });
                        return;
                    }
                }
                // enumerate 从 0 计数，进度需要已完成数，加 1 后推进。
                let finished = done + 1;
                let _ = this.update(cx, |tree, cx| {
                    tree.active_transfer = Some((finished, total));
                    cx.notify();
                });
            }
            // 全部完成：清进度、记录可逆副本并选中首个成功目标（select 重置多选集合，回到单选态）。
            let _ = this.update(cx, |tree, cx| {
                tree.active_transfer = None;
                tree.undo_manager.record(undo_changes);
                tree.present_transfer_result(origin, &succeeded);
                cx.notify();
            });
        })
        .detach();
    }
}
