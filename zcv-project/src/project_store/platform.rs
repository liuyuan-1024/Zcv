use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use zcv_path::AbsolutePathBuf;

/// 本次会话内已移入系统回收站条目的不透明句柄。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TrashId(u64);

/// 从系统回收站恢复条目时的错误类型。
#[derive(Debug, thiserror::Error)]
pub enum TrashRestoreError {
    #[error("恢复目标位置已存在条目：{}", path.display())]
    Collision { path: PathBuf },
    #[error("回收站条目已恢复或无效")]
    AlreadyRestored,
    #[error("从系统回收站恢复失败：{description}")]
    Unknown { description: String },
}

impl From<trash::Error> for TrashRestoreError {
    fn from(error: trash::Error) -> Self {
        match error {
            trash::Error::RestoreCollision { path, .. } => Self::Collision { path },
            trash::Error::Unknown { description } => Self::Unknown { description },
            other => Self::Unknown {
                description: other.to_string(),
            },
        }
    }
}

/// 保留足以将条目从系统回收站还原回原位置的最小信息。
#[derive(Clone, Debug)]
pub(super) struct TrashedEntry {
    id: OsString,
    name: OsString,
    original_parent: PathBuf,
}

impl From<trash::TrashItem> for TrashedEntry {
    fn from(item: trash::TrashItem) -> Self {
        Self {
            id: item.id,
            name: item.name,
            original_parent: item.original_parent,
        }
    }
}

impl TrashedEntry {
    fn original_path(&self) -> PathBuf {
        self.original_parent.join(&self.name)
    }

    fn into_trash_item(self) -> trash::TrashItem {
        trash::TrashItem {
            id: self.id,
            name: self.name,
            original_parent: self.original_parent,
            time_deleted: 0,
        }
    }
}

/// 由 `Project` 持有的会话级回收站条目映射表，不持久化到磁盘。
#[derive(Default)]
pub(super) struct TrashRegistry {
    next_id: u64,
    entries: HashMap<TrashId, TrashedEntry>,
}

impl TrashRegistry {
    pub(super) fn insert(&mut self, entry: TrashedEntry) -> TrashId {
        self.next_id += 1;
        let id = TrashId(self.next_id);
        self.entries.insert(id, entry);
        id
    }

    pub(super) fn get(&self, id: TrashId) -> Option<&TrashedEntry> {
        self.entries.get(&id)
    }

    pub(super) fn remove(&mut self, id: TrashId) -> Option<TrashedEntry> {
        self.entries.remove(&id)
    }

    pub(super) fn original_path(&self, id: TrashId) -> Option<AbsolutePathBuf> {
        self.entries
            .get(&id)
            .and_then(|entry| AbsolutePathBuf::new(entry.original_path()).ok())
    }
}

/// 将文件或目录移入系统回收站并返回可还原的条目信息。
///
/// 使用 `std::path::absolute` 而非 `canonicalize`，避免解析符号链接导致误删链接目标。
pub(super) fn recycle(path: &Path) -> anyhow::Result<TrashedEntry> {
    let path =
        std::path::absolute(path).with_context(|| format!("无法绝对化路径：{}", path.display()))?;
    let item = trash::delete_with_info(&path)
        .map_err(|error| anyhow::anyhow!("移入系统回收站失败（{}）：{error}", path.display()))?;
    Ok(item.into())
}

/// 将系统回收站中的条目精确还原回原路径。
pub(super) fn restore(entry: TrashedEntry) -> Result<PathBuf, TrashRestoreError> {
    let original_path = entry.original_path();
    if original_path.symlink_metadata().is_ok() {
        return Err(TrashRestoreError::Collision {
            path: original_path,
        });
    }
    trash::restore_all([entry.into_trash_item()])?;
    Ok(original_path)
}

pub(super) fn create_symlink(
    source: &Path,
    target: &Path,
    destination: &Path,
    file_type: std::fs::FileType,
) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        let _ = file_type;
        std::os::unix::fs::symlink(target, destination)
            .with_context(|| format!("重建符号链接失败：{}", source.display()))?;
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt as _;

        if file_type.is_symlink_dir() {
            std::os::windows::fs::symlink_dir(target, destination)
        } else {
            std::os::windows::fs::symlink_file(target, destination)
        }
        .with_context(|| format!("重建符号链接失败：{}", source.display()))?;
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (source, target, destination, file_type);
        anyhow::bail!("当前平台不支持符号链接复制")
    }

    Ok(())
}
