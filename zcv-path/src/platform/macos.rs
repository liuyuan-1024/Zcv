//! macOS 名称校对后端：通过 CoreFoundation 使用固定中文拼音与数字自然排序。

use std::{cmp::Ordering, ffi::c_void, ptr, sync::LazyLock};

type CFIndex = isize;
type CFOptionFlags = usize;
type CFStringEncoding = u32;
type CFComparisonResult = isize;

const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
const K_CF_COMPARE_CASE_INSENSITIVE: CFOptionFlags = 1;
const K_CF_COMPARE_NUMERIC: CFOptionFlags = 64;
const K_CF_COMPARE_LESS_THAN: CFComparisonResult = -1;
const K_CF_COMPARE_EQUAL_TO: CFComparisonResult = 0;

#[repr(C)]
struct CFRange {
    location: CFIndex,
    length: CFIndex,
}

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

    fn CFLocaleCreate(allocator: *const c_void, locale_identifier: *const c_void) -> *const c_void;

    fn CFStringCompareWithOptionsAndLocale(
        the_string1: *const c_void,
        the_string2: *const c_void,
        range_to_compare: CFRange,
        compare_options: CFOptionFlags,
        locale: *const c_void,
    ) -> CFComparisonResult;

    fn CFRelease(cf: *const c_void);
}

struct CFHandle(*const c_void);

impl CFHandle {
    fn from_utf8_borrowed(text: &str) -> Option<Self> {
        let len = CFIndex::try_from(text.len()).ok()?;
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
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }
}

impl Drop for CFHandle {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}

/// 进程级只读拼音区域设置句柄；创建后只读共享，随进程结束释放。
struct PinyinLocale(*const c_void);

unsafe impl Send for PinyinLocale {}
unsafe impl Sync for PinyinLocale {}

static PINYIN_LOCALE: LazyLock<PinyinLocale> = LazyLock::new(|| {
    let identifier =
        CFHandle::from_utf8_borrowed("zh-Hans@collation=pinyin").expect("应能构造拼音区域标识");
    let locale = unsafe { CFLocaleCreate(ptr::null(), identifier.0) };
    assert!(!locale.is_null(), "CoreFoundation 拼音区域设置必须可用");
    PinyinLocale(locale)
});

pub(super) fn compare_names(left: &str, right: &str) -> Ordering {
    if left.is_empty() || right.is_empty() {
        return left.len().cmp(&right.len());
    }
    let (Some(left_cf), Some(right_cf)) = (
        CFHandle::from_utf8_borrowed(left),
        CFHandle::from_utf8_borrowed(right),
    ) else {
        return left.cmp(right);
    };
    let range = CFRange {
        location: 0,
        length: unsafe { CFStringGetLength(left_cf.0) },
    };
    let result = unsafe {
        CFStringCompareWithOptionsAndLocale(
            left_cf.0,
            right_cf.0,
            range,
            K_CF_COMPARE_CASE_INSENSITIVE | K_CF_COMPARE_NUMERIC,
            PINYIN_LOCALE.0,
        )
    };
    if result == K_CF_COMPARE_LESS_THAN {
        Ordering::Less
    } else if result == K_CF_COMPARE_EQUAL_TO {
        Ordering::Equal
    } else {
        Ordering::Greater
    }
}
