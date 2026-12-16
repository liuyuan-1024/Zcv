//! Git 分组的成员语义与有序文件集合，不包含界面或文档投影状态。
use super::RepositorySnapshot;
use std::path::{Path, PathBuf};
use zcv_git::{FileStatus, GitRevision, StatusCode};
use zcv_path::compare_tree_entries;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectDiffKind {
    Staged,
    Unstaged,
    Conflict,
}

impl ProjectDiffKind {
    pub fn revisions(self) -> &'static [GitRevision] {
        match self {
            Self::Staged => &[GitRevision::Head, GitRevision::Index],
            Self::Unstaged => &[GitRevision::Index],
            Self::Conflict => &[],
        }
    }
    pub fn includes(self, status: FileStatus) -> bool {
        match self {
            Self::Staged => status.has_staged(),
            Self::Unstaged => status.has_unstaged(),
            Self::Conflict => matches!(status, FileStatus::Unmerged),
        }
    }
    pub fn base_revision(self) -> GitRevision {
        match self {
            Self::Staged => GitRevision::Head,
            Self::Unstaged | Self::Conflict => GitRevision::Index,
        }
    }
    pub fn is_deleted(self, status: FileStatus) -> bool {
        matches!(
            (self, status),
            (
                Self::Staged,
                FileStatus::Tracked {
                    index_status: StatusCode::Deleted,
                    ..
                }
            ) | (
                Self::Unstaged,
                FileStatus::Tracked {
                    worktree_status: StatusCode::Deleted,
                    ..
                }
            )
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitChangeFile {
    pub path: PathBuf,
    pub status: FileStatus,
}

/// 仓库与比较范围明确的派生集合；文件内容和编辑状态仍由源文档拥有。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffFileList {
    pub repository: Option<PathBuf>,
    pub kind: ProjectDiffKind,
    pub files: Vec<GitChangeFile>,
}

/// 每次从权威快照派生；路径归属以最内层仓库为准。
pub fn diff_file_list<'a>(
    kind: ProjectDiffKind,
    workdir: Option<&Path>,
    repositories: impl IntoIterator<Item = (&'a Path, Option<&'a RepositorySnapshot>)>,
) -> DiffFileList {
    let mut list = DiffFileList {
        repository: workdir.map(Path::to_path_buf),
        kind,
        files: Vec::new(),
    };
    let Some(workdir) = workdir else {
        return list;
    };
    let repositories: Vec<_> = repositories.into_iter().collect();
    let Some((_, Some(snapshot))) = repositories.iter().find(|(path, _)| *path == workdir) else {
        return list;
    };
    let mut files = snapshot
        .statuses_by_path
        .iter()
        .filter_map(|(relative, entry)| {
            let path = workdir.join(relative.as_path());
            let owner = repositories
                .iter()
                .filter(|(candidate, _)| path.starts_with(candidate))
                .max_by_key(|(candidate, _)| candidate.components().count())
                .map(|(candidate, _)| *candidate);
            (kind.includes(entry.status) && owner == Some(workdir)).then_some(GitChangeFile {
                path,
                status: entry.status,
            })
        })
        .collect::<Vec<_>>();
    files.sort_by(|a, b| compare_tree_entries((&a.path, false), (&b.path, false)));
    list.files = files;
    list
}

#[cfg(test)]
#[path = "tests/diff_file_list_tests.rs"]
mod tests;
