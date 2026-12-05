//! Locator：有序集合中的稳定位置标识。
//!
//! 对齐 text::Locator：用分数索引在相邻标识之间插入新标识，无需重编号已有元素。
//! 初始集合应使用 `Locator::between(min, max)`，为前后插入都留出空间。

use std::iter;

/// 有序集合中的一个稳定位置标识。
///
/// 比较按字典序进行；已存在的标识在插入新标识后保持不变，因此以 Locator 为键的顺序不会因编辑而失稳。
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Clone)]
pub(crate) struct Locator(Vec<u64>);

impl Locator {
    pub(crate) fn min() -> Self {
        Self(vec![u64::MIN])
    }

    pub(crate) fn max() -> Self {
        Self(vec![u64::MAX])
    }

    /// 返回严格位于 `lhs` 与 `rhs` 之间的新标识。
    ///
    /// 调用方保证 `lhs < rhs`；两者相等或逆序时行为未定义。
    pub(crate) fn between(lhs: &Self, rhs: &Self) -> Self {
        let lhs = lhs.0.iter().copied().chain(iter::repeat(u64::MIN));
        let rhs = rhs.0.iter().copied().chain(iter::repeat(u64::MAX));
        let mut location = Vec::new();
        for (lhs, rhs) in lhs.zip(rhs) {
            // 这个位移很关键：它让连续输入的常见情形产生尽量短的标识。
            let mid = lhs + ((rhs.saturating_sub(lhs)) >> 48);
            location.push(mid);
            if mid > lhs {
                break;
            }
        }
        Self(location)
    }
}

impl Default for Locator {
    fn default() -> Self {
        Self::min()
    }
}

#[cfg(test)]
#[path = "tests/locator_tests.rs"]
mod tests;
