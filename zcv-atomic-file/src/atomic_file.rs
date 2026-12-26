//! 同目录暂存与原子文件替换。目标路径解析和权限策略由调用方决定。
use anyhow::{Context as _, Result};
use std::{
    fs::{self, Permissions},
    io::Write as _,
    path::Path,
};

/// 原子写盘：在目标目录通过 `tempfile::NamedTempFile` 写入并同步后覆盖提交，避免中断留下半截文件。
/// 目录按需创建；不提前删除旧文件。
pub fn atomic_write(path: &Path, content: &[u8], permissions: Option<Permissions>) -> Result<()> {
    let parent = path.parent().context("持久化路径没有父目录")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("无法创建持久化目录 {}", parent.display()))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("无法在 {} 中创建临时文件", parent.display()))?;
    temporary.write_all(content).context("无法写入临时文件")?;
    if let Some(permissions) = permissions {
        temporary
            .as_file()
            .set_permissions(permissions)
            .context("无法设置临时文件权限")?;
    }
    temporary.as_file().sync_all().context("无法同步临时文件")?;
    temporary
        .persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("无法提交文件 {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
#[path = "tests/atomic_file_tests.rs"]
mod tests;
