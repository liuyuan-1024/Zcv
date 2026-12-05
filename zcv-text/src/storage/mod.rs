//! 文本存储抽象。
//!
//! `RopeStorage` 基于单棵持久化 `SumTree<Chunk>`，以 `ByteOffset` / `TextRange(byte range)` 为唯一坐标，
//! 同时维护文本内容与多维坐标摘要（字节、字符、UTF-16、行数、最长行）。
//!
//! `TextRead` 是跨文本算法（如项目搜索）消费只读视图的**跨 crate 协议**，`MultiBufferSnapshot` 实现它；
//! `Buffer` 借用其只读视图，`Snapshot` 持有 O(1) 结构共享的同版本快照，读取与坐标换算共用 `RopeSnapshot`。

mod rope;
mod traits;

pub use rope::TextSummary;
pub(crate) use rope::{RopeSnapshot, RopeStorage};
pub use traits::TextRead;
pub(crate) use traits::text_coordinate_gateway;
