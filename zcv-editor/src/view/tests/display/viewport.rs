use std::{iter, sync::Arc};

use gpui::TestAppContext;

use zcv_language::LanguageRegistry;
use zcv_multi_buffer::MultiBufferOffset;
use zcv_settings::{SettingsStore, SoftWrapMode, TabConfig, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::super::{
    test_support::{buffer_text, inject_file_diff, test_buffer, test_file, test_file_buffer},
    *,
};
use crate::display_map::{DisplayBias, DisplayRow, DisplayRowEvent, HighlightStyles};

/// 行宽缓存失效、超长行高亮预算裁剪与水平窗口化。
#[gpui::test]
fn display_width_cache_highlight_budget_and_horizontal_windowing(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings {
        soft_wrap: SoftWrapMode::None,
        ..UserSettings::default()
    }));

    // tab 宽度变化仅推进显示版本，仍必须让行宽缓存失效。
    let buffer = test_buffer(cx, "\tX\n");
    let (editor, visual) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(buffer, cx));
    let measure = |cx: &mut gpui::VisualTestContext| {
        let row = cx.read_entity(&editor, |e, cx| {
            e.display_map.read(cx).longest_unwrapped_row()
        });
        cx.update(|window, cx| {
            let style = window.text_style();
            let font = style.font();
            let font_size = style.font_size.to_pixels(window.rem_size());
            editor.update(cx, |e, cx| {
                e.longest_line_width(row, font, font_size, window, cx)
            })
        })
    };
    let before = measure(visual);
    editor.update(visual, |e, cx| {
        let (source, _) = e.active_buffer(cx).unwrap();
        source.update(cx, |s, cx| {
            let tab = s.snapshot().settings.tab;
            s.set_tab_override(
                Some(TabConfig {
                    tab_size: std::num::NonZeroUsize::new(8).unwrap(),
                    ..tab
                }),
                cx,
            );
        });
    });
    visual.run_until_parked();
    assert_ne!(
        before,
        measure(visual),
        "仅显示版本变化（tab 宽度）也必须让行宽缓存失效"
    );

    // 超长单行高亮查询裁剪在渲染预算（1024 字节）内。
    let long_rs = "let text = \"".to_owned() + &"a".repeat(8192) + "\";\n";
    let buffer = test_file_buffer(cx, "main.rs", long_rs);
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx));
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let snapshot = e.display_snapshot(cx);
        let spans = snapshot.highlighted_spans_for_source_ranges(
            snapshot.rows(DisplayRow::ZERO, 1).source_line_ranges(),
        );
        let second_line = snapshot
            .buffer_snapshot()
            .line_start_byte(Line::new(1))
            .unwrap();
        let covered = spans
            .iter()
            .map(|s| s.range.end)
            .max()
            .expect("可见前缀应有语法高亮");
        assert!(
            covered <= 1024 && covered < second_line.get(),
            "超长行高亮终点应在预算内，实际 {covered}（第二行行首 {}）",
            second_line.get()
        );
    });

    // 未换行 + 超长行：窗口化裁剪非光标行并回报窗口起点列，无窗口参数受 1024 上限约束。
    let long = "a".repeat(4096) + "tail";
    let raw = Buffer::from_text(format!("{long}\n{long}\n"), BufferConfig::default()).unwrap();
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw,
            Some(test_file("main.rs".into())),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let (editor, visual) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(buffer, cx));
    visual.run_until_parked();
    let (windowed_len, window_start, full_len) = visual.read_entity(&editor, |e, cx| {
        let snapshot = e.display_snapshot(cx);
        let row_metrics = |start: usize, window| {
            let (mut len, mut win_start) = (0, 0);
            snapshot
                .chunks(
                    DisplayRow::new(start)..DisplayRow::new(start + 1),
                    HighlightStyles::default(),
                    window,
                )
                .for_each_row(|event| {
                    if let DisplayRowEvent::Text { row, chunks } = event {
                        win_start = row.window_start_column;
                        len += chunks.map(|c| c.text.len()).sum::<usize>();
                    }
                });
            (len, win_start)
        };
        let (windowed_len, window_start) = row_metrics(0, Some((200, 500)));
        let (full_len, _) = row_metrics(1, None);
        (windowed_len, window_start, full_len)
    });
    assert!(
        windowed_len < 4096,
        "非光标超长行应被窗口化裁剪，实际 {windowed_len}"
    );
    assert_eq!(window_start, 200, "窗口化行应回报窗口起点列");
    assert_eq!(
        full_len, 1024,
        "无窗口参数时整行 shaping 受 1024 上限约束，实际 {full_len}"
    );
}

/// 连续源事务、直接编辑和重载都必须保持文本与显示坐标严格对齐。
#[gpui::test]
fn plain_editor_batched_edits_and_reload_keep_display_aligned(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for with_diff in [false, true] {
        let initial = "fn main() {\n    let name = \"中文🙂\";\n}\n";
        let source = test_file_buffer(cx, "src/main.rs", initial);
        let editor = cx.new(|cx| Editor::for_language_buffer(source.clone(), cx));
        if with_diff {
            inject_file_diff(&editor, &source, Arc::from(initial), cx);
        }
        cx.run_until_parked();

        let mut expected = initial.to_owned();
        let mut state = 0x9e37_79b9_u64;
        for round in 0..128 {
            cx.update(|cx| {
                for tx in 0..3 {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    let boundaries: Vec<_> = expected
                        .char_indices()
                        .map(|(o, _)| o)
                        .chain(iter::once(expected.len()))
                        .collect();
                    let si = state as usize % boundaries.len();
                    let ei = si + state.rotate_left(17) as usize % (boundaries.len() - si);
                    let (start, end) = (boundaries[si], boundaries[ei]);
                    let replacement = match (round + tx) % 5 {
                        0 => "",
                        1 => "a",
                        2 => "中🙂",
                        3 => "\n\tline\n",
                        _ => "fn next() {}\n",
                    };
                    let edit = Edit::replace(
                        TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap(),
                        replacement,
                    );
                    if tx == 0 {
                        editor.update(cx, |e, cx| {
                            e.multi_buffer.update(cx, |mb, cx| {
                                mb.edit(vec![edit], TransactionMetadata::default(), cx)
                                    .unwrap();
                            });
                        });
                    } else {
                        source.update(cx, |s, cx| {
                            s.edit([edit], TransactionMetadata::default(), cx).unwrap();
                        });
                    }
                    expected.replace_range(start..end, replacement);
                }
                if round % 7 == 0 {
                    expected = format!("// 重载 {round}\n{expected}尾🙂\n");
                    source.update(cx, |s, cx| s.replace_text(expected.clone(), cx).unwrap());
                }
            });
            cx.run_until_parked();
            assert_eq!(buffer_text(&source, cx), expected);
            editor.update(cx, |e, cx| {
                e.advance_snapshots(cx);
                let display = e.display_snapshot(cx);
                assert_eq!(
                    display.buffer_snapshot().text_bytes(),
                    expected.as_bytes(),
                    "第 {round} 轮文本必须一致，Git 装饰：{with_diff}"
                );
                assert_eq!(
                    display.line_count(),
                    expected.bytes().filter(|b| *b == b'\n').count() + 1
                );
                let mut row = 0;
                for (offset, ch) in expected.char_indices() {
                    assert_eq!(
                        display
                            .offset_to_display_point_with_bias(
                                MultiBufferOffset::new(offset),
                                DisplayBias::Right
                            )
                            .unwrap()
                            .row()
                            .get(),
                        row
                    );
                    row += usize::from(ch == '\n');
                }
                assert_eq!(
                    display
                        .offset_to_display_point_with_bias(
                            MultiBufferOffset::new(expected.len()),
                            DisplayBias::Right
                        )
                        .unwrap()
                        .row()
                        .get(),
                    row
                );
            });
        }
    }
}
