use super::*;
use crate::{
    transaction::{Edit, EditList},
    types::{ByteOffset, TextRange},
};

fn apply(
    index: InsertionIndex,
    range: std::ops::Range<usize>,
    text: &str,
    version: u64,
) -> InsertionIndex {
    let edit = Edit::new(
        TextRange::new(ByteOffset::new(range.start), ByteOffset::new(range.end)).unwrap(),
        text,
    );
    index.with_edits(
        &EditList::new(vec![edit]).unwrap(),
        BufferVersion::new(version),
    )
}

fn pos(index: &InsertionIndex, offset: usize) -> InsertionPosition {
    index.position_at(offset, Affinity::After).unwrap()
}

fn has_pos(index: &InsertionIndex, offset: usize) -> bool {
    index.position_at(offset, Affinity::After).is_some()
}

#[test]
fn insertions_splits_and_deletions_preserve_order_and_identity() {
    // 连续插入保持稳定顺序
    let mut index = InsertionIndex::new();
    for (r, text, v) in [(0..0, "abc", 1), (3..3, "def", 2), (0..0, "xy", 3)] {
        index = apply(index, r, text, v);
    }
    assert!(has_pos(&index, 7) && has_pos(&index, 8) && !has_pos(&index, 9));
    let [p0, p2, p5] = [0, 2, 5].map(|o| pos(&index, o));
    assert!(index.locator_of(p0.id, p0.offset) < index.locator_of(p2.id, p2.offset));
    assert!(index.locator_of(p2.id, p2.offset) < index.locator_of(p5.id, p5.offset));

    // run 内插入排在拆分两半之间
    let index = apply(
        apply(InsertionIndex::new(), 0..0, "abcdef", 1),
        3..3,
        "XY",
        2,
    );
    assert!(has_pos(&index, 7) && has_pos(&index, 8) && !has_pos(&index, 9));
    let [before, inserted, after] = [0, 3, 5].map(|o| pos(&index, o));
    assert!(
        index.locator_of(before.id, before.offset) < index.locator_of(inserted.id, inserted.offset)
    );
    assert!(
        index.locator_of(inserted.id, inserted.offset) < index.locator_of(after.id, after.offset)
    );

    // 删除保留幸存文本的身份
    let index = apply(InsertionIndex::new(), 0..0, "abcdef", 1);
    let (before, surviving) = (pos(&index, 0), pos(&index, 5));
    let index = apply(index, 1..3, "", 2);
    assert!(has_pos(&index, 3) && has_pos(&index, 4) && !has_pos(&index, 5));
    let after = pos(&index, 3);
    assert_eq!(surviving.id, after.id);
    assert!(index.locator_of(before.id, before.offset) < index.locator_of(after.id, after.offset));
}

#[test]
fn visibility_changes_and_shared_immutability_across_splits_and_undo() {
    // 片段可见性语义
    let base = InsertionIndex::with_text("hello".len());
    assert!(!base.has_edits_since(BufferVersion::INITIAL));
    let inserted = apply(base.clone(), 5..5, "!", 1);
    assert!(inserted.has_edits_since(BufferVersion::INITIAL));
    assert!(!inserted.has_edits_since(BufferVersion::new(1)));
    let removed = apply(inserted, 5..6, "", 2);
    assert!(!removed.has_edits_since(BufferVersion::INITIAL));
    assert!(removed.has_edits_since(BufferVersion::new(1)));
    assert!(apply(base, 0..1, "", 3).has_edits_since(BufferVersion::INITIAL));

    // 共享索引在拆分与 undo 后保持旧版本不可变
    let original = InsertionIndex::with_text(6);
    let orig_pos = pos(&original, 2);
    let orig_loc = original.locator_of(orig_pos.id, orig_pos.offset).cloned();
    let inserted = apply(original.clone(), 3..3, "X", 1);
    let deleted = apply(inserted.clone(), 1..2, "", 2);
    let restored = deleted.undone(
        BufferVersion::new(1),
        BufferVersion::new(2),
        BufferVersion::new(3),
    );

    assert!(has_pos(&original, 6) && !has_pos(&original, 7));
    assert_eq!(
        original.locator_of(orig_pos.id, orig_pos.offset),
        orig_loc.as_ref()
    );
    assert_ne!(
        inserted.locator_of(orig_pos.id, orig_pos.offset),
        orig_loc.as_ref()
    );
    assert!(has_pos(&inserted, 7) && !has_pos(&deleted, 7) && has_pos(&restored, 7));
    assert!(!restored.has_edits_since(BufferVersion::new(1)));
}

#[test]
fn repeated_splits_and_fragment_boundary_affinity() {
    let mut index = InsertionIndex::with_text(8);
    let id = pos(&index, 0).id;
    for (r, text, v) in [(2..2, "X", 1), (5..5, "Y", 2), (7..8, "", 3)] {
        index = apply(index, r, text, v);
    }
    for offset in 0..=8 {
        assert!(index.locator_of(id, offset).is_some());
    }
    assert!(has_pos(&index, 9) && !has_pos(&index, 10));
    assert!(index.locator_of(InsertionId(99), 0).is_none());

    // 片段边界：Before 绑定左侧，After 绑定右侧。
    let v1 = apply(InsertionIndex::with_text(5), 2..2, "edited\n", 1);
    let before_pos = v1.position_at(2, Affinity::Before).unwrap();
    let after_pos = v1.position_at(2, Affinity::After).unwrap();
    assert_ne!(before_pos.id, after_pos.id);
    let before_anchor = Anchor::new(BufferVersion::new(1), ByteOffset::new(2))
        .with_affinity(Affinity::Before)
        .with_insertion(before_pos.id, before_pos.offset);
    let after_anchor = Anchor::new(BufferVersion::new(1), ByteOffset::new(2))
        .with_affinity(Affinity::After)
        .with_insertion(after_pos.id, after_pos.offset);
    let v2 = apply(v1, 2..2, "more\n", 2);
    assert_eq!(v2.resolve_anchor(before_anchor), Some(ByteOffset::new(2)));
    assert_eq!(v2.resolve_anchor(after_anchor), Some(ByteOffset::new(7)));
}
