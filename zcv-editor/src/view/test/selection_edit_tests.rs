//! Editor 选区编辑行为测试。

use super::common::test_file;
use std::{path::PathBuf, sync::Arc};
use zcv_language::{LanguageBuffer, LanguageRegistry};

use gpui::{AppContext, Entity, TestAppContext};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset};
use zcv_text::{Buffer, BufferConfig};

use super::Editor;
use crate::selection::{Selection, SelectionSet};
use zcv_settings::{SettingsStore, UserSettings};

fn editor_with_text(
    cx: &mut TestAppContext,
    text: &str,
    selections: SelectionSet,
) -> (Entity<LanguageBuffer>, Entity<Editor>) {
    let buffer =
        Buffer::from_text(text.to_string(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let language_buffer =
        cx.new(move |cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
    let editor = cx.new({
        let language_buffer = language_buffer.clone();
        move |cx| {
            let mut editor = Editor::for_language_buffer(language_buffer, cx);
            editor.set_selections(selections, cx);
            editor
        }
    });
    (language_buffer, editor)
}

fn buffer_text(buffer: &Entity<LanguageBuffer>, cx: &TestAppContext) -> String {
    cx.read_entity(buffer, |language_buffer, _| {
        let snapshot = language_buffer.text_snapshot();
        snapshot
            .slice_byte_range(MultiBufferOffset::ZERO.into(), snapshot.len_bytes())
            .expect("完整测试范围应可读取")
            .as_str()
            .to_string()
    })
}

#[gpui::test]
fn indent_and_outdent_are_editor_owned_selection_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let selections = SelectionSet::new(vec![Selection::new(
        MultiBufferOffset::new(0),
        MultiBufferOffset::new(3),
    )]);
    let (buffer, editor) = editor_with_text(cx, "a\nb", selections);

    cx.update_entity(&editor, |editor, cx| editor.indent(cx));
    assert_eq!(buffer_text(&buffer, cx), "    a\n    b");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(4),
                MultiBufferOffset::new(11),
            )]),
            "多行缩进后应保持一个覆盖原内容的选区"
        );
    });

    cx.update_entity(&editor, |editor, cx| editor.outdent(cx));
    assert_eq!(buffer_text(&buffer, cx), "a\nb");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::ZERO,
                MultiBufferOffset::new(3)
            )]),
            "减少缩进后应恢复原选区"
        );
    });
}

#[gpui::test]
fn caret_indent_uses_display_map_tab_column(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (buffer, editor) =
        editor_with_text(cx, "\tx", SelectionSet::caret(MultiBufferOffset::new(1)));

    cx.update_entity(&editor, |editor, cx| editor.indent(cx));

    assert_eq!(buffer_text(&buffer, cx), "\t    x");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(5)
        );
    });
}

#[gpui::test]
fn editing_a_later_composite_excerpt_keeps_following_input_in_that_source(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = Buffer::from_text("first\n".to_string(), BufferConfig::default())
        .expect("应创建测试 Buffer");
    let second = Buffer::from_text("second\n".to_string(), BufferConfig::default())
        .expect("应创建测试 Buffer");
    let first = cx.new(|cx| {
        LanguageBuffer::new(
            first,
            Some(test_file(PathBuf::from("src/first.rs"))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let second = cx.new(|cx| {
        LanguageBuffer::new(
            second,
            Some(test_file(PathBuf::from("src/second.rs"))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(second.clone(), 0..1, cx)], cx);
    });
    let editor = cx.new({
        let combined = combined.clone();
        move |cx| Editor::for_multi_buffer(combined, cx)
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(6)), cx);
        editor.replace_text(None, "A", cx);
        editor.replace_text(None, "B", cx);
    });

    assert_eq!(buffer_text(&second, cx), "ABsecond\n");
}
