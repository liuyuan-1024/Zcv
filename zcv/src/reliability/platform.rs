//! 图形应用尚未就绪或没有窗口时的启动错误呈现。
#[cfg(target_os = "macos")]
pub(super) fn show_error(message: &str) {
    let result = std::process::Command::new("/usr/bin/osascript")
        .arg("-e").arg("on run argv\ndisplay alert \"Zcv 诊断错误\" message (item 1 of argv) as critical\nend run")
        .arg(message).status();
    if !matches!(result, Ok(status) if status.success()) {
        eprintln!("Zcv 无法呈现启动错误：{message}");
    }
}
#[cfg(target_os = "windows")]
pub(super) fn show_error(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::PCWSTR;
    let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "Zcv 诊断错误".encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub(super) fn show_error(message: &str) {
    eprintln!("Zcv 启动失败：{message}");
}
