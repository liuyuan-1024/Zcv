use super::*;
use crate::{Buffer, BufferConfig, Edit, TransactionMetadata};

fn buf(text: &str) -> Buffer {
    Buffer::from_text(text.to_owned(), BufferConfig::default()).unwrap()
}

fn insert(buffer: &mut Buffer, offset: ByteOffset, text: &str) {
    buffer
        .edit(
            [Edit::insert(offset, text).unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
}

#[test]
fn snapshot_coordinates_and_immutability_across_buffer_advances() {
    let empty = buf("").snapshot();
    assert_eq!(
        (empty.len_bytes(), empty.line_count()),
        (ByteOffset::ZERO, 1)
    );
    assert_eq!(empty.line_start_byte(Line::ZERO).unwrap(), ByteOffset::ZERO);
    assert!(empty.line_start_byte(Line::new(1)).is_err());
    assert_eq!(empty.byte_to_line(ByteOffset::ZERO).unwrap(), Line::ZERO);

    let trailing = buf("a\n").snapshot();
    assert_eq!(trailing.line_count(), 2);
    assert_eq!(
        trailing.line_start_byte(Line::new(1)).unwrap(),
        ByteOffset::new(2)
    );
    assert_eq!(
        trailing.byte_to_line(trailing.len_bytes()).unwrap(),
        Line::new(1)
    );
    assert!(trailing.line_start_byte(Line::new(2)).is_err());

    let mut buffer = buf("a");
    let before = buffer.snapshot();
    insert(&mut buffer, ByteOffset::new(1), "b");
    let after = buffer.snapshot();
    assert_ne!(before.version(), after.version());
    assert_eq!(
        (before.len_bytes(), after.len_bytes()),
        (ByteOffset::new(1), ByteOffset::new(2))
    );
    assert_eq!(
        before
            .slice_byte_range(ByteOffset::ZERO, before.len_bytes())
            .unwrap()
            .as_str(),
        "a"
    );
    assert_eq!(
        after
            .slice_byte_range(ByteOffset::ZERO, after.len_bytes())
            .unwrap()
            .as_str(),
        "ab"
    );
}

#[test]
fn stable_anchor_order_preserves_document_and_empty_boundaries() {
    // 非空文档末端锚点排序
    let mut buffer = buf("中文 abc");
    let before = buffer.snapshot();
    let interior = before.anchor_with_affinity(ByteOffset::new("中文 ".len()), Affinity::After);
    let end = before.anchor_before(before.len_bytes());
    assert_eq!(before.stable_anchor_cmp(&interior, &end), Ordering::Less);
    insert(&mut buffer, before.len_bytes(), " appended");
    let after = buffer.snapshot();
    assert_eq!(after.stable_anchor_cmp(&interior, &end), Ordering::Less);
    assert_eq!(
        after.stable_anchor_cmp(&end, &after.anchor_before(after.len_bytes())),
        Ordering::Less
    );
    assert_eq!(end.resolve_in(&after).unwrap(), before.len_bytes());

    // 空文档起止边界锚点
    let mut buffer = buf("");
    let empty = buffer.snapshot();
    let start = empty.anchor_before(ByteOffset::ZERO);
    let end = empty.anchor_with_affinity(ByteOffset::ZERO, Affinity::After);
    insert(&mut buffer, ByteOffset::ZERO, "one\ntwo\n");
    let snap = buffer.snapshot();
    let middle = snap.anchor_with_affinity(ByteOffset::new(4), Affinity::After);
    assert_eq!(snap.stable_anchor_cmp(&start, &middle), Ordering::Less);
    assert_eq!(snap.stable_anchor_cmp(&middle, &end), Ordering::Less);
    assert_eq!(start.resolve_in(&snap).unwrap(), ByteOffset::ZERO);
    assert_eq!(end.resolve_in(&snap).unwrap(), snap.len_bytes());

    // 前后缀插入后首尾锚点仍包裹所有新插入点
    let mut buffer = buf("original\n");
    let before = buffer.snapshot();
    let start = before.anchor_before(ByteOffset::ZERO);
    let end = before.anchor_with_affinity(before.len_bytes(), Affinity::After);
    buffer
        .edit(
            [
                Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap(),
                Edit::insert(before.len_bytes(), "suffix\n").unwrap(),
            ],
            TransactionMetadata::default(),
        )
        .unwrap();
    let after = buffer.snapshot();
    for offset in [ByteOffset::new(1), ByteOffset::new(18)] {
        let inserted = after.anchor_with_affinity(offset, Affinity::After);
        assert_eq!(after.stable_anchor_cmp(&start, &inserted), Ordering::Less);
        assert_eq!(after.stable_anchor_cmp(&inserted, &end), Ordering::Less);
    }
}
