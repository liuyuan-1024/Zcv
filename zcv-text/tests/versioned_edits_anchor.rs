use zcv_text::*;

#[path = "support/buffer.rs"]
mod buffer;
#[path = "support/byte_range.rs"]
mod byte_range;

use buffer::buffer;
use byte_range::{b, range};

fn insert(buf: &mut Buffer, offset: usize, text: &str) {
    buf.edit(
        [Edit::insert(b(offset), text).unwrap()],
        TransactionMetadata::default(),
    )
    .unwrap();
}

fn evicting_buffer(text: &str, entries: usize, bytes: usize) -> Buffer {
    let mut config = BufferConfig::default();
    config.large_file.max_edit_history_entries = entries;
    config.large_file.max_edit_history_bytes = bytes;
    Buffer::from_text(text.to_string(), config).unwrap()
}

#[test]
fn edits_since_composes_continuous_versions_into_old_and_new_coordinates() {
    let mut buf = buffer("abc");
    let v0 = buf.version();
    insert(&mut buf, 3, "d");
    let v1 = buf.version();
    buf.edit(
        [Edit::replace(range(0, 1), "X")],
        TransactionMetadata::default(),
    )
    .unwrap();
    let current = buf.version();

    let snap = buf.snapshot();
    let batch = snap.edits_since(v0).unwrap();
    assert_eq!(
        (batch.old_version(), batch.new_version()),
        (Some(v0), Some(current))
    );
    let pairs: Vec<_> = batch
        .patch()
        .edits()
        .iter()
        .map(|e| (e.old_range(), e.new_range()))
        .collect();
    assert_eq!(
        pairs,
        vec![(range(0, 1), range(0, 1)), (range(3, 3), range(3, 4))]
    );

    let since_v1 = snap.edits_since(v1).unwrap();
    assert_eq!(since_v1.patch().edits().len(), 1);
    assert_eq!(
        (
            since_v1.patch().edits()[0].old_range(),
            since_v1.patch().edits()[0].new_range()
        ),
        (range(0, 1), range(0, 1))
    );
}

#[test]
fn edit_log_eviction_reports_error_while_coordinate_index_and_anchors_survive() {
    let mut buf = evicting_buffer("abc", 1, 0);
    let v0 = buf.version();
    insert(&mut buf, 3, "d");
    insert(&mut buf, 4, "e");
    let current = buf.version();

    assert!(matches!(
        buf.snapshot().edits_since(v0).unwrap_err(),
        TextError::VersionEvicted { requested, .. } if requested == v0
    ));
    let batch = buf
        .snapshot()
        .coordinate_edits_since(v0)
        .expect("坐标索引应覆盖被裁剪的版本");
    assert_eq!(
        (batch.old_version(), batch.new_version()),
        (Some(v0), Some(current))
    );
    assert!(!batch.patch().edits().is_empty());

    // 分别以条目数与字节预算逼出 eviction，锚点仍可解析。
    for (entries, bytes) in [(1usize, 0usize), (usize::MAX, 1usize)] {
        let mut buf = evicting_buffer("abc", entries, bytes);
        let anchor = buf.snapshot().anchor_before(b(3));
        for _ in 0..4 {
            let end = buf.len_bytes().get();
            insert(&mut buf, end, "x");
        }
        assert!(matches!(
            buf.snapshot().edits_since(anchor.version()),
            Err(TextError::VersionEvicted { .. })
        ));
        assert_eq!(anchor.resolve_in(&buf.snapshot()).unwrap(), b(3));
    }
}

#[test]
fn replace_text_maps_anchors_and_preserves_affinity() {
    // 1. 前缀插入保持坐标链。
    // 2. 实际插入点保留 Affinity::After。
    // 3. 被整词替换的旧片段内部锚点统一收敛到替换末端。
    for (initial, replaced, offset, affinity, expected) in [
        ("abc", "XYZ abc", 2, Affinity::Before, 6),
        ("abc xyz", "abc NEW xyz", 4, Affinity::After, 8),
        ("abc", "XYZabc", 2, Affinity::Before, 6),
        ("abc", "XYZabc", 2, Affinity::After, 6),
    ] {
        let mut buf = buffer(initial);
        let anchor = buf.snapshot().anchor_with_affinity(b(offset), affinity);
        buf.replace_text(replaced.to_string()).unwrap();
        assert_eq!(anchor.resolve_in(&buf.snapshot()).unwrap(), b(expected));
    }
}

#[test]
fn anchor_resolves_across_versions_with_affinity_and_rejects_older_snapshots() {
    let mut buf = buffer("abc");
    let older = buf.snapshot();
    let before = older.anchor_before(b(1));
    let after = older.anchor_with_affinity(b(1), Affinity::After);
    insert(&mut buf, 1, "XY");

    let snap = buf.snapshot();
    assert_eq!(before.resolve_in(&snap).unwrap(), b(1));
    assert_eq!(after.resolve_in(&snap).unwrap(), b(3));

    let newer_anchor = snap.anchor_with_affinity(b(0), Affinity::After);
    assert!(matches!(
        newer_anchor.resolve_in(&older),
        Err(TextError::Anchor(AnchorError::TargetBeforeSource { .. }))
    ));
}
