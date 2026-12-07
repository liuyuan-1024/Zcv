//! HTML 默认浏览器预览的平台后端选择入口。

use std::path::Path;

use anyhow::Result;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

/// 使用系统默认浏览器打开指定本地 HTML 文件；
/// 按 `https` 协议查询默认浏览器，避免 `.html` 关联给编辑器时弹回自身。
#[cfg(target_os = "macos")]
pub(super) fn open_in_default_browser(path: &Path) -> Result<()> {
    macos::open_in_default_browser(path)
}

#[cfg(target_os = "windows")]
pub(super) fn open_in_default_browser(path: &Path) -> Result<()> {
    windows::open_in_default_browser(path)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(super) fn open_in_default_browser(_path: &Path) -> Result<()> {
    anyhow::bail!("当前平台暂不支持自动查询系统默认浏览器")
}

#[cfg(all(test, target_os = "macos"))]
pub(super) fn default_browser_app_path() -> Result<std::path::PathBuf> {
    macos::default_browser_app_path()
}
