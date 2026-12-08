//! 项目树文件操作撤销／重做管理器。
//!
//! 采用「已发生的事实（`Change`）↔ 可执行的逆操作（`Operation`）」对偶模型：
//! 历史栈只保存 `Change`，并由单一游标 `cursor` 分隔可撤销与可重做区间。
//! 每次 Undo／Redo 取出对应 `Change` 执行其逆操作，成功后将产生的新 `Change` 原地写回历史，从而天然支持连续 Undo／Redo；执行失败则丢弃失效条目，避免历史栈卡死。
//! 所有 Record／Undo／Redo 通过单通道异步循环严格串行执行，避免并发文件系统竞态。

use std::collections::VecDeque;

use anyhow::{Context as _, Result, anyhow};
use futures::{StreamExt as _, channel::mpsc};
use gpui::{AsyncApp, Context, Task, WeakEntity};
use zcv_path::AbsolutePathBuf;
use zcv_project::{Project, TrashId, TrashRestoreError};

use super::ProjectTreePanel;

const MAX_UNDO_OPERATIONS: usize = 10_000;

/// 已在磁盘上发生的可逆文件变更事实。
#[derive(Clone, Debug)]
pub(super) enum Change {
    Created(AbsolutePathBuf),
    Trashed(TrashId),
    Renamed {
        from: AbsolutePathBuf,
        to: AbsolutePathBuf,
    },
    Restored(AbsolutePathBuf),
    /// 新建或移动条目时顺带补齐的中间目录；撤销时仅在为空时删除。
    DirCreated(AbsolutePathBuf),
    DirRemoved(AbsolutePathBuf),
    /// 同一用户动作触发的多个变更（如多选删除或带祖先目录的新建），作为单步原子历史。
    Batched(Vec<Change>),
}

impl Change {
    fn into_inverse(self) -> Operation {
        match self {
            Self::Created(path) | Self::Restored(path) => Operation::Trash(path),
            Self::Trashed(trash_id) => Operation::Restore(trash_id),
            Self::Renamed { from, to } => Operation::Move { from: to, to: from },
            Self::DirCreated(path) => Operation::RemoveEmptyDir(path),
            Self::DirRemoved(path) => Operation::CreateDir(path),
            // 批量变更逆序回滚，确保先移除子文件再清理其空祖先目录。
            Self::Batched(changes) => {
                Operation::Batch(changes.into_iter().rev().map(Self::into_inverse).collect())
            }
        }
    }
}

enum Operation {
    Trash(AbsolutePathBuf),
    Restore(TrashId),
    Move {
        from: AbsolutePathBuf,
        to: AbsolutePathBuf,
    },
    CreateDir(AbsolutePathBuf),
    RemoveEmptyDir(AbsolutePathBuf),
    Batch(Vec<Operation>),
}

impl Operation {
    async fn execute(self, runner: &Inner, cx: &mut AsyncApp) -> Result<Change> {
        match self {
            Self::Trash(path) => {
                let trash_id = runner.trash(&path, cx).await?;
                Ok(Change::Trashed(trash_id))
            }
            Self::Restore(trash_id) => {
                let restored = runner.restore(trash_id, cx).await?;
                Ok(Change::Restored(restored))
            }
            Self::Move { from, to } => {
                runner.move_or_rename(&from, &to, cx)?;
                Ok(Change::Renamed { from, to })
            }
            Self::CreateDir(path) => {
                runner.create_dir(&path, cx)?;
                Ok(Change::DirCreated(path))
            }
            Self::RemoveEmptyDir(path) => {
                runner.remove_empty_dir(&path, cx)?;
                Ok(Change::DirRemoved(path))
            }
            Self::Batch(operations) => {
                let mut changes = Vec::with_capacity(operations.len());
                for operation in operations {
                    changes.push(Box::pin(operation.execute(runner, cx)).await?);
                }
                Ok(Change::Batched(changes))
            }
        }
    }
}

enum UndoMessage {
    Changed(Vec<Change>),
    Undo,
    Redo,
}

/// 项目树面板持有的撤销／重做管理器，生命周期与面板绑定。
pub(super) struct UndoManager {
    tx: mpsc::Sender<UndoMessage>,
    _task: Task<()>,
}

impl UndoManager {
    pub(super) fn new(
        panel: WeakEntity<ProjectTreePanel>,
        project: WeakEntity<Project>,
        cx: &Context<ProjectTreePanel>,
    ) -> Self {
        let (tx, rx) = mpsc::channel(1024);
        let inner = Inner {
            panel,
            project,
            history: VecDeque::new(),
            cursor: 0,
            limit: MAX_UNDO_OPERATIONS,
            rx,
        };
        let _task = cx.spawn(async move |_, cx| {
            inner.run(cx.clone()).await;
        });
        Self { tx, _task }
    }

    pub(super) fn record(&mut self, changes: impl IntoIterator<Item = Change>) {
        let changes: Vec<Change> = changes.into_iter().collect();
        if changes.is_empty() {
            return;
        }
        let _ = self.tx.try_send(UndoMessage::Changed(changes));
    }

    pub(super) fn undo(&mut self) -> Result<()> {
        self.tx
            .try_send(UndoMessage::Undo)
            .context("项目树撤销任务队列已满")
    }

    pub(super) fn redo(&mut self) -> Result<()> {
        self.tx
            .try_send(UndoMessage::Redo)
            .context("项目树重做任务队列已满")
    }
}

struct Inner {
    panel: WeakEntity<ProjectTreePanel>,
    project: WeakEntity<Project>,
    history: VecDeque<Change>,
    cursor: usize,
    limit: usize,
    rx: mpsc::Receiver<UndoMessage>,
}

impl Inner {
    async fn run(mut self, mut cx: AsyncApp) {
        while let Some(message) = self.rx.next().await {
            let result = match message {
                UndoMessage::Changed(changes) => {
                    self.record(changes);
                    Ok(())
                }
                UndoMessage::Undo => {
                    let result = self.undo(&mut cx).await;
                    let _ = self.panel.update(&mut cx, |_, cx| cx.notify());
                    result.map_err(|error| format!("项目树撤销失败：{error:#}"))
                }
                UndoMessage::Redo => {
                    let result = self.redo(&mut cx).await;
                    let _ = self.panel.update(&mut cx, |_, cx| cx.notify());
                    result.map_err(|error| format!("项目树重做失败：{error:#}"))
                }
            };

            if let Err(message) = result {
                let _ = self.panel.update(&mut cx, |panel, cx| {
                    panel.report_error(message, cx);
                });
            }
        }
    }

    fn record(&mut self, mut changes: Vec<Change>) {
        let change = match changes.len() {
            0 => return,
            1 => changes.remove(0),
            _ => Change::Batched(changes),
        };
        if self.cursor < self.history.len() {
            self.history.drain(self.cursor..);
        }
        if self.history.len() >= self.limit {
            self.history.pop_front();
        } else {
            self.cursor += 1;
        }
        self.history.push_back(change);
    }

    async fn undo(&mut self, cx: &mut AsyncApp) -> Result<()> {
        if self.cursor == 0 {
            return Ok(());
        }
        // 先移动游标并移除条目：若逆操作失败，直接丢弃该失效记录，避免历史栈卡死。
        self.cursor -= 1;
        let change = self.history.remove(self.cursor).expect("游标前必有历史项");
        let undo_change = change.into_inverse().execute(self, cx).await?;
        self.history.insert(self.cursor, undo_change);
        Ok(())
    }

    async fn redo(&mut self, cx: &mut AsyncApp) -> Result<()> {
        if self.cursor >= self.history.len() {
            return Ok(());
        }
        let change = self.history.remove(self.cursor).expect("游标处必有历史项");
        let redo_change = change.into_inverse().execute(self, cx).await?;
        self.history.insert(self.cursor, redo_change);
        self.cursor += 1;
        Ok(())
    }

    fn update_project<R>(
        &self,
        cx: &mut AsyncApp,
        update: impl FnOnce(&mut Project, &mut Context<Project>) -> R,
    ) -> Result<R> {
        self.project
            .update(cx, update)
            .map_err(|_| anyhow!("项目实体已释放"))
    }

    async fn trash(&self, path: &AbsolutePathBuf, cx: &mut AsyncApp) -> Result<TrashId> {
        let task =
            self.update_project(cx, |project, cx| project.trash_path(path.as_path(), cx))??;
        task.await
    }

    async fn restore(&self, trash_id: TrashId, cx: &mut AsyncApp) -> Result<AbsolutePathBuf> {
        let original = self
            .project
            .read_with(cx, |project, _| {
                project.original_path_for_trash_id(trash_id)
            })
            .ok()
            .flatten();
        let task = self.update_project(cx, |project, cx| {
            project.restore_trashed_entry(trash_id, cx)
        })?;
        task.await.map_err(|error| match error {
            TrashRestoreError::Collision { path } => {
                anyhow!("无法恢复 `{}`，原位置已存在同名条目", path.display())
            }
            other => match original {
                Some(path) => anyhow!("无法恢复 `{}`：{other}", path.display()),
                None => anyhow!("{other}"),
            },
        })
    }

    fn move_or_rename(
        &self,
        from: &AbsolutePathBuf,
        to: &AbsolutePathBuf,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.update_project(cx, |project, cx| {
            if from.parent() == to.parent() {
                project.rename_path(from.as_path(), to.as_path(), cx)
            } else {
                project.move_path(from.as_path(), to.as_path(), false, cx)
            }
        })?
    }

    fn create_dir(&self, path: &AbsolutePathBuf, cx: &mut AsyncApp) -> Result<()> {
        self.update_project(cx, |project, cx| {
            project.create_dir_if_missing(path.as_path(), cx)
        })?
    }

    fn remove_empty_dir(&self, path: &AbsolutePathBuf, cx: &mut AsyncApp) -> Result<()> {
        self.update_project(cx, |project, cx| {
            project.remove_empty_dir(path.as_path(), cx)
        })?
    }
}
