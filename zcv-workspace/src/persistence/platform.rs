//! 工作区文件提交的平台后端；业务层只依赖覆盖提交语义。

use std::path::Path;

use anyhow::{Context as _, Result};

#[cfg(not(target_os = "windows"))]
pub(super) fn replace_file(temporary: &Path, destination: &Path) -> Result<()> {
    std::fs::rename(temporary, destination)
        .with_context(|| format!("无法提交文件 {}", destination.display()))
}

#[cfg(target_os = "windows")]
pub(super) fn replace_file(temporary: &Path, destination: &Path) -> Result<()> {
    use std::{io, iter, os::windows::ffi::OsStrExt as _};
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let temporary = temporary
        .as_os_str()
        .encode_wide()
        .chain(iter::once(0))
        .collect::<Vec<_>>();
    let destination_wide = destination
        .as_os_str()
        .encode_wide()
        .chain(iter::once(0))
        .collect::<Vec<_>>();
    // 两条路径都来自存活的以 NUL 结尾的 UTF-16 缓冲区；调用不接管内存所有权。
    let result = unsafe {
        MoveFileExW(
            temporary.as_ptr(),
            destination_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error())
            .with_context(|| format!("无法提交文件 {}", destination.display()));
    }
    Ok(())
}
