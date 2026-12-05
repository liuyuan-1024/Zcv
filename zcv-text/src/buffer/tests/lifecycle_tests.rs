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
