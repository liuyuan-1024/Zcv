//! 项目数据层：仓库发现与 git 状态编排、项目快照。
//! 此文件是 `zcv-project` crate 的公共入口。

mod buffer_store;
mod directory_chain;
mod document_index;
mod git_store;
mod image_store;
mod project_store;
mod search;
mod text_file;
pub use text_file::{BufferLoadError, BufferSaveError, UnsupportedTextReason};

#[cfg(test)]
#[path = "tests/support.rs"]
mod test_support;

mod worktree;

pub use directory_chain::{AutoFoldDir, auto_fold_dirs};
pub use git_store::{
    ConflictSet, ConflictSetChanged, ConflictSetSnapshot, DiffFileList, GitChangeFile,
    GitJobStatus, GitOperationKind, GitOperationOutcome, GitScanState, GitStatusSnapshot, GitStore,
    GitStoreEvent, ProjectDiffKind, RemoteOperationState, RepositorySnapshot, RevisionLoadResult,
    StatusEntry, diff_file_list,
};
pub use image_store::{ImageDocument, ImageDocumentEvent, image_format_for_path};
pub use project_store::{
    FileSaveConflictPolicy, FileWatcherError, FileWatcherOperation, Project, ProjectEvent, TrashId,
    TrashRestoreError,
};
pub use search::{
    RegexSearchResult, SearchQuery, SearchQueryResult, SearchResult, regex_replacement_for_match,
    regex_replacements_in_text,
};
pub use worktree::{
    WorktreeEntry, new_entry_destination, owning_workspace_root, rename_destination, translate_path,
};
