use alacritty_terminal::{
    grid::Scroll as AlacScroll,
    term::{TermMode, test::mock_term},
};

use super::super::super::*;

#[test]
fn paste_bytes_and_wheel_scroll_accumulation() {
    for text in ["first\nsecond", "first\r\nsecond", "first\rsecond"] {
        assert_eq!(paste_bytes(text, Modes::NONE), b"first\rsecond");
    }
    assert_eq!(
        paste_bytes("first\n\r\nsecond\n", Modes::NONE),
        b"first\r\rsecond\r"
    );
    assert_eq!(
        paste_bytes("first\n\r\nsecond", Modes::BRACKETED_PASTE),
        b"\x1b[200~first\n\r\nsecond\x1b[201~"
    );
    assert_eq!(
        paste_bytes("first\x1b[201~\nsecond", Modes::BRACKETED_PASTE),
        b"\x1b[200~first[201~\nsecond\x1b[201~"
    );

    let mut remainder = Pixels::ZERO;
    let height = Pixels::from(20.);
    for (phase, delta, expected_lines, expected_rem) in [
        (TouchPhase::Started, 0., 0, 0.),
        (TouchPhase::Moved, 8., 0, 8.),
        (TouchPhase::Moved, 15., 1, 3.),
        (TouchPhase::Moved, -28., -1, -5.),
        (TouchPhase::Ended, 30., 0, -5.),
        (TouchPhase::Started, 0., 0, 0.),
    ] {
        assert_eq!(
            scroll_lines_for_pixels(&mut remainder, phase, Pixels::from(delta), height),
            expected_lines
        );
        assert_eq!(remainder, Pixels::from(expected_rem));
    }
}

#[test]
fn lifecycle_and_content_snapshots() {
    let mut lifecycle = TerminalLifecycle::Running;
    assert!(lifecycle.begin_close());
    assert_eq!(lifecycle, TerminalLifecycle::Closing);
    assert!(lifecycle.begin_close());
    assert!(lifecycle.mark_exited());
    assert_eq!(lifecycle, TerminalLifecycle::Exited);
    assert!(!lifecycle.begin_close() && !lifecycle.mark_exited());

    let content = alacritty::make_content(&mock_term("hello"), None);
    assert_eq!(content.cells.len(), 5);
    assert_eq!(
        (content.cells[0].point.line, content.cells[0].point.column),
        (0, 0)
    );
    assert_eq!(
        (
            content.cells[0].cell.character(),
            content.cells[4].cell.character()
        ),
        ('h', 'o')
    );
    assert_eq!((content.columns, content.screen_lines), (5, 1));
    assert!(content.scrolled_to_bottom && content.scrolled_to_top && content.bottom_row_occupied);

    let cursor_content = alacritty::make_content(&mock_term("hi\n"), None);
    assert_eq!(cursor_content.cursor.point, Point { line: 0, column: 0 });
    assert_eq!(cursor_content.cursor_cell.character(), 'h');

    let wide = alacritty::make_content(&mock_term("你好"), None);
    assert_eq!(wide.cells.len(), 4);
    assert_eq!(wide.cells[0].cell.character(), '你');
    assert!(wide.cells[0].cell.is_wide_char() && wide.cells[1].cell.is_wide_char_spacer());
}

#[test]
fn mappings_bounds_and_selection_range() {
    assert!(matches!(
        Scroll::Delta(3).to_alacritty(),
        AlacScroll::Delta(3)
    ));
    assert!(matches!(Scroll::Bottom.to_alacritty(), AlacScroll::Bottom));

    let modes = Modes::from_alacritty(TermMode::default());
    assert!(modes.contains(Modes::SHOW_CURSOR) && modes.contains(Modes::LINE_WRAP));
    assert!(!modes.contains(Modes::ALT_SCREEN));

    let bounds = TerminalBounds::new(
        Pixels::from(8.),
        Pixels::from(16.),
        Size {
            width: Pixels::from(100.),
            height: Pixels::from(50.),
        },
    );
    assert_eq!((bounds.num_columns(), bounds.num_lines()), (12, 3));

    let range = SelectionRange {
        start: Point { line: 0, column: 1 },
        end: Point { line: 1, column: 3 },
        is_block: false,
    };
    for (line, column, expected) in [(0, 1, true), (1, 3, true), (0, 0, false), (2, 0, false)] {
        assert_eq!(range.contains(Point { line, column }), expected);
    }
}

#[test]
fn terminal_settings_typography_and_cursor_shape() {
    let mut settings = UserSettings::default();
    let default = TerminalSettings::from_user_settings(&settings, None);
    assert_eq!((default.font_size, default.line_height), (16., 1.618));

    let overridden = TerminalSettings::from_user_settings(&settings, Some(20.));
    assert_eq!(overridden.font_size, 20.);
    assert_eq!(
        TerminalSettings::from_user_settings(&settings, None).font_size,
        settings.terminal_font_size
    );

    settings.terminal_font_size = 14.;
    settings.terminal_line_height = 1.2;
    let configured = TerminalSettings::from_user_settings(&settings, None);
    assert_eq!((configured.font_size, configured.line_height), (14., 1.2));

    for (setting, expected) in [
        (TerminalCursorShape::Block, CursorShape::Block),
        (TerminalCursorShape::Underline, CursorShape::Underline),
        (TerminalCursorShape::Bar, CursorShape::Beam),
        (TerminalCursorShape::Hollow, CursorShape::HollowBlock),
    ] {
        settings.terminal_cursor_shape = setting;
        assert_eq!(
            TerminalSettings::from_user_settings(&settings, None).cursor_shape,
            expected
        );
    }
}
