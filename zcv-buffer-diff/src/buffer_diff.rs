//! 单个文件的版本化 diff 状态实体与不可变快照。
//! 此文件是 `zcv-buffer-diff` crate 的公共入口。

mod entity;
mod snapshot;

pub use entity::{BufferDiff, BufferDiffEvent, BufferDiffInput, DiffOperations};
pub use snapshot::{
    BufferDiffSnapshot, DiffHunk, DiffHunkKind, DiffHunkStaging, DiffHunkSummary, PendingHunk,
    PendingSense, diff_line_boundary,
};
