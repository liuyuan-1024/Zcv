//! 文件系统语义的唯一入口；监听注册和事件生命周期归 FsWatcher。
use anyhow::Result;
use std::path::Path;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(all(unix, not(target_os = "macos")))]
mod unix;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos::path_case_sensitive;
#[cfg(all(unix, not(target_os = "macos")))]
use unix::path_case_sensitive;
#[cfg(target_os = "windows")]
use windows::path_case_sensitive;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FileSystemSemantics {
    pub(super) case_sensitive: bool,
    pub(super) requires_poll_watcher: bool,
}
pub(super) fn path_semantics(path: &Path) -> Result<FileSystemSemantics> {
    Ok(FileSystemSemantics {
        case_sensitive: path_case_sensitive(path)?,
        requires_poll_watcher: requires_poll_watcher(path),
    })
}

#[cfg(target_os = "linux")]
use unix::requires_poll_watcher;
#[cfg(not(target_os = "linux"))]
fn requires_poll_watcher(_: &Path) -> bool {
    false
}

#[cfg(not(any(unix, target_os = "windows")))]
fn path_case_sensitive(path: &Path) -> Result<bool> {
    anyhow::bail!("当前平台无法查询路径大小写语义：{}", path.display())
}
