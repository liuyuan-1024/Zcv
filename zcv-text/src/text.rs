//! Zcv 的纯文本内核。
//! 此文件是 `zcv-text` crate 的公共入口。
//!
//! 不直接负责 UI 渲染、文件 IO、LSP 协议、语法树生成或项目级索引。
//! 仅专注于文本存储、坐标模型、事务变异、历史系统与只读快照。

mod buffer;
mod config;
mod diff;
mod encoding;
mod errors;
mod indent;
mod line_endings;
mod movement;
mod position_map;
mod save_format;
mod search;
mod slicing;
mod snapshot;
mod storage;
mod text_changes;
mod tracking;
mod transaction;
mod types;
pub mod word_diff;

pub use buffer::{
    Buffer, EditedBufferSnapshot, HistoryEditOutcome, is_inside_word_in_range,
    movement_boundary_in_text, surrounding_word_in_range,
};
pub use config::{BufferConfig, LargeFilePolicy, LargeTransactionPolicy, WordBoundaryPolicy};
pub use diff::diff_edits;
pub use encoding::{DecodeError, TextEncoding};
pub use errors::{
    AnchorError, CoordinateError, EditError, StorageError, TextError, TextResult, TransactionError,
};
pub use indent::LineIndent;
pub use line_endings::{LineEnding, normalize_arc_to_lf, normalize_to_lf};
pub use movement::{MovementDirection, MovementUnit};
pub use position_map::{Affinity, MappingResult, PositionMap, Stickiness};
pub use search::{
    PreparedSearchQuery, RegexSearchResult, SearchError, SearchMatch, SearchQuery,
    SearchQueryResult, SearchResult, regex_replacement_for_match, regex_replacements_in_text,
};
pub use slicing::{LineContent, LineSlice, TextSlice};
pub use snapshot::Snapshot;
pub use storage::{TextRead, TextSummary};
pub use text_changes::{PatchEdit, TextChangeBatch, TextPatch, TextSubscription};
pub use tracking::Anchor;
pub use transaction::{
    Edit, EditOperation, TransactionMergePolicy, TransactionMetadata, TransactionSource,
};
pub use types::{
    BufferId, BufferVersion, ByteOffset, CharOffset, Line, LineRange, LogicalColumn, Position,
    TextRange, TransactionId, Utf16Offset,
};
