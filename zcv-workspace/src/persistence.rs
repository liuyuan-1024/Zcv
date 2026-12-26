//! 工作区持久化边界：应用存储目录与项目身份哈希。
//!
//! 布局状态与窗口边界共用同一套键控机制，保证两个文件域中的项目身份一致。

use std::path::{Path, PathBuf};

use gpui::{App, Global};
use zcv_path::stable_identity;

/// 应用级工作区存储位置；由宿主在创建工作区前显式安装。
/// 最近项目、布局与窗口边界共享此目录，生命周期与当前 App 一致。
pub struct WorkspaceStorage {
    directory: PathBuf,
}

impl Global for WorkspaceStorage {}

impl WorkspaceStorage {
    pub fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    pub(crate) fn directory(cx: &App) -> &Path {
        &cx.global::<Self>().directory
    }
}

/// 工作区（有序根集合）的身份：固定 FNV-1a 64 位哈希的十六进制形式。
/// 空工作区使用固定标识；同一工作区在所有持久化文件中共用同一身份。
/// 单根工作区的身份与历史单根格式一致（单元素拼接即自身），升级后已有布局记录不失效。
pub(crate) fn workspace_identity(roots: &[PathBuf]) -> String {
    let identity = if roots.is_empty() {
        "__empty__".to_owned()
    } else {
        roots
            .iter()
            .map(|root| stable_identity(root))
            .collect::<Vec<_>>()
            .join("\u{1f}")
    };
    // 固定 FNV-1a，避免依赖 DefaultHasher 的跨版本实现细节。
    let hash = identity.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    format!("{hash:016x}")
}

#[cfg(test)]
#[path = "persistence/tests/persistence_tests.rs"]
pub(crate) mod tests;
