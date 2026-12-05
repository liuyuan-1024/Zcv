use crate::{Affinity, Buffer, BufferConfig, ByteOffset, TextRange};

fn b(value: usize) -> ByteOffset {
    ByteOffset::new(value)
}

#[test]
fn anchor_ranges_should_express_boundary_insertion_policy() {
    let buffer = Buffer::from_text("0123456789".to_owned(), BufferConfig::default()).unwrap();
    let snapshot = buffer.snapshot();
    let range = TextRange::new(b(2), b(5)).unwrap();
    let inside = snapshot.anchor_range_inside(range);
    let outside = snapshot.anchor_range_outside(range);

    assert_eq!(inside.start.affinity(), Affinity::After);
    assert_eq!(inside.end.affinity(), Affinity::Before);
    assert_eq!(outside.start.affinity(), Affinity::Before);
    assert_eq!(outside.end.affinity(), Affinity::After);
}
