use gpui::{point, px, size};

use super::*;

fn test_row(display_row: usize, logical_line: usize, y: f32, has_number: bool) -> GutterRow {
    GutterRow {
        display_row: DisplayRow::new(display_row),
        logical_line: Line::new(logical_line),
        y: px(y),
        line_number: has_number.then_some(GutterLineNumber {
            x: px(30.),
            shaped: Arc::new(ShapedLine::default()),
        }),
        crease: None,
    }
}

#[test]
fn gutter_dimensions_and_slot_ranges() {
    // 至少预留 4 位行号宽度，超过 4 位按字宽增长。
    let d = GutterDimensions::line_numbers_only(9, px(8.), px(3.));
    assert_eq!(
        (
            d.crease_width,
            d.left_padding,
            d.right_padding,
            d.width,
            d.margin,
            d.full_width()
        ),
        (px(8.), px(8.), px(8.), px(56.), px(3.), px(59.))
    );
    let four = GutterDimensions::line_numbers_only(9_999, px(8.), px(-3.));
    let five = GutterDimensions::line_numbers_only(10_000, px(8.), px(-3.));
    assert_eq!(five.width - four.width, px(8.));
    assert_eq!(five.margin, px(3.));

    // 标注槽宽度与 slot_x_range 共享单一几何源。
    let base = GutterDimensions::line_numbers_only(20, px(8.), px(2.));
    assert_eq!(base.with_annotation_slot(false).width, base.width);
    assert_eq!(
        base.with_annotation_slot(true).width,
        base.width + px(ANNOTATION_SLOT)
    );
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
fn gutter_hit_testing_and_wrapped_rows() {
    // 1. 最近可见行映射。
    let layout = GutterLayout {
        bounds: Bounds::new(point(px(0.), px(0.)), size(px(48.), px(100.))),
        line_height: px(20.),
        rows: vec![test_row(0, 10, -5., true), test_row(1, 11, 15., true)],
        crease_width: px(8.),
    };
    for (x, y, expected) in [
        (4., 2., Some(Line::new(10))),
        (4., 22., Some(Line::new(11))),
        (60., 22., None),
    ] {
        assert_eq!(
            layout.logical_line_for_position(point(px(x), px(y))),
            expected
        );
    }

    // 2. 精确行命中与单列标注槽 [ANNOTATION_SLOT_LEFT, ANNOTATION_SLOT_LEFT + ANNOTATION_SLOT) = [6, 22)。
    let layout = GutterLayout {
        bounds: Bounds::new(point(px(0.), px(0.)), size(px(72.), px(100.))),
        line_height: px(20.),
        rows: vec![test_row(0, 10, 0., true), test_row(1, 11, 20., true)],
        crease_width: px(8.),
    };
    for (y, expected) in [
        (10., Some((DisplayRow::new(0), Line::new(10)))),
        (25., Some((DisplayRow::new(1), Line::new(11)))),
        (50., None),
    ] {
        assert_eq!(
            layout
                .row_at(point(px(10.), px(y)))
                .map(|r| (r.display_row, r.logical_line)),
            expected
        );
    }
    for (x, y, expected) in [
        (5., 10., None),
        (6., 10., Some(Line::new(10))),
        (21., 25., Some(Line::new(11))),
        (22., 10., None),
        (14., 50., None),
    ] {
        assert_eq!(layout.annotation_slot(point(px(x), px(y))), expected);
    }

    // 3. 软换行显示行：所有视觉子行均映射到同一逻辑行。
    let wrapped = GutterLayout {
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
    for (y, expected) in [
        (5., Some((DisplayRow::new(0), Line::new(3), true))),
        (25., Some((DisplayRow::new(1), Line::new(3), false))),
        (45., Some((DisplayRow::new(2), Line::new(3), false))),
        (65., Some((DisplayRow::new(3), Line::new(4), true))),
        (85., None),
    ] {
        assert_eq!(
            wrapped.row_at(point(px(14.), px(y))).map(|r| (
                r.display_row,
                r.logical_line,
                r.line_number.is_some()
            )),
            expected
        );
    }
    assert_eq!(
        wrapped.annotation_slot(point(px(14.), px(45.))),
        Some(Line::new(3))
    );
    assert_eq!(
        wrapped.logical_line_for_position(point(px(14.), px(45.))),
        Some(Line::new(3))
    );
}
