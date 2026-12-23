use anyhow::Result;
use std::{io, mem, path::Path, ptr};

pub(in crate::fs_watcher) fn path_case_sensitive(path: &Path) -> Result<bool> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, FILE_CASE_SENSITIVE_INFO, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FileCaseSensitiveInfo, GetFileInformationByHandleEx, OPEN_EXISTING,
        },
    };

    const FILE_CS_FLAG_CASE_SENSITIVE_DIR: u32 = 0x0000_0001;

    let wide_path = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let handle = unsafe {
        CreateFileW(
            wide_path.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        anyhow::bail!(
            "无法打开路径以查询大小写语义：{}：{}",
            path.display(),
            io::Error::last_os_error()
        );
    }

    let mut info = FILE_CASE_SENSITIVE_INFO::default();
    let result = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileCaseSensitiveInfo,
            (&mut info as *mut FILE_CASE_SENSITIVE_INFO).cast(),
            mem::size_of::<FILE_CASE_SENSITIVE_INFO>() as u32,
        )
    };
    let error = if result == 0 {
        Some(io::Error::last_os_error())
    } else {
        None
    };
    unsafe { CloseHandle(handle) };

    if let Some(error) = error {
        return Err(anyhow::anyhow!(
            "无法查询路径大小写语义：{}：{}",
            path.display(),
            error
        ));
    }

    Ok(info.Flags & FILE_CS_FLAG_CASE_SENSITIVE_DIR != 0)
}
