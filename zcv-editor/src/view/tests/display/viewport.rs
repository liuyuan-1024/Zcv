use std::{iter, path::PathBuf, sync::Arc};

use gpui::TestAppContext;

use zcv_language::LanguageRegistry;
use zcv_multi_buffer::MultiBufferOffset;
use zcv_settings::{SettingsStore, SoftWrapMode, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::super::{
    test_support::{buffer_text, inject_file_diff, test_buffer, test_file},
    *,
};
use crate::display_map::DisplayRow;

/// D-E：行宽缓存必须按显示版本失效；tab 宽度变化不推进文本版本，却改变实际行宽。
#[gpui::test]
fn longest_line_width_cache_invalidates_when_only_the_display_changes(cx: &mut TestAppContext) {
    let settings = UserSettings {
        soft_wrap: SoftWrapMode::None,
        ..UserSettings::default()
    };
    cx.set_global(SettingsStore::new(settings));
    let buffer = test_buffer(cx, "\tX\n");
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(buffer, cx));

    let measure = |cx: &mut gpui::VisualTestContext| {
        let row = cx.read_entity(&editor, |editor, cx| {
            editor.display_map.read(cx).longest_unwrapped_row()
        });
        cx.update(|window, cx| {
            let text_style = window.text_style();
            let font = text_style.font();
            let font_size = text_style.font_size.to_pixels(window.rem_size());
            editor.update(cx, |editor, cx| {
                editor.longest_line_width(row, font, font_size, window, cx)
            })
        })
    };

    let before = measure(cx);
    editor.update(cx, |editor, cx| {
        let (source, _) = editor.active_buffer(cx).unwrap();
        source.update(cx, |source, cx| {
            let tab = source.snapshot().settings.tab;
            source.set_tab_override(
                Some(zcv_settings::TabConfig {
                    tab_size: std::num::NonZeroUsize::new(8).unwrap(),
                    ..tab
                }),
                cx,
            );
        });
    });
    cx.run_until_parked();
    let after = measure(cx);
    assert_ne!(
        before, after,
        "仅显示版本变化（tab 宽度）也必须让行宽缓存失效"
    );
}

/// 普通文件不设置代码折叠；连续源事务、直接编辑和重载都必须提供同一帧的文本与显示坐标。
#[gpui::test]
fn plain_editor_batched_edits_and_reload_keep_display_aligned(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for with_diff in [false, true] {
        let initial = "fn main() {\n    let name = \"中文🙂\";\n}\n";
        let source = test_buffer(cx, initial);
        source.update(cx, |source, cx| {
            source.file_updated(test_file(PathBuf::from("src/main.rs")), cx);
        });
        let editor = cx.new(|cx| Editor::for_language_buffer(source.clone(), cx));
        if with_diff {
            inject_file_diff(&editor, &source, Arc::from(initial), cx);
        }
        cx.run_until_parked();

        let mut expected = initial.to_owned();
        let mut state = 0x9e37_79b9_u64;
        for round in 0..128 {
            cx.update(|cx| {
                for transaction in 0..3 {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    let boundaries: Vec<_> = expected
                        .char_indices()
                        .map(|(offset, _)| offset)
                        .chain(iter::once(expected.len()))
                        .collect();
                    let start_index = state as usize % boundaries.len();
                    let end_index = start_index
                        + state.rotate_left(17) as usize % (boundaries.len() - start_index);
                    let start = boundaries[start_index];
                    let end = boundaries[end_index];
                    let replacement = match (round + transaction) % 5 {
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
                    if transaction == 0 {
                        editor.update(cx, |editor, cx| {
                            editor.multi_buffer.update(cx, |buffer, cx| {
                                buffer
                                    .edit(vec![edit], TransactionMetadata::default(), cx)
                                    .expect("普通文件编辑应成功");
                            });
                        });
                    } else {
                        source.update(cx, |source, cx| {
                            source
                                .edit([edit], TransactionMetadata::default(), cx)
                                .expect("连续源事务应成功");
                        });
                    }
                    expected.replace_range(start..end, replacement);
                }
                if round % 7 == 0 {
                    expected = format!("// 重载 {round}\n{expected}尾🙂\n");
                    source.update(cx, |source, cx| {
                        source
                            .replace_text(expected.clone(), cx)
                            .expect("文件重载应成功");
                    });
                }
            });
            cx.run_until_parked();
            assert_eq!(buffer_text(&source, cx), expected);
            editor.update(cx, |editor, cx| {
                editor.advance_snapshots(cx);
                let display = editor.display_snapshot(cx);
                assert_eq!(
                    display.buffer_snapshot().text_bytes(),
                    expected.as_bytes(),
                    "第 {round} 轮文本必须一致，Git 装饰：{with_diff}"
                );
                let line_count = expected.bytes().filter(|byte| *byte == b'\n').count() + 1;
                assert_eq!(display.line_count(), line_count);
                let mut row = 0;
                for (offset, character) in expected.char_indices() {
                    assert_eq!(
                        display
                            .offset_to_display_point_with_bias(
                                MultiBufferOffset::new(offset),
                                crate::display_map::DisplayBias::Right,
                            )
                            .expect("字符边界应能映射到显示坐标")
                            .row()
                            .get(),
                        row
                    );
                    row += usize::from(character == '\n');
                }
                assert_eq!(
                    display
                        .offset_to_display_point_with_bias(
                            MultiBufferOffset::new(expected.len()),
                            crate::display_map::DisplayBias::Right,
                        )
                        .expect("文末应能映射到显示坐标")
                        .row()
                        .get(),
                    row
                );
            });
        }
    }
}

#[gpui::test]
fn long_line_highlight_query_is_clipped_to_render_budget(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 超长单行：高亮查询只覆盖可见前缀（渲染端同样只塑形前 MAX_RENDERED_LINE_LEN 字节）。
    let long = "let text = \"".to_owned() + &"a".repeat(8192) + "\";\n";
    let buffer = Buffer::from_text(long, BufferConfig::default()).expect("测试 Buffer 应能创建");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            crate::test_support::test_registry(),
            cx,
        )
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let source_ranges = snapshot.rows(DisplayRow::ZERO, 1).source_line_ranges();
        let spans = snapshot.highlighted_spans_for_source_ranges(source_ranges);
        let buffer = snapshot.buffer_snapshot();
        let second_line = buffer
            .line_start_byte(Line::new(1))
            .expect("第二行行首应存在");
        // 查询范围不超过渲染预算：spans 终点不超过第一行的前 MAX_RENDERED_LINE_LEN 字节。
        let covered = spans
            .iter()
            .map(|span| span.range.end)
            .max()
            .expect("可见前缀应有语法高亮");
        assert!(
            covered <= 1024 && covered < second_line.get(),
            "超长行高亮终点应在预算内，实际 {covered}（第二行行首 {}）",
            second_line.get()
        );
    });
}

#[gpui::test]
fn horizontal_windowing_clips_wide_rows_to_the_visible_window(cx: &mut TestAppContext) {
    let settings = UserSettings {
        soft_wrap: SoftWrapMode::None,
        ..UserSettings::default()
    };
    cx.set_global(SettingsStore::new(settings));
    // 未换行 + 超长行：非光标行只合成/塑形可见列窗口（±边距）内的文本，
    // 并回报窗口起点列供渲染端补偿行原点；光标行保持整行 shaping（autoscroll 依赖光标像素）。
    let long = "a".repeat(4096) + "tail";
    let buffer = Buffer::from_text(format!("{long}\n{long}\n"), BufferConfig::default())
        .expect("测试 Buffer 应能创建");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    let (windowed_len, window_start, full_len) = cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let row_metrics = |start: usize, window| {
            let mut chunks = snapshot.chunks(
                DisplayRow::new(start)..DisplayRow::new(start + 1),
                crate::display_map::HighlightStyles::default(),
                window,
            );
            let mut len = 0;
            let mut window_start = 0;
            chunks.for_each_row(|event| {
                if let crate::display_map::DisplayRowEvent::Text { row, chunks } = event {
                    window_start = row.window_start_column;
                    len += chunks.map(|chunk| chunk.text.len()).sum::<usize>();
                }
            });
            (len, window_start)
        };
        let (windowed_len, window_start) = row_metrics(0, Some((200usize, 500usize)));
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
