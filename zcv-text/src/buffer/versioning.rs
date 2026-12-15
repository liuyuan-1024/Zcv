//! Buffer 版本与快照入口：创建绑定当前版本的不可变 Snapshot，并判断外部版本是否过期。
//!
//! 本文件只连接 BufferVersion 与存储快照，不参与事务提交、保存点策略或后台任务调度。

use super::Buffer;
use crate::Snapshot;

impl Buffer {
    /// 创建绑定当前版本的不可变快照。
    ///
    /// 文本存储和插入索引都共享不可变树节点；这里将同版本状态绑定成 public Snapshot。
    pub fn snapshot(&self) -> Snapshot {
        Snapshot::new(
            self.storage.snapshot(),
            self.version,
            self.config.clone(),
            self.edit_log.clone(),
            self.insertions.clone(),
            self.line_ending,
            self.encoding,
        )
    }
}
