//! 项目文件系统 CRUD 操作：新建、重命名、移动、复制与移至回收站。
//!
//! 磁盘写入完成后统一通知 Worktree 失效、文档路径迁移与 Git 状态刷新。

use std::{
    fs::{self, OpenOptions},
    path::{Component, Path, PathBuf},
};

use anyhow::Context as _;
use gpui::{AsyncApp, Context, Task, WeakEntity};
use zcv_path::{AbsolutePathBuf, normalize_for_comparison};

use super::{
    Project, ProjectEvent,
    platform::{self, TrashId, TrashRestoreError},
};

impl Project {
    /// 在同一父目录内重命名文件或目录，并迁移项目持有的路径状态。
    pub fn rename_path(
        &mut self,
        from: &Path,
        to: &Path,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let from = normalize_for_comparison(from)?;
        let to = normalize_for_comparison(to)?;
        anyhow::ensure!(from != to, "新旧路径不能相同");
        anyhow::ensure!(from.parent() == to.parent(), "重命名不能移动条目");
        let index = self
            .worktree_index_for_path(&from)
            .ok_or_else(|| anyhow::anyhow!("条目不在当前工作区中"))?;
        let indexed_from = AbsolutePathBuf::canonicalize(&from)?;
        if to.exists() {
            anyhow::ensure!(
                AbsolutePathBuf::canonicalize(&to)?.as_path() == indexed_from.as_path(),
                "目标已存在：{}",
                to.display()
            );
        }
        let indexed_to = indexed_from
            .parent()
            .and_then(|parent| to.file_name().map(|name| parent.join(name)))
            .ok_or_else(|| anyhow::anyhow!("无法确定重命名目标路径"))?;
        self.buffer_store
            .validate_relocation(indexed_from.as_path(), &indexed_to)?;
        self.image_store
            .validate_relocation(indexed_from.as_path(), &indexed_to)?;
        fs::rename(&from, &to)?;
        let root_change = if from.as_path() == self.worktrees.root_at(index).as_path() {
            let new_root = AbsolutePathBuf::canonicalize(&to)?;
            let (id, old_root, new_root_path) = self
                .worktrees
                .rename_root_if_matches(index, &from, &new_root, cx)
                .expect("已匹配的根必须可迁移");
            // 根路径变化后 GitStore 的扫描基准与路径归属同步更新。
            self.sync_git_roots(cx);
            Some(ProjectEvent::WorktreeRootChanged {
                id,
                from: old_root,
                to: new_root_path,
            })
        } else {
            self.invalidate_worktree_paths(&[(&from, true), (&to, true)], cx);
            None
        };
        self.relocate_documents(indexed_from.as_path(), &indexed_to, cx);
        self.refresh_buffer_locations(cx);
        cx.emit(ProjectEvent::PathChanged {
            from: from.into_path_buf(),
            to: to.into_path_buf(),
        });
        if let Some(event) = root_change {
            cx.emit(event);
        }
        Ok(())
    }

    /// 校验路径位于某个工作区根内且相对路径不含父目录逃逸组件。
    fn validate_worktree_entry_path(&self, path: &Path) -> anyhow::Result<AbsolutePathBuf> {
        let path = normalize_for_comparison(path)?;
        let root = self
            .root_for_path(&path)
            .ok_or_else(|| anyhow::anyhow!("条目不在当前工作区中"))?;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| anyhow::anyhow!("条目不在当前工作区中"))?;
        anyhow::ensure!(
            relative
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
            "条目路径不安全：{}",
            path.display()
        );
        Ok(path)
    }

    /// 返回 `path` 在所属工作区内尚不存在的父目录列表，按从浅到深排序。
    ///
    /// 用于在新建或移动补齐多级目录前记录真正新创建的祖先目录，供撤销时仅清理空目录。
    pub fn missing_parent_dirs(&self, path: &Path) -> Vec<AbsolutePathBuf> {
        let Ok(path) = self.validate_worktree_entry_path(path) else {
            return Vec::new();
        };
        let Some(root) = self.root_for_path(&path) else {
            return Vec::new();
        };
        let mut missing = Vec::new();
        let mut current = path.parent();
        while let Some(dir) = current {
            if dir == root || !dir.starts_with(root) {
                break;
            }
            if dir.symlink_metadata().is_err()
                && let Ok(abs_dir) = AbsolutePathBuf::new(dir.to_path_buf())
            {
                missing.push(abs_dir);
            }
            current = dir.parent();
        }
        missing.reverse();
        missing
    }

    /// 在项目内新建一个空文件或目录，并补齐缺失的父目录。
    pub fn create_path(
        &mut self,
        path: &Path,
        is_dir: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let path = self.validate_worktree_entry_path(path)?;
        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("条目没有父目录"))?;
        anyhow::ensure!(!path.exists(), "目标已存在：{}", path.display());

        fs::create_dir_all(parent)?;
        if is_dir {
            fs::create_dir(&path)?;
        } else {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)?;
        }
        self.invalidate_worktree_paths(&[(&path, false)], cx);
        Ok(())
    }

    /// 幂等创建空目录：若目录已存在则静默成功；若同名位置存在非目录条目则返回错误。
    pub fn create_dir_if_missing(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let path = self.validate_worktree_entry_path(path)?;
        if let Ok(metadata) = path.symlink_metadata() {
            anyhow::ensure!(
                metadata.is_dir(),
                "目标位置已存在非目录条目：{}",
                path.display()
            );
            return Ok(());
        }
        fs::create_dir_all(&path)?;
        self.invalidate_worktree_paths(&[(&path, false)], cx);
        Ok(())
    }

    /// 校验路径位于工作区内且不是项目根目录（允许移除或移入回收站）。
    fn validate_removable_path(&self, path: &Path) -> anyhow::Result<AbsolutePathBuf> {
        let path = normalize_for_comparison(path)?;
        anyhow::ensure!(
            self.is_worktree_path(path.as_path()),
            "条目不在当前工作区中：{}",
            path.display()
        );
        anyhow::ensure!(
            !self.worktrees.contains_root(path.as_path()),
            "不能删除项目根目录"
        );
        Ok(path)
    }

    /// 仅在目录仍存在且为空时将其移除；不存在、非目录或目录非空时保持不动。
    ///
    /// 专供撤销自动补齐的中间目录使用，避免误删用户后续放入目录的文件，也不污染系统回收站。
    pub fn remove_empty_dir(&mut self, path: &Path, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let path = self.validate_removable_path(path)?;
        let Ok(metadata) = path.symlink_metadata() else {
            return Ok(());
        };
        if !metadata.is_dir() {
            return Ok(());
        }
        if fs::read_dir(&path)?.next().is_some() {
            return Ok(());
        }
        fs::remove_dir(&path)?;
        self.invalidate_worktree_paths(&[(&path, true)], cx);
        Ok(())
    }

    /// 将文件或目录移入系统回收站并登记可恢复的 `TrashId`。
    ///
    /// 同步完成路径校验后返回驱动任务：回收站调用在后台线程执行，避免阻塞 UI 线程；
    /// 成功后登记句柄并由 Worktree 核对受影响目录、发出 `PathsDeleted`。
    pub fn trash_path(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Task<anyhow::Result<TrashId>>> {
        let path = self.validate_removable_path(path)?.into_path_buf();
        Ok(
            cx.spawn(move |project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
                let mut cx = asynccx.clone();
                async move {
                    let target = path.clone();
                    let entry = cx
                        .background_executor()
                        .spawn(async move { platform::recycle(&target) })
                        .await?;
                    project.update(&mut cx, |project, cx| {
                        let trash_id = project.trash_registry.insert(entry);
                        project.invalidate_worktree_paths(&[(&path, true)], cx);
                        cx.emit(ProjectEvent::PathsDeleted {
                            paths: vec![path.clone()],
                        });
                        trash_id
                    })
                }
            }),
        )
    }

    /// 查询本次会话已移入回收站条目的原始绝对路径（用于错误提示与撤销确认展示）。
    pub fn original_path_for_trash_id(&self, trash_id: TrashId) -> Option<AbsolutePathBuf> {
        self.trash_registry.original_path(trash_id)
    }

    /// 将指定 `TrashId` 对应的条目从系统回收站恢复回原路径。
    ///
    /// 恢复失败时保留句柄登记（例如原路径冲突时，用户清理冲突后仍可重试）；
    /// 仅在恢复成功后移除登记并刷新 Worktree。
    pub fn restore_trashed_entry(
        &mut self,
        trash_id: TrashId,
        cx: &mut Context<Self>,
    ) -> Task<Result<AbsolutePathBuf, TrashRestoreError>> {
        let Some(entry) = self.trash_registry.get(trash_id).cloned() else {
            return Task::ready(Err(TrashRestoreError::AlreadyRestored));
        };
        cx.spawn(move |project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                let restored_path = cx
                    .background_executor()
                    .spawn(async move { platform::restore(entry) })
                    .await?;
                let restored = AbsolutePathBuf::new(restored_path).map_err(|error| {
                    TrashRestoreError::Unknown {
                        description: format!("恢复后的路径非法：{error}"),
                    }
                })?;
                let _ = project.update(&mut cx, |project, cx| {
                    project.trash_registry.remove(trash_id);
                    project.invalidate_worktree_paths(&[(&restored, false)], cx);
                });
                Ok(restored)
            }
        })
    }

    /// 在工作区内移动文件或目录到新位置（可跨目录、跨项目根），并迁移项目持有的路径状态。
    ///
    /// 与 `rename_path` 的区别：不要求同父目录；`overwrite` 为真时允许替换已存在的目标。
    pub fn move_path(
        &mut self,
        from: &Path,
        to: &Path,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let from = normalize_for_comparison(from)?;
        let to = normalize_for_comparison(to)?;
        anyhow::ensure!(from != to, "新旧路径不能相同");
        anyhow::ensure!(
            self.is_worktree_path(from.as_path()),
            "条目不在当前工作区中"
        );
        anyhow::ensure!(
            !self.worktrees.contains_root(from.as_path()),
            "不能移动项目根目录"
        );
        anyhow::ensure!(self.is_worktree_path(to.as_path()), "目标不在当前工作区中");
        anyhow::ensure!(!to.starts_with(&from), "不能把条目移动到自身内部");
        // 对称守卫：目标是源的祖先目录时，覆盖路径的「先删目标」会把源一起递归删掉。
        anyhow::ensure!(
            !from.starts_with(&to),
            "不能把条目移动到自身的祖先目录：{}",
            to.display()
        );
        if to.exists() {
            anyhow::ensure!(overwrite, "目标已存在：{}", to.display());
        }
        let indexed_from = AbsolutePathBuf::canonicalize(&from)?.into_path_buf();
        let parent = to
            .parent()
            .ok_or_else(|| anyhow::anyhow!("无法确定移动目标路径"))?;
        let name = to
            .file_name()
            .ok_or_else(|| anyhow::anyhow!("无法确定移动目标路径"))?;
        // 目标父目录必须已存在：目录移动场景下由调用方保证，缺失时在 canonicalize 处报错。
        let indexed_to = AbsolutePathBuf::canonicalize(parent)?.as_path().join(name);
        self.buffer_store
            .validate_relocation(&indexed_from, &indexed_to)?;
        self.image_store
            .validate_relocation(&indexed_from, &indexed_to)?;
        // 优先直接 rename：同文件系统上 POSIX rename 原子替换文件/空目录目标，没有「先删后写」的危险中间态；
        // 仅当失败且目标是非空目录（rename 无法原地替换的唯一情形）才退化为「删目标再 rename」，最终失败经 Result 向上传播。
        if let Err(error) = fs::rename(&from, &to) {
            let is_nonempty_dir =
                to.is_dir() && fs::read_dir(&to).is_ok_and(|mut entries| entries.next().is_some());
            if !(overwrite && is_nonempty_dir) {
                return Err(error)
                    .with_context(|| format!("移动失败：{} → {}", from.display(), to.display()));
            }
            remove_entry(&to)?;
            fs::rename(&from, &to)
                .with_context(|| format!("移动失败：{} → {}", from.display(), to.display()))?;
        }
        self.relocate_documents(&indexed_from, &indexed_to, cx);
        cx.emit(ProjectEvent::PathChanged {
            from: from.as_path().to_path_buf(),
            to: to.as_path().to_path_buf(),
        });
        // from 不可能是根（校验已排除），条目变化无需区分 WorktreeRootChanged。
        self.invalidate_worktree_paths(&[(&from, true), (&to, true)], cx);
        Ok(())
    }

    /// 在工作区内递归复制文件或目录到新位置（可跨项目根；后台执行，不阻塞 UI 线程）。
    ///
    /// 同步完成参数校验后返回驱动任务：复制本体在后台线程执行，完成后由 Worktree 核对目标目录；
    /// 任务返回值携带执行结果（调用方驱动进度用）。
    /// 失败通过任务结果交给调用方展示；失败项不发出变更事件。
    pub fn copy_path(
        &mut self,
        source: &Path,
        destination: &Path,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Task<anyhow::Result<()>>> {
        self.copy_path_impl(source, destination, overwrite, false, cx)
    }

    /// 从系统文件输入复制文件或目录到项目内，源路径可位于项目外。
    /// 源路径只读，目标仍由项目文件边界校验和通知。
    pub fn copy_external_path(
        &mut self,
        source: &Path,
        destination: &Path,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Task<anyhow::Result<()>>> {
        self.copy_path_impl(source, destination, overwrite, true, cx)
    }

    fn copy_path_impl(
        &mut self,
        source: &Path,
        destination: &Path,
        overwrite: bool,
        external: bool,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Task<anyhow::Result<()>>> {
        let source = normalize_for_comparison(source)?;
        let destination = normalize_for_comparison(destination)?;
        anyhow::ensure!(
            !self.worktrees.contains_root(source.as_path()),
            "不能复制项目根目录"
        );
        if !external {
            anyhow::ensure!(
                self.is_worktree_path(source.as_path()),
                "条目不在当前工作区中"
            );
        }
        anyhow::ensure!(
            self.is_worktree_path(destination.as_path()),
            "目标不在当前工作区中"
        );
        anyhow::ensure!(
            !destination.starts_with(&source),
            "不能把条目复制到自身内部"
        );
        // 对称守卫：目标是源的祖先目录时，覆盖路径的「先删目标」会把源一起递归删掉。
        anyhow::ensure!(
            !source.starts_with(&destination),
            "不能把条目复制到自身的祖先目录：{}",
            destination.display()
        );
        anyhow::ensure!(
            overwrite || !destination.exists(),
            "目标已存在：{}",
            destination.display()
        );
        anyhow::ensure!(source.exists(), "源条目不存在：{}", source.display());
        // 不在同步阶段预删已存在目标：后台复制先把完整副本落到同级临时条目，成功后才替换目标（见 `copy_entry_overwrite`），任何一步失败原目标内容完好。
        let source = source.as_path().to_path_buf();
        let destination = destination.as_path().to_path_buf();
        // 任务交由调用方驱动（drop 即取消）：进度面板逐项 await 推进，不随 Project 持久保存字段。
        Ok(
            cx.spawn(move |project: WeakEntity<Self>, asynccx: &mut AsyncApp| {
                let mut cx = asynccx.clone();
                async move {
                    let target = destination.clone();
                    let result = cx
                        .background_executor()
                        .spawn(async move { copy_entry_overwrite(&source, &destination) })
                        .await;
                    match result {
                        Ok(()) => {
                            let _ = project.update(&mut cx, |project, cx| {
                                project.invalidate_worktree_paths(&[(&target, true)], cx);
                            });
                            Ok(())
                        }
                        Err(error) => Err(error),
                    }
                }
            }),
        )
    }
}

/// 删除已存在的文件或目录（移动/复制以 overwrite 替换目标时调用）。
///
/// 用 `symlink_metadata` 判断类型：符号链接删除链接本身（`remove_dir_all` 对链接会失败）。
fn remove_entry(path: &Path) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        fs::remove_dir_all(path)?;
    } else {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// 生成目标的同级临时路径：同父目录，名称追加 `.zcv-copy-tmp` 后缀。
pub(super) fn sibling_tmp_path(destination: &Path) -> PathBuf {
    let name = destination
        .file_name()
        .map(|name| format!("{}.zcv-copy-tmp", name.to_string_lossy()))
        .unwrap_or_else(|| ".zcv-copy-tmp".to_string());
    destination.with_file_name(name)
}

/// 递归复制并替换已存在目标：完整副本先落到目标的同级临时条目，成功后再 rename 入位。
///
/// 触碰已存在目标的唯一时机是复制完全成功之后（目录：删旧目标再 rename；
/// 文件：rename 原地替换），任何一步失败都清理临时产物并把错误传出，原目标内容不会被损坏。
pub(super) fn copy_entry_overwrite(source: &Path, destination: &Path) -> anyhow::Result<()> {
    let tmp = sibling_tmp_path(destination);
    let result = copy_entry_overwrite_inner(source, destination, &tmp);
    if result.is_err() && tmp.symlink_metadata().is_ok() {
        // 失败清理：临时产物不残留（失败路径未触碰原目标，无需恢复）。
        let _ = remove_entry(&tmp);
    }
    result
}

fn copy_entry_overwrite_inner(source: &Path, destination: &Path, tmp: &Path) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(source)
        .with_context(|| format!("读取源条目失败：{}", source.display()))?;
    if metadata.file_type().is_dir() {
        // 目录：整树复制到临时目录 → 删除旧目标 → rename 入位。
        copy_entry_recursive(source, tmp)?;
        if destination.exists() {
            remove_entry(destination)?;
        }
        fs::rename(tmp, destination)
            .with_context(|| format!("临时目录入位失败：{}", destination.display()))?;
    } else {
        // 文件与符号链接：先写临时文件再 rename 入位（POSIX rename 原子替换文件目标）。
        copy_single_entry(source, tmp, metadata.file_type())?;
        // 已存在目标类型不匹配（如文件覆盖目录）时 rename 会失败：先行删除。
        if destination.exists() && !destination.is_file() {
            remove_entry(destination)?;
        }
        if fs::rename(tmp, destination).is_err() {
            // 兜底：个别平台 rename 不自动替换已存在文件目标，删除后重试一次。
            if destination.exists() {
                remove_entry(destination)?;
            }
            fs::rename(tmp, destination)
                .with_context(|| format!("临时文件入位失败：{}", destination.display()))?;
        }
    }
    Ok(())
}

/// 复制单个非目录条目（文件或符号链接）到目标路径。
///
/// 符号链接按链接本身复制（读出链接目标后重建），不跟随链接指向的内容。
fn copy_single_entry(
    source: &Path,
    destination: &Path,
    file_type: fs::FileType,
) -> anyhow::Result<()> {
    if file_type.is_symlink() {
        let target = fs::read_link(source)
            .with_context(|| format!("读取符号链接失败：{}", source.display()))?;
        platform::create_symlink(source, &target, destination, file_type)?;
    } else {
        fs::copy(source, destination)
            .with_context(|| format!("复制文件失败：{}", source.display()))?;
    }
    Ok(())
}

/// 递归复制文件或目录（同步实现，供后台线程调用）。
///
/// 类型判断基于 `symlink_metadata`：符号链接按链接本身复制，不跟随链接目标，避免指向祖先目录的链接环引发无限递归。
pub(super) fn copy_entry_recursive(source: &Path, destination: &Path) -> anyhow::Result<()> {
    let metadata = fs::symlink_metadata(source)
        .with_context(|| format!("读取源条目失败：{}", source.display()))?;
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        copy_single_entry(source, destination, file_type)?;
    } else if file_type.is_dir() {
        fs::create_dir_all(destination)
            .with_context(|| format!("创建目录失败：{}", destination.display()))?;
        for entry in
            fs::read_dir(source).with_context(|| format!("读取目录失败：{}", source.display()))?
        {
            let entry = entry?;
            copy_entry_recursive(&entry.path(), &destination.join(entry.file_name()))?;
        }
    } else {
        fs::copy(source, destination)
            .with_context(|| format!("复制文件失败：{}", source.display()))?;
    }
    Ok(())
}
