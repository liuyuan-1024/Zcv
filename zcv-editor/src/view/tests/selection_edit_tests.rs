//! Editor 选区编辑行为测试。

use super::test_support::{buffer_text, test_file};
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

#[gpui::test]
fn document_indent_override_updates_input_and_both_shared_editor_views(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (source, editor) =
        editor_with_text(cx, "\tx\n", SelectionSet::caret(MultiBufferOffset::new(1)));
    let second = cx.new(|cx| Editor::for_language_buffer(source.clone(), cx));
    source.update(cx, |source, cx| {
        source.set_tab_override(
            Some(zcv_settings::TabConfig {
                tab_size: std::num::NonZeroUsize::new(2).unwrap(),
                insert_spaces: true,
            }),
            cx,
        )
    });
    cx.run_until_parked();
    for editor in [&editor, &second] {
        editor.read_with(cx, |editor, cx| {
            let display = editor.display_snapshot(cx);
            let point = display
                .offset_to_display_point_with_bias(
                    MultiBufferOffset::new(1),
                    crate::display_map::DisplayBias::Right,
                )
                .unwrap();
            assert_eq!(point.column().get(), 2);
        });
    }
    editor.update(cx, |editor, cx| editor.indent(cx));
    assert_eq!(buffer_text(&source, cx), "\t  x\n");
    editor.update(cx, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&source, cx), "\tx\n");
    source.update(cx, |source, cx| {
        source.set_tab_override(
            Some(zcv_settings::TabConfig {
                tab_size: std::num::NonZeroUsize::new(2).unwrap(),
                insert_spaces: false,
            }),
            cx,
        )
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| editor.indent(cx));
    assert_eq!(buffer_text(&source, cx), "\t\tx\n");
}

#[gpui::test]
fn composite_indent_override_uses_the_selected_source_for_display_and_input(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (first, _) = editor_with_text(cx, "\tx\n", SelectionSet::caret(MultiBufferOffset::ZERO));
    let (second, _) = editor_with_text(cx, "\ty\n", SelectionSet::caret(MultiBufferOffset::ZERO));
    // 组合视图按路径组织源；为匿名测试文档安装正式文件身份。
    first.update(cx, |source, cx| {
        source.file_updated(test_file(PathBuf::from("a.txt")), cx)
    });
    second.update(cx, |source, cx| {
        source.file_updated(test_file(PathBuf::from("b.txt")), cx)
    });
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |multi, cx| {
        multi.set_excerpts_for_path(vec![ExcerptRange::line_range(first.clone(), 0..1, cx)], cx);
        multi.set_excerpts_for_path(vec![ExcerptRange::line_range(second.clone(), 0..1, cx)], cx);
    });
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    second.update(cx, |source, cx| {
        source.set_tab_override(
            Some(zcv_settings::TabConfig {
                tab_size: std::num::NonZeroUsize::new(2).unwrap(),
                insert_spaces: true,
            }),
            cx,
        )
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        let display = editor.display_snapshot(cx);
        let source_range = display
            .buffer_snapshot()
            .buffer_range(second.read(cx).buffer_id())
            .unwrap();
        let after_tab = MultiBufferOffset::new(source_range.start().get() + 1);
        assert_eq!(
            display
                .offset_to_display_point_with_bias(
                    MultiBufferOffset::new(1),
                    crate::display_map::DisplayBias::Right
                )
                .unwrap()
                .column()
                .get(),
            4
        );
        assert_eq!(
            display
                .offset_to_display_point_with_bias(
                    after_tab,
                    crate::display_map::DisplayBias::Right
                )
                .unwrap()
                .column()
                .get(),
            2
        );
        editor.set_selections(SelectionSet::caret(after_tab), cx);
        assert_eq!(editor.active_buffer(cx).unwrap().0, second);
        editor.indent(cx);
    });
    assert_eq!(buffer_text(&first, cx), "\tx\n");
    assert_eq!(buffer_text(&second, cx), "\t  y\n");
}
