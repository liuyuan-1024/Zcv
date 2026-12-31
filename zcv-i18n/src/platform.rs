//! 跨平台系统语言探测入口。

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod unsupported;
#[cfg(target_os = "windows")]
mod windows;

/// 返回操作系统当前用户的首选语言标签列表（按优先级从高到低）。
pub(crate) fn system_locales() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        macos::system_locales()
    }
    #[cfg(target_os = "windows")]
    {
        windows::system_locales()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        unsupported::system_locales()
    }
}
