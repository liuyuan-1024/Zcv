use super::*;
use crate::display_map::EditorHunkMarkerKind;
use gpui::SharedString;
use zcv_buffer_diff::DiffHunkKind;
use zcv_multi_buffer::{MultiBufferAnchor, MultiBufferSnapshot};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Edit, TransactionMetadata};

fn test_snapshot(len: usize) -> MultiBufferSnapshot {
    Buffer::from_text("x".repeat(len), BufferConfig::default())
        .expect("测试 Buffer 应能创建")
        .snapshot()
        .into()
}

fn resolved_range(
    snapshot: &MultiBufferSnapshot,
    range: &Range<MultiBufferAnchor>,
) -> Range<usize> {
    let start = snapshot
        .projected_anchor_offset(&range.start)
        .unwrap()
        .unwrap()
        .get();
    let end = snapshot
        .projected_anchor_offset(&range.end)
        .unwrap()
        .unwrap()
        .get();
    start..end
}

#[test]
fn conflict_hunk_maps_ours_and_theirs_ranges() {
    let snapshot = test_snapshot(64);
    let hunk = EditorHunk::conflict("path\n0", &snapshot, 10..26, 20, |offset| offset).unwrap();
    assert_eq!(hunk.id, SharedString::from("path\n0"));
    assert_eq!(resolved_range(&snapshot, &hunk.range), 10..26);
    assert_eq!(hunk.parts.len(), 2);
    assert_eq!(resolved_range(&snapshot, &hunk.parts[0].range), 10..20);
    assert_eq!(hunk.parts[0].content_kind, DiffHunkKind::Deleted);
    assert_eq!(hunk.parts[0].marker_kind, EditorHunkMarkerKind::Conflict);
    assert_eq!(resolved_range(&snapshot, &hunk.parts[1].range), 20..26);
    assert_eq!(hunk.parts[1].content_kind, DiffHunkKind::Added);
    assert_eq!(hunk.parts[1].marker_kind, EditorHunkMarkerKind::Conflict);
}

#[test]
fn conflict_hunk_applies_coordinate_mapping() {
    let snapshot = test_snapshot(200);
    let hunk = EditorHunk::conflict("path\n1", &snapshot, 4..12, 8, |offset| offset + 100).unwrap();
    assert_eq!(resolved_range(&snapshot, &hunk.range), 104..112);
    assert_eq!(resolved_range(&snapshot, &hunk.parts[0].range), 104..108);
    assert_eq!(resolved_range(&snapshot, &hunk.parts[1].range), 108..112);
}

#[test]
fn conflict_hunk_rejects_invalid_ranges() {
    let snapshot = test_snapshot(64);
    let reversed = std::ops::Range { start: 8, end: 4 };
    assert!(EditorHunk::conflict("path\n2", &snapshot, reversed, 6, |offset| offset).is_none());
    assert!(EditorHunk::conflict("path\n3", &snapshot, 4..8, 12, |offset| offset).is_none());
    assert!(EditorHunk::conflict("path\n4", &snapshot, 4..100, 12, |offset| offset).is_none());
}

#[test]
fn conflict_hunk_anchors_follow_prefix_edits() {
    let mut buffer =
        Buffer::from_text("prefix\nours\ntheirs\n".to_owned(), BufferConfig::default())
            .expect("测试 Buffer 应能创建");
    let before: MultiBufferSnapshot = buffer.snapshot().into();
    let hunk = EditorHunk::conflict("path\n5", &before, 7..19, 12, |offset| offset).unwrap();

    buffer
        .edit(
            [Edit::insert(ByteOffset::ZERO, "added\n").unwrap()],
            TransactionMetadata::default(),
        )
        .expect("前缀插入应成功");
    let after: MultiBufferSnapshot = buffer.snapshot().into();
    assert_eq!(resolved_range(&after, &hunk.range), 13..25);
    assert_eq!(resolved_range(&after, &hunk.parts[0].range), 13..18);
    assert_eq!(resolved_range(&after, &hunk.parts[1].range), 18..25);
}
