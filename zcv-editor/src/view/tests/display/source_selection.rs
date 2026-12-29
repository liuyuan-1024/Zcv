use std::{path::PathBuf, sync::Arc};

use gpui::TestAppContext;

use zcv_buffer_diff::{BufferDiff, BufferDiffInput};
use zcv_multi_buffer::{
    DiffExcerptRanges, DiffFile, ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange,
};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::super::{
    test_support::{
        buffer_text, diff_hunk_expanded, inject_file_diff, test_buffer, test_file_buffer,
    },
    *,
};

fn caret_source_range(editor: &Entity<Editor>, cx: &TestAppContext) -> TextRange {
    cx.read_entity(editor, |editor, cx| {
        let caret = editor.selections(cx).primary().head();
        editor
            .multi_buffer()
            .read(cx)
            .location_for_range(MultiBufferRange::new(caret, caret).unwrap())
            .expect("光标必须落在可见 excerpt 内")
            .source_range
    })
}

fn diff_file(
    working: Entity<LanguageBuffer>,
    base_text: &str,
    cx: &mut gpui::Context<MultiBuffer>,
) -> DiffFile {
    let path = PathBuf::from("src/a.rs");
    let language_registry = working.read(cx).language_registry();
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                operations: None,
                working,
                base_text: Some(Arc::from(base_text)),
                index_text: None,
                path: path.clone(),
                language_registry,
                key: 0,
            },
            cx,
        )
    });
    DiffFile {
        diff,
        display_path: path,
        excerpt_ranges: DiffExcerptRanges::FullFile,
    }
}

fn plain_diff_editor(
    cx: &mut TestAppContext,
    working: &str,
    base: &str,
) -> (Entity<LanguageBuffer>, Entity<Editor>) {
    let source = test_file_buffer(cx, "src/a.rs", working);
    let editor = cx.new(|cx| Editor::from_language_buffer(source.clone(), EditorMode::Full, cx));
    inject_file_diff(&editor, &source, Arc::from(base), cx);
    (source, editor)
}

#[gpui::test]
fn fold_toggle_and_excerpt_source_coordinates(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 折叠与展开切换。
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let buffer = test_file_buffer(cx, "main.rs", text);
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx));
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let snap = e.display_snapshot(cx);
        assert!(snap.crease_at_line(Line::ZERO).is_some());
        assert!(snap.crease_at_line(Line::new(3)).is_some());
    });
    editor.update(cx, |e, cx| e.toggle_fold_at_line(Line::ZERO, cx));
    cx.read_entity(&editor, |e, cx| {
        let snap = e.display_snapshot(cx);
        assert_eq!(snap.line_count(), 4);
        assert!(snap.fold_anchor_lines().contains(&Line::ZERO));
    });
    editor.update(cx, |e, cx| e.toggle_fold_at_line(Line::ZERO, cx));
    cx.read_entity(&editor, |e, cx| {
        let snap = e.display_snapshot(cx);
        assert_eq!(snap.line_count(), 6);
        assert!(!snap.fold_anchor_lines().contains(&Line::ZERO));
    });

    // 多文件 excerpt 与单文件的 cursor_text 均映射到真实源行（1 起始）。
    let source = test_file_buffer(cx, "src/a.rs", "a0\na1\na2\na3\na4\na5\na6\n");
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |mb, cx| {
        mb.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 5..7, cx)], cx);
    });
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));
    editor.update(cx, |e, cx| {
        e.select_byte_range(0..0, cx);
        assert_eq!(e.cursor_text(cx), "6:1");
        e.select_byte_range(4..4, cx);
        assert_eq!(e.cursor_text(cx), "7:2");
    });
    let single_buf = test_buffer(cx, "x\ny\n");
    let single = cx.new(|cx| Editor::for_language_buffer(single_buf, cx));
    single.update(cx, |e, cx| {
        e.select_byte_range(2..2, cx);
        assert_eq!(e.cursor_text(cx), "2:1");
    });

    // 物化的 Deleted hunk：光标可停在 HEAD 行显示修订行列，工作区仍可编辑写回。
    let work = test_file_buffer(cx, "src/a.rs", "a\nb\nc");
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |mb, cx| {
        let file = diff_file(work.clone(), "a\nold1\nold2\nb\nc", cx);
        mb.set_diff_hunks_expanded_by_default(true, cx);
        mb.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.text(cx)),
        "a\nold1\nold2\nb\nc"
    );
    editor.update(cx, |e, cx| {
        e.select_byte_range(2..2, cx);
        assert_eq!(e.cursor_text(cx), "2:1");
        e.select_byte_range(7..7, cx);
        assert_eq!(e.cursor_text(cx), "3:1");
        e.select_byte_range(12..13, cx);
        e.replace_text(None, "B", cx);
    });
    assert_eq!(buffer_text(&work, cx), "a\nB\nc");
}

#[gpui::test]
fn combined_diff_dirty_edit_and_undo_redo_preserve_cursor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working = "L0\nL1\nL2\nL3\nADDED\nL5\nL6\nL7\nL8\n";
    let head = "L0\nL1\nL2\nL3\nL5\nL6\nL7\nL8\n";
    let after_delete = "L0\nL1\nL3\nADDED\nL5\nL6\nL7\nL8\n";

    let source = test_file_buffer(cx, "src/a.rs", working);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    combined.update(cx, |mb, cx| {
        mb.set_diff_files(vec![diff_file(source.clone(), head, cx)], cx);
    });
    cx.run_until_parked();
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));
    assert_eq!(cx.read_entity(&editor, |e, cx| e.text(cx)), working);

    // 删除 L2 行，等待后台 diff 完成后验证文本与光标。
    editor.update(cx, |e, cx| {
        e.select_byte_range(6..9, cx);
        e.replace_text(None, "", cx);
    });
    cx.run_until_parked();
    assert_eq!(buffer_text(&source, cx), after_delete);
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), after_delete);
        let caret = *e.selections(cx).primary();
        assert!(caret.is_caret());
        assert_eq!(caret.head(), MultiBufferOffset::new(6));
    });

    // undo 恢复全文与原选区；redo 再次删除并恢复删除落点。
    cx.update_entity(&editor, |e, cx| e.undo(cx));
    cx.run_until_parked();
    assert_eq!(buffer_text(&source, cx), working);
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), working);
        let primary = *e.selections(cx).primary();
        assert_eq!(primary.tail(), MultiBufferOffset::new(6));
        assert_eq!(primary.head(), MultiBufferOffset::new(9));
    });

    cx.update_entity(&editor, |e, cx| e.redo(cx));
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), after_delete);
        let caret = *e.selections(cx).primary();
        assert!(caret.is_caret());
        assert_eq!(caret.head(), MultiBufferOffset::new(6));
    });
}

#[gpui::test]
fn diff_projection_rebuilds_and_external_edits_preserve_source_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 展开 Deleted hunk 重建投影后，光标跟随同一逻辑源位置（2 -> 12）。
    let (_, editor) = plain_diff_editor(cx, "a\nb\nc", "a\nold1\nold2\nc");
    editor.update(cx, |e, cx| e.select_byte_range(2..2, cx));
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), "a\nb\nc");
        assert_eq!(e.selections(cx).primary().head(), MultiBufferOffset::new(2));
    });
    editor.update(cx, |e, cx| e.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), "a\nold1\nold2\nb\nc");
        let caret = *e.selections(cx).primary();
        assert!(caret.is_caret());
        assert_eq!(caret.head(), MultiBufferOffset::new(12));
    });

    // 外部源 replace_text 更新后，光标随源文本下移（14 -> 18）。
    let (source, editor) =
        plain_diff_editor(cx, "alpha\nbravo\ncharlie", "alpha\nbravo\nold\ncharlie");
    editor.update(cx, |e, cx| e.select_byte_range(14..14, cx));
    cx.update_entity(&source, |b, cx| {
        b.replace_text("alpha\nbravo\nNEW\ncharlie".to_owned(), cx)
            .unwrap();
    });
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), "alpha\nbravo\nNEW\ncharlie");
        let caret = *e.selections(cx).primary();
        assert!(caret.is_caret());
        assert_eq!(caret.head(), MultiBufferOffset::new(18));
    });

    // 展开 Modified hunk 保持选区源 Anchor 不变；外部源前缀插入推进源 Anchor（2 -> 9）。
    let (source, editor) = plain_diff_editor(cx, "a\nworking\nc\n", "a\nold\nc\n");
    editor.update(cx, |e, cx| {
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
    });
    let before = caret_source_range(&editor, cx);
    assert_eq!(
        before,
        TextRange::new(ByteOffset::new(2), ByteOffset::new(2)).unwrap()
    );
    editor.update(cx, |e, cx| e.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    assert_eq!(cx.read_entity(&editor, diff_hunk_expanded), vec![true]);
    assert_eq!(
        caret_source_range(&editor, cx),
        before,
        "展开/折叠重建投影后，选区源位置不得改变"
    );

    cx.update_entity(&source, |s, cx| {
        s.edit(
            [Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        caret_source_range(&editor, cx),
        TextRange::new(ByteOffset::new(9), ByteOffset::new(9)).unwrap(),
        "外部源变更后选区源 Anchor 应按当前快照解析到同一逻辑位置"
    );

    // 清空 diff 输入后空投影不 panic，选区落到唯一结构边界 ZERO。
    let source = test_file_buffer(cx, "src/a.rs", "a\nworking\nc\n");
    let combined = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    inject_file_diff(&editor, &source, Arc::from("a\nold\nc\n"), cx);
    editor.update(cx, |e, cx| {
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
        e.set_diff_files(Vec::new(), cx);
    });
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.display_snapshot(cx).buffer_snapshot().len_bytes(),
            MultiBufferOffset::ZERO
        );
        assert_eq!(
            e.selections(cx),
            SelectionSet::caret(MultiBufferOffset::ZERO)
        );
        assert_eq!(e.text_snapshot(cx).len_bytes(), MultiBufferOffset::ZERO);
    });
}
