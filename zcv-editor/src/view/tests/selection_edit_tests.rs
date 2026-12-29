//! Editor 选区编辑行为测试。

use std::{num::NonZeroUsize, path::PathBuf, sync::Arc};

use gpui::{AppContext, Entity, TestAppContext};
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset};
use zcv_settings::{SettingsStore, TabConfig, UserSettings};
use zcv_text::{Buffer, BufferConfig};

use super::Editor;
use super::test_support::{buffer_text, test_file};
use crate::display_map::DisplayBias;
use crate::selection::{Selection, SelectionSet};

fn plain_buffer(cx: &mut TestAppContext, path: Option<&str>, text: &str) -> Entity<LanguageBuffer> {
    let buffer = Buffer::from_text(text.to_owned(), BufferConfig::default()).unwrap();
    let file = path.map(|p| test_file(PathBuf::from(p)));
    cx.new(move |cx| LanguageBuffer::new(buffer, file, Arc::new(LanguageRegistry::new()), cx))
}

fn editor_with_text(
    cx: &mut TestAppContext,
    text: &str,
    selections: SelectionSet,
) -> (Entity<LanguageBuffer>, Entity<Editor>) {
    let buffer = plain_buffer(cx, None, text);
    let editor = cx.new({
        let buffer = buffer.clone();
        move |cx| {
            let mut e = Editor::for_language_buffer(buffer, cx);
            e.set_selections(selections, cx);
            e
        }
    });
    (buffer, editor)
}

fn tab_config(tab_size: usize, insert_spaces: bool) -> TabConfig {
    TabConfig {
        tab_size: NonZeroUsize::new(tab_size).unwrap(),
        insert_spaces,
    }
}

fn display_col(editor: &Editor, cx: &gpui::App, offset: MultiBufferOffset) -> usize {
    editor
        .display_snapshot(cx)
        .offset_to_display_point_with_bias(offset, DisplayBias::Right)
        .unwrap()
        .column()
        .get()
}

#[gpui::test]
fn indent_outdent_and_tab_override_in_single_document(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 多行选区缩进/反缩进保持选区覆盖原内容。
    let selections = SelectionSet::new(vec![Selection::new(
        MultiBufferOffset::ZERO,
        MultiBufferOffset::new(3),
    )]);
    let (buffer, editor) = editor_with_text(cx, "a\nb", selections.clone());
    cx.update_entity(&editor, |e, cx| e.indent(cx));
    assert_eq!(buffer_text(&buffer, cx), "    a\n    b");
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        SelectionSet::new(vec![Selection::new(
            MultiBufferOffset::new(4),
            MultiBufferOffset::new(11),
        )])
    );
    cx.update_entity(&editor, |e, cx| e.outdent(cx));
    assert_eq!(buffer_text(&buffer, cx), "a\nb");
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        selections
    );

    // 单光标缩进使用显示映射 tab 列宽。
    let (buffer, editor) =
        editor_with_text(cx, "\tx", SelectionSet::caret(MultiBufferOffset::new(1)));
    cx.update_entity(&editor, |e, cx| e.indent(cx));
    assert_eq!(buffer_text(&buffer, cx), "\t    x");
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx).primary().head()),
        MultiBufferOffset::new(5)
    );

    // 文档级 tab 覆盖同步到共享同一源的多个编辑器视图，并控制输入空格/制表符。
    let (source, editor) =
        editor_with_text(cx, "\tx\n", SelectionSet::caret(MultiBufferOffset::new(1)));
    let second = cx.new(|cx| Editor::for_language_buffer(source.clone(), cx));
    source.update(cx, |s, cx| {
        s.set_tab_override(Some(tab_config(2, true)), cx)
    });
    cx.run_until_parked();
    for view in [&editor, &second] {
        view.read_with(cx, |e, cx| {
            assert_eq!(display_col(e, cx, MultiBufferOffset::new(1)), 2);
        });
    }
    editor.update(cx, |e, cx| e.indent(cx));
    assert_eq!(buffer_text(&source, cx), "\t  x\n");
    editor.update(cx, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&source, cx), "\tx\n");
    source.update(cx, |s, cx| {
        s.set_tab_override(Some(tab_config(2, false)), cx)
    });
    cx.run_until_parked();
    editor.update(cx, |e, cx| e.indent(cx));
    assert_eq!(buffer_text(&source, cx), "\t\tx\n");
}

#[gpui::test]
fn composite_excerpt_editing_and_indent_override(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 连续编辑后续 excerpt 保持落在同一源文档。
    let first = plain_buffer(cx, Some("src/first.rs"), "first\n");
    let second = plain_buffer(cx, Some("src/second.rs"), "second\n");
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |mb, cx| {
        mb.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
        mb.set_excerpts_for_path(vec![ExcerptRange::line_range(second.clone(), 0..1, cx)], cx);
    });
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));
    cx.update_entity(&editor, |e, cx| {
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(6)), cx);
        e.replace_text(None, "A", cx);
        e.replace_text(None, "B", cx);
    });
    assert_eq!(buffer_text(&second, cx), "ABsecond\n");

    // 组合视图中各源文档的 tab 覆盖独立作用于显示与输入。
    let first = plain_buffer(cx, Some("a.txt"), "\tx\n");
    let second = plain_buffer(cx, Some("b.txt"), "\ty\n");
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |mb, cx| {
        mb.set_excerpts_for_path(vec![ExcerptRange::line_range(first.clone(), 0..1, cx)], cx);
        mb.set_excerpts_for_path(vec![ExcerptRange::line_range(second.clone(), 0..1, cx)], cx);
    });
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));
    second.update(cx, |s, cx| {
        s.set_tab_override(Some(tab_config(2, true)), cx)
    });
    cx.run_until_parked();
    editor.update(cx, |e, cx| {
        let range = e
            .display_snapshot(cx)
            .buffer_snapshot()
            .buffer_range(second.read(cx).buffer_id())
            .unwrap();
        let after_tab = MultiBufferOffset::new(range.start().get() + 1);
        assert_eq!(display_col(e, cx, MultiBufferOffset::new(1)), 4);
        assert_eq!(display_col(e, cx, after_tab), 2);
        e.set_selections(SelectionSet::caret(after_tab), cx);
        assert_eq!(e.active_buffer(cx).unwrap().0, second);
        e.indent(cx);
    });
    assert_eq!(buffer_text(&first, cx), "\tx\n");
    assert_eq!(buffer_text(&second, cx), "\t  y\n");
}
