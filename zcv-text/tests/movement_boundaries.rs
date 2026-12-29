#[path = "support/buffer.rs"]
mod buffer;
#[path = "support/char_offset.rs"]
mod char_offset;

use buffer::buffer;
use char_offset::c;
use zcv_text::{
    Buffer, CoordinateError, MovementDirection, MovementUnit, TextError, WordBoundaryPolicy,
};

fn boundary(
    buf: &Buffer,
    offset: usize,
    dir: MovementDirection,
    unit: MovementUnit,
) -> Result<zcv_text::CharOffset, TextError> {
    buf.movement_boundary(WordBoundaryPolicy::default(), c(offset), dir, unit)
}

#[test]
fn movement_boundaries_dispatch_by_unit_and_reject_invalid_offsets() {
    let buf = buffer("foo_barBaz42 += 世界");
    for (offset, unit, expected) in [
        (0, MovementUnit::Word, 12),
        (0, MovementUnit::Identifier, 12),
        (0, MovementUnit::Subword, 3),
        (13, MovementUnit::Symbol, 15),
    ] {
        assert_eq!(
            boundary(&buf, offset, MovementDirection::Next, unit).unwrap(),
            c(expected)
        );
    }
    assert!(boundary(&buf, 99, MovementDirection::Next, MovementUnit::Word).is_err());
}

#[test]
fn grapheme_and_newline_word_boundaries() {
    let buf = buffer("e\u{301}x");
    assert!(buf.is_grapheme_boundary(c(0)).unwrap());
    assert!(!buf.is_grapheme_boundary(c(1)).unwrap());
    assert!(matches!(
        boundary(&buf, 1, MovementDirection::Next, MovementUnit::Grapheme).unwrap_err(),
        TextError::Coordinate(CoordinateError::InvalidGraphemeBoundary(_))
    ));
    assert_eq!(buf.next_grapheme_boundary(c(0)).unwrap(), c(2));

    // 换行作为独立词类别。
    let buf = buffer("abc\n\n  next");
    assert_eq!(
        boundary(&buf, 4, MovementDirection::Next, MovementUnit::Word).unwrap(),
        c(5)
    );
    assert_eq!(
        boundary(&buf, 4, MovementDirection::Previous, MovementUnit::Word).unwrap(),
        c(3)
    );
}
