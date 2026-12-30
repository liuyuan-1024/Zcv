use std::{iter, path::PathBuf, sync::Arc};

use gpui::{AppContext, Empty, Rgba, TestAppContext, TextSystem, WindowTextSystem, rgba};

use zcv_language::LanguageRegistry;
use zcv_multi_buffer::{MultiBuffer, MultiBufferOffset, MultiBufferRange, MultiBufferSnapshot};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_theme::typography;
use zcv_ui::selection::{ALL_STRAIGHT, SelectionSegmentShape};

use super::{super::*, ligature_text_system, support::*};
use crate::{
    display_map::{SearchDecorationSnapshot, test_support::new_display_map},
    element::{
        caret::local_byte_for_display_column,
        selection::layout_line_background_fragments,
        text::{TextPieceShaper, composite_background, shape_text_piece, text_run_with_contrast},
    },
};

fn ligature_text_system() -> WindowTextSystem {
    WindowTextSystem::new(Arc::new(TextSystem::new(Arc::new(
        ligature_text_system::LigatureTextSystem,
    ))))
}

fn plain_run(len: usize, color: Rgba) -> TextRun {
    TextRun {
        len,
        font: typography::content_font(),
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn expanded_diff_snapshot(old: &str, new: &str, cx: &mut TestAppContext) -> MultiBufferSnapshot {
    use zcv_buffer_diff::{BufferDiff, BufferDiffInput};
    use zcv_multi_buffer::{DiffExcerptRanges, DiffFile};

    let registry = Arc::new(LanguageRegistry::new());
    let path = PathBuf::from("src/example.rs");
    let working = lang_buffer(Some(path.clone()), new, registry.clone(), cx);
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                working: working.clone(),
                path: path.clone(),
                base_text: Some(old.into()),
                index_text: None,
                language_registry: registry,
                key: 0,
                operations: None,
            },
            cx,
        )
    });
    cx.run_until_parked();
    let combined = cx.new(|cx| MultiBuffer::singleton(working, cx));
    combined.update(cx, |buffer, cx| {
        buffer.add_diff(
            DiffFile {
                diff,
                display_path: path,
                excerpt_ranges: DiffExcerptRanges::FullFile,
            },
            cx,
        );
        buffer.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| buffer.snapshot(cx))
}

#[test]
fn word_diff_and_selection_backgrounds_split_ligatures_and_multibyte_text() {
    let text_system = ligature_text_system();

    // 1. 连字内的词级 diff 背景保留等号的实际字形宽度与命中。
    let text = "条件 <= limit";
    let start = text.find('=').unwrap();
    let run = plain_run(text.len(), rgba(0x44ccccff));
    let unsplit = text_system.shape_line(text.into(), px(16.), std::slice::from_ref(&run), None);
    assert_eq!(unsplit.x_for_index(start), unsplit.x_for_index(start + 1));
    let symbol = text_system.shape_line(
        "=".into(),
        px(16.),
        &[TextRun {
            len: 1,
            ..run.clone()
        }],
        None,
    );
    let backgrounds = LineBackgrounds {
        diffs: vec![(start..start + 1, rgba(0x22aa4444))],
        ..Default::default()
    };
    let mut frame_cache = crate::element::EditorFrameCache::default();
    frame_cache.begin_frame(px(16.), 1.0);
    let mut shaper = TextPieceShaper {
        contrast: ContrastStyle {
            editor_background: rgba(0x282c33ff),
            selection_background: rgba(0x485369ff),
            minimum: 45.0,
        },
        font_size: px(16.),
        frame_cache: &mut frame_cache,
        text_system: &text_system,
    };
    let line = FragmentedLine {
        fragments: shape_text_piece(text, &[run], 0, &backgrounds, &mut shaper)
            .into_iter()
            .map(LineFragment::Text)
            .collect(),
        text: text.into(),
    };
    let symbol_x = line.x_for_index(start);
    assert!((line.x_for_index(start + 1) - symbol_x - symbol.width).abs() < px(0.01));
    assert_eq!(
        line.closest_index_for_x(symbol_x + symbol.width * 0.2),
        start
    );
    assert_eq!(line.len(), text.len());

    // 2. 多字节文本的选区背景在塑形前按 UTF-8 边界切分。
    let text = "a世界b";
    let selected = text.find('世').unwrap();
    let backgrounds = LineBackgrounds {
        selections: iter::once(selected..selected + '世'.len_utf8()).collect(),
        ..Default::default()
    };
    let mut shaper = TextPieceShaper {
        contrast: ContrastStyle {
            editor_background: rgba(0xfafafaff),
            selection_background: rgba(0xd4d9f3ff),
            minimum: 45.0,
        },
        font_size: px(16.),
        frame_cache: &mut frame_cache,
        text_system: &text_system,
    };
    let shaped = shape_text_piece(
        text,
        &[plain_run(text.len(), rgba(0x58585aff))],
        0,
        &backgrounds,
        &mut shaper,
    );
    assert_eq!(
        shaped.iter().map(|p| p.text.as_ref()).collect::<Vec<_>>(),
        vec!["a", "世", "界b"]
    );
    assert_eq!(shaped.iter().map(|p| p.len()).sum::<usize>(), text.len());
}

#[test]
fn inline_highlight_adjusts_only_text_with_insufficient_contrast() {
    let editor_bg = rgba(0xfafafaff);
    let sel_bg = rgba(0x5c78e23d);
    let deleted_word = rgba(0xe06c76cc);
    let run = plain_run(3, rgba(0xe06c76ff));
    let word_bg = inline_background_color(None, Some(deleted_word), None).unwrap();

    let adjusted = text_run_with_contrast(run.clone(), Some(editor_bg.blend(word_bg).into()), 45.0);
    assert_ne!(adjusted.color, run.color, "低对比度时应调整原语法颜色");
    assert_eq!(adjusted.color.h, run.color.h, "优先保留语法色相");
    assert_eq!(
        text_run_with_contrast(run.clone(), None, 45.0).color,
        run.color
    );
    assert_eq!(
        text_run_with_contrast(run.clone(), Some(word_bg.into()), 0.0).color,
        run.color
    );
    assert_eq!(inline_background_color(None, None, None), None);
    assert_eq!(
        inline_background_color(None, Some(deleted_word), Some(sel_bg)),
        Some(composite_background(deleted_word, sel_bg))
    );

    let run_bg = rgba(0x3377aa66);
    let contrast = ContrastStyle {
        editor_background: editor_bg,
        selection_background: sel_bg,
        minimum: 45.0,
    };
    let mut backgrounds = LineBackgrounds {
        runs: vec![(0..3, run_bg)],
        ..Default::default()
    };
    assert_eq!(backgrounds.contrast_color_at(1, contrast), None);
    backgrounds.highlights.push((0..3, deleted_word));
    assert_eq!(
        backgrounds.contrast_color_at(1, contrast),
        Some(editor_bg.blend(deleted_word).into())
    );

    let assert_rgb_eq = |actual: Rgba, expected: Rgba| {
        for (a, e) in [
            (actual.r, expected.r),
            (actual.g, expected.g),
            (actual.b, expected.b),
        ] {
            assert!((a - e).abs() < 0.0001);
        }
    };
    let layered = inline_background_color(Some(run_bg), Some(deleted_word), Some(sel_bg)).unwrap();
    let expected = editor_bg.blend(run_bg).blend(deleted_word).blend(sel_bg);
    assert_rgb_eq(editor_bg.blend(layered), expected);

    let overlapping = inline_background_color([run_bg], [deleted_word], [sel_bg, sel_bg]).unwrap();
    assert_rgb_eq(editor_bg.blend(overlapping), expected.blend(sel_bg));
}

#[gpui::test]
fn word_diff_background_keeps_changed_operator_out_of_adjacent_ligatures(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for (prefix, wrap, scroll_columns, deleted) in [
        (String::new(), false, 0., false),
        ("\t条件 ".into(), false, 0., false),
        ("prefix_".repeat(18), false, 100., false),
        ("\t条件 ".into(), true, 0., false),
        (String::new(), false, 0., true),
    ] {
        let old = format!("{prefix}(offset < piece.base + piece.len).then_some(&piece.locator)\n");
        let new = format!("{prefix}(offset <= piece.base + piece.len).then_some(&piece.locator)\n");
        let snapshot = if deleted {
            expanded_diff_snapshot(&new, &old, cx)
        } else {
            expanded_diff_snapshot(&old, &new, cx)
        };
        let map = new_display_map(cx, snapshot.clone());
        let window = cx.add_window(|_, _| Empty);
        let scroll_x = window
            .update(cx, |_, window, cx| {
                let font = window.text_style().font();
                let font_size = window.text_style().font_size.to_pixels(window.rem_size());
                if wrap {
                    map.update(cx, |map, cx| {
                        map.set_wrap_width(
                            Some(px(130.)),
                            font.clone(),
                            font_size,
                            window.text_system(),
                            cx,
                        );
                    });
                }
                window
                    .text_system()
                    .em_advance(window.text_system().resolve_font(&font), font_size)
                    .unwrap()
                    * scroll_columns
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |_, window, cx| {
                let display = map.update(cx, |map, cx| map.snapshot(cx));
                let layout = layout_simple(
                    display.clone(),
                    &snapshot,
                    None,
                    SimpleLayoutViewport::new(
                        simple_geometry(60., 320., 600.),
                        0,
                        point(scroll_x, px(0.)),
                    ),
                    window,
                    cx,
                );
                let decorations = display.diff_decorations_for_viewport(0..display.line_count());
                let highlights: Vec<_> = decorations
                    .visible_word_diff_highlights(&(0..display.line_count()))
                    .collect();
                assert_eq!(highlights.len(), 1, "只有等号发生变化");
                let (kind, range) = highlights[0];
                assert_eq!(
                    kind,
                    if deleted {
                        DiffHunkKind::Deleted
                    } else {
                        DiffHunkKind::Added
                    }
                );
                let line = layout
                    .lines
                    .iter()
                    .find(|line| line.row == range.start().row())
                    .unwrap();
                let tab_w = display.tab_width_at(line.row).get();
                let start =
                    local_byte_for_display_column(line, range.start().column().get(), tab_w);
                let end = local_byte_for_display_column(line, range.end().column().get(), tab_w);
                assert_eq!(&line.line.text[start..end], "=");
                if scroll_columns > 0. {
                    assert!(line.window_start_column > 0);
                }
                let selection_color = rgba(0x334477ff);
                let backgrounds = layout_line_background_fragments(line, &[], selection_color);
                assert_eq!(backgrounds.len(), 1);
                let expected_color = if deleted {
                    color::current(cx).version_control_word_deleted
                } else {
                    color::current(cx).version_control_word_added
                };
                assert_eq!(backgrounds[0].color, expected_color);
                assert_eq!(
                    backgrounds[0].start_x,
                    line.origin.x + line.line.x_for_index(start)
                );
                assert_eq!(
                    backgrounds[0].end_x,
                    line.origin.x + line.line.x_for_index(end)
                );
                let selected = layout_line_background_fragments(
                    line,
                    &[SelectionSegmentShape {
                        index: 0,
                        start_x: backgrounds[0].start_x,
                        end_x: backgrounds[0].end_x,
                        corners: ALL_STRAIGHT,
                    }],
                    selection_color,
                );
                assert_eq!(
                    selected[0].color,
                    composite_background(expected_color, selection_color)
                );
                let mut byte = 0;
                for fragment in &line.line.fragments {
                    let len = match fragment {
                        LineFragment::Text(shaped) => {
                            assert!(
                                !(byte < start && start < byte + shaped.len())
                                    && !(byte < end && end < byte + shaped.len()),
                                "词级背景边界必须成为塑形边界"
                            );
                            shaped.len()
                        }
                        LineFragment::Element { len, .. } => *len,
                    };
                    byte += len;
                }
                assert_eq!(byte, line.line.len());
            })
            .unwrap();
    }
}

/// 回归：run 背景（搜索高亮等）片段必须叠加行原点 x。
#[gpui::test]
fn background_fragments_include_line_origin_x(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let language_buffer = lang_buffer(
        Some(PathBuf::from("README.md")),
        "代码 abc 代码\n",
        Arc::new(LanguageRegistry::new()),
        cx,
    );
    cx.run_until_parked();
    let snapshot: MultiBufferSnapshot = cx
        .read_entity(&language_buffer, |lb, _| lb.text_snapshot())
        .into();
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(language_buffer, cx));
    cx.run_until_parked();
    let multi_snapshot = multi_buffer.update(cx, |mb, cx| mb.snapshot(cx));
    let ranges = [
        MultiBufferRange::new(MultiBufferOffset::new(0), MultiBufferOffset::new(6)).unwrap(),
        MultiBufferRange::new(MultiBufferOffset::new(11), MultiBufferOffset::new(17)).unwrap(),
    ];

    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let map = new_display_map(cx, multi_snapshot.clone());
            let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
            let search = SearchDecorationSnapshot::for_test(&display, &ranges, 0);
            let layout = layout_simple(
                display,
                &snapshot,
                Some(&search),
                SimpleLayoutViewport::new(
                    simple_geometry(60., 700., 80.),
                    0,
                    point(px(0.), px(0.)),
                ),
                window,
                cx,
            );
            let line = &layout.lines[0];
            assert_eq!(line.row, DisplayRow::new(0));
            assert_eq!(line.backgrounds.highlights.len(), 2);
            let fragments = layout_line_background_fragments(line, &[], rgba(0xff0000ff));
            assert_eq!(fragments.len(), line.backgrounds.highlights.len());
            for (fragment, (byte_range, _)) in fragments.iter().zip(&line.backgrounds.highlights) {
                let expected_start = line.origin.x + line.line.x_for_index(byte_range.start);
                let expected_end = line.origin.x + line.line.x_for_index(byte_range.end);
                assert!(
                    (fragment.start_x - expected_start).abs() < px(1.)
                        && (fragment.end_x - expected_end).abs() < px(1.),
                    "搜索高亮片段必须与文本对齐"
                );
            }
        })
        .expect("测试窗口应保持可用");
}
