//! Windows 系统语言探测后端：通过 `GetUserDefaultLocaleName` 读取用户区域标识。

use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
use windows_sys::Win32::System::SystemServices::LOCALE_NAME_MAX_LENGTH;

pub(super) fn system_locales() -> Vec<String> {
    let mut buffer = [0u16; LOCALE_NAME_MAX_LENGTH as usize];
    let len = unsafe { GetUserDefaultLocaleName(buffer.as_mut_ptr(), buffer.len() as i32) };
    if len <= 1 {
        return Vec::new();
    }
    // 返回长度包含末尾的 NUL 终止符。
    let tag = String::from_utf16_lossy(&buffer[..(len as usize - 1)]);
    if tag.is_empty() {
        Vec::new()
    } else {
        vec![tag]
    }
}
