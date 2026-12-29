use gpui::{Modifiers, Point, px};

use super::*;

#[test]
fn grid_point_handles_basic_scrolled_and_clamped_coordinates() {
    let origin = Point::new(px(0.), px(0.));
    let cases = [
        (16., 32., 0, GridPoint { line: 2, column: 2 }),
        // display_offset=5：视口顶部绝对行 = -5。
        (
            0.,
            0.,
            5,
            GridPoint {
                line: -5,
                column: 0,
            },
        ),
        // 负 y 钳制到视口顶行；超宽 x 钳制到最后一列。
        (
            9999.,
            -50.,
            0,
            GridPoint {
                line: 0,
                column: 79,
            },
        ),
    ];
    for (x, y, offset, expected) in cases {
        let p = grid_point(
            Point::new(px(x), px(y)),
            origin,
            px(8.),
            px(16.),
            offset,
            24,
            80,
        );
        assert_eq!(p, expected);
    }
}

#[test]
fn mouse_and_scroll_reports() {
    let sgr = Modes::SGR_MOUSE | Modes::MOUSE_REPORT_CLICK;
    let report = mouse_button_report(
        gpui::MouseButton::Left,
        &Modifiers::none(),
        GridPoint {
            line: 23,
            column: 2,
        },
        0,
        24,
        &sgr,
        true,
    )
    .unwrap();
    assert_eq!(report, b"\x1b[<0;3;24M");
    assert!(
        mouse_button_report(
            gpui::MouseButton::Left,
            &Modifiers::none(),
            GridPoint { line: 0, column: 0 },
            0,
            24,
            &Modes::NONE,
            true,
        )
        .is_none()
    );

    assert_eq!(alt_scroll(2), b"\x1b[B\x1b[B");
    assert_eq!(alt_scroll(-1), b"\x1b[A");

    let reports = scroll_report(
        2,
        GridPoint {
            line: 23,
            column: 0,
        },
        0,
        24,
        &sgr,
    )
    .unwrap();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0], b"\x1b[<64;1;24M");
}
