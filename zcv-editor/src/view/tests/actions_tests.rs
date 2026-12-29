use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext, point, px, size};
use zcv_actions::{Backspace, Delete};
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, Edit, Line, TransactionId, TransactionMetadata};

use super::{
    test_support::{buffer_text, focus_editor, inject_file_diff, test_buffer, test_file},
    *,
};
use crate::{
    display_map::{DisplayPoint, DisplayRow},
    scroll::ScrollViewport,
    selection::{Selection, SelectionSet},
    test_support::{TestWatcher, test_registry},
};

fn init_settings(cx: &mut TestAppContext) {
    if !cx.update(|cx| cx.has_global::<SettingsStore>()) {
        cx.set_global(SettingsStore::new(UserSettings::default()));
    }
}

fn editor_for(cx: &mut TestAppContext, text: &str) -> (Entity<LanguageBuffer>, Entity<Editor>) {
    init_settings(cx);
    let buffer = test_buffer(cx, text);
    let editor = cx.new({
        let buffer = buffer.clone();
        move |cx| Editor::for_language_buffer(buffer, cx)
    });
    (buffer, editor)
}

fn window_editor<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    init_settings(cx);
    let buffer = test_buffer(cx, text);
    let (editor, vcx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    (buffer, editor, vcx)
}

fn lang_editor(
    cx: &mut TestAppContext,
    path: &str,
    source: &str,
) -> (Entity<LanguageBuffer>, Entity<Editor>) {
    init_settings(cx);
    let raw = Buffer::from_text(source.to_owned(), BufferConfig::default()).unwrap();
    let file = test_file(PathBuf::from(path));
    let lb = cx.new(move |cx| LanguageBuffer::new(raw, Some(file), test_registry(), cx));
    let editor = cx.new({
        let lb = lb.clone();
        move |cx| Editor::for_language_buffer(lb, cx)
    });
    cx.run_until_parked();
    (lb, editor)
}

fn set_caret(editor: &Entity<Editor>, offset: usize, cx: &mut TestAppContext) {
    cx.update_entity(editor, |e, cx| {
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(offset)), cx);
    });
}

fn set_range(editor: &Entity<Editor>, start: usize, end: usize, cx: &mut TestAppContext) {
    cx.update_entity(editor, |e, cx| {
        e.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(start),
                MultiBufferOffset::new(end),
            )]),
            cx,
        );
    });
}

fn caret_head(editor: &Entity<Editor>, cx: &TestAppContext) -> usize {
    cx.read_entity(editor, |e, cx| e.selections(cx).primary().head().get())
}

fn read_clipboard(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

#[gpui::test]
fn editors_share_buffer_but_keep_view_state_independent(cx: &mut TestAppContext) {
    init_settings(cx);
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
            .unwrap()
            .set_redo(redo);
        editor.multi_buffer().update(cx, |mb, cx| {
            mb.edit(
                vec![Edit::insert(MultiBufferOffset::new(3).into(), "d").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        });
    });
    cx.run_until_parked();

    cx.read_entity(&second, |editor, cx| {
        assert_eq!(editor.mode, EditorMode::Full);
        assert_eq!(
            editor.multi_buffer().read(cx).singleton_source(),
            Some(buffer.clone())
        );
        assert_eq!(
            editor.text_snapshot(cx).len_bytes(),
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
            .unwrap();
        assert_eq!(
            history.undo().resolve(&snapshot).unwrap(),
            SelectionSet::caret(MultiBufferOffset::ZERO)
        );
        assert_eq!(
            history.resolve_redo(&snapshot).unwrap(),
            Some(SelectionSet::caret(MultiBufferOffset::new(1)))
        );
    });
}

#[gpui::test]
fn editors_sharing_a_singleton_source_also_share_text_history(cx: &mut TestAppContext) {
    init_settings(cx);
    let buffer = test_buffer(cx, "abc");
    let first = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    let second = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));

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
fn text_input_undo_grouping_rules(cx: &mut TestAppContext) {
    // 连续输入合并为一个撤销/重做步
    let (buffer, editor) = editor_for(cx, "");
    cx.update_entity(&editor, |e, cx| {
        e.replace_text(None, "a", cx);
        e.replace_text(None, "b", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "");
    assert_eq!(caret_head(&editor, cx), 0);
    cx.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");
    assert_eq!(caret_head(&editor, cx), 2);

    // 移动选区打断连续输入分组
    let (buffer, editor) = editor_for(cx, "");
    cx.update_entity(&editor, |e, cx| {
        e.replace_text(None, "a", cx);
        e.replace_text(None, "b", cx);
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(1)), cx);
        e.replace_text(None, "X", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "aXb");
    cx.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "");

    // 替换选区后继续输入保持在同一撤销组
    let (buffer, editor) = editor_for(cx, "old");
    set_range(&editor, 0, 3, cx);
    cx.update_entity(&editor, |e, cx| {
        e.replace_text(None, "a", cx);
        e.replace_text(None, "b", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "old");
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx).primary().range(),
            MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(3)).unwrap()
        );
    });

    // 粘贴与普通输入分属不同撤销组
    let (buffer, editor) = editor_for(cx, "");
    cx.update_entity(&editor, |e, cx| {
        e.replace_text(None, "a", cx);
        e.replace_pasted_text("P", cx);
        e.replace_text(None, "b", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "aPb");
    for expected in ["aP", "a", ""] {
        cx.update_entity(&editor, |e, cx| e.undo(cx));
        assert_eq!(buffer_text(&buffer, cx), expected);
    }
}

#[gpui::test]
fn consecutive_backspaces_and_deletes_are_one_undo_step(cx: &mut TestAppContext) {
    let (buffer, editor, cx) = window_editor(cx, "abcd");
    set_caret(&editor, 4, cx);

    cx.update(|window, app| {
        editor.update(app, |e, cx| {
            e.handle_backspace(&Backspace, window, cx);
            e.handle_backspace(&Backspace, window, cx);
        });
    });
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "abcd");
    cx.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");

    cx.update(|window, app| {
        editor.update(app, |e, cx| {
            e.set_selections(SelectionSet::caret(MultiBufferOffset::ZERO), cx);
            e.handle_delete(&Delete, window, cx);
            e.handle_delete(&Delete, window, cx);
        });
    });
    assert_eq!(buffer_text(&buffer, cx), "");
    cx.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");
    cx.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&buffer, cx), "");
}

#[gpui::test]
fn multibuffer_editor_edits_the_underlying_file(cx: &mut TestAppContext) {
    init_settings(cx);
    let source = test_buffer(cx, "abc\n");
    cx.update_entity(&source, |b, cx| {
        b.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(
            vec![ExcerptRange::new(
                source.clone(),
                MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(4))
                    .unwrap()
                    .into(),
                Vec::new(),
            )],
            cx,
        )
    });
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));

    set_caret(&editor, 3, cx);
    cx.update_entity(&editor, |e, cx| e.replace_text(None, "X", cx));
    assert_eq!(buffer_text(&source, cx), "abcX\n");
    assert_eq!(cx.read_entity(&editor, |e, cx| e.text(cx)), "abcX\n");
    assert_eq!(caret_head(&editor, cx), 4);

    cx.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&source, cx), "abc\n");
    cx.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&source, cx), "abcX\n");
}

#[gpui::test]
fn navigate_to_line_column_handles_unicode_and_empty_document(cx: &mut TestAppContext) {
    let (_, editor) = editor_for(cx, "a你😀\nsecond");
    editor.update(cx, |editor, cx| {
        assert!(<Editor as zcv_workspace::Item>::can_navigate_to_line_column(editor, cx));
        for (line, col, expected) in [(0, 2, 4), (1, 3, 12), (99, 0, 9), (0, 99, 8), (99, 99, 15)] {
            assert!(editor.navigate_to_line_column(line, col, cx));
            assert_eq!(editor.selections(cx).primary().head().get(), expected);
        }
    });

    let (_, empty) = editor_for(cx, "");
    empty.update(cx, |editor, cx| {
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

    let source = "struct 数据 { value: i32 }\nfn 外层() {\n    fn 内层() { let value = 1; }\n}\n\n";
    let (_, editor) = lang_editor(cx, "main.rs", source);

    let inner = editor.update(cx, |editor, cx| {
        let pos = source.find("let value").unwrap();
        editor.select_byte_range(pos..pos, cx);
        let symbols = editor.breadcrumb_symbols(cx);
        let names: Vec<_> = symbols.iter().map(|s| s.name.as_ref()).collect();
        assert_eq!(names, ["外层", "内层"]);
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
        assert_eq!(
            editor.breadcrumb_symbols(cx).last().unwrap().name.as_ref(),
            "内层"
        );

        let structure = "// 中文前缀\n".len() + source.find("{ value").unwrap() + 1;
        editor.select_byte_range(structure..structure, cx);
        let symbols = editor.breadcrumb_symbols(cx);
        let names: Vec<_> = symbols.iter().map(|s| s.name.as_ref()).collect();
        assert_eq!(names, ["数据"]);

        let end = editor.text_snapshot(cx).len_bytes().get();
        editor.select_byte_range(end..end, cx);
        assert!(editor.breadcrumb_symbols(cx).is_empty());
        let body = source.find("let value").unwrap() + "// 中文前缀\n".len();
        editor.select_byte_range(body..body, cx);
    });

    let project = cx.new(|cx| {
        zcv_project::Project::empty_with_watcher(
            Arc::new(LanguageRegistry::new()),
            Arc::new(TestWatcher),
            cx,
        )
    });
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
fn outline_entries_navigate_and_survive_utf8_shift(cx: &mut TestAppContext) {
    let (_, editor) = lang_editor(
        cx,
        "main.rs",
        "struct 数据 {\n    value: i32,\n}\nfn build() {}\n",
    );
    let build = cx.read_entity(&editor, |e, cx| {
        let entries = e.outline_source(cx).entries();
        assert!(entries.iter().any(|entry| entry.item.name == "数据"));
        entries
            .into_iter()
            .map(|e| e.item)
            .find(|i| i.name == "build")
            .unwrap()
    });
    cx.update_entity(&editor, |e, cx| {
        assert!(e.navigate_to_outline_item(&build, cx));
        let buf = e.display_snapshot(cx).buffer_snapshot().clone();
        assert_eq!(
            e.selections(cx).primary().range(),
            MultiBufferRange::new(
                buf.anchor_offset(&build.name_range.start).unwrap(),
                buf.anchor_offset(&build.name_range.end).unwrap(),
            )
            .unwrap()
        );
    });

    // 过时的大纲条目在 UTF-8 偏移移动后仍能安全高亮并按锚点跳转
    let (_, editor) = lang_editor(cx, "main.rs", "fn 数据() {}\n");
    let (stale_item, old_start) = cx.read_entity(&editor, |e, cx| {
        let item = e
            .outline_source(cx)
            .entries()
            .into_iter()
            .map(|entry| entry.item)
            .find(|item| item.name == "数据")
            .unwrap();
        let old = e
            .display_snapshot(cx)
            .buffer_snapshot()
            .anchor_offset(&item.name_range.start)
            .unwrap()
            .get();
        (item, old)
    });
    assert!(!stale_item.highlight_ranges.is_empty());
    editor.update(cx, |e, cx| {
        e.select_byte_range(0..0, cx);
        e.replace_text(None, "😀", cx);
    });
    cx.run_until_parked();
    editor.update(cx, |e, cx| {
        assert!(!e.text(cx).is_char_boundary(old_start));
        let highlights = Editor::outline_item_highlights(&stale_item, cx);
        assert!(!highlights.is_empty());
        assert!(highlights.iter().all(|(r, _)| {
            stale_item.text.is_char_boundary(r.start) && stale_item.text.is_char_boundary(r.end)
        }));
        assert!(e.navigate_to_outline_item(&stale_item, cx));
        assert_eq!(e.selections(cx).primary().range().start().get(), 7);
    });
}

/// Markdown section 的范围从标题延伸到文件末尾；diff hunk 会把工作区源切成多段，
/// 单文件大纲必须来自源的完整语法快照，不能丢失跨段定义。
#[gpui::test]
fn diff_injection_keeps_outline_entries_spanning_hunks(cx: &mut TestAppContext) {
    let text = "# 一级\n\n正文\n\n## 二级\n\n正文\n\n### 三级\n\n正文\n\n## 二级乙\n\n正文\n";
    let (language_buffer, editor) = lang_editor(cx, "README.md", text);
    let names = |cx: &mut TestAppContext| {
        cx.read_entity(&editor, |e, cx| {
            e.outline_source(cx)
                .entries()
                .into_iter()
                .map(|entry| entry.item.name)
                .collect::<Vec<_>>()
        })
    };
    let before = names(cx);
    assert_eq!(before, vec!["一级", "二级", "三级", "二级乙"]);
    let stale = cx.read_entity(&editor, |e, cx| {
        e.outline_source(cx)
            .entries()
            .into_iter()
            .map(|e| e.item)
            .find(|i| i.name == "二级乙")
            .unwrap()
    });

    let base = text.replace("### 三级\n\n正文", "### 三级\n\n修改正文");
    inject_file_diff(&editor, &language_buffer, Arc::from(base.as_str()), cx);
    cx.run_until_parked();

    assert_eq!(names(cx), before);
    editor.update(cx, |e, cx| {
        let highlights = Editor::outline_item_highlights(&stale, cx);
        assert!(highlights.iter().all(|(r, _)| {
            stale.text.is_char_boundary(r.start) && stale.text.is_char_boundary(r.end)
        }));
        assert!(e.navigate_to_outline_item(&stale, cx));
        let expected = e
            .display_snapshot(cx)
            .buffer_snapshot()
            .projected_anchor_offset(&stale.name_range.start)
            .unwrap()
            .unwrap();
        assert_eq!(e.selections(cx).primary().range().start(), expected);
    });
}

#[gpui::test]
fn shared_edits_and_external_reload_update_selections(cx: &mut TestAppContext) {
    // 另一 Editor 编辑共享源时，本 Editor 选区锚点跟随移动
    init_settings(cx);
    let buffer = test_buffer(cx, "abc");
    let first = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    let second = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    set_caret(&first, 3, cx);
    set_caret(&second, 3, cx);
    cx.update_entity(&first, |e, cx| e.replace_text(None, "d", cx));
    cx.run_until_parked();
    assert_eq!(caret_head(&first, cx), 4);
    assert_eq!(caret_head(&second, cx), 4);

    // 外部 reload 经 diff 迁移选区
    let (buffer, editor) = editor_for(cx, "alpha\nbravo\ncharlie");
    set_caret(&editor, 8, cx);
    cx.update_entity(&buffer, |b, cx| {
        b.replace_text("alpha\nbrxavo\ncharlie".to_owned(), cx)
            .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(caret_head(&editor, cx), 12);

    // 完全重写时选区收敛到替换段末端
    let (buffer, editor) = editor_for(cx, "abc");
    set_caret(&editor, 2, cx);
    cx.update_entity(&buffer, |b, cx| b.replace_text("x".to_owned(), cx).unwrap());
    cx.run_until_parked();
    assert_eq!(caret_head(&editor, cx), 1);
}

#[gpui::test]
fn editor_modes_create_independent_buffers_and_handle_newlines(cx: &mut TestAppContext) {
    init_settings(cx);
    let single = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let auto = cx.new(|cx| Editor::auto_height(2, Some(6), Arc::new(LanguageRegistry::new()), cx));

    let single_id = cx.read_entity(&single, |e, cx| {
        assert_eq!(e.mode, EditorMode::SingleLine);
        assert_eq!(e.selections(cx), SelectionSet::default());
        let _ = e.focus_handle();
        e.multi_buffer().entity_id()
    });
    let auto_id = cx.read_entity(&auto, |e, _| {
        assert_eq!(
            e.mode,
            EditorMode::AutoHeight {
                min_lines: 2,
                max_lines: Some(6)
            }
        );
        e.multi_buffer().entity_id()
    });
    assert_ne!(single_id, auto_id);

    cx.update_entity(&single, |e, cx| e.set_text("a\nb", cx));
    cx.update_entity(&auto, |e, cx| e.set_text("a\nb", cx));
    assert_eq!(cx.read_entity(&single, |e, cx| e.text(cx)), "ab");
    assert_eq!(cx.read_entity(&auto, |e, cx| e.text(cx)), "a\nb");
}

#[gpui::test]
fn mouse_gutter_and_committed_unicode_input(cx: &mut TestAppContext) {
    // 多行 Unicode 点击命中
    let (_, editor, cx) = window_editor(cx, "a你\n😀b");
    cx.run_until_parked();
    cx.simulate_click(point(px(1000.), px(12.)), Modifiers::default());
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text_snapshot(cx).line_count(), 2);
        assert_eq!(e.selections(cx).primary().head().get(), 4);
    });

    // 点击行号槽选中整行 + Shift 扩展
    let (_, editor, cx) = window_editor(cx, "first\nsecond\nthird");
    cx.run_until_parked();
    cx.simulate_click(point(px(4.), px(32.)), Modifiers::default());
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx),
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(6),
                MultiBufferOffset::new(13),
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
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx),
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(6),
                MultiBufferOffset::new(18),
            )])
        );
    });

    // 提交输入保留 Unicode 组合字符
    let (buffer, editor, cx) = window_editor(cx, "");
    cx.simulate_click(point(px(4.), px(12.)), Modifiers::default());
    cx.simulate_input("中😀e\u{301}");
    assert_eq!(buffer_text(&buffer, cx), "中😀e\u{301}");
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx).primary().head().get(),
            "中😀e\u{301}".len()
        );
        assert!(e.composition.is_none());
    });
}

#[gpui::test]
fn selection_actions_and_reversed_selection_editing(cx: &mut TestAppContext) {
    // Unicode 移动、扩展、退格、撤销与重做
    let (buffer, editor, cx) = window_editor(cx, "a😀b");
    focus_editor(&editor, cx);
    cx.dispatch_action(MoveRight);
    cx.dispatch_action(SelectRight);
    let emoji_sel = SelectionSet::new(vec![Selection::new(
        MultiBufferOffset::new(1),
        MultiBufferOffset::new(5),
    )]);
    cx.read_entity(&editor, |e, cx| assert_eq!(e.selections(cx), emoji_sel));

    cx.dispatch_action(Backspace);
    assert_eq!(buffer_text(&buffer, cx), "ab");
    assert_eq!(caret_head(&editor, cx), 1);

    cx.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, cx), "a😀b");
    cx.read_entity(&editor, |e, cx| assert_eq!(e.selections(cx), emoji_sel));

    cx.dispatch_action(Redo);
    assert_eq!(buffer_text(&buffer, cx), "ab");
    assert_eq!(caret_head(&editor, cx), 1);

    // 反向选区删除落在起点
    let (buffer, editor, cx) = window_editor(cx, "abcdef");
    set_range(&editor, 5, 2, cx);
    focus_editor(&editor, cx);
    cx.dispatch_action(Backspace);
    assert_eq!(buffer_text(&buffer, cx), "abf");
    assert_eq!(caret_head(&editor, cx), 2);

    // 反向选区替换光标落在插入文本之后
    let (buffer, editor) = editor_for(cx, "abcdef");
    set_range(&editor, 5, 2, cx);
    cx.update_entity(&editor, |e, cx| e.replace_text(None, "XYZ", cx));
    assert_eq!(buffer_text(&buffer, cx), "abXYZf");
    assert_eq!(caret_head(&editor, cx), 5);
}

#[gpui::test]
fn matching_brackets_come_from_tree_sitter_query(cx: &mut TestAppContext) {
    let source = "fn main() { call(); }\n";
    let (_, editor) = lang_editor(cx, "main.rs", source);
    let open = source.find("()").unwrap();
    set_caret(&editor, open + 1, cx);

    cx.update_entity(&editor, |e, cx| {
        let pair = e.matching_bracket_pair(cx).unwrap();
        assert_eq!(&source[pair.open], "(");
        assert_eq!(&source[pair.close], ")");
        e.set_selections(
            SelectionSet::new(vec![
                Selection::caret(MultiBufferOffset::new(open + 1)),
                Selection::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(2)),
            ]),
            cx,
        );
        assert!(e.matching_bracket_pair(cx).is_none());
    });
}

#[gpui::test]
fn word_line_and_document_boundary_actions(cx: &mut TestAppContext) {
    let (buffer, editor, cx) = window_editor(cx, "alpha beta gamma");
    focus_editor(&editor, cx);

    set_caret(&editor, 10, cx);
    cx.dispatch_action(DeleteToPreviousWordStart);
    assert_eq!(buffer_text(&buffer, cx), "alpha  gamma");

    cx.update_entity(&editor, |e, cx| e.set_text("alpha beta gamma", cx));
    set_caret(&editor, 6, cx);
    cx.dispatch_action(DeleteToNextWordEnd);
    assert_eq!(buffer_text(&buffer, cx), "alpha  gamma");

    cx.update_entity(&editor, |e, cx| e.set_text("one two three four", cx));
    set_range(&editor, 4, 13, cx);
    cx.dispatch_action(DeleteToBeginningOfLine);
    assert_eq!(buffer_text(&buffer, cx), " four");

    cx.update_entity(&editor, |e, cx| e.set_text("one two three four", cx));
    set_range(&editor, 4, 13, cx);
    cx.dispatch_action(DeleteToEndOfLine);
    assert_eq!(buffer_text(&buffer, cx), "one ");

    cx.update_entity(&editor, |e, cx| e.set_text("one\ntwo", cx));
    set_caret(&editor, 4, cx);
    cx.dispatch_action(DeleteToBeginningOfLine);
    assert_eq!(buffer_text(&buffer, cx), "onetwo");

    // 文档首尾移动与扩展选区
    let text = "ab\n中😀z";
    let (_, editor, cx) = window_editor(cx, text);
    let end = MultiBufferOffset::new(text.len());
    focus_editor(&editor, cx);
    cx.dispatch_action(MoveToEnd);
    assert_eq!(caret_head(&editor, cx), end.get());
    cx.dispatch_action(MoveToBeginning);
    assert_eq!(caret_head(&editor, cx), 0);

    let anchor = MultiBufferOffset::new(2);
    set_caret(&editor, 2, cx);
    cx.dispatch_action(SelectToEnd);
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx),
            SelectionSet::new(vec![Selection::new(anchor, end)])
        );
    });
    set_caret(&editor, 2, cx);
    cx.dispatch_action(SelectToBeginning);
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx),
            SelectionSet::new(vec![Selection::new(anchor, MultiBufferOffset::ZERO)])
        );
    });
}

#[gpui::test]
fn page_actions_move_selection_and_viewport_together(cx: &mut TestAppContext) {
    let text = (0..40).map(|row| format!("{row}\n")).collect::<String>();
    let (buffer, editor, cx) = window_editor(cx, &text);
    cx.simulate_resize(size(px(100.), px(100.)));
    cx.run_until_parked();
    focus_editor(&editor, cx);

    let page_rows = cx.read_entity(&editor, |e, _| e.scroll_manager.page_row_count().unwrap());
    assert!(page_rows > 0);
    let snapshot = cx.read_entity(&buffer, |b, _| b.text_snapshot());
    let first_page: MultiBufferOffset = snapshot
        .line_start_byte(Line::new(page_rows))
        .unwrap()
        .into();
    let second_page: MultiBufferOffset = snapshot
        .line_start_byte(Line::new(page_rows * 2))
        .unwrap()
        .into();

    cx.dispatch_action(MovePageDown);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let row = e
            .text_snapshot(cx)
            .byte_to_position(e.selections(cx).primary().head())
            .unwrap()
            .line()
            .get();
        assert_eq!(row, page_rows);
        assert_eq!(e.scroll_manager.anchor().row(), DisplayRow::new(page_rows));
    });

    cx.dispatch_action(SelectPageDown);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx),
            SelectionSet::new(vec![
                Selection::new(first_page, second_page).with_goal(Some(0.0))
            ])
        );
        assert_eq!(
            e.scroll_manager.anchor().row(),
            DisplayRow::new(page_rows * 2)
        );
    });

    cx.dispatch_action(MovePageUp);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx),
            SelectionSet::new(vec![Selection::caret(first_page).with_goal(Some(0.0))])
        );
        assert_eq!(e.scroll_manager.anchor().row(), DisplayRow::new(page_rows));
    });

    cx.dispatch_action(SelectPageUp);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.selections(cx),
            SelectionSet::new(vec![
                Selection::new(first_page, MultiBufferOffset::ZERO).with_goal(Some(0.0))
            ])
        );
        assert_eq!(e.scroll_manager.anchor().row(), DisplayRow::ZERO);
    });
}

#[gpui::test]
fn clipboard_actions_for_selection_whole_line_and_single_line(cx: &mut TestAppContext) {
    // 选区复制/剪切/撤销/粘贴
    let (buffer, editor, cx) = window_editor(cx, "hello");
    focus_editor(&editor, cx);
    set_range(&editor, 1, 4, cx);
    cx.dispatch_action(Copy);
    assert_eq!(read_clipboard(cx).as_deref(), Some("ell"));
    cx.dispatch_action(Cut);
    assert_eq!(buffer_text(&buffer, cx), "ho");
    cx.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, cx), "hello");
    set_caret(&editor, 5, cx);
    cx.dispatch_action(Paste);
    assert_eq!(buffer_text(&buffer, cx), "helloell");
    assert!(cx.read_entity(&buffer, |b, _| b.can_undo()));

    // 无选区整行复制/粘贴上方/剪切中间行与末行/多光标去重/有选区替换
    let (buffer, editor, cx) = window_editor(cx, "alpha\nbeta\ngamma");
    focus_editor(&editor, cx);
    set_caret(&editor, 8, cx);
    cx.dispatch_action(Copy);
    assert_eq!(read_clipboard(cx).as_deref(), Some("beta\n"));
    cx.dispatch_action(Paste);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta\nbeta\ngamma");
    assert_eq!(caret_head(&editor, cx), 13);

    cx.dispatch_action(Cut);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta\ngamma");
    cx.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta\nbeta\ngamma");
    cx.dispatch_action(Redo);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta\ngamma");

    set_caret(&editor, 13, cx);
    cx.dispatch_action(Cut);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nbeta");
    assert_eq!(read_clipboard(cx).as_deref(), Some("gamma\n"));

    cx.update_entity(&editor, |e, cx| {
        e.set_selections(
            SelectionSet::new(vec![
                Selection::caret(MultiBufferOffset::new(1)),
                Selection::caret(MultiBufferOffset::new(3)),
            ]),
            cx,
        );
    });
    cx.dispatch_action(Copy);
    assert_eq!(read_clipboard(cx).as_deref(), Some("alpha\n"));

    set_range(&editor, 6, 10, cx);
    cx.dispatch_action(Paste);
    assert_eq!(buffer_text(&buffer, cx), "alpha\nalpha\n");

    // 单行编辑器忽略无选区整行复制/剪切
    let (single, cx) = cx.add_window_view(|_, cx| {
        let mut e = Editor::single_line(Arc::new(LanguageRegistry::new()), cx);
        e.set_text("hello", cx);
        e
    });
    focus_editor(&single, cx);
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".to_owned())));
    set_caret(&single, 2, cx);
    cx.dispatch_action(Copy);
    cx.dispatch_action(Cut);
    assert_eq!(read_clipboard(cx).as_deref(), Some("kept"));
    assert_eq!(cx.read_entity(&single, |e, cx| e.text(cx)), "hello");
}

#[gpui::test]
fn directional_and_boundary_movements(cx: &mut TestAppContext) {
    // 选区按方向键折叠到边界或上下移动
    let (_, editor, cx) = window_editor(cx, "alpha\nbravo\ncharlie\ndelta");
    focus_editor(&editor, cx);

    set_range(&editor, 7, 11, cx);
    cx.dispatch_action(MoveLeft);
    assert_eq!(caret_head(&editor, cx), 7);

    set_range(&editor, 7, 11, cx);
    cx.dispatch_action(MoveRight);
    assert_eq!(caret_head(&editor, cx), 11);

    set_range(&editor, 7, 18, cx);
    cx.dispatch_action(MoveUp);
    assert_eq!(caret_head(&editor, cx), 1);

    set_range(&editor, 7, 18, cx);
    cx.dispatch_action(MoveDown);
    assert_eq!(caret_head(&editor, cx), 25);

    // 词/行尾/垂直移动使用引擎边界
    let (_, editor, cx) = window_editor(cx, "alpha 你好\nxy");
    set_caret(&editor, "alpha 你好".len(), cx);
    focus_editor(&editor, cx);
    cx.dispatch_action(MoveToPreviousWord);
    assert_eq!(caret_head(&editor, cx), 6);
    cx.dispatch_action(MoveToEndOfLine);
    assert_eq!(caret_head(&editor, cx), "alpha 你好".len());
    cx.dispatch_action(MoveDown);
    assert_eq!(caret_head(&editor, cx), "alpha 你好\nxy".len());
}

#[gpui::test]
fn newline_transactions_and_tree_sitter_indent_queries(cx: &mut TestAppContext) {
    // 换行事务与撤销恢复选区
    let (buffer, editor) = editor_for(cx, "ab");
    set_caret(&editor, 1, cx);
    cx.update_entity(&editor, |e, cx| e.insert_newline(cx));
    assert_eq!(buffer_text(&buffer, cx), "a\nb");
    assert!(cx.read_entity(&buffer, |b, _| b.can_undo()));
    assert_eq!(caret_head(&editor, cx), 2);
    cx.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab");
    assert_eq!(caret_head(&editor, cx), 1);

    // Rust Tree-sitter 缩进查询（含不叠加外层块缩进与就近代码行缩进基准）
    let cases = [
        ("fn main() {}\n", "{", 1, "fn main() {\n    \n}\n"),
        (
            "pub(crate) fn config_dir() -> &'static Path {\n    static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();\n    CONFIG_DIR.get_or_init(|| home_dir().join(\".zcv\")).as_path()\n}",
            ".as_path()",
            2,
            "pub(crate) fn config_dir() -> &'static Path {\n    static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();\n    CONFIG_DIR.get_or_init(|| home_dir().join(\".zcv\")).as_path()\n    \n    \n}",
        ),
        (
            "fn main() {\n    build()\n}",
            "build(",
            2,
            "fn main() {\n    build(\n        \n        \n    )\n}",
        ),
    ];
    for (source, needle, presses, expected) in cases {
        let (lb, editor) = lang_editor(cx, "main.rs", source);
        let caret = source.find(needle).unwrap() + needle.len();
        set_caret(&editor, caret, cx);
        for _ in 0..presses {
            cx.update_entity(&editor, |e, cx| e.insert_newline(cx));
        }
        assert_eq!(buffer_text(&lb, cx), expected);
    }

    // 组合 excerpt 沿用源的 Tree-sitter 缩进查询
    let source = "fn main() {}\n";
    let caret = source.find('{').unwrap() + 1;
    let raw = Buffer::from_text(source.to_owned(), BufferConfig::default()).unwrap();
    let lb = cx.new(move |cx| {
        LanguageBuffer::new(
            raw,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(
            vec![ExcerptRange::new(
                lb.clone(),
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
    let editor = cx.new(move |cx| {
        let mut e = Editor::for_multi_buffer(combined, cx);
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(caret)), cx);
        e
    });
    cx.run_until_parked();
    cx.update_entity(&editor, |e, cx| e.insert_newline(cx));
    assert_eq!(buffer_text(&lb, cx), "fn main() {\n    \n}\n");
}
