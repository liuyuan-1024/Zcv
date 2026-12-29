//! macOS 默认浏览器预览后端：经 LaunchServices 查询 `https://` 默认应用并打开本地文件。

use std::{
    ffi::{CStr, c_char, c_void},
    path::{Path, PathBuf},
    process::Command,
    ptr,
};

use anyhow::{Context as _, Result, bail, ensure};

type CFIndex = isize;
type CFStringEncoding = u32;
type CFURLPathStyle = isize;
type LSRolesMask = u32;

const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
const K_CF_URL_POSIX_PATH_STYLE: CFURLPathStyle = 0;
const K_LS_ROLES_VIEWER: LSRolesMask = 0x0000_0002;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFAllocatorNull: *const c_void;

    fn CFStringCreateWithBytesNoCopy(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: CFStringEncoding,
        is_external_representation: u8,
        contents_deallocator: *const c_void,
    ) -> *const c_void;

    fn CFStringGetLength(the_string: *const c_void) -> CFIndex;

    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: CFStringEncoding) -> CFIndex;

    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: CFStringEncoding,
    ) -> u8;

    fn CFURLCreateWithString(
        allocator: *const c_void,
        url_string: *const c_void,
        base_url: *const c_void,
    ) -> *const c_void;

    fn CFURLCopyFileSystemPath(an_url: *const c_void, path_style: CFURLPathStyle) -> *const c_void;

    fn CFRelease(cf: *const c_void);
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn LSCopyDefaultApplicationURLForURL(
        in_url: *const c_void,
        in_role_mask: LSRolesMask,
        out_error: *mut *const c_void,
    ) -> *const c_void;
}

struct CFHandle(*const c_void);

impl CFHandle {
    fn from_utf8_borrowed(text: &str) -> Result<Self> {
        let len = CFIndex::try_from(text.len()).context("字符串长度超出范围")?;
        let ptr = unsafe {
            CFStringCreateWithBytesNoCopy(
                ptr::null(),
                text.as_ptr(),
                len,
                K_CF_STRING_ENCODING_UTF8,
                0,
                kCFAllocatorNull,
            )
        };
        ensure!(!ptr.is_null(), "无法构造 CoreFoundation 字符串");
        Ok(Self(ptr))
    }

    fn to_rust_string(&self) -> Result<String> {
        let utf16_len = unsafe { CFStringGetLength(self.0) };
        let max_bytes =
            unsafe { CFStringGetMaximumSizeForEncoding(utf16_len, K_CF_STRING_ENCODING_UTF8) };
        let capacity = usize::try_from(max_bytes)
            .context("默认浏览器路径长度无效")?
            .saturating_add(1);
        let mut buffer = vec![0u8; capacity];
        let ok = unsafe {
            CFStringGetCString(
                self.0,
                buffer.as_mut_ptr().cast::<c_char>(),
                CFIndex::try_from(buffer.len()).context("缓冲区长度超出范围")?,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        ensure!(ok != 0, "无法读取默认浏览器路径");
        let text = CStr::from_bytes_until_nul(&buffer)
            .context("默认浏览器路径缺少终止符")?
            .to_str()
            .context("默认浏览器路径不是有效 UTF-8")?;
        ensure!(!text.is_empty(), "系统未配置默认浏览器");
        Ok(text.to_owned())
    }
}

impl Drop for CFHandle {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

pub(super) fn default_browser_app_path() -> Result<PathBuf> {
    let probe = CFHandle::from_utf8_borrowed("https://example.com")?;
    let probe_url = unsafe { CFURLCreateWithString(ptr::null(), probe.0, ptr::null()) };
    ensure!(!probe_url.is_null(), "无法构造 https 探测 URL");
    let probe_url = CFHandle(probe_url);

    let mut error: *const c_void = ptr::null();
    let app_url =
        unsafe { LSCopyDefaultApplicationURLForURL(probe_url.0, K_LS_ROLES_VIEWER, &mut error) };
    if !error.is_null() {
        let _error = CFHandle(error);
    }
    ensure!(!app_url.is_null(), "系统未配置 https 默认浏览器");
    let app_url = CFHandle(app_url);

    let fs_path = unsafe { CFURLCopyFileSystemPath(app_url.0, K_CF_URL_POSIX_PATH_STYLE) };
    ensure!(!fs_path.is_null(), "无法解析默认浏览器应用路径");
    let path = CFHandle(fs_path).to_rust_string()?;
    Ok(PathBuf::from(path))
}

pub(super) fn open_in_default_browser(path: &Path) -> Result<()> {
    let browser_app = default_browser_app_path()?;
    let output = Command::new("/usr/bin/open")
        .arg("-a")
        .arg(&browser_app)
        .arg("--")
        .arg(path)
        .output()
        .with_context(|| format!("无法启动默认浏览器（{}）", browser_app.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if stderr.is_empty() {
            bail!(
                "启动默认浏览器（{}）失败，退出码 {}",
                browser_app.display(),
                output.status
            );
        }
        bail!("启动默认浏览器（{}）失败：{stderr}", browser_app.display());
    }
    Ok(())
}
