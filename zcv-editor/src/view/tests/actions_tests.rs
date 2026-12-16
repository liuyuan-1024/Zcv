use zcv_language::LanguageRegistry;
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};

use gpui::{Modifiers, TestAppContext, point, px, size};
use zcv_actions::{Backspace, Delete};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Edit, TransactionId, TransactionMetadata};

use super::test_support::{buffer_text, focus_editor, inject_file_diff, test_buffer, test_file};
use super::*;
use crate::{
    display_map::{DisplayPoint, DisplayRow},
    scroll::ScrollViewport,
    selection::{Selection, SelectionSet},
};
use std::sync::Arc;

#[gpui::test]
fn editors_share_buffer_but_keep_view_state_independent(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abc");
    let first = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    let second = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));

    cx.update_entity(&first, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(1)), cx);
        let display = editor.display_snapshot(cx);
        editor.scroll_manager.update_viewport(
            ScrollViewport::new(1, px(100.0), px(40.0), px(200.0), px(20.0), px(0.0)),
            &display,
        );
        editor
            .scroll_manager
            .scroll_by(point(px(-4.0), px(0.0)), &display);
        editor.selection_history.insert_transaction(
            TransactionId::new(1),
            SelectionSet::caret(MultiBufferOffset::ZERO).anchored(display.buffer_snapshot()),
            16,
        );
        let redo =
            SelectionSet::caret(MultiBufferOffset::new(1)).anchored(display.buffer_snapshot());
        editor
            .selection_history
            .transaction_mut(TransactionId::new(1))
            .expect("插入后应存在")
            .set_redo(redo);
        // 编辑经组合文档写回共享工作区源，另一个 Editor 经源订阅链同步。
        editor.multi_buffer().update(cx, |multi_buffer, cx| {
            multi_buffer
                .edit(
                    vec![Edit::insert(MultiBufferOffset::new(3).into(), "d").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .expect("共享工作区源编辑应成功");
        });
    });
    cx.run_until_parked();

    cx.read_entity(&second, |editor, cx| {
        assert_eq!(editor.mode, EditorMode::Full);
        // 新架构下两个 Editor 各自持有独立组合文档，共享的是工作区源 LanguageBuffer。
        assert_eq!(
            editor.multi_buffer().read(cx).singleton_source(),
            Some(buffer.clone())
        );
        assert_eq!(
            editor.render_snapshot(cx).len_bytes(),
            MultiBufferOffset::new(4)
        );
        assert_eq!(
            editor.render_snapshot(cx).len_bytes(),
            MultiBufferOffset::new(4)
        );
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::ZERO)
        );
        assert_eq!(editor.scroll_manager.anchor(), DisplayPoint::ZERO);
        assert_eq!(editor.scroll_manager.offset(), point(px(0.0), px(0.0)));
        assert!(
            editor
                .selection_history
                .transaction(TransactionId::new(1))
                .is_none()
        );
    });

    cx.read_entity(&first, |editor, cx| {
        assert_eq!(editor.scroll_manager.offset().x, px(4.0));
        let snapshot = editor.display_snapshot(cx).buffer_snapshot().clone();
        let history = editor
            .selection_history
            .transaction(TransactionId::new(1))
            .expect("第一个 Editor 应保存自己的选区历史");
        assert_eq!(
            history
                .undo()
                .resolve(&snapshot)
                .expect("undo 选区应可解析"),
            SelectionSet::caret(MultiBufferOffset::ZERO)
        );
        assert_eq!(
            history.resolve_redo(&snapshot).expect("redo 选区应能解析"),
            Some(SelectionSet::caret(MultiBufferOffset::new(1)))
        );
    });
}

#[gpui::test]
fn editors_sharing_a_singleton_source_also_share_text_history(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abc");
    let first = cx.new({
        let buffer = buffer.clone();
        move |cx| Editor::for_language_buffer(buffer, cx)
    });
    let second = cx.new({
        let buffer = buffer.clone();
        move |cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.update_entity(&first, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(3)), cx);
        editor.replace_text(None, "d", cx);
    });
    cx.run_until_parked();
    assert_eq!(buffer_text(&buffer, cx), "abcd");

    cx.update_entity(&second, |editor, cx| editor.undo(cx));
    cx.run_until_parked();
    assert_eq!(buffer_text(&buffer, cx), "abc");

    cx.update_entity(&second, |editor, cx| editor.redo(cx));
    cx.run_until_parked();
    assert_eq!(buffer_text(&buffer, cx), "abcd");
}

#[gpui::test]
fn consecutive_text_input_is_one_undo_and_redo_step(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "");
    let editor = cx.new({
        let buffer = buffer.clone();
        move |cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.replace_text(None, "a", cx);
        editor.replace_text(None, "b", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "ab");

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::ZERO)
        );
    });

    cx.update_entity(&editor, |editor, cx| editor.redo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::new(2))
        );
    });
}

#[gpui::test]
fn changing_selection_breaks_text_input_undo_group(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "");
    let editor = cx.new({
        let buffer = buffer.clone();
        move |cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.replace_text(None, "a", cx);
        editor.replace_text(None, "b", cx);
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(1)), cx);
        editor.replace_text(None, "X", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "aXb");

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "");
}

#[gpui::test]
fn typing_after_replacing_a_selection_stays_in_one_undo_group(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "old");
    let editor = cx.new({
        let buffer = buffer.clone();
        move |cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::ZERO,
                MultiBufferOffset::new(3),
            )]),
            cx,
        );
        editor.replace_text(None, "a", cx);
        editor.replace_text(None, "b", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "ab");

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "old");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().range(),
            MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(3)).unwrap()
        );
    });
}

#[gpui::test]
fn paste_stays_separate_from_text_input_undo_groups(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "");
    let editor = cx.new({
        let buffer = buffer.clone();
        move |cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.replace_text(None, "a", cx);
        editor.replace_pasted_text("P", cx);
        editor.replace_text(None, "b", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "aPb");

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "aP");
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "a");
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "");
}

#[gpui::test]
fn consecutive_backspaces_are_one_undo_and_redo_step(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abcd");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| {
            let mut editor = Editor::for_language_buffer(buffer, cx);
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(4)), cx);
            editor
        }
    });

    cx.update(|window, app| {
        editor.update(app, |editor, cx| {
            editor.handle_backspace(&Backspace, window, cx);
            editor.handle_backspace(&Backspace, window, cx);
        });
    });
    assert_eq!(buffer_text(&buffer, cx), "ab");

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "abcd");
    cx.update_entity(&editor, |editor, cx| editor.redo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");

    cx.update(|window, app| {
        editor.update(app, |editor, cx| {
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::ZERO), cx);
            editor.handle_delete(&Delete, window, cx);
            editor.handle_delete(&Delete, window, cx);
        });
    });
    assert_eq!(buffer_text(&buffer, cx), "");
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.update_entity(&editor, |editor, cx| editor.redo(cx));
    assert_eq!(buffer_text(&buffer, cx), "");
}

#[gpui::test]
fn multibuffer_editor_edits_the_underlying_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "abc\n");
    cx.update_entity(&source, |buffer, cx| {
        buffer.file_updated(test_file(std::path::PathBuf::from("src/a.rs")), cx)
    });
    let source_multi = source.clone();
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(
                source_multi,
                MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(4))
                    .unwrap()
                    .into(),
                Vec::new(),
            )],
            cx,
        )
    });
    let editor = cx.new({
        let combined = combined.clone();
        move |cx| Editor::for_multi_buffer(combined, cx)
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(3)), cx);
        editor.replace_text(None, "X", cx);
    });

    assert_eq!(buffer_text(&source, cx), "abcX\n");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "abcX\n");
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(4)
        );
    });
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&source, cx), "abc\n");
    cx.update_entity(&editor, |editor, cx| editor.redo(cx));
    assert_eq!(buffer_text(&source, cx), "abcX\n");
}

#[gpui::test]
fn navigate_to_line_column_uses_unicode_logical_columns(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a你😀\nsecond");
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer, cx));

    editor.update(cx, |editor, cx| {
        assert!(<Editor as zcv_workspace::Item>::can_navigate_to_line_column(editor, cx));
        assert!(editor.navigate_to_line_column(0, 2, cx));
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(4)
        );
        assert!(editor.navigate_to_line_column(1, 3, cx));
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(12)
        );
        assert!(<Editor as zcv_workspace::Item>::can_navigate_to_line_column(editor, cx));
        assert!(editor.navigate_to_line_column(99, 0, cx));
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(9)
        );
        assert!(editor.navigate_to_line_column(0, 99, cx));
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(8)
        );
        assert!(editor.navigate_to_line_column(99, 99, cx));
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(15)
        );
    });
}

#[gpui::test]
fn navigate_to_line_column_clamps_empty_document(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "");
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer, cx));
    editor.update(cx, |editor, cx| {
        assert!(<Editor as zcv_workspace::Item>::can_navigate_to_line_column(editor, cx));
        assert!(editor.navigate_to_line_column(999, 999, cx));
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::ZERO
        );
    });
}

#[gpui::test]
fn breadcrumb_symbols_follow_cursor_and_navigate_after_unicode_edit(cx: &mut TestAppContext) {
    use zcv_workspace::Item;

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = "struct 数据 { value: i32 }\nfn 外层() {\n    fn 内层() { let value = 1; }\n}\n\n";
    let raw = Buffer::from_text(source.to_owned(), BufferConfig::default()).unwrap();
    let language_buffer = cx.new(move |cx| {
        LanguageBuffer::new(
            raw,
            Some(test_file(PathBuf::from("main.rs"))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let editor = cx.new(|cx| Editor::for_language_buffer(language_buffer, cx));
    cx.run_until_parked();

    let inner = editor.update(cx, |editor, cx| {
        editor.select_byte_range(
            source.find("let value").unwrap()..source.find("let value").unwrap(),
            cx,
        );
        let symbols = editor.breadcrumb_symbols(cx);
        assert_eq!(
            symbols
                .iter()
                .map(|symbol| symbol.name.as_ref())
                .collect::<Vec<_>>(),
            ["外层", "内层"]
        );
        symbols[1].clone()
    });
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(0..0, cx);
        editor.replace_text(None, "// 中文前缀\n", cx);
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        assert!(editor.navigate_to_anchor_range(inner.range.clone(), cx));
        let selected = editor.selections(cx).primary().range();
        let start = source.find("内层").unwrap() + "// 中文前缀\n".len();
        assert_eq!(
            selected.start().get()..selected.end().get(),
            start..start + "内层".len()
        );
        let symbols = editor.breadcrumb_symbols(cx);
        assert_eq!(symbols.last().unwrap().name.as_ref(), "内层");

        let structure = "// 中文前缀\n".len() + source.find("{ value").unwrap() + 1;
        editor.select_byte_range(structure..structure, cx);
        assert_eq!(
            editor
                .breadcrumb_symbols(cx)
                .iter()
                .map(|symbol| symbol.name.as_ref())
                .collect::<Vec<_>>(),
            ["数据"]
        );

        let end = editor.render_snapshot(cx).len_bytes().get();
        editor.select_byte_range(end..end, cx);
        assert!(
            editor.breadcrumb_symbols(cx).is_empty(),
            "符号外不保留旧符号"
        );
        let body = source.find("let value").unwrap() + "// 中文前缀\n".len();
        editor.select_byte_range(body..body, cx);
    });

    let project =
        cx.new(|cx| zcv_project::Project::new(vec![], Arc::new(LanguageRegistry::new()), cx));
    let (breadcrumbs, visual) =
        cx.add_window_view(|_, cx| zcv_workspace::Breadcrumbs::new(project, cx));
    breadcrumbs.update_in(visual, |view, window, cx| {
        zcv_workspace::PaneToolbarItemView::set_active_pane_item(view, Some(&editor), window, cx);
    });
    visual.run_until_parked();
    let bounds = visual.debug_bounds("breadcrumb-symbol-0").unwrap();
    visual.simulate_mouse_down(
        bounds.center(),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    visual.simulate_mouse_up(
        bounds.center(),
        gpui::MouseButton::Left,
        Modifiers::default(),
    );
    visual.run_until_parked();
    editor.read_with(visual, |editor, cx| {
        let selected = editor.selections(cx).primary().range();
        let start = source.find("外层").unwrap() + "// 中文前缀\n".len();
        assert_eq!(
            selected.start().get()..selected.end().get(),
            start..start + "外层".len()
        );
    });
}

#[gpui::test]
fn outline_entries_filter_and_navigate_using_current_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = "struct 数据 {\n    value: i32,\n}\nfn build() {}\n";
    let raw_buffer = Buffer::from_text(source.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("main.rs"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let editor = cx.new({
        let language_buffer = language_buffer.clone();
        move |cx| Editor::for_language_buffer(language_buffer, cx)
    });
    cx.run_until_parked();

    let build = cx.read_entity(&editor, |editor, cx| {
        let entries = editor.outline_source(cx).entries();
        assert!(entries.iter().any(|entry| entry.item.name == "数据"));
        entries
            .into_iter()
            .map(|entry| entry.item)
            .find(|item| item.name == "build")
            .expect("函数应出现在当前文件大纲中")
    });
    cx.update_entity(&editor, |editor, cx| {
        assert!(editor.navigate_to_outline_item(&build, cx));
        let snapshot = editor.display_snapshot(cx);
        let buffer = snapshot.buffer_snapshot();
        assert_eq!(
            editor.selections(cx).primary().range(),
            MultiBufferRange::new(
                buffer.anchor_offset(&build.name_range.start).unwrap(),
                buffer.anchor_offset(&build.name_range.end).unwrap()
            )
            .unwrap()
        );
    });
}

#[gpui::test]
fn stale_outline_label_survives_utf8_shift_and_navigates_by_anchor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let raw_buffer = Buffer::from_text("fn 数据() {}\n".to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new(move |cx| {
        LanguageBuffer::new(
            raw_buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let editor = cx.new(move |cx| Editor::for_language_buffer(language_buffer, cx));
    cx.run_until_parked();

    let (stale_item, old_name_start) = cx.read_entity(&editor, |editor, cx| {
        let item = editor
            .outline_source(cx)
            .entries()
            .into_iter()
            .map(|entry| entry.item)
            .find(|item| item.name == "数据")
            .expect("函数应出现在大纲中");
        let old_start = editor
            .display_snapshot(cx)
            .buffer_snapshot()
            .anchor_offset(&item.name_range.start)
            .unwrap()
            .get();
        (item, old_start)
    });
    assert!(!stale_item.highlight_ranges.is_empty());

    editor.update(cx, |editor, cx| {
        editor.select_byte_range(0..0, cx);
        editor.replace_text(None, "😀", cx);
    });
    cx.run_until_parked();

    editor.update(cx, |editor, cx| {
        let current = editor.text(cx);
        assert!(!current.is_char_boundary(old_name_start));
        let highlights = Editor::outline_item_highlights(&stale_item, cx);
        assert!(!highlights.is_empty());
        assert!(highlights.iter().all(|(range, _)| {
            stale_item.text.is_char_boundary(range.start)
                && stale_item.text.is_char_boundary(range.end)
        }));
        assert!(editor.navigate_to_outline_item(&stale_item, cx));
        assert_eq!(editor.selections(cx).primary().range().start().get(), 7);
    });
}

/// Markdown section 的范围从标题延伸到文件末尾；diff hunk 会把工作区源切成多段。
/// 单文件大纲必须来自源的完整语法快照，不能按 diff 片段裁剪，否则跨段定义会丢失。
#[gpui::test]
fn diff_injection_keeps_outline_entries_spanning_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "# 一级\n\n正文\n\n## 二级\n\n正文\n\n### 三级\n\n正文\n\n## 二级乙\n\n正文\n";
    let raw_buffer = Buffer::from_text(text.to_owned(), BufferConfig::default())
        .expect("Markdown 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("README.md"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let editor = cx.new({
        let language_buffer = language_buffer.clone();
        move |cx| Editor::for_language_buffer(language_buffer, cx)
    });
    cx.run_until_parked();

    let names = |cx: &mut TestAppContext, editor: &Entity<Editor>| {
        cx.read_entity(editor, |editor, cx| {
            editor
                .outline_source(cx)
                .entries()
                .into_iter()
                .map(|entry| entry.item.name.clone())
                .collect::<Vec<_>>()
        })
    };
    let before = names(cx, &editor);
    let stale = cx.read_entity(&editor, |editor, cx| {
        editor
            .outline_source(cx)
            .entries()
            .into_iter()
            .map(|entry| entry.item)
            .find(|item| item.name == "二级乙")
            .expect("跨 hunk 的标题应存在")
    });
    assert_eq!(
        before,
        vec!["一级", "二级", "三级", "二级乙"],
        "Markdown 标题应完整出现在大纲中"
    );

    // 在“三级”段内制造 diff hunk：工作区源被切成多段，跨段的 section 不能因此丢失。
    let base = text.replace("### 三级\n\n正文", "### 三级\n\n修改正文");
    inject_file_diff(&editor, &language_buffer, Arc::from(base.as_str()), cx);
    cx.run_until_parked();

    let after = names(cx, &editor);
    assert_eq!(after, before, "diff 注入不得丢失跨 hunk 的大纲条目");
    editor.update(cx, |editor, cx| {
        let highlights = Editor::outline_item_highlights(&stale, cx);
        assert!(highlights.iter().all(|(range, _)| {
            stale.text.is_char_boundary(range.start) && stale.text.is_char_boundary(range.end)
        }));
        assert!(editor.navigate_to_outline_item(&stale, cx));
        let snapshot = editor.display_snapshot(cx);
        let expected = snapshot
            .buffer_snapshot()
            .projected_anchor_offset(&stale.name_range.start)
            .unwrap()
            .expect("标题仍在当前投影中");
        assert_eq!(editor.selections(cx).primary().range().start(), expected);
    });
}

#[gpui::test]
fn other_editor_editing_shared_buffer_moves_this_editors_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abc");
    let first = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    let second = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));

    // 两个 Editor 的光标都在偏移 3（"abc" 末尾）。
    cx.update_entity(&first, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(3)), cx);
    });
    cx.update_entity(&second, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(3)), cx);
    });

    // 第一个 Editor 在光标处输入 "d"。
    cx.update_entity(&first, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(3)), cx);
        editor.replace_text(None, "d", cx);
    });
    cx.run_until_parked();

    // 第二个 Editor 的选区端点锚点自动跟随到新文本之后。
    cx.read_entity(&second, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(4)
        );
    });
    cx.read_entity(&first, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(4)
        );
    });
}
#[gpui::test]
fn external_reload_moves_selection_through_diff(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha\nbravo\ncharlie");
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    // 光标在 "bravo" 行内 "br" 之后（行内第 2 字节）。
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(8)), cx);
    });

    // 外部把 "bravo" 改写为 "brxavo"：行内词级 diff 把整个词视为替换，
    // Fragment 树按「先插后删」顺序排列，落在被替换旧词内的光标收敛到替换段末端。
    cx.update_entity(&buffer, |buffer, cx| {
        buffer
            .replace_text("alpha\nbrxavo\ncharlie".to_owned(), cx)
            .expect("外部 reload 应成功");
    });
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(12)
        );
    });
}
#[gpui::test]
fn external_reload_collapses_selection_when_text_is_rewritten(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abc");
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
    });

    // 完全重写（无公共内容）：diff 回退为整体替换段，光标随 Fragment 树收敛到替换段末端。
    cx.update_entity(&buffer, |buffer, cx| {
        buffer
            .replace_text("x".to_owned(), cx)
            .expect("外部 reload 应成功");
    });
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::new(1))
        );
    });
}
#[gpui::test]
fn constructors_create_expected_modes_and_independent_scratch_buffers(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let single_line = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let auto_height =
        cx.new(|cx| Editor::auto_height(2, Some(6), Arc::new(LanguageRegistry::new()), cx));

    let single_buffer = cx.read_entity(&single_line, |editor, cx| {
        assert_eq!(editor.mode, EditorMode::SingleLine);
        assert_eq!(editor.selections(cx), SelectionSet::default());
        assert_eq!(
            editor.display_snapshot(cx).buffer_snapshot().version(),
            editor.display_snapshot(cx).buffer_snapshot().version()
        );
        let _focus = editor.focus_handle();
        editor.multi_buffer().entity_id()
    });
    let auto_height_buffer = cx.read_entity(&auto_height, |editor, _cx| {
        assert_eq!(
            editor.mode,
            EditorMode::AutoHeight {
                min_lines: 2,
                max_lines: Some(6),
            }
        );
        editor.multi_buffer().entity_id()
    });

    assert_ne!(single_buffer, auto_height_buffer);
}
#[gpui::test]
fn auto_height_keeps_newlines_single_line_strips(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let single_line = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let auto_height =
        cx.new(|cx| Editor::auto_height(1, Some(4), Arc::new(LanguageRegistry::new()), cx));

    cx.update_entity(&single_line, |editor, cx| editor.set_text("a\nb", cx));
    cx.update_entity(&auto_height, |editor, cx| editor.set_text("a\nb", cx));

    let single_text = cx.read_entity(&single_line, |editor, cx| editor.text(cx));
    let multi_text = cx.read_entity(&auto_height, |editor, cx| editor.text(cx));
    assert_eq!(single_text, "ab", "单行输入应剥离换行");
    assert_eq!(
        multi_text, "a\nb",
        "多行输入应保留换行（搜索/替换多行依赖此行为）"
    );
}
#[gpui::test]
fn editor_element_renders_multiline_unicode_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a你\n😀b");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.run_until_parked();
    cx.simulate_click(point(px(1000.), px(12.)), Modifiers::default());
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.render_snapshot(cx).line_count(), 2);
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(4)
        );
    });
}
#[gpui::test]
fn clicking_the_gutter_selects_a_logical_line(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "first\nsecond\nthird");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.run_until_parked();
    cx.simulate_click(point(px(4.), px(32.)), Modifiers::default());

    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(6),
                MultiBufferOffset::new(13)
            )])
        );
    });

    cx.simulate_click(
        point(px(4.), px(58.)),
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(6),
                MultiBufferOffset::new(18)
            )])
        );
    });
}
#[gpui::test]
fn committed_input_uses_element_input_handler_and_preserves_unicode(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.simulate_click(point(px(4.), px(12.)), Modifiers::default());
    cx.simulate_input("中😀e\u{301}");

    assert_eq!(buffer_text(&buffer, cx), "中😀e\u{301}");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new("中😀e\u{301}".len())
        );
        assert!(editor.composition.is_none());
    });
}
#[gpui::test]
fn editor_actions_move_extend_delete_and_restore_unicode_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a😀b");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    focus_editor(&editor, cx);
    cx.dispatch_action(MoveRight);
    cx.dispatch_action(SelectRight);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(1),
                MultiBufferOffset::new(5)
            )])
        );
    });

    cx.dispatch_action(Backspace);
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::new(1))
        );
    });

    cx.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, cx), "a😀b");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(1),
                MultiBufferOffset::new(5)
            )])
        );
    });

    cx.dispatch_action(Redo);
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::new(1))
        );
    });
}

#[gpui::test]
fn deleting_a_reversed_selection_always_leaves_a_caret_at_its_start(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abcdef");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(5),
                MultiBufferOffset::new(2),
            )]),
            cx,
        );
    });
    focus_editor(&editor, cx);
    cx.dispatch_action(Backspace);

    assert_eq!(buffer_text(&buffer, cx), "abf");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::new(2))
        );
    });
}

#[gpui::test]
fn replacing_a_reversed_selection_places_the_caret_after_inserted_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abcdef");
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(5),
                MultiBufferOffset::new(2),
            )]),
            cx,
        );
        editor.replace_text(None, "XYZ", cx);
    });

    assert_eq!(buffer_text(&buffer, cx), "abXYZf");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::new(5))
        );
    });
}
#[gpui::test]
fn select_larger_smaller_syntax_node_uses_tree_sitter_ancestors(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = "fn main() { let value = 1; }\n";
    let raw_buffer = Buffer::from_text(source.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("main.rs"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    cx.run_until_parked();
    let (editor, cx) = cx.add_window_view({
        let language_buffer = language_buffer.clone();
        move |_, cx| Editor::for_language_buffer(language_buffer, cx)
    });
    cx.run_until_parked();
    let value = source.find("value").unwrap();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(value)), cx);
    });
    focus_editor(&editor, cx);

    cx.dispatch_action(SelectLargerSyntaxNode);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).primary().range();
        assert_eq!(
            &source[selection.start().get()..selection.end().get()],
            "value"
        );
    });
    cx.dispatch_action(SelectLargerSyntaxNode);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).primary().range();
        assert_eq!(
            &source[selection.start().get()..selection.end().get()],
            "let value = 1;"
        );
    });
    for _ in 0..4 {
        cx.dispatch_action(SelectLargerSyntaxNode);
    }
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).primary().range();
        assert_eq!(selection.start(), MultiBufferOffset::ZERO);
        assert_eq!(selection.end(), MultiBufferOffset::new(source.len()));
    });
    cx.dispatch_action(SelectSmallerSyntaxNode);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).primary().range();
        assert_eq!(
            &source[selection.start().get()..selection.end().get()],
            "fn main() { let value = 1; }"
        );
    });
    cx.dispatch_action(SelectSmallerSyntaxNode);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).primary().range();
        assert_eq!(
            &source[selection.start().get()..selection.end().get()],
            "{ let value = 1; }"
        );
    });
    cx.dispatch_action(SelectSmallerSyntaxNode);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).primary().range();
        assert_eq!(
            &source[selection.start().get()..selection.end().get()],
            "let value = 1;"
        );
    });
    cx.dispatch_action(SelectSmallerSyntaxNode);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).primary().range();
        assert_eq!(
            &source[selection.start().get()..selection.end().get()],
            "value"
        );
    });
    cx.dispatch_action(SelectSmallerSyntaxNode);
    cx.read_entity(&editor, |editor, cx| {
        assert!(editor.selections(cx).primary().is_caret());
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(value)
        );
    });
}

#[gpui::test]
fn select_larger_syntax_node_reaches_file_root_from_rust_imports_and_structures(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = "use gpui::{\n    AnyElement,\n    Entity,\n    App,\n};\n\nstruct EditorState {\n    value: usize,\n}\n";
    let raw_buffer = Buffer::from_text(source.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("main.rs"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    cx.run_until_parked();
    let (editor, cx) = cx.add_window_view({
        let language_buffer = language_buffer.clone();
        move |_, cx| Editor::for_language_buffer(language_buffer, cx)
    });
    cx.run_until_parked();
    let any_element = source.find("AnyElement").unwrap();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(any_element)), cx);
    });
    focus_editor(&editor, cx);

    for _ in 0..16 {
        cx.dispatch_action(SelectLargerSyntaxNode);
    }
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().range(),
            MultiBufferRange::new(
                MultiBufferOffset::ZERO,
                MultiBufferOffset::new(source.len())
            )
            .unwrap()
        );
    });
}

#[gpui::test]
fn matching_brackets_come_from_tree_sitter_query(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = "fn main() { call(); }\n";
    let raw_buffer = Buffer::from_text(source.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("main.rs"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let editor = cx.new({
        let language_buffer = language_buffer.clone();
        move |cx| Editor::for_language_buffer(language_buffer, cx)
    });
    cx.run_until_parked();
    let open = source.find("()").unwrap();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(open + 1)), cx);
    });

    cx.update_entity(&editor, |editor, cx| {
        let pair = editor
            .matching_bracket_pair(cx)
            .expect("光标旁的括号应由 tree-sitter query 匹配");
        assert_eq!(&source[pair.open], "(");
        assert_eq!(&source[pair.close], ")");
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![
                Selection::caret(MultiBufferOffset::new(open + 1)),
                Selection::new(MultiBufferOffset::new(0), MultiBufferOffset::new(2)),
            ]),
            cx,
        );
        assert!(
            editor.matching_bracket_pair(cx).is_none(),
            "任一非空选区都应隐藏括号匹配高亮"
        );
    });
}
#[gpui::test]
fn word_and_line_delete_actions_follow_editor_boundaries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha beta gamma");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    focus_editor(&editor, cx);

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(10)), cx);
    });
    cx.dispatch_action(DeleteToPreviousWordStart);
    assert_eq!(buffer_text(&buffer, cx), "alpha  gamma");

    cx.update_entity(&editor, |editor, cx| {
        editor.set_text("alpha beta gamma", cx);
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(6)), cx);
    });
    cx.dispatch_action(DeleteToNextWordEnd);
    assert_eq!(buffer_text(&buffer, cx), "alpha  gamma");

    cx.update_entity(&editor, |editor, cx| {
        editor.set_text("one two three four", cx);
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(4),
                MultiBufferOffset::new(13),
            )]),
            cx,
        );
    });
    cx.dispatch_action(DeleteToBeginningOfLine);
    assert_eq!(buffer_text(&buffer, cx), " four");

    cx.update_entity(&editor, |editor, cx| {
        editor.set_text("one two three four", cx);
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(4),
                MultiBufferOffset::new(13),
            )]),
            cx,
        );
    });
    cx.dispatch_action(DeleteToEndOfLine);
    assert_eq!(buffer_text(&buffer, cx), "one ");

    cx.update_entity(&editor, |editor, cx| {
        editor.set_text("one\ntwo", cx);
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(4)), cx);
    });
    cx.dispatch_action(DeleteToBeginningOfLine);
    assert_eq!(buffer_text(&buffer, cx), "onetwo");
}
#[gpui::test]
fn document_boundary_actions_move_and_extend_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "ab\n中😀z";
    let buffer = test_buffer(cx, text);
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    let end = MultiBufferOffset::new(text.len());

    focus_editor(&editor, cx);
    cx.dispatch_action(MoveToEnd);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.selections(cx), SelectionSet::caret(end));
    });

    cx.dispatch_action(MoveToBeginning);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::ZERO)
        );
    });

    let anchor = MultiBufferOffset::new(2);
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(anchor), cx);
    });
    cx.dispatch_action(SelectToEnd);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::new(anchor, end)])
        );
    });

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(anchor), cx);
    });
    cx.dispatch_action(SelectToBeginning);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::new(anchor, MultiBufferOffset::ZERO)])
        );
    });
}

#[gpui::test]
fn page_actions_move_selection_and_viewport_together(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = (0..40).map(|row| format!("{row}\n")).collect::<String>();
    let buffer = test_buffer(cx, text);
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    cx.simulate_resize(size(px(100.), px(100.)));
    cx.run_until_parked();
    focus_editor(&editor, cx);

    let page_rows = cx.read_entity(&editor, |editor, _| {
        editor
            .scroll_manager
            .page_row_count()
            .expect("完成布局后应有可见页行数")
    });
    assert!(page_rows > 0);

    cx.dispatch_action(MovePageDown);
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        let caret_row = editor
            .render_snapshot(cx)
            .byte_to_position(editor.selections(cx).primary().head())
            .expect("翻页后的光标应有效")
            .line()
            .get();
        assert_eq!(caret_row, page_rows);
        assert_eq!(
            editor.scroll_manager.anchor().row(),
            DisplayRow::new(page_rows)
        );
    });

    let snapshot = cx.read_entity(&buffer, |buffer, _| buffer.text_snapshot());
    let first_page: MultiBufferOffset = snapshot
        .line_start_byte(Line::new(page_rows))
        .expect("第一页目标行应存在")
        .into();
    let second_page: MultiBufferOffset = snapshot
        .line_start_byte(Line::new(page_rows * 2))
        .expect("第二页目标行应存在")
        .into();

    cx.dispatch_action(SelectPageDown);
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        // 垂直移动持久保留像素目标（从行首起始，目标 x 仍为 0）。
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![
                Selection::new(first_page, second_page).with_goal(Some(0.0))
            ])
        );
        assert_eq!(
            editor.scroll_manager.anchor().row(),
            DisplayRow::new(page_rows * 2)
        );
    });

    cx.dispatch_action(MovePageUp);
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![Selection::caret(first_page).with_goal(Some(0.0))])
        );
        assert_eq!(
            editor.scroll_manager.anchor().row(),
            DisplayRow::new(page_rows)
        );
    });

    cx.dispatch_action(SelectPageUp);
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::new(vec![
                Selection::new(first_page, MultiBufferOffset::ZERO).with_goal(Some(0.0))
            ])
        );
        assert_eq!(editor.scroll_manager.anchor().row(), DisplayRow::ZERO);
    });
}
#[gpui::test]
fn clipboard_actions_edit_selected_text_through_transactions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "hello");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    focus_editor(&editor, cx);
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(1),
                MultiBufferOffset::new(4),
            )]),
            cx,
        );
    });
    cx.dispatch_action(Copy);
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("ell".to_owned())
        );
    });

    cx.dispatch_action(Cut);
    assert_eq!(buffer_text(&buffer, cx), "ho");
    cx.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, cx), "hello");

    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(5)), cx);
    });
    cx.dispatch_action(Paste);
    assert_eq!(buffer_text(&buffer, cx), "helloell");
    assert!(cx.read_entity(&buffer, |buffer, _| buffer.can_undo()));
}

#[gpui::test]
fn copy_and_cut_without_selection_operate_on_whole_lines_and_paste_above(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha\nbeta\ngamma");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    focus_editor(&editor, cx);

    // 无选区复制第二行：复制含换行的整行，并在无选区粘贴时插入到当前行上方且保持光标列位
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(8)), cx);
    });
    cx.dispatch_action(Copy);
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("beta\n".to_owned())
        );
    });
    cx.dispatch_action(Paste);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta\nbeta\ngamma");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).as_slice()[0].head(),
            MultiBufferOffset::new(13)
        );
    });

    // 无选区剪切中间行：删掉该行及行尾换行符，支持一次撤销还原
    cx.dispatch_action(Cut);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta\ngamma");
    cx.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta\nbeta\ngamma");
    cx.dispatch_action(Redo);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta\ngamma");

    // 无选区剪切末行：连同前置换行一并删除，不残留多余空行
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(13)), cx);
    });
    cx.dispatch_action(Cut);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta");
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("gamma\n".to_owned())
        );
    });

    // 多光标落在同一行时复制去重，仅输出一次整行
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![
                Selection::caret(MultiBufferOffset::new(1)),
                Selection::caret(MultiBufferOffset::new(3)),
            ]),
            cx,
        );
    });
    cx.dispatch_action(Copy);
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("alpha\n".to_owned())
        );
    });

    // 存在非空选区时粘贴整行剪贴板内容仍走普通替换，而不是整行前插
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(6),
                MultiBufferOffset::new(10),
            )]),
            cx,
        );
    });
    cx.dispatch_action(Paste);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nalpha\n");
}

#[gpui::test]
fn single_line_editor_ignores_whole_line_copy_and_cut_without_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (editor, cx) = cx.add_window_view(|_, cx| {
        let mut editor = Editor::single_line(Arc::new(zcv_language::LanguageRegistry::new()), cx);
        editor.set_text("hello", cx);
        editor
    });

    focus_editor(&editor, cx);
    cx.update(|_, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".to_owned()));
    });
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
    });
    cx.dispatch_action(Copy);
    cx.dispatch_action(Cut);
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("kept".to_owned())
        );
    });
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor.text(cx)),
        "hello"
    );
}
#[gpui::test]
fn move_line_up_and_down_reorders_lines_and_follows_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha\nbravo\ncharlie\ndelta");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    focus_editor(&editor, cx);

    // 光标在第二行上移：整行移动，光标保持行内相对位置
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(9)), cx);
    });
    cx.dispatch_action(MoveLineUp);
    assert_eq!(buffer_text(&buffer, cx), "bravo\nalpha\ncharlie\ndelta");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).as_slice()[0].head(),
            MultiBufferOffset::new(3)
        );
    });

    // 光标在第二行下移：与下一行交换
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(8)), cx);
    });
    cx.dispatch_action(MoveLineDown);
    assert_eq!(buffer_text(&buffer, cx), "bravo\ncharlie\nalpha\ndelta");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).as_slice()[0].head(),
            MultiBufferOffset::new(16)
        );
    });

    // 撤销恢复
    cx.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, cx), "bravo\nalpha\ncharlie\ndelta");
}
#[gpui::test]
fn move_line_skips_document_edges_and_moves_multi_line_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha\nbravo\ncharlie\ndelta");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });

    focus_editor(&editor, cx);

    // 首行不能上移：文本不变
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
    });
    cx.dispatch_action(MoveLineUp);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbravo\ncharlie\ndelta");

    // 末行不能下移：文本不变
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(22)), cx);
    });
    cx.dispatch_action(MoveLineDown);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbravo\ncharlie\ndelta");

    // 多行选区（bravo + charlie 两行）整体上移
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(6),
                MultiBufferOffset::new(19),
            )]),
            cx,
        );
    });
    cx.dispatch_action(MoveLineUp);
    assert_eq!(buffer_text(&buffer, cx), "bravo\ncharlie\nalpha\ndelta");
}
#[gpui::test]
fn move_line_keeps_newline_separation_at_document_edge(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha\nbravo\ncharlie\ndelta");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    focus_editor(&editor, cx);

    // 倒数第二行下移到末行：行块与无换行的末行交换，换行必须保持
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(15)), cx); // charlie 行
    });
    cx.dispatch_action(MoveLineDown);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbravo\ndelta\ncharlie");

    // 末行上移到倒数第二行
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(20)), cx); // charlie（末行）
    });
    cx.dispatch_action(MoveLineUp);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbravo\ncharlie\ndelta");

    // 从首行连续下移三次，行块沉到文档末尾，光标始终跟随
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx); // alpha 行
    });
    for _ in 0..3 {
        cx.dispatch_action(MoveLineDown);
    }
    assert_eq!(buffer_text(&buffer, cx), "bravo\ncharlie\ndelta\nalpha");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).as_slice()[0].head(),
            MultiBufferOffset::new(22)
        );
    });
}
#[gpui::test]
fn move_line_moves_rows_of_partial_selection_and_keeps_shape(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha\nbravo\ncharlie\ndelta");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    focus_editor(&editor, cx);

    // 选中 bravo 行内部分文本（非整行选区）上移：所在行块移动，选区形状保持
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(7),
                MultiBufferOffset::new(9),
            )]),
            cx,
        );
    });
    cx.dispatch_action(MoveLineUp);
    assert_eq!(buffer_text(&buffer, cx), "bravo\nalpha\ncharlie\ndelta");
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).as_slice()[0];
        assert_eq!(selection.start(), MultiBufferOffset::new(1));
        assert_eq!(selection.end(), MultiBufferOffset::new(3));
    });

    // 跨行选区（alpha 行首到 charlie 行内）下移：两个整行块移动，选区形状保持
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(6),
                MultiBufferOffset::new(17),
            )]),
            cx,
        );
    });
    cx.dispatch_action(MoveLineDown);
    assert_eq!(buffer_text(&buffer, cx), "bravo\ndelta\nalpha\ncharlie");
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).as_slice()[0];
        assert_eq!(selection.start(), MultiBufferOffset::new(12));
        assert_eq!(selection.end(), MultiBufferOffset::new(23));
    });
}
#[gpui::test]
fn directional_moves_collapse_selection_to_its_edges(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha\nbravo\ncharlie\ndelta");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    focus_editor(&editor, cx);

    // 选区按 ←：光标折叠到选区左端（不移动）
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(7),
                MultiBufferOffset::new(11),
            )]),
            cx,
        );
    });
    cx.dispatch_action(MoveLeft);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).as_slice()[0];
        assert!(selection.is_caret());
        assert_eq!(selection.head(), MultiBufferOffset::new(7));
    });

    // 选区按 →：光标折叠到选区右端
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(7),
                MultiBufferOffset::new(11),
            )]),
            cx,
        );
    });
    cx.dispatch_action(MoveRight);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).as_slice()[0];
        assert!(selection.is_caret());
        assert_eq!(selection.head(), MultiBufferOffset::new(11));
    });

    // 跨行选区按 ↑：光标从选区顶端出发向上移动一行
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(7),
                MultiBufferOffset::new(18),
            )]),
            cx,
        );
    });
    cx.dispatch_action(MoveUp);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).as_slice()[0];
        assert!(selection.is_caret());
        assert_eq!(selection.head(), MultiBufferOffset::new(1));
    });

    // 跨行选区按 ↓：光标从选区底端出发向下移动一行（列越界钳制到行尾）
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(7),
                MultiBufferOffset::new(18),
            )]),
            cx,
        );
    });
    cx.dispatch_action(MoveDown);
    cx.read_entity(&editor, |editor, cx| {
        let selection = editor.selections(cx).as_slice()[0];
        assert!(selection.is_caret());
        // 列 6 越界钳制到末行行尾（delta 无换行，行尾即文档末尾）。
        assert_eq!(selection.head(), MultiBufferOffset::new(25));
    });
}
#[gpui::test]
fn word_line_and_vertical_movement_use_engine_boundaries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha 你好\nxy");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| {
            let mut editor = Editor::for_language_buffer(buffer, cx);
            editor.set_selections(
                SelectionSet::caret(MultiBufferOffset::new("alpha 你好".len())),
                cx,
            );
            editor
        }
    });

    focus_editor(&editor, cx);
    cx.dispatch_action(MoveToPreviousWord);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(6)
        );
    });

    cx.dispatch_action(MoveToEndOfLine);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new("alpha 你好".len())
        );
    });

    cx.dispatch_action(MoveDown);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new("alpha 你好\nxy".len())
        );
    });
}
#[gpui::test]
fn newline_is_a_transaction_and_undo_restores_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "ab");
    let editor = cx.new({
        let buffer = buffer.clone();
        move |cx| {
            let mut editor = Editor::for_language_buffer(buffer, cx);
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(1)), cx);
            editor
        }
    });

    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    assert_eq!(buffer_text(&buffer, cx), "a\nb");
    assert!(cx.read_entity(&buffer, |buffer, _| buffer.can_undo()));
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::new(2))
        );
    });

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::new(1))
        );
    });
}
#[gpui::test]
fn newline_uses_tree_sitter_indent_query(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = "fn main() {}\n";
    let caret = source.find('{').unwrap() + 1;
    let raw_buffer = Buffer::from_text(source.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("main.rs"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let editor = cx.new({
        let language_buffer = language_buffer.clone();
        move |cx| {
            let mut editor = Editor::for_language_buffer(language_buffer, cx);
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(caret)), cx);
            editor
        }
    });
    cx.run_until_parked();

    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    // 光标在 `{` 与自动补全的 `}` 之间：额外补一个基准缩进空行（newline 配对行为）。
    assert_eq!(buffer_text(&language_buffer, cx), "fn main() {\n    \n}\n");
}

#[gpui::test]
fn composite_excerpt_uses_its_source_tree_sitter_indent_query(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source_text = "fn main() {}\n";
    let caret = source_text.find('{').unwrap() + 1;
    let raw_buffer = Buffer::from_text(source_text.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("main.rs"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(
                language_buffer.clone(),
                MultiBufferRange::new(
                    MultiBufferOffset::ZERO,
                    MultiBufferOffset::new(source_text.len()),
                )
                .unwrap()
                .into(),
                Vec::new(),
            )],
            cx,
        );
    });
    let editor = cx.new({
        let combined = combined.clone();
        move |cx| {
            let mut editor = Editor::for_multi_buffer(combined, cx);
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(caret)), cx);
            editor
        }
    });
    cx.run_until_parked();

    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));

    assert_eq!(buffer_text(&language_buffer, cx), "fn main() {\n    \n}\n");
}

#[gpui::test]
fn newline_does_not_compound_indent_inside_an_outer_rust_block(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = "pub(crate) fn config_dir() -> &'static Path {\n    static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();\n    CONFIG_DIR.get_or_init(|| home_dir().join(\".zcv\")).as_path()\n}";
    let caret = source.find(".as_path()").unwrap() + ".as_path()".len();
    let raw_buffer = Buffer::from_text(source.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("main.rs"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let editor = cx.new({
        let language_buffer = language_buffer.clone();
        move |cx| {
            let mut editor = Editor::for_language_buffer(language_buffer, cx);
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(caret)), cx);
            editor
        }
    });
    cx.run_until_parked();

    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));

    assert_eq!(
        buffer_text(&language_buffer, cx),
        "pub(crate) fn config_dir() -> &'static Path {\n    static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();\n    CONFIG_DIR.get_or_init(|| home_dir().join(\".zcv\")).as_path()\n    \n    \n}"
    );
}

#[gpui::test]
fn newline_uses_the_nearest_code_line_as_its_indent_basis(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = "fn main() {\n    build()\n}";
    let caret = source.find("build(").unwrap() + "build(".len();
    let raw_buffer = Buffer::from_text(source.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let language_buffer = cx.new({
        move |cx| {
            LanguageBuffer::new(
                raw_buffer,
                Some(test_file(PathBuf::from("main.rs"))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        }
    });
    let editor = cx.new({
        let language_buffer = language_buffer.clone();
        move |cx| {
            let mut editor = Editor::for_language_buffer(language_buffer, cx);
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(caret)), cx);
            editor
        }
    });
    cx.run_until_parked();

    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));

    assert_eq!(
        buffer_text(&language_buffer, cx),
        "fn main() {\n    build(\n        \n        \n    )\n}"
    );
}
