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

#[test]
fn position_maps_to_the_nearest_visible_gutter_row() {
    let layout = GutterLayout {
        bounds: Bounds::new(point(px(0.), px(0.)), size(px(48.), px(100.))),
        line_height: px(20.),
        rows: vec![
            GutterRow {
                logical_line: Line::new(10),
                origin: point(px(20.), px(-5.)),
                shaped_line_number: ShapedLine::default(),
                crease: None,
            },
            GutterRow {
                logical_line: Line::new(11),
                origin: point(px(20.), px(15.)),
                shaped_line_number: ShapedLine::default(),
                crease: None,
            },
        ],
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
        rows: vec![
            GutterRow {
                logical_line: Line::new(10),
                origin: point(px(30.), px(0.)),
                shaped_line_number: ShapedLine::default(),
                crease: None,
            },
            GutterRow {
                logical_line: Line::new(11),
                origin: point(px(30.), px(20.)),
                shaped_line_number: ShapedLine::default(),
                crease: None,
            },
        ],
        crease_width: px(8.),
    };

    assert_eq!(
        layout.exact_row_line_for_position(point(px(10.), px(10.))),
        Some(Line::new(10))
    );
    assert_eq!(
        layout.exact_row_line_for_position(point(px(10.), px(25.))),
        Some(Line::new(11))
    );
    assert_eq!(
        layout.exact_row_line_for_position(point(px(10.), px(50.))),
        None
    );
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
