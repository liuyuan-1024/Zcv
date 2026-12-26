//! 最近项目列表持久化。
//!
//! 数据存储在当前 App 的 `WorkspaceStorage` 目录下的 `recent_projects.json`，最多保留 20 条。

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use gpui::App;
use serde::{Deserialize, Serialize};
use zcv_path::AbsolutePathBuf;

use crate::WorkspaceStorage;

// ═══ 数据 ════════════════════════════════════════════════════════

/// 一条最近项目记录：一个工作区的有序根集合。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ProjectEntry {
    pub(crate) paths: Vec<String>,
}

impl ProjectEntry {
    /// 显示名：各根末段以顿号连接。
    pub(crate) fn label(&self) -> String {
        self.paths
            .iter()
            .map(|path| {
                Path::new(path)
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join("、")
    }

    /// 过滤匹配文本：全部根路径拼接（与显示名一起参与模糊匹配）。
    pub(crate) fn search_text(&self) -> String {
        self.paths.join(" ")
    }
}

#[derive(Serialize, Deserialize)]
struct RecentProjectsFile {
    recent: Vec<ProjectEntry>,
}

// ═══ 路径 ════════════════════════════════════════════════════════

fn recent_path(cx: &App) -> PathBuf {
    WorkspaceStorage::directory(cx).join("recent_projects.json")
}

// ═══ 读写 ════════════════════════════════════════════════════════

/// 从磁盘加载最近项目列表。
pub(crate) fn load_recent_projects(cx: &App) -> Vec<ProjectEntry> {
    read_recent_projects(&recent_path(cx)).unwrap_or_default()
}

fn read_recent_projects(path: &Path) -> anyhow::Result<Vec<ProjectEntry>> {
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).context("读取最近项目列表失败"),
    };
    let file: RecentProjectsFile =
        serde_json::from_slice(&content).context("解析最近项目列表失败")?;
    Ok(file.recent)
}

fn write_recent_projects(path: &Path, projects: Vec<ProjectEntry>) -> anyhow::Result<()> {
    let content = serde_json::to_vec_pretty(&RecentProjectsFile { recent: projects })
        .context("序列化最近项目列表失败")?;
    zcv_atomic_file::atomic_write(path, &content, None)
}

/// 返回最近的仍有效工作区（至少一个根仍存在）。
///
/// 每个根必须是带名称的绝对目录。这样不会把从 `.app` 启动时的 `/` 或旧版本曾写入的相对路径 `.` 当成项目重新打开。
///
/// 失效记录只在此处读取时跳过，不清理写回。
pub fn most_recent_valid_project(cx: &App) -> Option<Vec<PathBuf>> {
    load_recent_projects(cx)
        .iter()
        .find_map(valid_project_paths)
}

/// 条目中仍有效的根集合；全部失效时条目视为失效。
pub(crate) fn valid_project_paths(entry: &ProjectEntry) -> Option<Vec<PathBuf>> {
    let paths = entry
        .paths
        .iter()
        .filter_map(|path| canonical_project_path(Path::new(path)))
        .collect::<Vec<_>>();
    (!paths.is_empty()).then_some(paths)
}

/// 项目根必须是带名称的绝对目录（canonicalize 失败即视为失效）。
fn canonical_project_path(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() {
        return None;
    }
    let path = AbsolutePathBuf::canonicalize(path).ok()?.into_path_buf();
    (path.is_dir() && path.file_name().is_some()).then_some(path)
}

/// 从最近项目列表移除一条工作区记录（幂等，不存在时无副作用）。
pub fn remove_from_recent(paths: &[String], cx: &App) -> anyhow::Result<()> {
    let path = recent_path(cx);
    let mut projects = read_recent_projects(&path)?;
    let before = projects.len();
    projects.retain(|p| p.paths != paths);
    // 列表未变化时不写盘，避免无谓 IO
    if projects.len() == before {
        return Ok(());
    }
    write_recent_projects(&path, projects)
}

/// 把工作区记录移到列表首位。
pub fn add_to_recent(paths: &[PathBuf], cx: &App) -> anyhow::Result<()> {
    replace_recent_project(&[], paths, cx)
}

/// 在一次提交中替换工作区根集合记录；空的新集合只移除旧记录。
pub(crate) fn replace_recent_project(
    old_roots: &[PathBuf],
    new_roots: &[PathBuf],
    cx: &App,
) -> anyhow::Result<()> {
    replace_recent_project_at(&recent_path(cx), old_roots, new_roots)
}

fn replace_recent_project_at(
    path: &Path,
    old_roots: &[PathBuf],
    new_roots: &[PathBuf],
) -> anyhow::Result<()> {
    // 旧根可能已被重命名或删除，身份比较不能依赖它仍存在。
    let old_paths = old_roots
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let new_paths = new_roots
        .iter()
        .filter_map(|path| canonical_project_path(path))
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let mut projects = read_recent_projects(path)?;
    let previous = projects.clone();
    projects.retain(|entry| entry.paths != old_paths && entry.paths != new_paths);
    if !new_paths.is_empty() {
        projects.insert(0, ProjectEntry { paths: new_paths });
    }
    projects.truncate(20);
    if projects != previous {
        write_recent_projects(path, projects)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests/storage_tests.rs"]
mod tests;
