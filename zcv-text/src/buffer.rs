//! 可编辑 Buffer 的 public 入口与状态聚合。
//!
//! `buffer` 模块按能力域拆分，`Buffer` 的 public API 不依赖这些目录路径：
//! - `versioning`：BufferVersion、低成本 Snapshot 创建与过期判断
//! - `coordinates`：byte / char / UTF-16 / line 坐标转换与 grapheme 边界
//! - `movement`：Word / Identifier / Subword / Symbol 移动
//! - `edit_ops`：单范围文本变异入口
//! - `history`：Undo / Redo、历史合并与本地分支
//! - `transaction_pipeline`：事务准备、提交和 history 收尾
//! - `validation`：Buffer 级边界校验

use crate::{
    BufferConfig, BufferId, BufferVersion, LineEnding, TextEncoding, TransactionId,
    storage::RopeStorage,
    text_changes::TextChangeTopic,
    tracking::{EditLog, InsertionIndex},
};

mod coordinates;
mod derived;
mod edit_ops;
mod events;
mod history;
mod lifecycle;
mod movement;
mod replace;
mod slicing;
mod transaction_pipeline;
mod validation;
mod versioning;

pub use movement::{is_inside_word_in_range, movement_boundary_in_text, surrounding_word_in_range};
pub(crate) use movement::{is_inside_word_in_text, surrounding_word_in_text};

pub use derived::EditedBufferSnapshot;
pub use history::HistoryEditOutcome;

/// 最小可编辑 Buffer。
#[derive(Debug)]
pub struct Buffer {
    /// Buffer 生命周期内稳定的实体身份；与文本版本无关。
    buffer_id: BufferId,
    read_only: bool,
    line_ending: LineEnding,
    encoding: TextEncoding,
    config: BufferConfig,
    storage: RopeStorage,
    version: BufferVersion,
    next_transaction_id: TransactionId,
    text_changes: TextChangeTopic,
    /// 唯一的版本化编辑事实：Snapshot 据此重建净编辑，History 据此回放 undo/redo。
    edit_log: EditLog,
    /// 单棵 `SumTree<Fragment>`：稳定插入身份、O(log F) 锚点解析与版本化可见性的唯一事实。
    insertions: InsertionIndex,
    history: history::HistoryState,
    /// 进行中的编辑会话（`start_transaction` 开启，`end_transaction` 提交）。
    session: Option<history::TransactionSession>,
}
