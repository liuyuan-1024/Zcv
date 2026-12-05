//! 工作区持久化边界：应用存储目录、项目身份哈希与原子写盘。
//!
//! 布局状态与窗口边界共用同一套键控与提交机制，保证两个文件域中的项目身份一致。

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use gpui::{App, Global};
use zcv_path::stable_identity;

mod platform;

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

/// 原子写盘：先写临时文件再重命名提交，避免中断留下半截文件。
/// 目录按需创建；平台后端直接覆盖提交，不提前删除旧文件。
pub(crate) fn atomic_write(path: &Path, content: &[u8]) -> Result<()> {
    let parent = path.parent().context("持久化路径没有父目录")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("无法创建持久化目录 {}", parent.display()))?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, content)
        .with_context(|| format!("无法写入临时文件 {}", temporary.display()))?;
    platform::replace_file(&temporary, path)
}

#[cfg(test)]
#[path = "persistence/tests/persistence_tests.rs"]
mod tests;
