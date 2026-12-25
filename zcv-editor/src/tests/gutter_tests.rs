use gpui::{point, px, size};

use super::*;

#[test]
fn reserves_at_least_four_line_number_digits() {
    let dimensions = GutterDimensions::line_numbers_only(9, px(8.), px(3.));

    assert_eq!(dimensions.crease_width, px(8.));
    assert_eq!(dimensions.left_padding, px(8.));
    assert_eq!(dimensions.right_padding, px(8.));
    assert_eq!(dimensions.width, px(56.));
    assert_eq!(dimensions.margin, px(3.));
    assert_eq!(dimensions.full_width(), px(59.));
}

#[test]
fn grows_after_the_reserved_digit_count_is_exceeded() {
    let four_digits = GutterDimensions::line_numbers_only(9_999, px(8.), px(-3.));
    let five_digits = GutterDimensions::line_numbers_only(10_000, px(8.), px(-3.));

    assert_eq!(five_digits.width - four_digits.width, px(8.));
    assert_eq!(five_digits.margin, px(3.));
}

fn test_row(display_row: usize, logical_line: usize, y: f32, has_number: bool) -> GutterRow {
    GutterRow {
        display_row: DisplayRow::new(display_row),
        logical_line: Line::new(logical_line),
        y: px(y),
        line_number: has_number.then_some(GutterLineNumber {
            x: px(30.),
            shaped: ShapedLine::default(),
        }),
        crease: None,
    }
}

#[test]
fn position_maps_to_the_nearest_visible_gutter_row() {
    let layout = GutterLayout {
        bounds: Bounds::new(point(px(0.), px(0.)), size(px(48.), px(100.))),
        line_height: px(20.),
        rows: vec![test_row(0, 10, -5., true), test_row(1, 11, 15., true)],
        crease_width: px(8.),
    };

    assert_eq!(
        layout.logical_line_for_position(point(px(4.), px(2.))),
        Some(Line::new(10))
    );
    assert_eq!(
        layout.logical_line_for_position(point(px(4.), px(22.))),
        Some(Line::new(11))
    );
    assert_eq!(
        layout.logical_line_for_position(point(px(60.), px(22.))),
        None
    );
}

#[test]
fn exact_row_and_single_annotation_slot_hit_only_matching_row() {
    let layout = GutterLayout {
        bounds: Bounds::new(point(px(0.), px(0.)), size(px(72.), px(100.))),
        line_height: px(20.),
        rows: vec![test_row(0, 10, 0., true), test_row(1, 11, 20., true)],
        crease_width: px(8.),
    };

    assert_eq!(
        layout
            .row_at(point(px(10.), px(10.)))
            .map(|r| (r.display_row, r.logical_line)),
        Some((DisplayRow::new(0), Line::new(10)))
    );
    assert_eq!(
        layout
            .row_at(point(px(10.), px(25.)))
            .map(|r| (r.display_row, r.logical_line)),
        Some((DisplayRow::new(1), Line::new(11)))
    );
    assert!(layout.row_at(point(px(10.), px(50.))).is_none());
    // 单列槽位于 [ANNOTATION_SLOT_LEFT, ANNOTATION_SLOT_LEFT + ANNOTATION_SLOT) = [6, 22)
    assert_eq!(layout.annotation_slot(point(px(5.), px(10.))), None);
    assert_eq!(
        layout.annotation_slot(point(px(6.), px(10.))),
        Some(Line::new(10))
    );
    assert_eq!(
        layout.annotation_slot(point(px(21.), px(25.))),
        Some(Line::new(11))
    );
    assert_eq!(layout.annotation_slot(point(px(22.), px(10.))), None);
    assert_eq!(layout.annotation_slot(point(px(14.), px(50.))), None);
}

#[test]
fn gutter_dimensions_and_slot_ranges_share_single_geometry_source() {
    let base = GutterDimensions::line_numbers_only(20, px(8.), px(2.));
    let disabled = base.with_annotation_slot(false);
    let enabled = base.with_annotation_slot(true);
    assert_eq!(disabled.width, base.width);
    assert_eq!(enabled.width, base.width + px(ANNOTATION_SLOT));

    let layout = GutterLayout {
        bounds: Bounds::new(point(px(10.), px(0.)), size(px(80.), px(60.))),
        line_height: px(20.),
        rows: Vec::new(),
        crease_width: px(12.),
    };
    assert_eq!(
        layout.slot_x_range(GutterSlotKind::Annotation),
        px(10. + ANNOTATION_SLOT_LEFT)..px(10. + ANNOTATION_SLOT_LEFT + ANNOTATION_SLOT)
    );
    assert_eq!(
        layout.slot_x_range(GutterSlotKind::FoldCrease),
        px(78.)..px(90.)
    );
}

#[test]
fn wrapped_display_rows_hit_every_visual_row_for_same_logical_line() {
    let layout = GutterLayout {
        bounds: Bounds::new(point(px(0.), px(0.)), size(px(72.), px(120.))),
        line_height: px(20.),
        rows: vec![
            test_row(0, 3, 0., true),
            test_row(1, 3, 20., false),
            test_row(2, 3, 40., false),
            test_row(3, 4, 60., true),
        ],
        crease_width: px(8.),
    };

    assert_eq!(
        layout.row_at(point(px(14.), px(5.))).map(|r| (
            r.display_row,
            r.logical_line,
            r.line_number.is_some()
        )),
        Some((DisplayRow::new(0), Line::new(3), true))
    );
    assert_eq!(
        layout.row_at(point(px(14.), px(25.))).map(|r| (
            r.display_row,
            r.logical_line,
            r.line_number.is_some()
        )),
        Some((DisplayRow::new(1), Line::new(3), false))
    );
    assert_eq!(
        layout.row_at(point(px(14.), px(45.))).map(|r| (
            r.display_row,
            r.logical_line,
            r.line_number.is_some()
        )),
        Some((DisplayRow::new(2), Line::new(3), false))
    );
    assert_eq!(
        layout.row_at(point(px(14.), px(65.))).map(|r| (
            r.display_row,
            r.logical_line,
            r.line_number.is_some()
        )),
        Some((DisplayRow::new(3), Line::new(4), true))
    );
    assert_eq!(
        layout.annotation_slot(point(px(14.), px(45.))),
        Some(Line::new(3))
    );
    assert_eq!(
        layout.logical_line_for_position(point(px(14.), px(45.))),
        Some(Line::new(3))
    );
    assert!(layout.row_at(point(px(14.), px(85.))).is_none());
}
