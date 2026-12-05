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

fn col(value: usize) -> LogicalColumn {
    LogicalColumn::new(value)
}

#[test]
fn byte_char_and_position_projection_should_preserve_explicit_coordinate_domains() {
    let buffer = buffer("a你\n😀z");

    assert_eq!(buffer.char_to_byte(c(0)).unwrap(), b(0));
    assert_eq!(buffer.char_to_byte(c(1)).unwrap(), b(1));
    assert_eq!(buffer.char_to_byte(c(2)).unwrap(), b(4));
    assert_eq!(buffer.byte_to_char(b(9)).unwrap(), c(4));
    assert_eq!(
        buffer.byte_to_position(b(9)).unwrap(),
        Position::new(line(1), col(1))
    );
    assert_eq!(
        buffer
            .position_to_byte(Position::new(line(1), col(1)))
            .unwrap(),
        b(9)
    );
}

#[test]
fn flat_utf16_cu_should_roundtrip_against_byte_offsets_across_planes_and_newlines() {
    // 文本内容：
    //   "a" — 1 字节 / 1 UTF-16 cu
    //   "你" — 3 字节 / 1 UTF-16 cu
    //   "\n" — 1 字节 / 1 UTF-16 cu
    //   "😀" — 4 字节 / 2 UTF-16 cu（BMP 外，surrogate pair）
    //   "z" — 1 字节 / 1 UTF-16 cu
    let buffer = buffer("a你\n😀z");

    // 累计 byte → utf16 cu。
    assert_eq!(buffer.byte_to_utf16_cu(b(0)).unwrap(), Utf16Offset::new(0));
    assert_eq!(buffer.byte_to_utf16_cu(b(1)).unwrap(), Utf16Offset::new(1)); // 跨过 "a"
    assert_eq!(buffer.byte_to_utf16_cu(b(4)).unwrap(), Utf16Offset::new(2)); // 跨过 "你"
    assert_eq!(buffer.byte_to_utf16_cu(b(5)).unwrap(), Utf16Offset::new(3)); // 跨过 "\n"
    assert_eq!(buffer.byte_to_utf16_cu(b(9)).unwrap(), Utf16Offset::new(5)); // 跨过 "😀"
    assert_eq!(buffer.byte_to_utf16_cu(b(10)).unwrap(), Utf16Offset::new(6)); // 跨过 "z"

    // 反向回放：每个 utf16 cu 边界回到对应 byte。
    for (utf16, byte) in [(0, 0), (1, 1), (2, 4), (3, 5), (5, 9), (6, 10)] {
        assert_eq!(
            buffer.utf16_cu_to_byte(Utf16Offset::new(utf16)).unwrap(),
            b(byte)
        );
    }

    // 落在 surrogate pair 中间（utf16=4）→ InvalidUtf16Boundary。
    assert!(matches!(
        buffer.utf16_cu_to_byte(Utf16Offset::new(4)).unwrap_err(),
        TextError::Coordinate(CoordinateError::InvalidUtf16Boundary(_))
    ));

    // 越界 → Utf16OffsetOutOfBounds。
    assert!(matches!(
        buffer.utf16_cu_to_byte(Utf16Offset::new(999)).unwrap_err(),
        TextError::Coordinate(CoordinateError::Utf16OffsetOutOfBounds(_))
    ));
}

#[test]
fn flat_utf16_cu_should_work_on_empty_buffer_and_be_zero_at_origin() {
    let buffer = buffer("");
    assert_eq!(buffer.byte_to_utf16_cu(b(0)).unwrap(), Utf16Offset::new(0));
    assert_eq!(buffer.utf16_cu_to_byte(Utf16Offset::new(0)).unwrap(), b(0));
}

#[test]
fn invalid_utf8_byte_boundary_should_be_rejected_by_byte_projection_and_slice() {
    let buffer = buffer("你a");

    let coordinate = buffer.byte_to_position(b(1)).unwrap_err();
    let slice = buffer.slice_text(range(1, 2)).unwrap_err();

    assert!(matches!(
        coordinate,
        TextError::Coordinate(CoordinateError::InvalidByteBoundary(offset)) if offset == b(1)
    ));
    assert!(matches!(
        slice,
        TextError::Coordinate(CoordinateError::InvalidByteBoundary(offset)) if offset == b(1)
    ));
}

#[test]
fn crlf_input_uses_lf_line_coordinates() {
    let mut buffer = buffer("a\r\nb");

    assert_eq!(buffer_text(&buffer), "a\nb");
    assert_eq!(buffer.char_to_position(c(2)).unwrap().line, line(1));
    buffer
        .edit(
            [Edit::insert(b(2), "x").unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
    assert_eq!(buffer_text(&buffer), "a\nxb");
    assert_eq!(
        buffer
            .byte_to_char(buffer.line_start_byte(line(1)).unwrap())
            .unwrap(),
        c(2)
    );
    assert_eq!(buffer.line_start_byte(line(1)).unwrap(), b(2));
}

#[test]
fn trailing_empty_line_position_should_project_to_document_end() {
    let buffer = buffer("aa\n");

    assert_eq!(buffer.line_count(), 2);
    assert_eq!(
        buffer.char_to_position(c(3)).unwrap(),
        Position::new(line(1), col(0))
    );
    assert_eq!(
        buffer
            .position_to_char(Position::new(line(1), col(0)))
            .unwrap(),
        c(3)
    );
}

#[test]
fn grapheme_boundary_should_reject_combining_mark_middle_and_map_to_nearest_boundaries() {
    let buffer = buffer("ae\u{301}b");

    assert!(buffer.is_grapheme_boundary(c(1)).unwrap());
    assert!(!buffer.is_grapheme_boundary(c(2)).unwrap());
    assert!(matches!(
        buffer
            .movement_boundary(
                WordBoundaryPolicy::default(),
                c(2),
                MovementDirection::Next,
                MovementUnit::Grapheme
            )
            .unwrap_err(),
        TextError::Coordinate(CoordinateError::InvalidGraphemeBoundary(offset)) if offset == b(2)
    ));
    assert_eq!(buffer.previous_grapheme_boundary(c(3)).unwrap(), c(1));
    assert_eq!(buffer.next_grapheme_boundary(c(1)).unwrap(), c(3));
}

#[test]
fn text_and_line_slices_should_preserve_byte_ranges_and_newline_boundaries() {
    let buffer = buffer("one\n二三\nlast");
    let slice = buffer.slice_text(range(4, 10)).unwrap();
    let line_slice = buffer.slice_line(line(1)).unwrap();

    assert_eq!(slice.as_str(), "二三");
    assert_eq!(slice.range(), range(4, 10));
    assert_eq!(line_slice.as_str(), "二三\n");
    assert_eq!(line_slice.range(), range(4, 11));
}

#[test]
fn snapshot_coordinate_and_slicing_queries_should_read_old_version_after_state_transition() {
    let mut buffer = buffer("alpha\nbeta");
    let snapshot = buffer.snapshot();

    buffer
        .edit(
            [Edit::replace(range(6, 10), "BETA")],
            TransactionMetadata::default(),
        )
        .unwrap();

    assert_eq!(buffer_text(&snapshot), "alpha\nbeta");
    assert_eq!(snapshot.slice_line(line(1)).unwrap().as_str(), "beta");
    assert_eq!(
        snapshot
            .position_to_byte(Position::new(line(1), col(2)))
            .unwrap(),
        b(8)
    );
    assert_eq!(buffer.slice_line(line(1)).unwrap().as_str(), "BETA");
}
