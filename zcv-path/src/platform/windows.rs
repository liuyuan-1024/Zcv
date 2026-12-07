//! Windows 名称校对后端：通过 Win32 `CompareStringEx` 使用固定中文拼音与数字自然排序。

use std::{cmp::Ordering, ffi::c_void, ptr};

const NORM_IGNORECASE: u32 = 0x0000_0001;
const SORT_DIGITSASNUMBERS: u32 = 0x0000_0008;
const CSTR_LESS_THAN: i32 = 1;
const CSTR_EQUAL: i32 = 2;
const CSTR_GREATER_THAN: i32 = 3;

/// `"zh-CN\0"` UTF-16 编码；Windows 下 `zh-CN` 默认使用拼音校对。
const ZH_CN_LOCALE: [u16; 6] = [
    b'z' as u16,
    b'h' as u16,
    b'-' as u16,
    b'C' as u16,
    b'N' as u16,
    0,
];

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CompareStringEx(
        locale_name: *const u16,
        cmp_flags: u32,
        string1: *const u16,
        count1: i32,
        string2: *const u16,
        count2: i32,
        version_information: *const c_void,
        reserved: *mut c_void,
        param: isize,
    ) -> i32;
}

pub(super) fn compare_names(left: &str, right: &str) -> Ordering {
    if left.is_empty() || right.is_empty() {
        return left.len().cmp(&right.len());
    }
    let left_utf16: Vec<u16> = left.encode_utf16().collect();
    let right_utf16: Vec<u16> = right.encode_utf16().collect();
    let (Ok(left_len), Ok(right_len)) = (
        i32::try_from(left_utf16.len()),
        i32::try_from(right_utf16.len()),
    ) else {
        return left.cmp(right);
    };
    let result = unsafe {
        CompareStringEx(
            ZH_CN_LOCALE.as_ptr(),
            NORM_IGNORECASE | SORT_DIGITSASNUMBERS,
            left_utf16.as_ptr(),
            left_len,
            right_utf16.as_ptr(),
            right_len,
            ptr::null(),
            ptr::null_mut(),
            0,
        )
    };
    match result {
        CSTR_LESS_THAN => Ordering::Less,
        CSTR_EQUAL => Ordering::Equal,
        CSTR_GREATER_THAN => Ordering::Greater,
        _ => left.cmp(right),
    }
}
