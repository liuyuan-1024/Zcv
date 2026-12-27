use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext, Empty, TestAppContext, TextSystem, WindowTextSystem, rgba};

use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{MultiBuffer, MultiBufferOffset, MultiBufferRange, MultiBufferSnapshot};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig};
use zcv_theme::typography;
use zcv_ui::selection::{ALL_STRAIGHT, SelectionSegmentShape};

use super::{super::*, ligature_text_system, support::*};
use crate::{
    display_map::{SearchDecorationSnapshot, test_support::new_display_map},
    element::{
        caret::local_byte_for_display_column,
        selection::layout_line_background_fragments,
        text::{composite_background, shape_text_piece, text_run_with_contrast},
    },
    view::EditorPresentation,
};

fn expanded_diff_snapshot(old: &str, new: &str, cx: &mut TestAppContext) -> MultiBufferSnapshot {
    use zcv_buffer_diff::{BufferDiff, BufferDiffInput};
    use zcv_multi_buffer::{DiffExcerptRanges, DiffFile};

    let registry = Arc::new(LanguageRegistry::new());
    let working = cx.new(|cx| {
        LanguageBuffer::new(
            Buffer::from_text(new.into(), BufferConfig::default()).unwrap(),
            Some(FileHandle::new(
                PathBuf::from("src/example.rs"),
                FileDiskState::Historic,
            )),
            registry.clone(),
            cx,
        )
    });
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                working: working.clone(),
                path: PathBuf::from("src/example.rs"),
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
                display_path: PathBuf::from("src/example.rs"),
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
fn word_diff_background_has_character_geometry_inside_a_ligature() {
    let text_system = WindowTextSystem::new(Arc::new(TextSystem::new(Arc::new(
        ligature_text_system::LigatureTextSystem,
    ))));
    let text = "条件 <= limit";
    let start = text.find('=').unwrap();
    let run = TextRun {
        len: text.len(),
        font: typography::content_font(),
        color: rgba(0x44ccccff).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let unsplit = text_system.shape_line(text.into(), px(16.), std::slice::from_ref(&run), None);
    assert_eq!(
        unsplit.x_for_index(start),
        unsplit.x_for_index(start + 1),
        "字体必须能复现连字内的字符边界丢失"
    );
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
        highlights: Vec::new(),
        runs: Vec::new(),
        selections: Vec::new(),
    };
    let line = FragmentedLine {
        fragments: shape_text_piece(
            text.into(),
            &[run],
            0,
            &backgrounds,
            ContrastStyle {
                editor_background: rgba(0x282c33ff),
                selection_background: rgba(0x485369ff),
                minimum: 45.0,
            },
            px(16.),
            &text_system,
        )
        .into_iter()
        .map(|line| LineFragment::Text(Box::new(line)))
        .collect(),
        text: text.into(),
    };
    let symbol_x = line.x_for_index(start);
    assert!(
        (line.x_for_index(start + 1) - symbol_x - symbol.width).abs() < px(0.01),
        "新增背景必须覆盖等号的实际字形宽度"
    );
    assert_eq!(
        line.closest_index_for_x(symbol_x + symbol.width * 0.2),
        start,
        "高亮内的命中必须返回新增字符"
    );
    assert_eq!(
        line.len(),
        text.len(),
        "塑形不能改变源文本或 UTF-8 字节索引"
    );
}

#[test]
fn inline_highlight_adjusts_only_text_with_insufficient_contrast() {
    let editor_background = rgba(0xfafafaff);
    let selection_background = rgba(0x5c78e23d);
    let deleted_word = rgba(0xe06c76cc);
    let foreground = rgba(0xe06c76ff).into();
    let run = TextRun {
        len: 3,
        font: typography::content_font(),
        color: foreground,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let word_background =
        inline_background_color(None, Some(deleted_word), None).expect("删除词应有背景");
    let adjusted = text_run_with_contrast(
        run.clone(),
        Some(editor_background.blend(word_background).into()),
        45.0,
    );
    assert_ne!(adjusted.color, run.color, "低对比度时应调整原语法颜色");
    assert_eq!(adjusted.color.h, run.color.h, "优先保留语法色相");
    assert_eq!(
        text_run_with_contrast(run.clone(), None, 45.0).color,
        run.color
    );
    assert_eq!(
        text_run_with_contrast(run.clone(), Some(word_background.into()), 0.0).color,
        run.color,
        "设置为 0 时不调整文字"
    );
    assert_eq!(
        inline_background_color(None, None, None),
        None,
        "整行 Git 背景不进入行内文字对比度路径"
    );
    assert_eq!(
        inline_background_color(None, Some(deleted_word), Some(selection_background)),
        Some(composite_background(deleted_word, selection_background)),
        "选区应半透明叠加在词级背景上"
    );
    let run_background = rgba(0x3377aa66);
    let contrast = ContrastStyle {
        editor_background,
        selection_background,
        minimum: 45.0,
    };
    let mut backgrounds = LineBackgrounds {
        runs: vec![(0..3, run_background)],
        ..Default::default()
    };
    assert_eq!(
        backgrounds.contrast_color_at(1, contrast),
        None,
        "语法样式背景自身不触发字色修正"
    );
    backgrounds.highlights.push((0..3, deleted_word));
    assert_eq!(
        backgrounds.contrast_color_at(1, contrast),
        Some(editor_background.blend(deleted_word).into()),
        "独立高亮的对比度计算不叠加语法样式背景"
    );
    let layered = inline_background_color(
        Some(run_background),
        Some(deleted_word),
        Some(selection_background),
    )
    .unwrap();
    let actual = editor_background.blend(layered);
    let expected = editor_background
        .blend(run_background)
        .blend(deleted_word)
        .blend(selection_background);
    for (actual, expected) in [
        (actual.r, expected.r),
        (actual.g, expected.g),
        (actual.b, expected.b),
    ] {
        assert!((actual - expected).abs() < 0.0001);
    }
    let overlapping = inline_background_color(
        [run_background],
        [deleted_word],
        [selection_background, selection_background],
    )
    .unwrap();
    let actual = editor_background.blend(overlapping);
    let expected = expected.blend(selection_background);
    for (actual, expected) in [
        (actual.r, expected.r),
        (actual.g, expected.g),
        (actual.b, expected.b),
    ] {
        assert!((actual - expected).abs() < 0.0001);
    }
}

#[test]
fn selection_background_splits_multibyte_text_before_shaping() {
    let text_system = WindowTextSystem::new(Arc::new(TextSystem::new(Arc::new(
        ligature_text_system::LigatureTextSystem,
    ))));
    let text = "a世界b";
    let selected = text.find('世').unwrap();
    let run = TextRun {
        len: text.len(),
        font: typography::content_font(),
        color: rgba(0x58585aff).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let selection = selected..selected + '世'.len_utf8();
    let backgrounds = LineBackgrounds {
        selections: vec![selection],
        ..Default::default()
    };
    let shaped = shape_text_piece(
        text.into(),
        &[run],
        0,
        &backgrounds,
        ContrastStyle {
            editor_background: rgba(0xfafafaff),
            selection_background: rgba(0xd4d9f3ff),
            minimum: 45.0,
        },
        px(16.),
        &text_system,
    );
    assert_eq!(
        shaped
            .iter()
            .map(|piece| piece.text.as_ref())
            .collect::<Vec<_>>(),
        vec!["a", "世", "界b"]
    );
    assert_eq!(
        shaped.iter().map(|piece| piece.len()).sum::<usize>(),
        text.len()
    );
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
                let layout = layout_visible_lines(
                    display.clone(),
                    None,
                    EditorPresentation::new(&snapshot, None),
                    None,
                    VisibleLineLayoutParams {
                        geometry: EditorGeometry {
                            text_bounds: Bounds::new(
                                point(px(60.), px(0.)),
                                size(px(320.), px(600.)),
                            ),
                            text_clip_bounds: Bounds::new(
                                point(px(60.), px(0.)),
                                size(px(320.), px(600.)),
                            ),
                            gutter: None,
                        },
                        active_lines: &BTreeSet::new(),
                        fold_anchor_lines: &BTreeSet::new(),
                        start_row: DisplayRow::ZERO,
                        scroll_offset: point(scroll_x, px(0.)),
                        primary_caret_column: None,
                        line_height: px(20.),
                    },
                    window,
                    cx,
                );
                let decorations = display.diff_decorations_for_viewport(0..display.line_count());
                let highlights = decorations
                    .visible_word_diff_highlights(&(0..display.line_count()))
                    .collect::<Vec<_>>();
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
                let start = local_byte_for_display_column(
                    line,
                    range.start().column().get(),
                    display.tab_width_at(line.row).get(),
                );
                let end = local_byte_for_display_column(
                    line,
                    range.end().column().get(),
                    display.tab_width_at(line.row).get(),
                );
                assert_eq!(&line.line.text[start..end], "=");
                if scroll_columns > 0. {
                    assert!(line.window_start_column > 0, "必须实际覆盖水平窗口化的布局");
                }
                let selection_color = rgba(0x334477ff);
                let backgrounds = layout_line_background_fragments(line, &[], selection_color);
                assert_eq!(backgrounds.len(), 1, "词级背景应进入统一合成管线");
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
                    composite_background(expected_color, selection_color),
                    "选区应按既定顺序叠加在词级背景上"
                );
                let mut byte = 0;
                for fragment in &line.line.fragments {
                    let len = match fragment {
                        LineFragment::Text(shaped) => {
                            assert!(
                                !(byte < start && start < byte + shaped.len())
                                    && !(byte < end && end < byte + shaped.len()),
                                "词级背景边界必须成为塑形边界，避免未变化的字符与等号形成连字"
                            );
                            shaped.len()
                        }
                        LineFragment::Element { len, .. } => *len,
                    };
                    byte += len;
                }
                assert_eq!(byte, line.line.len(), "片段不能改变文本索引空间");
            })
            .unwrap();
    }
}

/// 回归：run 背景（搜索高亮等）片段必须叠加行原点 x。
///
/// 背景片段与选区片段同处窗口绝对坐标；
/// run 背景的字节区间是 shaped 文本内偏移，只取 `x_for_index` 而不加 `line.origin.x` 会把高亮整体左移（漏掉文本区起点偏移）。
#[gpui::test]
fn background_fragments_include_line_origin_x(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "代码 abc 代码\n";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建 Buffer");
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from("README.md"),
                FileDiskState::Historic,
            )),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    cx.run_until_parked();
    let snapshot = cx.read_entity(&language_buffer, |language_buffer, _| {
        language_buffer.text_snapshot()
    });
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(language_buffer, cx));
    cx.run_until_parked();
    let multi_snapshot =
        cx.update_entity(&multi_buffer, |multi_buffer, cx| multi_buffer.snapshot(cx));

    let ranges = vec![
        MultiBufferRange::new(MultiBufferOffset::new(0), MultiBufferOffset::new(6)).unwrap(),
        MultiBufferRange::new(MultiBufferOffset::new(11), MultiBufferOffset::new(17)).unwrap(),
    ];
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let map = new_display_map(cx, multi_snapshot.clone());
            let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
            let search_decorations =
                SearchDecorationSnapshot::for_test(&display, &ranges, 0);
            // 文本区起点 = 60px（真实编辑器带 gutter 时的典型偏移）。
            let text_origin_x = px(60.);
            let layout = layout_visible_lines(
                display,
                None,
                EditorPresentation::new(&snapshot.clone().into(), None),
                Some(&search_decorations),
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(
                            point(text_origin_x, px(0.)),
                            size(px(700.), px(80.)),
                        ),
                        text_clip_bounds: Bounds::new(
                            point(text_origin_x, px(0.)),
                            size(px(700.), px(80.)),
                        ),
                        gutter: None,
                    },
                    active_lines: &BTreeSet::new(),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::new(0),
                    scroll_offset: point(px(0.), px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );
            assert_eq!(layout.lines[0].row, DisplayRow::new(0));
            let line = &layout.lines[0];
            assert_eq!(line.backgrounds.highlights.len(), 2, "两个匹配都应进入独立高亮层");
            // 每个搜索高亮的片段像素区间必须与“行原点 + 字形偏移”一致。
            let fragments = layout_line_background_fragments(line, &[], rgba(0xff0000ff));
            assert_eq!(fragments.len(), line.backgrounds.highlights.len());
            for (fragment, (byte_range, _)) in fragments.iter().zip(&line.backgrounds.highlights) {
                let expected_start =
                    line.origin.x + line.line.x_for_index(byte_range.start);
                let expected_end = line.origin.x + line.line.x_for_index(byte_range.end);
                assert!(
                    (fragment.start_x - expected_start).abs() < px(1.)
                        && (fragment.end_x - expected_end).abs() < px(1.),
                    "搜索高亮片段必须与文本对齐：片段 {fragment:?}，期望 {expected_start:?}..{expected_end:?}"
                );
            }
        })
        .expect("测试窗口应保持可用");
}
