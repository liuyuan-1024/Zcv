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
fn byte_char_position_and_trailing_empty_line_projections() {
    let buf = buffer("a你\n😀z");
    for (ch, byte) in [(0, 0), (1, 1), (2, 4)] {
        assert_eq!(buf.char_to_byte(c(ch)).unwrap(), b(byte));
    }
    assert_eq!(buf.byte_to_char(b(9)).unwrap(), c(4));
    let pos = Position::new(line(1), col(1));
    assert_eq!(buf.byte_to_position(b(9)).unwrap(), pos);
    assert_eq!(buf.position_to_byte(pos).unwrap(), b(9));

    // 末尾空行投影到文档末端。
    let trailing = buffer("aa\n");
    assert_eq!(trailing.line_count(), 2);
    let eof_pos = Position::new(line(1), col(0));
    assert_eq!(trailing.char_to_position(c(3)).unwrap(), eof_pos);
    assert_eq!(trailing.position_to_char(eof_pos).unwrap(), c(3));
}

#[test]
fn flat_utf16_cu_roundtrips_across_planes_newlines_and_empty_buffer() {
    // "a"(1B/1cu) "你"(3B/1cu) "\n"(1B/1cu) "😀"(4B/2cu) "z"(1B/1cu)
    let buf = buffer("a你\n😀z");
    for (byte, utf16) in [(0, 0), (1, 1), (4, 2), (5, 3), (9, 5), (10, 6)] {
        assert_eq!(
            buf.byte_to_utf16_cu(b(byte)).unwrap(),
            Utf16Offset::new(utf16)
        );
        assert_eq!(
            buf.utf16_cu_to_byte(Utf16Offset::new(utf16)).unwrap(),
            b(byte)
        );
    }
    // surrogate pair 中间与越界错误。
    assert!(matches!(
        buf.utf16_cu_to_byte(Utf16Offset::new(4)).unwrap_err(),
        TextError::Coordinate(CoordinateError::InvalidUtf16Boundary(_))
    ));
    assert!(matches!(
        buf.utf16_cu_to_byte(Utf16Offset::new(999)).unwrap_err(),
        TextError::Coordinate(CoordinateError::Utf16OffsetOutOfBounds(_))
    ));

    let empty = buffer("");
    assert_eq!(empty.byte_to_utf16_cu(b(0)).unwrap(), Utf16Offset::new(0));
    assert_eq!(empty.utf16_cu_to_byte(Utf16Offset::new(0)).unwrap(), b(0));
}

#[test]
fn invalid_utf8_and_grapheme_boundaries_are_rejected() {
    let buf = buffer("你a");
    for err in [
        buf.byte_to_position(b(1)).unwrap_err(),
        buf.slice_text(range(1, 2)).unwrap_err(),
    ] {
        assert!(
            matches!(err, TextError::Coordinate(CoordinateError::InvalidByteBoundary(o)) if o == b(1))
        );
    }

    let buf = buffer("ae\u{301}b");
    assert!(buf.is_grapheme_boundary(c(1)).unwrap());
    assert!(!buf.is_grapheme_boundary(c(2)).unwrap());
    assert!(matches!(
        buf.movement_boundary(WordBoundaryPolicy::default(), c(2), MovementDirection::Next, MovementUnit::Grapheme)
            .unwrap_err(),
        TextError::Coordinate(CoordinateError::InvalidGraphemeBoundary(o)) if o == b(2)
    ));
    assert_eq!(buf.previous_grapheme_boundary(c(3)).unwrap(), c(1));
    assert_eq!(buf.next_grapheme_boundary(c(1)).unwrap(), c(3));
}

#[test]
fn crlf_normalization_slices_and_snapshot_isolation() {
    let mut buf = buffer("a\r\nb");
    assert_eq!(buffer_text(&buf), "a\nb");
    assert_eq!(buf.char_to_position(c(2)).unwrap().line, line(1));
    buf.edit(
        [Edit::insert(b(2), "x").unwrap()],
        TransactionMetadata::default(),
    )
    .unwrap();
    assert_eq!(buffer_text(&buf), "a\nxb");
    assert_eq!(buf.line_start_byte(line(1)).unwrap(), b(2));
    assert_eq!(buf.byte_to_char(b(2)).unwrap(), c(2));

    let buf = buffer("one\n二三\nlast");
    let slice = buf.slice_text(range(4, 10)).unwrap();
    let line_slice = buf.slice_line(line(1)).unwrap();
    assert_eq!((slice.as_str(), slice.range()), ("二三", range(4, 10)));
    assert_eq!(
        (line_slice.as_str(), line_slice.range()),
        ("二三\n", range(4, 11))
    );

    let mut buf = buffer("alpha\nbeta");
    let snap = buf.snapshot();
    buf.edit(
        [Edit::replace(range(6, 10), "BETA")],
        TransactionMetadata::default(),
    )
    .unwrap();
    assert_eq!(buffer_text(&snap), "alpha\nbeta");
    assert_eq!(snap.slice_line(line(1)).unwrap().as_str(), "beta");
    assert_eq!(
        snap.position_to_byte(Position::new(line(1), col(2)))
            .unwrap(),
        b(8)
    );
    assert_eq!(buf.slice_line(line(1)).unwrap().as_str(), "BETA");
}
