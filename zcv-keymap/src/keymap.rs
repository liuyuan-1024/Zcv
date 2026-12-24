//! 快捷键加载与解析。
//! 此文件是 `zcv-keymap` crate 的公共入口。
//!
//! 内置平台快捷键随程序发布，由 GPUI 的键位表统一负责命令分发与界面反向查询。

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
compile_error!("Zcv 快捷键仅支持 macOS 和 Windows");

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod loader;

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub use loader::{display_shortcut, init};
