//! 事务会话：会话内多次编辑合并为单个历史节点。

use zcv_text::*;

#[path = "support/buffer.rs"]
mod buffer;
#[path = "support/byte_range.rs"]
mod byte_range;
#[path = "support/full_text.rs"]
mod full_text;

use buffer::buffer;
use byte_range::{b, range};
use full_text::buffer_text;

fn insert(buf: &mut Buffer, offset: usize, text: &str) {
    buf.edit(
        [Edit::insert(b(offset), text).unwrap()],
        TransactionMetadata::default(),
    )
    .unwrap();
}

#[test]
fn session_groups_edits_shares_id_and_supports_undo_redo() {
    // 多次编辑合并为一个撤销步，且沿用开启时分配的事务身份。
    let mut buf = buffer("hello");
    let session_id = buf.start_transaction().unwrap().expect("应开启会话");
    insert(&mut buf, 5, " world");
    insert(&mut buf, 11, "!");
    assert_eq!(buf.end_transaction().unwrap(), Some(session_id));

    assert_eq!(buffer_text(&buf), "hello world!");
    assert!(buf.can_undo());
    let undone = buf.undo().unwrap().expect("应可撤销整个会话");
    assert_eq!(undone.transaction_id(), session_id);
    assert_eq!(buffer_text(&buf), "hello");

    buf.redo().unwrap().expect("应可重做会话");
    assert_eq!(buffer_text(&buf), "hello world!");
}

#[test]
fn empty_session_and_nested_start_transaction() {
    let mut buf = buffer("hello");
    buf.start_transaction().unwrap().expect("首次开启应成功");
    assert_eq!(
        buf.start_transaction().unwrap(),
        None,
        "重复 start 应幂等返回 None"
    );
    assert_eq!(buf.end_transaction().unwrap(), None, "空会话不产生历史节点");
    assert!(!buf.can_undo());
}

#[test]
fn session_with_merge_policy_and_replace_text() {
    // 会话内带 MergeWithPrevious：整个会话合并到前一个节点。
    let mut buf = buffer("hello");
    insert(&mut buf, 5, "!");
    buf.start_transaction().unwrap();
    buf.edit(
        [Edit::insert(b(6), "a").unwrap()],
        TransactionMetadata::new(TransactionSource::Programmatic)
            .with_merge_policy(TransactionMergePolicy::MergeWithPrevious),
    )
    .unwrap();
    buf.end_transaction().unwrap().expect("会话应提交");
    buf.undo().unwrap().expect("应可撤销合并节点与会话");
    assert_eq!(buffer_text(&buf), "hello");

    // replace_text 作为普通编辑加入活跃会话。
    let mut buf = buffer("hello");
    let session_id = buf.start_transaction().unwrap().expect("应开启会话");
    insert(&mut buf, 5, " world");
    buf.replace_text("replacement".to_owned()).unwrap();
    assert_eq!(buffer_text(&buf), "replacement");
    assert_eq!(buf.end_transaction().unwrap(), Some(session_id));
    assert!(buf.can_undo());
    assert!(!buf.can_redo());
    buf.undo().unwrap().expect("会话应可撤销");
    assert_eq!(buffer_text(&buf), "hello");
}

#[test]
fn skip_history_edit_discards_whole_session_history() {
    // 无论 without_history 出现在会话末尾还是中间，整个会话都不入历史。
    for trailing_edit in [false, true] {
        let mut buf = buffer("hello");
        buf.start_transaction().unwrap().expect("应开启会话");
        insert(&mut buf, 5, " world");
        buf.edit(
            [Edit::insert(b(11), "!").unwrap()],
            TransactionMetadata::new(TransactionSource::Programmatic).without_history(),
        )
        .unwrap();
        if trailing_edit {
            insert(&mut buf, 12, "?");
        }
        assert_eq!(buf.end_transaction().unwrap(), None);
        assert!(!buf.can_undo());
        assert_eq!(
            buffer_text(&buf),
            if trailing_edit {
                "hello world!?"
            } else {
                "hello world!"
            }
        );
    }
}

#[test]
fn session_survives_across_edit_failures() {
    let mut buf = buffer("hello");
    buf.start_transaction().unwrap();
    let err = buf
        .edit(
            [Edit::replace(range(1, 99), "x")],
            TransactionMetadata::default(),
        )
        .unwrap_err();
    assert!(matches!(
        err,
        TextError::Edit(EditError::RangeOutOfBounds { .. })
    ));
    insert(&mut buf, 5, "!");
    buf.end_transaction().unwrap().expect("会话应提交");
    assert_eq!(buffer_text(&buf), "hello!");
    buf.undo().unwrap().expect("应可撤销");
    assert_eq!(buffer_text(&buf), "hello");
}
