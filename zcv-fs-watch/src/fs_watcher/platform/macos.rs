use anyhow::{Context as _, Result};
use std::path::Path;

pub(in crate::fs_watcher) fn path_case_sensitive(path: &Path) -> Result<bool> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt as _};

    let c_path = CString::new(path.as_os_str().as_bytes())
        .with_context(|| format!("文件系统路径包含无效字节：{}", path.display()))?;
    let result = unsafe { libc::pathconf(c_path.as_ptr(), libc::_PC_CASE_SENSITIVE) };
    match result {
        0 => Ok(false),
        1 => Ok(true),
        value => Err(anyhow::anyhow!(
            "无法查询路径大小写语义：{}（pathconf 返回 {value}，系统错误：{}）",
            path.display(),
            std::io::Error::last_os_error()
        )),
    }
}
