//! Editor 与具体文本 Buffer 之间的组合文档边界。
//! 此文件是 `zcv-multi-buffer` crate 的公共入口。
//!
//! 普通组合文档按自然路径顺序组织 excerpts；项目差异组合文档默认按树形自然顺序组织，也可由宿主指定分组键。
//! 普通编辑器是「整文件单 excerpt」的组合文档；差异投影在稳定 excerpts 上叠加输出变换。

mod path_key;
mod store;

pub use path_key::PathOrder;
pub(crate) use path_key::{PathKey, PathKeyIndex};
pub use store::{
    AppendedExcerpts, DiffDisplaySnapshot, DiffExcerptRanges, DiffFile, DiffHunkSource,
    DiffRowStatus, DisplayHunk, ExcerptAnchor, ExcerptBoundary, ExcerptDiffKind, ExcerptLocation,
    ExcerptRange, ExcerptSnapshot, IndentGuide, MultiBuffer, MultiBufferAnchor, MultiBufferBytes,
    MultiBufferChunk, MultiBufferCoordinateCursor, MultiBufferEvent, MultiBufferHistoryOutcome,
    MultiBufferLineCursor, MultiBufferOffset, MultiBufferRange, MultiBufferSnapshot,
    MultiBufferSource, MultiBufferSubscription, OutlineEntry, ResolvedDiffHunk, SplitDiffFileBase,
    WordDiffs,
};
