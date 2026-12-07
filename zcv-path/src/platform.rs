//! 路径语义的平台后端。
//!
//! 承载本机路径字符串语法、Windows 扩展路径前缀转换与系统原生名称校对；
//! 值类型、相对路径规范化、稳定身份与路径逐层排序逻辑留在上层模块。

use std::{cmp::Ordering, path::Path};

use super::PathStyle;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "windows")]
pub(super) const fn local_style() -> PathStyle {
    PathStyle::Windows
}

#[cfg(not(target_os = "windows"))]
pub(super) const fn local_style() -> PathStyle {
    PathStyle::Unix
}

/// 用于缓存键和工作区持久化的稳定路径身份。
///
/// Windows 上移除可安全转换的 `\\?\` 扩展前缀并把分隔符统一为 `/`；
/// 其它平台直接返回路径文本。
#[cfg(target_os = "windows")]
pub(super) fn stable_identity(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = text
        .strip_prefix(r"\\?\UNC\")
        .map(|unc| format!(r"\\{unc}"))
        .or_else(|| text.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| text.into_owned());
    text.replace('\\', "/")
}

#[cfg(not(target_os = "windows"))]
pub(super) fn stable_identity(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 按固定中文拼音与数字自然顺序比较单个路径分量名称，忽略大小写。
#[cfg(target_os = "macos")]
pub(super) fn compare_names(left: &str, right: &str) -> Ordering {
    macos::compare_names(left, right)
}

#[cfg(target_os = "windows")]
pub(super) fn compare_names(left: &str, right: &str) -> Ordering {
    windows::compare_names(left, right)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(super) fn compare_names(left: &str, right: &str) -> Ordering {
    left.to_lowercase().cmp(&right.to_lowercase())
}
