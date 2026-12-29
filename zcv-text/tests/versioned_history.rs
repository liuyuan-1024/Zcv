//! 版本历史能力：历史可见性与锚点区间可见性。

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

fn apply(buf: &mut Buffer, edits: impl IntoIterator<Item = Edit>) {
    buf.edit(edits, TransactionMetadata::default()).unwrap();
}

#[test]
fn has_edits_since_tracks_net_edits_reinsert_and_undo_visibility() {
    // 1. 净编辑追踪与插入后删除抵消。
    let mut buf = buffer("abc");
    let v0 = buf.version();
    assert!(!buf.snapshot().has_edits_since(v0).unwrap());
    apply(&mut buf, [Edit::insert(b(3), "d").unwrap()]);
    let v1 = buf.version();
    assert!(buf.snapshot().has_edits_since(v0).unwrap());
    assert!(!buf.snapshot().has_edits_since(v1).unwrap());
    apply(&mut buf, [Edit::delete(range(3, 4))]);
    let v2 = buf.version();
    assert!(
        !buf.snapshot().has_edits_since(v0).unwrap(),
        "抵消后的净编辑为空"
    );
    assert!(buf.snapshot().has_edits_since(v1).unwrap());
    assert!(!buf.snapshot().has_edits_since(v2).unwrap());

    // 2. 删除后原位新插回同文本：新 fragment 不共享原身份，判为有编辑。
    let mut buf = buffer("abc");
    let v0 = buf.version();
    apply(&mut buf, [Edit::delete(range(1, 2))]);
    apply(&mut buf, [Edit::insert(b(1), "b").unwrap()]);
    assert_eq!(buffer_text(&buf), "abc");
    assert!(buf.snapshot().has_edits_since(v0).unwrap());

    // 3. 删除后 undo 原位恢复：恢复原片段可见性，相对删除前无编辑、相对删除后有编辑。
    let mut buf = buffer("abc");
    let v0 = buf.version();
    apply(&mut buf, [Edit::delete(range(1, 2))]);
    let v1 = buf.version();
    buf.undo().unwrap().expect("undo 应成功");
    assert_eq!(buffer_text(&buf), "abc");
    assert!(!buf.snapshot().has_edits_since(v0).unwrap());
    assert!(buf.snapshot().has_edits_since(v1).unwrap());
}

#[test]
fn has_edits_since_in_range_and_multi_edit_alignment() {
    // 局部锚点区间检查。
    let mut buf = buffer("abcdef");
    let (v0, before) = (buf.version(), buf.snapshot());
    apply(
        &mut buf,
        [
            Edit::replace(range(0, 1), "X"),
            Edit::replace(range(4, 5), "Y"),
        ],
    );
    let snap = buf.snapshot();
    for (start, end, expected) in [(0, 1, true), (4, 6, true), (1, 4, false), (1, 1, false)] {
        let anchors = before.anchor_before(b(start))..before.anchor_before(b(end));
        assert_eq!(
            snap.has_edits_since_in_range(v0, anchors).unwrap(),
            expected
        );
    }

    // 多编辑改变长度时，插入索引必须与存储倒序应用契约对齐。
    let mut buf = buffer("abcdef");
    let (v0, before) = (buf.version(), buf.snapshot());
    apply(
        &mut buf,
        [
            Edit::replace(range(0, 1), "XXXX"),
            Edit::delete(range(5, 6)),
        ],
    );
    assert_eq!(buffer_text(&buf), "XXXXbcde");
    let snap = buf.snapshot();
    assert!(
        !snap
            .has_edits_since_in_range(v0, before.anchor_before(b(2))..before.anchor_before(b(3)))
            .unwrap()
    );
    assert!(
        snap.has_edits_since_in_range(v0, before.anchor_before(b(5))..before.anchor_before(b(6)))
            .unwrap()
    );
}

#[test]
fn anchor_range_visibility_survives_eviction_and_respects_boundaries_and_undo() {
    // 编辑日志裁剪后，端点收敛到同一坐标仍可发现已删除旧片段。
    let mut config = BufferConfig::default();
    config.large_file.max_edit_history_entries = 1;
    let mut buf = Buffer::from_text("abcdef".into(), config).unwrap();
    let before = buf.snapshot();
    let v0 = before.version();
    let changed = before.anchor_before(b(2))..before.anchor_before(b(4));
    let unchanged = before.anchor_before(b(0))..before.anchor_before(b(2));

    apply(&mut buf, [Edit::delete(range(2, 4))]);
    for _ in 0..3 {
        let end = buf.snapshot().len_bytes();
        apply(&mut buf, [Edit::insert(end, "x").unwrap()]);
    }
    let snap = buf.snapshot();
    assert!(snap.edits_since(v0).is_err());
    assert!(snap.has_edits_since_in_range(v0, changed).unwrap());
    assert!(!snap.has_edits_since_in_range(v0, unchanged).unwrap());

    // 边界插入与 undo 可见性。
    let mut buf = buffer("abcdef");
    let before = buf.snapshot();
    let v0 = before.version();
    let selected = before.anchor_before(b(2))..before.anchor_before(b(4));
    apply(&mut buf, [Edit::insert(b(4), "!").unwrap()]);
    assert!(
        !buf.snapshot()
            .has_edits_since_in_range(v0, selected.clone())
            .unwrap()
    );
    apply(&mut buf, [Edit::insert(b(2), "?").unwrap()]);
    assert!(
        buf.snapshot()
            .has_edits_since_in_range(v0, selected.clone())
            .unwrap()
    );
    buf.undo().unwrap().expect("撤销区块起点插入");
    assert!(
        !buf.snapshot()
            .has_edits_since_in_range(v0, selected)
            .unwrap()
    );
}
