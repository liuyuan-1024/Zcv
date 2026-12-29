use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::SearchQuery;
use zcv_workspace::SearchableItem;

use super::test_support::{buffer_text, focus_editor, test_file, test_file_buffer};
use super::*;
use crate::display_map::DisplayBias;
use crate::selection::{Selection, SelectionSet};

fn editor_with_path<'a>(
    cx: &'a mut TestAppContext,
    path: &'static str,
    text: &str,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    let source = test_file_buffer(cx, path, text);
    let (editor, cx) = cx.add_window_view({
        let source = source.clone();
        move |_, cx| Editor::for_language_buffer(source, cx)
    });
    cx.run_until_parked();
    focus_editor(&editor, cx);
    (source, editor, cx)
}

fn caret(editor: &Entity<Editor>, cx: &mut VisualTestContext, at: usize) {
    editor.update(cx, |e, cx| {
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(at)), cx);
    });
}

fn head(editor: &Entity<Editor>, cx: &VisualTestContext) -> usize {
    cx.read_entity(editor, |e, cx| e.selections(cx).primary().head().get())
}

fn assert_primary_range(
    editor: &Entity<Editor>,
    cx: &VisualTestContext,
    start: usize,
    end: usize,
    msg: &str,
) {
    cx.read_entity(editor, |e, cx| {
        assert_eq!(
            e.selections(cx).primary().range(),
            MultiBufferRange::new(MultiBufferOffset::new(start), MultiBufferOffset::new(end))
                .unwrap(),
            "{msg}"
        );
    });
}

fn double_click(editor: &Entity<Editor>, cx: &mut VisualTestContext, at: usize) {
    editor.update(cx, |e, cx| {
        let point = e
            .display_snapshot(cx)
            .offset_to_display_point_with_bias(MultiBufferOffset::new(at), DisplayBias::Right)
            .unwrap();
        e.begin_selection(point, 2, false, cx);
    });
}

#[gpui::test]
fn word_movement_and_selection_across_scopes_unicode_and_language_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 代码、字符串、注释语境各自的词边界。
    let source = "const foo$bar = \"foo.bar\"; // foo-bar\n";
    let (_, editor, visual) = editor_with_path(cx, "main.js", source);
    for word in ["foo$bar", "foo.bar", "foo-bar"] {
        let start = source.find(word).unwrap();
        let end = start + word.len();
        caret(&editor, visual, start);
        visual.dispatch_action(MoveToNextWord);
        assert_eq!(head(&editor, visual), end, "{word}");
        visual.dispatch_action(MoveToPreviousWord);
        assert_eq!(head(&editor, visual), start, "{word}");
        visual.dispatch_action(SelectToNextWord);
        assert_primary_range(&editor, visual, start, end, word);
        double_click(&editor, visual, start + 4);
        assert_primary_range(&editor, visual, start, end, word);
        editor.update(visual, |e, _| e.end_selection());
    }

    // Unicode 字素簇与文档首尾边界。
    let source = "const x = \"e\u{301}.中\";\n";
    let (_, editor, visual) = editor_with_path(cx, "main.js", source);
    let start = source.find("e\u{301}.中").unwrap();
    let end = start + "e\u{301}.中".len();
    caret(&editor, visual, start);
    visual.dispatch_action(MoveToNextWord);
    assert_eq!(head(&editor, visual), end);
    double_click(&editor, visual, source.find('中').unwrap());
    assert_primary_range(&editor, visual, start, end, "unicode grapheme");
    editor.update(visual, |e, _| e.end_selection());
    caret(&editor, visual, 0);
    visual.dispatch_action(MoveToPreviousWord);
    assert_eq!(head(&editor, visual), 0);
    caret(&editor, visual, source.len());
    visual.dispatch_action(MoveToNextWord);
    assert_eq!(head(&editor, visual), source.len());

    // 行首与行尾词移动。
    let source = "foo$bar\nbaz";
    let (_, editor, visual) = editor_with_path(cx, "main.js", source);
    caret(&editor, visual, 8);
    visual.dispatch_action(MoveToNextWord);
    assert_eq!(head(&editor, visual), source.len());
    visual.dispatch_action(MoveToPreviousWord);
    assert_eq!(head(&editor, visual), 8);

    // 切换语言实时重算词策略（JS `$` 属于词字符，Rust 不属于）。
    let (buffer, editor, visual) = editor_with_path(cx, "main.js", "foo$bar");
    caret(&editor, visual, 0);
    visual.dispatch_action(MoveToNextWord);
    assert_eq!(head(&editor, visual), 7);
    buffer.update(visual, |b, cx| {
        b.file_updated(test_file("main.rs".into()), cx)
    });
    visual.run_until_parked();
    caret(&editor, visual, 0);
    visual.dispatch_action(MoveToNextWord);
    assert_eq!(head(&editor, visual), 3);
}

#[gpui::test]
fn word_deletion_undo_redo_and_read_only_guard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 带选区删词与 undo/redo 恢复文本及选区。
    let source = "const foo$bar = 1;";
    let (buffer, editor, visual) = editor_with_path(cx, "main.js", source);
    let start = source.find("foo$bar").unwrap();
    let end = start + "foo$bar".len();
    editor.update(visual, |e, cx| {
        e.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(start),
                MultiBufferOffset::new(end),
            )]),
            cx,
        );
    });
    visual.dispatch_action(DeleteToNextWordEnd);
    assert_eq!(buffer_text(&buffer, visual), "const  = 1;");
    assert_eq!(head(&editor, visual), start);
    editor.update(visual, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), source);
    assert_primary_range(&editor, visual, start, end, "undo restores selection");
    editor.update(visual, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&buffer, visual), "const  = 1;");
    assert_eq!(head(&editor, visual), start);

    // 前向/后向删词及文末 surrounding_word / 双击。
    let source = "const x = \"foo.bar\"; // foo-bar";
    let (buffer, editor, visual) = editor_with_path(cx, "main.js", source);
    let string_start = source.find("foo.bar").unwrap();
    caret(&editor, visual, string_start);
    visual.dispatch_action(DeleteToNextWordEnd);
    assert_eq!(buffer_text(&buffer, visual), "const x = \"\"; // foo-bar");
    assert_eq!(head(&editor, visual), string_start);
    editor.update(visual, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), source);
    assert_eq!(head(&editor, visual), string_start);

    let comment_end = source.len();
    let comment_word_start = source.find("foo-bar").unwrap();
    caret(&editor, visual, comment_end);
    visual.dispatch_action(DeleteToPreviousWordStart);
    assert_eq!(buffer_text(&buffer, visual), "const x = \"foo.bar\"; // ");
    assert_eq!(head(&editor, visual), comment_word_start);
    editor.update(visual, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), source);
    assert_eq!(head(&editor, visual), comment_end);
    visual.read_entity(&editor, |e, cx| {
        let snap = e.display_snapshot(cx);
        let buf = snap.buffer_snapshot();
        let (s, e) = buf
            .surrounding_word(
                buf.byte_to_char(MultiBufferOffset::new(comment_end))
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(buf.char_to_byte(s).unwrap().get(), comment_word_start);
        assert_eq!(buf.char_to_byte(e).unwrap().get(), comment_end);
    });
    double_click(&editor, visual, comment_end);
    assert_primary_range(
        &editor,
        visual,
        comment_word_start,
        comment_end,
        "comment end",
    );

    // 只读视图阻止删词并保持文本与光标。
    let source = "const x = \"foo.bar\";";
    let buffer = test_file_buffer(cx, "main.js", source);
    let combined = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    combined.update(cx, |mb, cx| {
        mb.set_excerpts_for_path(
            vec![ExcerptRange::new(
                buffer.clone(),
                MultiBufferRange::new(
                    MultiBufferOffset::ZERO,
                    MultiBufferOffset::new(source.len()),
                )
                .unwrap()
                .into(),
                Vec::new(),
            )],
            cx,
        );
    });
    let (editor, visual) = cx.add_window_view(move |_, cx| Editor::for_multi_buffer(combined, cx));
    visual.run_until_parked();
    focus_editor(&editor, visual);
    let start = source.find("foo.bar").unwrap();
    caret(&editor, visual, start);
    visual.dispatch_action(DeleteToNextWordEnd);
    assert_eq!(buffer_text(&buffer, visual), source);
    assert_eq!(head(&editor, visual), start);
}

#[gpui::test]
fn injected_language_word_scopes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // Markdown 代码块注入使用内层语言词边界。
    let source = "```javascript\nconst x = \"foo.bar\";\n```\n";
    let (_, editor, visual) = editor_with_path(cx, "README.md", source);
    let start = source.find("foo.bar").unwrap();
    let end = start + "foo.bar".len();
    caret(&editor, visual, start);
    visual.dispatch_action(MoveToNextWord);
    assert_eq!(head(&editor, visual), end);
    double_click(&editor, visual, start + 4);
    assert_primary_range(&editor, visual, start, end, "markdown js injection");

    // Markdown 嵌套 HTML `<script>` 使用内层字符串词边界并支持删词撤销。
    let source = "<script>const x = \"foo.bar\";</script>\n";
    let (buffer, editor, visual) = editor_with_path(cx, "README.md", source);
    let start = source.find("foo.bar").unwrap();
    let end = start + "foo.bar".len();
    caret(&editor, visual, start);
    visual.dispatch_action(MoveToNextWord);
    assert_eq!(head(&editor, visual), end);
    double_click(&editor, visual, start + 4);
    assert_primary_range(&editor, visual, start, end, "nested script");
    visual.dispatch_action(DeleteToNextWordEnd);
    assert_eq!(
        buffer_text(&buffer, visual),
        "<script>const x = \"\";</script>\n"
    );
    assert_eq!(head(&editor, visual), start);
    editor.update(visual, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), source);
    assert_primary_range(&editor, visual, start, end, "nested script undo");
}

#[gpui::test]
fn whole_word_search_and_composite_excerpt_boundaries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 无光标依赖的整词搜索使用宿主语言词规则。
    let source = "const x = \"foo.bar\";";
    let (_, editor, visual) = editor_with_path(cx, "main.js", source);
    visual.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.search(
                &SearchQuery {
                    query: "foo".into(),
                    whole_word: true,
                    ..Default::default()
                },
                window,
                cx,
            );
            assert_eq!(e.search_count(cx).0, 1);
            let pos = source.find("foo").unwrap();
            assert_eq!(
                e.search_highlights().unwrap().0,
                vec![
                    MultiBufferRange::new(
                        MultiBufferOffset::new(pos),
                        MultiBufferOffset::new(pos + 3),
                    )
                    .unwrap()
                ]
            );
        });
    });

    // 组合文档词移动在源片段边界处停住，不跨源推进。
    let first = test_file_buffer(cx, "a.js", "foo$bar");
    let second = test_file_buffer(cx, "b.rs", "baz");
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |mb, cx| {
        for (source, len) in [(first, 7), (second, 3)] {
            mb.set_excerpts_for_path(
                vec![ExcerptRange::new(
                    source,
                    MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(len))
                        .unwrap()
                        .into(),
                    Vec::new(),
                )],
                cx,
            );
        }
    });
    let (editor, visual) = cx.add_window_view(move |_, cx| Editor::for_multi_buffer(combined, cx));
    visual.run_until_parked();
    focus_editor(&editor, visual);
    visual.read_entity(&editor, |e, cx| {
        let snap = e.display_snapshot(cx);
        let buf = snap.buffer_snapshot();
        assert_eq!(String::from_utf8(buf.text_bytes()).unwrap(), "foo$bar\nbaz");
        assert_eq!(
            buf.input_scope_at(MultiBufferOffset::ZERO)
                .unwrap()
                .language_name(),
            "JavaScript"
        );
        let next = buf
            .movement_boundary(
                zcv_text::CharOffset::ZERO,
                zcv_text::MovementDirection::Next,
                zcv_text::MovementUnit::Word,
            )
            .unwrap();
        assert_eq!(buf.char_to_byte(next).unwrap().get(), 7);
    });
    caret(&editor, visual, 0);
    for expected in [7, 8, 11] {
        visual.dispatch_action(MoveToNextWord);
        assert_eq!(head(&editor, visual), expected);
    }
    double_click(&editor, visual, 9);
    assert_primary_range(&editor, visual, 8, 11, "second excerpt word");
}
