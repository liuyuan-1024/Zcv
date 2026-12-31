//! macOS 系统语言探测后端：通过 CoreFoundation 读取用户首选语言列表。

use std::ffi::{CStr, c_char, c_void};

type CFIndex = isize;
type CFStringEncoding = u32;

const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFLocaleCopyPreferredLanguages() -> *const c_void;
    fn CFArrayGetCount(the_array: *const c_void) -> CFIndex;
    fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: CFIndex) -> *const c_void;
    fn CFStringGetLength(the_string: *const c_void) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: CFStringEncoding) -> CFIndex;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: CFStringEncoding,
    ) -> u8;
    fn CFRelease(cf: *const c_void);
}

struct OwnedCf(*const c_void);

impl Drop for OwnedCf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

fn cf_string_to_rust(cf_str: *const c_void) -> Option<String> {
    if cf_str.is_null() {
        return None;
    }
    let len = unsafe { CFStringGetLength(cf_str) };
    if len <= 0 {
        return None;
    }
    let max_size = unsafe { CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) };
    if max_size < 0 {
        return None;
    }
    let buf_len = usize::try_from(max_size).ok()?.checked_add(1)?;
    let mut buffer = vec![0u8; buf_len];
    let ok = unsafe {
        CFStringGetCString(
            cf_str,
            buffer.as_mut_ptr().cast::<c_char>(),
            CFIndex::try_from(buf_len).ok()?,
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    let cstr = CStr::from_bytes_until_nul(&buffer).ok()?;
    cstr.to_str().ok().map(str::to_owned)
}

pub(super) fn system_locales() -> Vec<String> {
    let array_ptr = unsafe { CFLocaleCopyPreferredLanguages() };
    if array_ptr.is_null() {
        return Vec::new();
    }
    let _guard = OwnedCf(array_ptr);
    let count = unsafe { CFArrayGetCount(array_ptr) };
    if count <= 0 {
        return Vec::new();
    }
    let mut locales = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for idx in 0..count {
        let item = unsafe { CFArrayGetValueAtIndex(array_ptr, idx) };
        if let Some(tag) = cf_string_to_rust(item) {
            locales.push(tag);
        }
    }
    locales
}
