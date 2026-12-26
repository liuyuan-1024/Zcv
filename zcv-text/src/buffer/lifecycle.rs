//! Buffer 生命周期门面：构造 Buffer、暴露身份与只读状态。
//!
//! 本文件只管理 Buffer 作为文档对象的外部可见状态，不执行具体编辑、坐标转换或历史回放。

use super::{Buffer, history};
use crate::{
    BufferConfig, BufferId, BufferVersion, LineEnding, TextEncoding, TextResult, TransactionId,
    line_endings::normalize_to_lf,
    storage::{RopeStorage, TextRead},
    tracking::InsertionIndex,
};

impl Buffer {
    /// 从已有文本创建匿名来源 Buffer；内部换行统一为 LF，默认编码为 UTF-8。
    pub fn from_text(text: String, config: BufferConfig) -> TextResult<Self> {
        Self::from_text_with_encoding(text, TextEncoding::Utf8, config)
    }

    /// 从已解码文本与源编码创建 Buffer；内部换行统一为 LF。
    pub fn from_text_with_encoding(
        text: String,
        encoding: TextEncoding,
        config: BufferConfig,
    ) -> TextResult<Self> {
        let line_ending = LineEnding::detect(&text);
        let text = normalize_to_lf(text);
        let storage = RopeStorage::new(text);
        Ok(Self::from_parts(storage, config, line_ending, encoding))
    }

    /// Buffer 构造的共享路径：绑定存储与默认状态。
    ///
    /// Buffer 字段默认值变更只需改这一处。
    fn from_parts(
        storage: RopeStorage,
        config: BufferConfig,
        line_ending: LineEnding,
        encoding: TextEncoding,
    ) -> Self {
        let insertions = InsertionIndex::with_text(storage.read().len_bytes().get());
        let mut buffer = Self {
            buffer_id: BufferId::next_local(),
            read_only: false,
            line_ending,
            encoding,
            config,
            storage,
            version: BufferVersion::INITIAL,
            next_transaction_id: TransactionId::INITIAL,
            text_changes: Default::default(),
            edit_log: Default::default(),
            insertions,
            history: history::HistoryState::new(),
            session: None,
        };
        buffer.apply_large_file_auto_read_only();
        buffer
    }

    /// 加载 / 外部重置后按 `LargeFilePolicy::auto_read_only_on_large_file`
    /// 决定是否切到只读；只在大文件触发时把 `read_only` 置为 `true`，
    /// 不会主动取消既有的只读状态。
    pub(in crate::buffer) fn apply_large_file_auto_read_only(&mut self) {
        if self.config.large_file.auto_read_only_on_large_file && self.is_large_file() {
            self.read_only = true;
        }
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn set_line_ending(&mut self, line_ending: LineEnding) -> TextResult<()> {
        self.ensure_writable()?;
        self.line_ending = line_ending;
        Ok(())
    }

    pub fn encoding(&self) -> TextEncoding {
        self.encoding
    }

    pub fn set_encoding(&mut self, encoding: TextEncoding) -> TextResult<()> {
        self.ensure_writable()?;
        self.encoding = encoding;
        Ok(())
    }

    /// 用外部解码后的文本与编码替换正文（用于按编码重新打开、磁盘重载等只读也可执行的操作）。
    pub fn replace_decoded_text(&mut self, text: String, encoding: TextEncoding) -> TextResult<()> {
        self.replace_text(text)?;
        self.encoding = encoding;
        Ok(())
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn config(&self) -> &BufferConfig {
        &self.config
    }

    /// 当前 Buffer 文本字节数是否被 `LargeFilePolicy::large_file_threshold_bytes`
    /// 视为大文件。
    ///
    /// `large_file_threshold_bytes == 0` 时永远返回 `false`。
    pub fn is_large_file(&self) -> bool {
        self.config
            .large_file
            .is_large_byte_size(self.storage.read().len_bytes().get())
    }

    pub fn version(&self) -> BufferVersion {
        self.version
    }

    /// 与 `Buffer::remote_id` 对齐的稳定 Buffer 身份。
    ///
    /// Zcv 当前不引入协作或远程同步；本地创建时分配进程内唯一 ID，重载文本不会改变它。
    pub fn buffer_id(&self) -> BufferId {
        self.buffer_id
    }
}

#[cfg(test)]
#[path = "tests/lifecycle_tests.rs"]
mod tests;
