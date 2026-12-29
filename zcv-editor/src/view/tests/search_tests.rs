//! 文件内搜索：SearchableItem 实现（搜索/跳转/替换/编辑后自动重搜）。

use std::{iter, ops::Range, path::PathBuf, sync::Arc};

use gpui::{AppContext, Entity, Rgba, TestAppContext, VisualTestContext};
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, SearchQuery, TextRange};
use zcv_theme::color;
use zcv_workspace::{Direction, SearchableItem};

use super::{
    Editor,
    test_support::{test_buffer, test_file},
};
use crate::{
    display_map::{
        ChunkSource, ChunkText, DisplayRow, HighlightStyles, WrapChunks,
        test_support::{WrapRowKind, project_display_snapshot, projected_line_text},
    },
    selection::{Selection, SelectionSet},
    test_support::test_registry,
};

fn ensure_default_settings(cx: &mut TestAppContext) {
    if !cx.update(|cx| cx.has_global::<SettingsStore>()) {
        cx.set_global(SettingsStore::new(UserSettings::default()));
    }
}

fn editor_with_text<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    ensure_default_settings(cx);
    let buffer = test_buffer(cx, text);
    cx.add_window_view(move |_, cx| Editor::for_language_buffer(buffer, cx))
}

fn editor_text(editor: &Entity<Editor>, cx: &VisualTestContext) -> String {
    cx.read_entity(editor, |this, cx| {
        String::from_utf8(this.display_snapshot(cx).buffer_snapshot().text_bytes())
            .expect("完整测试 Buffer 应可读取")
    })
}

fn query(text: &str) -> SearchQuery {
    SearchQuery {
        query: text.to_string(),
        case_sensitive: false,
        whole_word: false,
        regex: false,
    }
}

/// 统计当前搜索命中在显示投影所有行上实际渲染出的背景 chunk 数量。
fn count_search_background_chunks(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    with_syntax: bool,
) -> (usize, usize) {
    cx.update(|_, cx| {
        let snapshot = editor.read(cx).text_snapshot(cx);
        let display = project_display_snapshot(cx, snapshot);
        let line_count = display.line_count();
        let search_highlights = editor.read(cx).search_highlights().unwrap();
        let colors = color::current(cx);
        let backgrounds: Vec<(Range<usize>, Rgba)> = search_highlights
            .0
            .iter()
            .enumerate()
            .map(|(index, m)| {
                (
                    m.start().get()..m.end().get(),
                    if index == search_highlights.1 {
                        colors.search_active_match_background
                    } else {
                        colors.search_match_background
                    },
                )
            })
            .collect();
        let mut cursor = display.rows(DisplayRow::new(0), line_count);
        let viewport: Vec<_> = iter::from_fn(|| cursor.next()).collect();
        let syntax_spans = if with_syntax {
            let source_ranges = display
                .rows(DisplayRow::new(0), line_count)
                .source_line_ranges();
            let spans = display.highlighted_spans_for_source_ranges(source_ranges);
            assert!(!spans.is_empty(), "带语法的搜索结果应保留语法高亮");
            spans
        } else {
            Arc::from([])
        };
        let highlight_styles = display.highlight_styles(cx);
        let mut with_bg = 0usize;
        for row in &viewport {
            let WrapRowKind::Text {
                byte_range,
                content_range,
                projected_line,
                ..
            } = row.text_kind().expect("显示行应为文本行");
            let text = projected_line_text(&display, *projected_line).expect("显示行文本应可解析");
            let tab_width = display.tab_width_at(row.index()).get();
            let rendered = WrapChunks::new(
                ChunkSource {
                    text: ChunkText::Borrowed(text.as_ref()),
                    projected_len: text.len(),
                    global_byte_start: content_range.start.get(),
                    segments: None,
                },
                tab_width,
                HighlightStyles {
                    spans: &syntax_spans,
                    styles: if with_syntax { &highlight_styles } else { &[] },
                    backgrounds: &backgrounds,
                    marked: &[],
                },
                byte_range.clone(),
                usize::MAX,
            );
            with_bg += rendered.filter(|c| c.background.is_some()).count();
        }
        (backgrounds.len(), with_bg)
    })
}

#[gpui::test]
fn search_options_and_clearing_behavior(cx: &mut TestAppContext) {
    // 基础匹配、空查询清空、clear_search 清空
    let (editor, cx) = editor_with_text(cx, "abc abc abc");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("abc"), window, cx);
            assert_eq!(editor.search_count(cx), (3, Some(0)));
            assert_eq!(
                editor.search_highlights().unwrap().0[0],
                MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(3)).unwrap()
            );
            editor.search(&query(""), window, cx);
            assert_eq!(editor.search_count(cx), (0, None));
            assert!(editor.search_highlights().is_none());

            editor.search(&query("abc"), window, cx);
            assert!(editor.search_highlights().is_some());
            editor.clear_search(window, cx);
            assert_eq!(editor.search_count(cx), (0, None));
            assert!(editor.search_highlights().is_none());
        });
    });

    // 大小写与整词选项
    let (editor, cx) = editor_with_text(cx, "Cat catalog cat");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("cat"), window, cx);
            assert_eq!(editor.search_count(cx), (3, Some(0)));
            let mut sensitive = query("cat");
            sensitive.case_sensitive = true;
            editor.search(&sensitive, window, cx);
            assert_eq!(editor.search_count(cx), (2, Some(0)));
            let mut whole_word = query("cat");
            whole_word.whole_word = true;
            editor.search(&whole_word, window, cx);
            assert_eq!(editor.search_count(cx), (2, Some(0)));
        });
    });

    // 正则匹配
    let (editor, cx) = editor_with_text(cx, "a1 b22 c333");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            let mut regex = query(r"\d+");
            regex.regex = true;
            editor.search(&regex, window, cx);
            assert_eq!(editor.search_count(cx), (3, Some(0)));
            assert_eq!(
                editor.search_highlights().unwrap().0[2],
                MultiBufferRange::new(MultiBufferOffset::new(8), MultiBufferOffset::new(11))
                    .unwrap()
            );
        });
    });
}

#[gpui::test]
fn external_search_ranges_append_without_resetting_active_match(cx: &mut TestAppContext) {
    ensure_default_settings(cx);
    let source = |path: &str, cx: &mut TestAppContext| {
        cx.new(|cx| {
            LanguageBuffer::new(
                Buffer::from_text("abc\n".into(), BufferConfig::default()).unwrap(),
                Some(test_file(path.into())),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    };
    let first = source("a.txt", cx);
    let second = source("b.txt", cx);
    let multi_buffer = cx.new(MultiBuffer::empty);
    let (editor, cx) = cx.add_window_view({
        let multi_buffer = multi_buffer.clone();
        move |_, cx| Editor::for_multi_buffer(multi_buffer, cx)
    });
    let source_range = TextRange::new(ByteOffset::ZERO, ByteOffset::new(4)).unwrap();
    let matched = TextRange::new(ByteOffset::ZERO, ByteOffset::new(3)).unwrap();
    let first_append = multi_buffer.update(cx, |buffer, cx| {
        buffer.append_excerpts_for_paths(
            vec![vec![ExcerptRange::new(first, source_range, vec![matched])]],
            cx,
        )
    });
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.append_search_ranges(query("abc"), first_append, cx);
            assert_eq!(editor.search_count(cx), (1, Some(0)));
            editor.activate_match_in_direction(Direction::Next, 1, window, cx);
        });
    });
    let second_append = multi_buffer.update(cx, |buffer, cx| {
        buffer.append_excerpts_for_paths(
            vec![vec![ExcerptRange::new(second, source_range, vec![matched])]],
            cx,
        )
    });
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.append_search_ranges(query("abc"), second_append, cx);
            assert_eq!(editor.search_count(cx), (2, Some(0)));
            let starts: Vec<_> = editor
                .search_highlights()
                .unwrap()
                .0
                .iter()
                .map(|range| range.start().get())
                .collect();
            assert_eq!(starts, vec![0, 5]);
        });
    });
}

#[gpui::test]
fn activate_match_wraps_and_respects_manual_cursor(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with_text(cx, "abc abc abc");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("abc"), window, cx);
            assert_eq!(editor.search_count(cx), (3, Some(0)));
            for (dir, expected) in [
                (Direction::Next, 1),
                (Direction::Next, 2),
                (Direction::Next, 0),
                (Direction::Prev, 2),
            ] {
                editor.activate_match_in_direction(dir, 1, window, cx);
                assert_eq!(editor.search_count(cx), (3, Some(expected)));
            }
            assert_eq!(
                editor.selections(cx).primary().range(),
                (MultiBufferOffset::new(8)..MultiBufferOffset::new(11)).into()
            );

            // 手动移动光标后按光标位置跳转
            editor.select_byte_range(7..7, cx);
            editor.activate_match_in_direction(Direction::Next, 1, window, cx);
            assert_eq!(editor.search_count(cx), (3, Some(2)));
            assert_eq!(
                editor.selections(cx).primary().range(),
                (MultiBufferOffset::new(8)..MultiBufferOffset::new(11)).into()
            );

            editor.select_byte_range(4..7, cx);
            editor.activate_match_in_direction(Direction::Prev, 1, window, cx);
            assert_eq!(editor.search_count(cx), (3, Some(0)));
            assert_eq!(
                editor.selections(cx).primary().range(),
                (MultiBufferOffset::ZERO..MultiBufferOffset::new(3)).into()
            );
        });
    });
}

#[gpui::test]
fn activate_match_handles_adjacent_and_zero_width_matches(cx: &mut TestAppContext) {
    for (text, pattern, regex) in [("abcabcabc", "abc", false), ("a\nb\nc", "(?m)$", true)] {
        let (editor, cx) = editor_with_text(cx, text);
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let mut q = query(pattern);
                q.regex = regex;
                editor.search(&q, window, cx);
                for (direction, count, expected_index) in [
                    (Direction::Next, 1, 1),
                    (Direction::Next, 1, 2),
                    (Direction::Prev, 1, 1),
                    (Direction::Prev, 1, 0),
                    (Direction::Prev, 1, 2),
                    (Direction::Prev, 2, 0),
                    (Direction::Next, 0, 0),
                ] {
                    editor.activate_match_in_direction(direction, count, window, cx);
                    assert_eq!(editor.search_count(cx), (3, Some(expected_index)));
                    assert_eq!(
                        editor.selections(cx).primary().range(),
                        editor.search_highlights().unwrap().0[expected_index]
                    );
                }
            });
        });
    }
}

#[gpui::test]
fn replace_current_and_replace_all_research_after_edit(cx: &mut TestAppContext) {
    // 替换当前：仅替换首个活动匹配并自动重搜
    let (editor, cx) = editor_with_text(cx, "abc abc abc");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("abc"), window, cx);
            assert!(editor.replace_current("X", window, cx));
        });
    });
    assert_eq!(editor_text(&editor, cx), "X abc abc");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.search_count(cx), (2, Some(0)));
    });

    // 全部替换：替换所有匹配并清空过时高亮
    let (editor, cx) = editor_with_text(cx, "abc abc abc");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("abc"), window, cx);
            assert_eq!(editor.replace_all("X", window, cx), 3);
        });
    });
    assert_eq!(editor_text(&editor, cx), "X X X");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.search_count(cx), (0, None));
        assert!(editor.search_highlights().is_none());
    });
}

#[gpui::test]
fn editing_undo_and_redo_recompute_matches(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with_text(cx, "foo bar foo");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("foo"), window, cx);
            assert_eq!(editor.search_count(cx), (2, Some(0)));
            editor.set_text("foo baz foo foo", cx);
        });
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.search_count(cx), (3, Some(0)));
    });

    let (editor, cx) = editor_with_text(cx, "foo");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("foo"), window, cx);
            assert_eq!(editor.search_count(cx), (1, Some(0)));
            editor.set_text("bar", cx);
        });
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.search_count(cx), (0, None));
    });
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.search_count(cx), (1, Some(0)));
    });
    cx.update_entity(&editor, |editor, cx| editor.redo(cx));
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.search_count(cx), (0, None));
    });
}

#[gpui::test]
fn replace_keeps_syntax_snapshot_in_sync(cx: &mut TestAppContext) {
    ensure_default_settings(cx);
    let buffer = Buffer::from_text(
        "fn main() {\n    let x = 1;\n}\n".to_owned(),
        BufferConfig::default(),
    )
    .expect("测试 Buffer 应能创建");
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    cx.run_until_parked();
    let (editor, cx) =
        cx.add_window_view(|_, cx| Editor::for_language_buffer(language_buffer.clone(), cx));
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("fn main"), window, cx);
            assert!(editor.replace_current("MAIN", window, cx));
        });
    });
    cx.run_until_parked();
    cx.read_entity(&language_buffer, |lb, _| {
        assert_eq!(
            lb.snapshot().syntax.version(),
            lb.version(),
            "替换后语法快照必须与文本版本同步"
        );
    });
}

#[gpui::test]
fn replace_capability_follows_editor_read_only_state(cx: &mut TestAppContext) {
    ensure_default_settings(cx);
    let source = test_buffer(cx, "只读内容\n");
    let combined = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx)
    });

    let (editable, cx) = editor_with_text(cx, "alpha");
    cx.read_entity(&editable, |editor, cx| {
        assert!(editor.supports_replace(cx));
    });
    let (read_only, cx) = cx.add_window_view(move |_, cx| Editor::for_multi_buffer(combined, cx));
    cx.read_entity(&read_only, |editor, cx| {
        assert!(editor.is_read_only(cx));
        assert!(!editor.supports_replace(cx));
    });
}

#[gpui::test]
fn search_backgrounds_render_for_single_line_multiline_and_syntax_markdown(
    cx: &mut TestAppContext,
) {
    // 单行多匹配
    let (editor, cx) = editor_with_text(cx, "abc abc abc");
    cx.update(|window, cx| editor.update(cx, |e, cx| e.search(&query("abc"), window, cx)));
    let (bg_count, with_bg) = count_search_background_chunks(&editor, cx, false);
    assert_eq!(bg_count, 3);
    assert!(with_bg >= 2);

    // 跨多行匹配
    let (editor, cx) = editor_with_text(cx, "abc\nxxx\nabc\nabc");
    cx.update(|window, cx| editor.update(cx, |e, cx| e.search(&query("abc"), window, cx)));
    let (_, with_bg) = count_search_background_chunks(&editor, cx, false);
    assert_eq!(with_bg, 3);

    // 带语法高亮的 Markdown：spans 与搜索背景共存
    let md = "# zcv editor\n\n- **zcv** search\n- `zcv` highlighting\n- [zcv](https://example.com/zcv)\n\n## zcv rendering\n\n> zcv backgrounds coexist with *zcv syntax spans*.\n\n```text\nzcv active\nzcv inactive\nzcv final\n```\n";
    let expected = md.matches("zcv").count();
    let buffer = Buffer::from_text(md.to_owned(), Default::default()).unwrap();
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("search_fixture.md"))),
            test_registry(),
            cx,
        )
    });
    cx.run_until_parked();
    let (editor, cx) =
        cx.add_window_view(move |_, cx| Editor::for_language_buffer(language_buffer, cx));
    cx.update(|window, cx| editor.update(cx, |e, cx| e.search(&query("zcv"), window, cx)));
    let (bg_count, with_bg) = count_search_background_chunks(&editor, cx, true);
    assert_eq!(bg_count, expected);
    assert_eq!(with_bg, expected);
}

#[gpui::test]
fn query_suggestion_seeds_search_from_single_and_composite_selections(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with_text(cx, "hello world");
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_selections(
                SelectionSet::new(vec![Selection::new(
                    MultiBufferOffset::new(6),
                    MultiBufferOffset::new(11),
                )]),
                cx,
            );
            assert_eq!(editor.query_suggestion(cx).as_deref(), Some("world"));
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(3)), cx);
            assert_eq!(editor.query_suggestion(cx), None);
        });
    });

    let first = test_buffer(cx, "alpha\n");
    first.update(cx, |b, cx| b.file_updated(test_file("a.rs".into()), cx));
    let second = test_buffer(cx, "beta\n");
    second.update(cx, |b, cx| b.file_updated(test_file("b.rs".into()), cx));
    let combined = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 0..1, cx)], cx);
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::for_multi_buffer(combined, cx));
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_selections(
                SelectionSet::new(vec![Selection::new(
                    MultiBufferOffset::new(6),
                    MultiBufferOffset::new(10),
                )]),
                cx,
            );
            assert_eq!(editor.query_suggestion(cx).as_deref(), Some("beta"));
        });
    });
}

#[gpui::test]
fn activating_a_match_after_an_external_edit_stays_in_bounds(cx: &mut TestAppContext) {
    ensure_default_settings(cx);
    let buffer = test_buffer(cx, "abc abc abc");
    let (first, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    let second = cx.new(move |cx| Editor::for_language_buffer(buffer, cx));
    cx.update(|window, cx| {
        first.update(cx, |editor, cx| {
            editor.search(&query("abc"), window, cx);
            editor.activate_match_in_direction(Direction::Next, 2, window, cx);
            assert_eq!(editor.search_count(cx), (3, Some(2)));
        });
    });
    second.update(cx, |editor, cx| editor.set_text("abc", cx));
    cx.update(|window, cx| {
        first.update(cx, |editor, cx| {
            editor.activate_match_in_direction(Direction::Next, 2, window, cx);
        });
    });
    cx.read_entity(&first, |editor, cx| {
        let len = editor.display_snapshot(cx).buffer_snapshot().len_bytes();
        assert!(editor.selections(cx).primary().head() <= len);
    });
}

#[gpui::test]
fn editing_external_search_results_keeps_them_external(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with_text(cx, "abc xyz abc");
    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.set_search_ranges(
                query("abc"),
                vec![
                    MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(3))
                        .unwrap(),
                    MultiBufferRange::new(MultiBufferOffset::new(8), MultiBufferOffset::new(11))
                        .unwrap(),
                ],
                cx,
            );
            assert!(editor.search_result_is_external());
        });
    });
    cx.update_entity(&editor, |editor, cx| editor.set_text("abc xyz abc abc", cx));
    cx.read_entity(&editor, |editor, _| {
        assert!(editor.search_result_is_external());
    });
}

#[gpui::test]
fn search_state_change_reaches_display_decorations_without_a_text_change(cx: &mut TestAppContext) {
    let (editor, cx) = editor_with_text(cx, "abc abc abc");
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.search(&query("abc"), window, cx);
            let search = editor.display_snapshot(cx).search_decorations().unwrap();
            assert_eq!(search.visible_ranges(0..11).count(), 3);
            assert!(search.is_active(0));

            editor.search(&query("abc abc abc"), window, cx);
            let search = editor.display_snapshot(cx).search_decorations().unwrap();
            assert_eq!(search.visible_ranges(0..11).count(), 1);

            editor.clear_search(window, cx);
            assert!(editor.display_snapshot(cx).search_decorations().is_none());
        });
    });
}
