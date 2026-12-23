//! 查询监听路径所在文件系统的大小写语义。

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
pub(super) use macos::path_case_sensitive;
#[cfg(target_os = "windows")]
pub(super) use windows::path_case_sensitive;
