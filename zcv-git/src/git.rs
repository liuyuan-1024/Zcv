//! Git 命令行的同步封装与输出解析。
//! 此文件是 `zcv-git` crate 的公共入口。

mod conflict;
mod paths;
mod repository;
mod status;

pub use conflict::{ConflictChoice, ConflictRegion, parse_conflict_regions, resolve_conflict};
pub use repository::{
    Branch, GitCancellation, GitHunkOperation, GitRepository, GitRevision, GraphCommit, HunkEdit,
    RealGitRepository, WorkingCopySnapshot, apply_hunk_edits_to_text, configured_user_name, init,
};
pub use status::{DiffStat, FileStatus, FileStatusTone, GitStatus, StatusCode};
