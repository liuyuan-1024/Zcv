//! Windows 默认浏览器预览后端：经 `AssocQueryStringW` 查询 `https` 默认浏览器并打开本地文件。

use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::Path, process::Command, ptr};

use anyhow::{Context as _, Result, ensure};

const ASSOCF_NONE: u32 = 0;
const ASSOCSTR_EXECUTABLE: i32 = 2;
const S_OK: i32 = 0;
const S_FALSE: i32 = 1;

const HTTPS_SCHEME: [u16; 6] = [
    b'h' as u16,
    b't' as u16,
    b't' as u16,
    b'p' as u16,
    b's' as u16,
    0,
];
const OPEN_VERB: [u16; 5] = [b'o' as u16, b'p' as u16, b'e' as u16, b'n' as u16, 0];

#[link(name = "shlwapi")]
unsafe extern "system" {
    fn AssocQueryStringW(
        flags: u32,
        str_kind: i32,
        assoc: *const u16,
        extra: *const u16,
        out: *mut u16,
        out_len: *mut u32,
    ) -> i32;
}

fn default_browser_executable() -> Result<OsString> {
    let mut len: u32 = 0;
    let first = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            HTTPS_SCHEME.as_ptr(),
            OPEN_VERB.as_ptr(),
            ptr::null_mut(),
            &mut len,
        )
    };
    ensure!(
        (first == S_FALSE || first == S_OK) && len > 1,
        "系统未配置 https 默认浏览器"
    );

    let mut buffer = vec![0u16; len as usize];
    let second = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_EXECUTABLE,
            HTTPS_SCHEME.as_ptr(),
            OPEN_VERB.as_ptr(),
            buffer.as_mut_ptr(),
            &mut len,
        )
    };
    ensure!(second == S_OK && len > 1, "无法读取系统默认浏览器路径");
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(len as usize);
    ensure!(end > 0, "系统默认浏览器路径为空");
    Ok(OsString::from_wide(&buffer[..end]))
}

pub(super) fn open_in_default_browser(path: &Path) -> Result<()> {
    let browser = default_browser_executable()?;
    let target = url::Url::from_file_path(path)
        .map_err(|()| anyhow::anyhow!("无法将本地路径转换为 file URL：{}", path.display()))?;
    Command::new(&browser)
        .arg(target.as_str())
        .spawn()
        .with_context(|| format!("无法启动默认浏览器（{}）", browser.to_string_lossy()))?;
    Ok(())
}
