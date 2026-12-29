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

fn metadata(description: &str) -> TransactionMetadata {
    TransactionMetadata::new(TransactionSource::Programmatic).with_description(description)
}

fn merge_metadata(description: &str) -> TransactionMetadata {
    metadata(description).with_merge_policy(TransactionMergePolicy::MergeWithPrevious)
}

fn insert(buf: &mut Buffer, offset: usize, text: &str, meta: TransactionMetadata) {
    buf.edit([Edit::insert(b(offset), text).unwrap()], meta)
        .unwrap();
}

#[test]
fn edit_should_publish_position_map_and_subscription_patch() {
    let mut buf = buffer("abc def");
    let sub = buf.subscribe();
    let base = buf.version();
    buf.edit(
        [
            Edit::insert(b(3), "!").unwrap(),
            Edit::replace(range(4, 7), "XYZ"),
        ],
        TransactionMetadata::default(),
    )
    .unwrap();
    let changes = sub.consume();

    assert_eq!(buffer_text(&buf), "abc! XYZ");
    assert_eq!(changes.old_version(), Some(base));
    assert_eq!(changes.new_version(), Some(buf.version()));
    let edits = changes.patch().edits();
    assert_eq!(edits.len(), 2);
    assert_eq!(
        (edits[0].old_range(), edits[0].new_range()),
        (range(3, 3), range(3, 4))
    );
    assert_eq!(
        (edits[1].old_range(), edits[1].new_range()),
        (range(4, 7), range(5, 8))
    );
}

#[test]
fn anchors_follow_continuous_and_multi_edit_transactions_with_affinity() {
    // 连续编辑
    let mut buf = buffer("abcd");
    let mut anchor = Anchor::new(buf.version(), b(2)).with_affinity(Affinity::After);
    insert(&mut buf, 2, "XY", TransactionMetadata::default());
    anchor = Anchor::new(buf.version(), anchor.resolve_in(&buf.snapshot()).unwrap())
        .with_affinity(Affinity::After);
    assert_eq!(anchor.offset(), b(4));
    insert(&mut buf, 4, "!", TransactionMetadata::default());
    assert_eq!(anchor.resolve_in(&buf.snapshot()).unwrap(), b(5));
    assert_eq!(buf.version(), buf.snapshot().version());
    assert_eq!(buffer_text(&buf), "abXY!cd");

    // 单事务多编辑 + 亲和度
    let mut buf = buffer("abcdef");
    let v = buf.version();
    let mut anchors = [
        (Anchor::new(v, b(1)).with_affinity(Affinity::Before), b(1)),
        (Anchor::new(v, b(1)).with_affinity(Affinity::After), b(3)),
        (Anchor::new(v, b(3)).with_affinity(Affinity::Before), b(5)),
        (Anchor::new(v, b(5)).with_affinity(Affinity::After), b(6)),
    ];
    buf.edit(
        [
            Edit::insert(b(1), "XY").unwrap(),
            Edit::replace(range(3, 5), "Z"),
        ],
        TransactionMetadata::default(),
    )
    .unwrap();
    let snap = buf.snapshot();
    assert_eq!(buffer_text(&buf), "aXYbcZf");
    for (anchor, expected) in &mut anchors {
        *anchor = Anchor::new(snap.version(), anchor.resolve_in(&snap).unwrap())
            .with_affinity(anchor.affinity());
        assert_eq!(anchor.version(), snap.version());
        assert_eq!(anchor.offset(), *expected);
    }
}

#[test]
fn failed_multi_edit_boundary_and_large_transaction_reject_stay_atomic() {
    // 非法 UTF-8 边界保证事务原子性
    let mut buf = buffer("a🙂b");
    let (text, version) = (buffer_text(&buf), buf.version());
    let err = buf
        .edit(
            [
                Edit::insert(buf.len_bytes(), "!").unwrap(),
                Edit::insert(b(2), "x").unwrap(),
            ],
            TransactionMetadata::default(),
        )
        .unwrap_err();
    assert!(
        matches!(err, TextError::Edit(EditError::RangeOutOfBounds { range }) if range.start() == b(2))
    );
    assert_eq!((buffer_text(&buf), buf.version()), (text, version));

    // 大事务拒绝策略保留历史与状态
    let mut buf = Buffer::from_text(
        "abc".to_string(),
        BufferConfig {
            large_file: LargeFilePolicy {
                large_transaction_threshold_bytes: 2,
                large_transaction_policy: LargeTransactionPolicy::Reject,
                ..LargeFilePolicy::default()
            },
        },
    )
    .unwrap();
    let version = buf.version();
    let err = buf
        .edit(
            [Edit::insert(b(3), "long").unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap_err();
    assert!(
        matches!(err, TextError::Edit(EditError::PayloadTooLarge { size, limit }) if size > limit)
    );
    assert_eq!(
        (buffer_text(&buf), buf.version(), buf.can_undo()),
        ("abc".to_string(), version, false)
    );
}

#[test]
fn undo_redo_history_identity_branching_and_disabled_history() {
    // 基本 undo/redo、脏状态与历史事务身份
    let mut buf = buffer("abc");
    insert(&mut buf, 1, "X", metadata("insert"));
    let first_id = buf.current_history_transaction_id().unwrap();
    let saved = buf.version();
    insert(&mut buf, 4, "!", TransactionMetadata::default());
    assert_eq!(buffer_text(&buf), "aXbc!");
    assert!(buf.snapshot().has_edits_since(saved).unwrap());
    assert!(buf.can_undo());

    let undo = buf.undo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "aXbc");
    assert!(!buf.snapshot().has_edits_since(saved).unwrap());
    assert_ne!(undo.transaction_id(), first_id);

    let redo = buf.redo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "aXbc!");
    assert!(buf.snapshot().has_edits_since(saved).unwrap());
    assert_eq!(redo.transaction_id(), undo.transaction_id());

    // 默认事务各自独立
    let mut buf = buffer("");
    insert(&mut buf, 0, "a", metadata("insert"));
    buf.edit([Edit::delete(range(0, 1))], metadata("delete"))
        .unwrap();
    assert_eq!(buffer_text(&buf), "");
    buf.undo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "a");
    buf.undo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "");

    // 撤销后新编辑形成分支，redo 沿最新默认分支回放
    let mut buf = buffer("a");
    insert(&mut buf, 1, "b", TransactionMetadata::default());
    buf.undo().unwrap().unwrap();
    insert(&mut buf, 1, "c", TransactionMetadata::default());
    buf.undo().unwrap().unwrap();
    buf.redo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "ac");

    // 禁用历史时不报告历史身份
    let mut buf = Buffer::from_text(
        String::new(),
        BufferConfig {
            large_file: LargeFilePolicy {
                max_undo_history: 0,
                ..LargeFilePolicy::default()
            },
        },
    )
    .unwrap();
    insert(&mut buf, 0, "a", metadata("insert"));
    assert!(buf.current_history_transaction_id().is_none());
    assert!(!buf.can_undo());
}

#[test]
fn explicit_history_merge_identity_and_composed_undo_batch() {
    // 合并事务共享唯一历史身份
    let mut buf = buffer("");
    let mut canonical_id = None;
    for (i, text) in ["a", "b", "c"].into_iter().enumerate() {
        let meta = if i == 0 {
            metadata("insert")
        } else {
            merge_metadata("insert")
        };
        let len = buf.len_bytes().get();
        insert(&mut buf, len, text, meta);
        let id = buf.current_history_transaction_id().unwrap();
        assert_eq!(*canonical_id.get_or_insert(id), id);
    }
    assert_eq!(buffer_text(&buf), "abc");
    assert_eq!(
        buf.undo().unwrap().unwrap().transaction_id(),
        canonical_id.unwrap()
    );
    assert_eq!(buffer_text(&buf), "");
    assert_eq!(
        buf.redo().unwrap().unwrap().transaction_id(),
        canonical_id.unwrap()
    );
    assert_eq!(buffer_text(&buf), "abc");

    // 合并事务 undo 发布单批组合变更
    let mut buf = buffer("ab");
    let changes = buf.subscribe();
    insert(&mut buf, 1, "z", TransactionMetadata::default());
    changes.consume();
    for (r, repl) in [(range(1, 2), "zh"), (range(1, 3), "中")] {
        buf.edit([Edit::replace(r, repl)], merge_metadata("ime"))
            .unwrap();
        changes.consume();
    }
    buf.undo().unwrap().unwrap();
    let undo_changes = changes.consume();
    assert_eq!(buffer_text(&buf), "ab");
    assert_eq!(undo_changes.old_version(), Some(BufferVersion::new(3)));
    assert_eq!(undo_changes.new_version(), Some(BufferVersion::new(6)));
    assert_eq!(undo_changes.patch().edits().len(), 1);
    assert_eq!(undo_changes.patch().edits()[0].old_range(), range(1, 4));
    assert_eq!(undo_changes.patch().edits()[0].new_range(), range(1, 1));
}

#[test]
fn merge_with_previous_across_replay_and_history_skipping_boundaries() {
    // undo/redo 回放后的合并节点仍可整体撤销
    let mut buf = buffer("abc");
    insert(&mut buf, 3, "A", metadata("A"));
    buf.undo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "abc");
    buf.redo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "abcA");
    insert(&mut buf, 4, "B", merge_metadata("B"));
    assert_eq!(buffer_text(&buf), "abcAB");
    buf.undo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "abc");

    // MergeWithPrevious 不能跨越 without_history 事务
    let mut buf = buffer("abc");
    insert(&mut buf, 3, "A", metadata("A"));
    insert(
        &mut buf,
        4,
        "B",
        TransactionMetadata::new(TransactionSource::Programmatic).without_history(),
    );
    insert(&mut buf, 5, "C", merge_metadata("C"));
    assert_eq!(buffer_text(&buf), "abcABC");
    buf.undo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "abcAB");
}
