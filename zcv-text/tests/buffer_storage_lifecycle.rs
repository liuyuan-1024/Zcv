use zcv_text::*;

#[path = "support/buffer.rs"]
mod buffer;
#[path = "support/byte_range.rs"]
mod byte_range;
#[path = "support/char_offset.rs"]
mod char_offset;
#[path = "support/full_text.rs"]
mod full_text;
#[path = "support/line.rs"]
mod line;

use buffer::buffer;
use byte_range::{b, range};
use char_offset::c;
use full_text::buffer_text;
use line::line;

fn apply(buf: &mut Buffer, edits: impl IntoIterator<Item = Edit>) {
    buf.edit(edits, TransactionMetadata::default()).unwrap();
}

#[test]
fn create_edit_delete_replace_updates_text_version_dirty_and_line_index() {
    let mut buf = buffer("helo\n世界");
    apply(&mut buf, [Edit::insert(b(2), "l").unwrap()]);
    apply(&mut buf, [Edit::replace(range(6, 12), "Rust")]);
    apply(&mut buf, [Edit::delete(range(5, 6))]);

    assert_eq!(buffer_text(&buf), "helloRust");
    assert_eq!(buf.version(), BufferVersion::new(3));
    assert!(
        buf.snapshot()
            .has_edits_since(BufferVersion::INITIAL)
            .unwrap()
    );
    assert_eq!(
        (buf.line_count(), buf.len_bytes(), buf.len_chars()),
        (1, b(9), c(9))
    );
}

#[test]
fn apply_edit_at_invalid_utf8_boundary_fails_atomically() {
    let mut buf = buffer("你a");
    let (before_text, before_version) = (buffer_text(&buf), buf.version());
    let err = buf
        .edit(
            [Edit::insert(b(1), "x").unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap_err();
    assert!(
        matches!(
            err,
            TextError::Coordinate(CoordinateError::InvalidByteBoundary(offset))
                | TextError::Edit(EditError::InvalidBoundary { offset })
                if offset == b(1)
        ) || matches!(
            err,
            TextError::Edit(EditError::RangeOutOfBounds { range }) if range == TextRange::new(b(1), b(1)).unwrap()
        )
    );
    assert_eq!(
        (buffer_text(&buf), buf.version()),
        (before_text, before_version)
    );
    assert!(!buf.snapshot().has_edits_since(before_version).unwrap());
}

#[test]
fn large_file_auto_read_only_rejects_all_mutations() {
    let mut buf = Buffer::from_text(
        "abcd".to_string(),
        BufferConfig {
            large_file: LargeFilePolicy {
                large_file_threshold_bytes: 3,
                auto_read_only_on_large_file: true,
                ..LargeFilePolicy::default()
            },
        },
    )
    .unwrap();
    let version = buf.version();
    assert!(buf.is_large_file());
    assert!(buf.is_read_only());

    for edit in [
        Edit::insert(b(4), "x").unwrap(),
        Edit::delete(range(0, 1)),
        Edit::replace(range(0, 1), "A"),
    ] {
        let err = buf
            .edit([edit], TransactionMetadata::default())
            .unwrap_err();
        assert!(matches!(err, TextError::Storage(StorageError::ReadOnly)));
    }
    assert_eq!(
        (buffer_text(&buf), buf.version()),
        ("abcd".to_string(), version)
    );
}

#[test]
fn saved_version_baseline_and_snapshot_immutability() {
    let mut buf = buffer("one\ntwo");
    let saved = buf.version();
    let snap = buf.snapshot();
    assert!(!snap.has_edits_since(saved).unwrap());

    apply(&mut buf, [Edit::replace(range(4, 7), "TWO")]);
    assert!(buf.snapshot().has_edits_since(saved).unwrap());
    assert_eq!(
        (buffer_text(&snap), snap.version()),
        ("one\ntwo".to_string(), BufferVersion::INITIAL)
    );
    assert_eq!(buffer_text(&buf), "one\nTWO");

    // 保存点推进后当前版本即干净基线。
    let saved = buf.version();
    assert!(!buf.snapshot().has_edits_since(saved).unwrap());
}

#[test]
fn replace_text_pipeline_and_no_op_same_text() {
    let mut buf = buffer("old");
    apply(&mut buf, [Edit::insert(b(3), "!").unwrap()]);
    let version = buf.version();
    assert!(
        buf.snapshot()
            .has_edits_since(BufferVersion::INITIAL)
            .unwrap()
    );
    assert!(buf.can_undo());

    // 文本相同时不产生新版本，也不改变历史。
    buf.replace_text("old!".to_string()).unwrap();
    assert_eq!(buf.version(), version);
    buf.undo().unwrap().unwrap();
    assert_eq!(buffer_text(&buf), "old");

    // 文本不同时走正常历史与行索引管线。
    apply(&mut buf, [Edit::insert(b(3), "!").unwrap()]);
    buf.replace_text("new\n".to_string()).unwrap();
    assert_eq!(buffer_text(&buf), "new\n");
    assert_eq!(
        buf.byte_to_char(buf.line_start_byte(line(1)).unwrap())
            .unwrap(),
        c(4)
    );
    assert!(buf.can_undo());
    assert!(!buf.can_redo());
    assert!(!buf.snapshot().has_edits_since(buf.version()).unwrap());
}
