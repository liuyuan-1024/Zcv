use super::super::*;
use crate::{Point as TerminalPoint, alacritty::AlacrittyCell};
use alacritty_terminal::{
    term::cell::Flags,
    vte::ansi::{Color, NamedColor, Rgb},
};
use gpui::{Context, IntoElement, TestAppContext, div};

#[derive(Default)]
struct EmptyView;

impl gpui::Render for EmptyView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn cell(ch: char, column: usize, fg: Color, bg: Color, flags: Flags) -> IndexedCell {
    IndexedCell {
        point: TerminalPoint { line: 0, column },
        cell: Cell::new(AlacrittyCell {
            c: ch,
            fg,
            bg,
            flags,
            ..Default::default()
        }),
    }
}

#[test]
fn terminal_style_maps_to_text_run_and_fingerprint_tracks_changes() {
    let foreground: Hsla = gpui::red();
    let background: Hsla = gpui::blue();
    let underline = gpui::UnderlineStyle {
        color: Some(foreground),
        thickness: px(1.),
        wavy: false,
    };
    let strikethrough = gpui::StrikethroughStyle {
        color: Some(foreground),
        thickness: px(1.),
    };
    let run = styled_text_run(
        TextRun {
            len: 3,
            font: gpui::font(".SystemUIFont"),
            color: Default::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        },
        HighlightStyle {
            color: Some(foreground),
            background_color: Some(background),
            font_weight: Some(gpui::FontWeight::BOLD),
            font_style: Some(gpui::FontStyle::Italic),
            underline: Some(underline),
            strikethrough: Some(strikethrough),
            ..Default::default()
        },
    );
    assert_eq!(run.len, 3);
    assert_eq!(run.color, foreground);
    assert_eq!(run.background_color, Some(background));
    assert_eq!(run.font.weight, gpui::FontWeight::BOLD);
    assert_eq!(run.font.style, gpui::FontStyle::Italic);
    assert_eq!(run.underline, Some(underline));
    assert_eq!(run.strikethrough, Some(strikethrough));

    let red = Color::Spec(Rgb { r: 255, g: 0, b: 0 });
    let bg = Color::Named(NamedColor::Background);
    let same = || {
        vec![
            cell('a', 0, red, bg, Flags::empty()),
            cell('b', 0, red, bg, Flags::empty()),
        ]
    };
    let changed = || {
        vec![
            cell('a', 0, red, bg, Flags::empty()),
            cell('c', 0, red, bg, Flags::empty()),
        ]
    };
    assert_eq!(row_fingerprint(&same()), row_fingerprint(&same()));
    assert_ne!(row_fingerprint(&same()), row_fingerprint(&changed()));
}

/// 宽字符渲染：force_width 强制每字形 1 格宽，宽字符占 2 格的间距由段起始列号 × 格宽定位补足。
#[gpui::test]
fn wide_char_force_width_and_row_to_styled_line(cx: &mut TestAppContext) {
    cx.update(|cx| {
        zcv_assets::Assets.load_fonts(cx).expect("内置字体应能加载");
    });
    let (_, cx) = cx.add_window_view(|_, cx| {
        zcv_theme::apply_theme("dark", cx);
        EmptyView
    });

    cx.update(|window, cx| {
        let font = typography::content_font();
        let font_size = typography::content_size(cx);
        let run = |ch: char| TextRun {
            len: ch.len_utf8(),
            font: font.clone(),
            color: color::current(cx).text.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shape = |s: &'static str, runs: &[TextRun], force: Option<Pixels>| {
            window
                .text_system()
                .shape_line(s.into(), font_size, runs, force)
                .width
        };
        let cw = shape("m", &[run('m')], None);
        let zhong = shape("中", &[run('中')], None);
        assert!(
            (f32::from(zhong) - f32::from(cw)).abs() < 0.1,
            "CJK 字形应恰好 1 格"
        );

        let forced = shape("中文", &[run('中'), run('文')], Some(cw));
        assert!((f32::from(forced) - f32::from(cw) * 2.0).abs() < 0.1);

        let total = [("中", 0usize), ("文", 2), ("a", 4)]
            .into_iter()
            .map(|(ch, col)| {
                let w = shape(ch, &[run(ch.chars().next().unwrap())], Some(cw));
                col as f32 * f32::from(cw) + f32::from(w)
            })
            .fold(0.0f32, f32::max);
        assert!(
            (total - f32::from(cw) * 5.0).abs() < 0.1,
            "列号定位后宽字符行宽应为 5 格"
        );
    });

    let red = Color::Spec(Rgb { r: 255, g: 0, b: 0 });
    let green = Color::Spec(Rgb { r: 0, g: 255, b: 0 });
    let bg = Color::Named(NamedColor::Background);

    // 宽字符占位格不产生文本；跨列切段并记录段起始列号。
    let wide_row = cx.update(|_, cx| {
        let cells = vec![
            cell('中', 0, red, bg, Flags::WIDE_CHAR),
            cell(' ', 1, red, bg, Flags::WIDE_CHAR_SPACER),
            cell('文', 2, red, bg, Flags::WIDE_CHAR),
            cell(' ', 3, red, bg, Flags::WIDE_CHAR_SPACER),
        ];
        row_to_styled_line(&cells, cx)
    });
    assert_eq!(wide_row.text, "中文");
    assert_eq!(wide_row.spans.len(), 2);
    assert_eq!(
        (&wide_row.spans[0].range, &wide_row.spans[1].range),
        (&(0..3), &(3..6))
    );
    assert_eq!(wide_row.span_columns.as_ref(), [0, 2]);

    // 相邻同样式合并、样式变化分段、尾随空格裁剪。
    let row = cx.update(|_, cx| {
        let cells = vec![
            cell('a', 0, red, bg, Flags::empty()),
            cell('b', 1, red, bg, Flags::empty()),
            cell('c', 2, green, bg, Flags::empty()),
            cell(' ', 3, red, bg, Flags::empty()),
        ];
        row_to_styled_line(&cells, cx)
    });
    assert_eq!(row.text, "abc");
    assert_eq!(row.spans.len(), 2);
    assert_eq!(
        (&row.spans[0].range, &row.spans[1].range),
        (&(0..2), &(2..3))
    );
    assert_eq!(row.span_columns.as_ref(), [0, 2]);

    // 逆显格样式不同应分段。
    let inverse_row = cx.update(|_, cx| {
        let cells = vec![
            cell('x', 0, red, bg, Flags::empty()),
            cell('y', 1, red, bg, Flags::INVERSE),
        ];
        row_to_styled_line(&cells, cx)
    });
    assert_eq!(inverse_row.spans.len(), 2);
}
