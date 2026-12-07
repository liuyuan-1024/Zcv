//! 路径展示顺序；不参与路径身份、文件系统比较或祖先归并。

use std::{cmp::Ordering, path::Path};

use crate::platform;

/// 按路径分量自然排序，不按目录或文件分组。
/// 中文按拼音、数字按数值比较；忽略大小写，校对等价时按原始路径区分身份。
pub fn compare_natural_paths(left: &Path, right: &Path) -> Ordering {
    compare_paths(left, right, None)
}

/// 逐层目录优先，再使用与自然路径顺序相同的名称校对规则。
/// 布尔值表示路径本身是否为目录；中间路径分量始终视为目录。
pub fn compare_tree_entries(
    (left, left_is_dir): (&Path, bool),
    (right, right_is_dir): (&Path, bool),
) -> Ordering {
    compare_paths(left, right, Some((left_is_dir, right_is_dir)))
}

fn compare_paths(left: &Path, right: &Path, directories: Option<(bool, bool)>) -> Ordering {
    let mut left_parts = left.components().peekable();
    let mut right_parts = right.components().peekable();
    loop {
        match (left_parts.next(), right_parts.next()) {
            (Some(left_part), Some(right_part)) => {
                if let Some((left_is_dir, right_is_dir)) = directories {
                    let left_dir = left_parts.peek().is_some() || left_is_dir;
                    let right_dir = right_parts.peek().is_some() || right_is_dir;
                    let kind = right_dir.cmp(&left_dir);
                    if !kind.is_eq() {
                        return kind;
                    }
                }
                let names = platform::compare_names(
                    &left_part.as_os_str().to_string_lossy(),
                    &right_part.as_os_str().to_string_lossy(),
                );
                if !names.is_eq() {
                    return names;
                }
            }
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            // 校对等价不等于路径身份相同，尤其是大小写、前导零与非 UTF-8 路径。
            (None, None) => return left.cmp(right),
        }
    }
}
