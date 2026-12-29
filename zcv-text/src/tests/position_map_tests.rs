use super::*;

fn b(value: usize) -> ByteOffset {
    ByteOffset::new(value)
}

fn range(start: usize, end: usize) -> TextRange {
    TextRange::new(b(start), b(end)).unwrap()
}

#[test]
fn old_position_and_range_mapping_with_stickiness() {
    let map = PositionMap::from_edits(&[Edit::replace(range(1, 3), "XYZ")]);
    assert!(matches!(map.map_old_position(b(2)), MappingResult::Deleted(pos) if pos == b(1)));
    assert_eq!(
        map.map_old_range_with_stickiness(range(1, 3), Stickiness::Expand)
            .value(),
        range(1, 4)
    );
    assert_eq!(map.map_old_position(b(0)).value(), b(0));
    assert_eq!(map.map_old_position(b(4)).value(), b(5));

    // 映射端点交叉时不 panic，折叠为空区间。
    let insert_map = PositionMap::from_edits(&[Edit::insert(b(0), "X").unwrap()]);
    assert_eq!(
        insert_map.map_old_range_with_stickiness(range(0, 0), Stickiness::Never),
        MappingResult::Collapsed(range(0, 0))
    );
}

#[test]
fn new_position_reverse_mapping_across_replace_insert_and_delete() {
    let replace_map = PositionMap::from_edits(&[Edit::replace(range(1, 3), "XYZ")]);
    for (new, old) in [(0, 0), (1, 1), (2, 2), (3, 3), (4, 3)] {
        assert_eq!(
            replace_map.map_new_position_with_affinity(b(new), Affinity::After),
            MappingResult::Mapped(b(old))
        );
    }

    let insert_map = PositionMap::from_edits(&[Edit::insert(b(1), "XY").unwrap()]);
    for (new, expected) in [
        (0, MappingResult::Mapped(b(0))),
        (1, MappingResult::Ambiguous(b(1))),
        (2, MappingResult::Ambiguous(b(1))),
        (3, MappingResult::Mapped(b(1))),
        (4, MappingResult::Mapped(b(2))),
    ] {
        assert_eq!(
            insert_map.map_new_position_with_affinity(b(new), Affinity::After),
            expected
        );
    }

    let delete_map = PositionMap::from_edits(&[Edit::delete(range(1, 3))]);
    assert_eq!(
        delete_map.map_new_position_with_affinity(b(1), Affinity::Before),
        MappingResult::Mapped(b(1))
    );
    assert_eq!(
        delete_map.map_new_position_with_affinity(b(1), Affinity::After),
        MappingResult::Mapped(b(3))
    );
    for (new, old) in [(0, 0), (2, 4)] {
        assert_eq!(
            delete_map.map_new_position_with_affinity(b(new), Affinity::After),
            MappingResult::Mapped(b(old))
        );
    }
}
