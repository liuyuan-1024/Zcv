use super::*;
use crate::{ByteOffset, Edit, TransactionMetadata, TransactionSource};

impl Buffer {
    fn set_config(&mut self, config: BufferConfig) {
        self.config = config;
        self.truncate_edit_history_to_budget();
    }
}

#[test]
fn set_config_applies_the_new_history_budget_immediately() {
    let mut buffer =
        Buffer::from_text(String::new(), BufferConfig::default()).expect("空 Buffer 应能创建");
    buffer
        .edit(
            [Edit::insert(ByteOffset::ZERO, "a").expect("插入编辑必须合法")],
            TransactionMetadata::new(TransactionSource::Programmatic),
        )
        .expect("编辑应成功");
    assert!(buffer.can_undo());

    let mut config = buffer.config().clone();
    config.large_file.max_undo_history = 0;
    buffer.set_config(config);

    assert!(!buffer.can_undo());
}

#[test]
fn line_ending_metadata_preserves_snapshot_and_text_coordinates() {
    let mut buffer = Buffer::from_text("甲\r\n乙\r\n".into(), BufferConfig::default()).unwrap();
    let before = buffer.snapshot();
    buffer.set_line_ending(LineEnding::Lf).unwrap();
    assert_eq!(before.line_ending(), LineEnding::Crlf);
    assert_eq!(buffer.snapshot().line_ending(), LineEnding::Lf);
    assert_eq!(buffer.version(), before.version());
    assert_eq!(buffer.len_bytes().get(), "甲\n乙\n".len());
    assert!(!buffer.can_undo());
}

#[test]
fn line_ending_change_rejects_read_only_buffer() {
    let mut config = BufferConfig::default();
    config.large_file.large_file_threshold_bytes = 1;
    config.large_file.auto_read_only_on_large_file = true;
    let mut buffer = Buffer::from_text("内容\n".into(), config).unwrap();
    assert!(buffer.set_line_ending(LineEnding::Crlf).is_err());
    assert_eq!(buffer.line_ending(), LineEnding::Lf);
}

#[test]
fn encoding_metadata_preserves_snapshot_and_rejects_read_only() {
    let mut buffer = Buffer::from_text_with_encoding(
        "中文\n".into(),
        TextEncoding::Gb18030,
        BufferConfig::default(),
    )
    .unwrap();
    let before = buffer.snapshot();
    buffer.set_encoding(TextEncoding::Utf8).unwrap();
    assert_eq!(before.encoding(), TextEncoding::Gb18030);
    assert_eq!(buffer.snapshot().encoding(), TextEncoding::Utf8);
    assert_eq!(buffer.version(), before.version());

    let mut config = BufferConfig::default();
    config.large_file.large_file_threshold_bytes = 1;
    config.large_file.auto_read_only_on_large_file = true;
    let mut read_only =
        Buffer::from_text_with_encoding("内容\n".into(), TextEncoding::Utf8, config).unwrap();
    assert!(read_only.set_encoding(TextEncoding::Gb18030).is_err());
    assert_eq!(read_only.encoding(), TextEncoding::Utf8);
}
