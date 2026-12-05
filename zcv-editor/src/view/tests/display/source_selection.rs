use std::{path::PathBuf, sync::Arc};

use gpui::TestAppContext;

use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkKind, DiffHunkStaging};
use zcv_language::LanguageRegistry;
use zcv_multi_buffer::{
    DiffExcerptRanges, DiffFile, DisplayHunk, ExcerptRange, MultiBuffer, MultiBufferOffset,
    MultiBufferRange,
};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::super::{
    test_support::{
        buffer_text, diff_hunk_expanded, inject_editor_diff, inject_file_diff, test_buffer,
        test_file,
    },
    *,
};

/// 读取主光标所在投影偏移对应的源位置。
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

/// 带文件路径的测试源：diff 旧侧源复用同一路径，展开旧侧时路径身份才能一致。
fn test_file_buffer(cx: &mut TestAppContext, path: &str, text: &str) -> Entity<LanguageBuffer> {
    let buffer =
        Buffer::from_text(text.to_string(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from(path))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    })
}

/// 构造组合文档的文件差异项。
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
                path,
                language_registry,
                key: 0,
            },
            cx,
        )
    });
    DiffFile {
        diff,
        display_path: PathBuf::from("src/a.rs"),
        excerpt_ranges: DiffExcerptRanges::FullFile,
    }
}

#[gpui::test]
fn toggle_fold_collapses_and_expands_the_cursor_block(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    cx.run_until_parked();
    // 语法候选不做持久缓存，而是在显示层请求入口行时即时生成。
    assert!(cx.read_entity(&editor, |editor, cx| {
        editor
            .display_snapshot(cx)
            .crease_at_line(Line::ZERO)
            .is_some()
    }));
    assert!(cx.read_entity(&editor, |editor, cx| {
        editor
            .display_snapshot(cx)
            .crease_at_line(Line::new(3))
            .is_some()
    }));

    // 折叠 fn main（入口行 0）：隐藏块内 2 行，无占位行，总行数 6 → 4。
    editor.update(cx, |editor, cx| editor.toggle_fold_at_line(Line::ZERO, cx));
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .line_count()),
        4
    );
    assert!(cx.read_entity(&editor, |editor, cx| {
        editor
            .display_snapshot(cx)
            .fold_anchor_lines()
            .contains(&Line::ZERO)
    }));

    // 再次切换：展开，恢复 6 行。
    editor.update(cx, |editor, cx| editor.toggle_fold_at_line(Line::ZERO, cx));
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .line_count()),
        6
    );
    assert!(!cx.read_entity(&editor, |editor, cx| {
        editor
            .display_snapshot(cx)
            .fold_anchor_lines()
            .contains(&Line::ZERO)
    }));
}

/// 回归：多文件编辑器中 cursor_text 必须显示源文件的真实行（1 起始）。
///
/// `source_start_line` 约定为 1 起始（gutter、悬浮标题直接使用），光标显示不得再次 +1，否则会显示成比实际大 1 的行号。
#[gpui::test]
fn cursor_text_maps_excerpt_output_to_real_source_line(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 源文件 8 行（0 起始 0..7）；excerpt 只取 0 起始第 5、6 行（a5 / a6）。
    let source = test_buffer(cx, "a0\na1\na2\na3\na4\na5\na6\n");
    source.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let source_multi = source;
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(vec![ExcerptRange::line_range(source_multi, 5..7, cx)], cx);
    });
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));

    editor.update(cx, |editor, cx| {
        // excerpt 首行对应源文件第 6 行（1 起始）。
        editor.select_byte_range(0..0, cx);
        assert_eq!(editor.cursor_text(cx), "6:1");
        // 源文件第 7 行第 2 列（1 起始）。
        editor.select_byte_range(4..4, cx);
        assert_eq!(editor.cursor_text(cx), "7:2");
    });

    // 单文件文档：组合坐标即源坐标（0 起始 → 1 起始显示）。
    let single_buffer = test_buffer(cx, "x\ny\n");
    let single = cx.new(|cx| Editor::for_language_buffer(single_buffer, cx));
    single.update(cx, |editor, cx| {
        editor.select_byte_range(2..2, cx);
        assert_eq!(editor.cursor_text(cx), "2:1");
    });
}

/// 整文件作为可编辑工作区 excerpt，展开的 Deleted hunk 作为只读 HEAD excerpt 插入删除点（工作区切分拼接）：
/// 光标可停在 HEAD 行、显示修订行列、工作区可编辑写回。
#[gpui::test]
fn materialized_deleted_excerpt_keeps_editing_and_cursor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 工作区（新侧）与 HEAD（旧侧，含被删行 old1/old2）。
    let work = test_buffer(cx, "a\nb\nc");
    work.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        let file = diff_file(work.clone(), "a\nold1\nold2\nb\nc", cx);
        combined.set_diff_hunks_expanded_by_default(true, cx);
        combined.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));

    // 组合文本：HEAD 旧行插在删除点；普通 excerpt 保留源文本原样（末尾无多余换行）。
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nold1\nold2\nb\nc");
    });
    // 光标可移动到 HEAD 行（组合 offset 2 = "old1"），并显示 HEAD 修订行列（第 2 行，1 起始）。
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(2..2, cx);
        assert_eq!(editor.cursor_text(cx), "2:1");
        // HEAD 第二行（old2）行首：修订第 3 行。
        editor.select_byte_range(7..7, cx);
        assert_eq!(editor.cursor_text(cx), "3:1");
    });
    // 工作区 excerpt 仍可编辑并写回工作区文件（"b" → "B"）。
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(12..13, cx);
        editor.replace_text(None, "B", cx);
    });
    assert_eq!(buffer_text(&work, cx), "a\nB\nc");
}

/// 回归：组合文档删除整行后，完整文档投影与源光标保持一致。
#[gpui::test]
fn combined_diff_dirty_edit_keeps_document_and_cursor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working_text = "L0\nL1\nL2\nL3\nADDED\nL5\nL6\nL7\nL8\n";
    let head_text = "L0\nL1\nL2\nL3\nL5\nL6\nL7\nL8\n";

    // 普通组合文档的范围由文档构造方提供；Git 项目视图另在视图装配处传入裁剪范围。
    let source = test_buffer(cx, working_text);
    source.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let combined_source = source.clone();
    let combined = cx.new(|cx| MultiBuffer::singleton(combined_source.clone(), cx));
    combined.update(cx, |combined, cx| {
        combined.set_diff_files(vec![diff_file(combined_source, head_text, cx)], cx);
    });
    // diff 后台计算完成后投影才可用；组合文档断言前等待落定。
    cx.run_until_parked();
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));

    // 普通组合文档仍展示完整工作区文本。
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), working_text);
    });

    // 删除工作区中的 L2 行。
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(6..9, cx);
        editor.replace_text(None, "", cx);
    });
    // dirty source 的文本增量先更新投影；等待 diff 结果到达后再检查光标。
    cx.run_until_parked();

    assert_eq!(
        buffer_text(&source, cx),
        "L0\nL1\nL3\nADDED\nL5\nL6\nL7\nL8\n"
    );
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "L0\nL1\nL3\nADDED\nL5\nL6\nL7\nL8\n");
        // 光标仍绑定删除后的源位置。
        let selections = editor.selections(cx);
        let caret = selections.primary();
        assert!(caret.is_caret(), "删除后应为单光标");
        assert_eq!(caret.head(), MultiBufferOffset::new(6));
    });
}

/// 回归：组合文档折叠/展开 hunk 触发投影整体重建后，光标必须停在同一逻辑源位置，而不是被重置到投影开头——与普通编辑器折叠不移动光标的行为保持一致。
#[gpui::test]
fn combined_diff_toggle_hunk_keeps_cursor_at_same_source_position(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..1,
            old_range: 1..3,
            kind: DiffHunkKind::Deleted,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("a\nold1\nold2\nc")),
        cx,
    );

    // 折叠态：光标停在工作区源 "b" 行首（源 offset 2，折叠投影 offset 2）。
    editor.update(cx, |editor, cx| editor.select_byte_range(2..2, cx));
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nb\nc");
        let selections = editor.selections(cx);
        assert_eq!(selections.primary().head(), MultiBufferOffset::new(2));
    });

    // 展开 Deleted hunk：只读旧行插入删除点，投影整体重建（reload，版本重置）。
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();

    // 工作区源未变，"b" 行首仍是源 offset 2；新投影中它落在 offset 12。
    // 光标必须跟随源位置到 12，而不是被重建重置到投影开头 offset 0（"a" 行首）。
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nold1\nold2\nb\nc");
        let selections = editor.selections(cx);
        let caret = selections.primary();
        assert!(caret.is_caret(), "折叠/展开后应保持单光标");
        assert_eq!(caret.head(), MultiBufferOffset::new(12));
    });
}

/// 回归：组合文档下工作区源被外部编辑（非经编辑器）时，光标必须像普通编辑器一样跟随到同一逻辑源位置，而不是被投影重建重置到开头——与普通编辑器 external_reload 行为一致（参见 actions_tests::external_reload_moves_selection_through_diff）。
#[gpui::test]
fn external_source_edit_moves_combined_diff_cursor_like_plain_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha\nbravo\ncharlie");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 2..2,
            old_range: 2..3,
            kind: DiffHunkKind::Deleted,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("alpha\nbravo\nold\ncharlie")),
        cx,
    );

    // 折叠态投影显示整个工作区文件；光标停在 "charlie" 行内 "ch" 之后（投影 offset 14）。
    editor.update(cx, |editor, cx| editor.select_byte_range(14..14, cx));
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "alpha\nbravo\ncharlie");
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(14)
        );
    });

    // 外部在 "bravo" 与 "charlie" 之间插入整行 "NEW"：hunk 位置随源下移，组合投影按增量更新。
    cx.update_entity(&buffer, |buffer, cx| {
        buffer
            .replace_text("alpha\nbravo\nNEW\ncharlie".to_owned(), cx)
            .expect("外部 reload 应成功");
    });
    cx.run_until_parked();

    // 光标必须跟随 "charlie" 下移 4 字节到 offset 18（源忠实），而不是被重建重置到投影开头。
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "alpha\nbravo\nNEW\ncharlie");
        let selections = editor.selections(cx);
        let caret = selections.primary();
        assert!(caret.is_caret(), "外部编辑后应保持单光标");
        assert_eq!(caret.head(), MultiBufferOffset::new(18));
    });
}

/// 回归：组合文档局部删除后，undo/redo 恢复全文与同一源位置的选择。
#[gpui::test]
fn combined_diff_undo_redo_restores_cursor_parity_with_plain_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working_text = "L0\nL1\nL2\nL3\nADDED\nL5\nL6\nL7\nL8\n";
    let head_text = "L0\nL1\nL2\nL3\nL5\nL6\nL7\nL8\n";
    let source = test_buffer(cx, working_text);
    source.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let combined_source = source.clone();
    let combined = cx.new(|cx| MultiBuffer::singleton(combined_source.clone(), cx));
    combined.update(cx, |combined, cx| {
        combined.set_diff_files(vec![diff_file(combined_source, head_text, cx)], cx);
    });
    // diff 后台计算完成后投影才可用；组合文档断言前等待落定。
    cx.run_until_parked();
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));

    // 删除 L2 行，全文投影中的位置与工作区源一致。
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(6..9, cx);
        editor.replace_text(None, "", cx);
    });
    // 等待后台 diff 结果到达。
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "L0\nL1\nL3\nADDED\nL5\nL6\nL7\nL8\n");
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(6)
        );
    });

    // undo 恢复源文本和原选择。
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    cx.run_until_parked();
    assert_eq!(buffer_text(&source, cx), working_text);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), working_text);
        let selections = editor.selections(cx);
        assert_eq!(selections.primary().tail(), MultiBufferOffset::new(6));
        assert_eq!(selections.primary().head(), MultiBufferOffset::new(9));
    });

    // redo 再次删除并恢复删除落点。
    cx.update_entity(&editor, |editor, cx| editor.redo(cx));
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "L0\nL1\nL3\nADDED\nL5\nL6\nL7\nL8\n");
        let selections = editor.selections(cx);
        let caret = selections.primary();
        assert!(caret.is_caret(), "redo 后应为删除落点的单光标");
        assert_eq!(caret.head(), MultiBufferOffset::new(6));
    });
}

/// 回归：diff 展开/折叠只重建投影拓扑，选区按源 Anchor 解析到同一源位置。
#[gpui::test]
fn diff_expansion_preserves_selection_source_anchor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_file_buffer(cx, "src/a.rs", "a\nworking\nc\n");
    let editor = cx.new(|cx| Editor::from_language_buffer(source.clone(), EditorMode::Full, cx));
    inject_file_diff(&editor, &source, Arc::from("a\nold\nc\n"), cx);

    editor.update(cx, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
    });
    let before = caret_source_range(&editor, cx);

    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();

    assert_eq!(
        cx.read_entity(&editor, diff_hunk_expanded),
        vec![true],
        "切换后 hunk 应处于展开态"
    );
    assert_eq!(
        caret_source_range(&editor, cx),
        before,
        "展开/折叠重建投影后，选区源位置不得改变"
    );
}

/// 回归：提交暂存内容后 ProjectDiff 的 diff 输入会变为空，但 Editor 仍沿同一条
/// 选区与渲染管线读取空投影，不能因原 source Anchor 已退出投影而崩溃。
#[gpui::test]
fn empty_diff_projection_keeps_selection_at_the_structural_boundary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_file_buffer(cx, "src/a.rs", "a\nworking\nc\n");
    let combined = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    inject_file_diff(&editor, &source, Arc::from("a\nold\nc\n"), cx);

    editor.update(cx, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
        editor.set_diff_files(Vec::new(), cx);
    });

    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.display_snapshot(cx).buffer_snapshot().len_bytes(),
            MultiBufferOffset::ZERO,
            "提交后没有剩余 diff 时组合投影必须为空"
        );
        assert_eq!(
            editor.selections(cx),
            SelectionSet::caret(MultiBufferOffset::ZERO),
            "退出投影的选区必须定位到空投影的唯一结构边界"
        );
        assert!(
            editor.render_snapshot(cx).len_bytes() == MultiBufferOffset::ZERO,
            "渲染读取空投影时不得再触发选区 Anchor panic"
        );
    });
}

/// 回归：外部源变更后选区源 Anchor 按当前快照解析，重建投影后仍落在同一逻辑源位置。
#[gpui::test]
fn external_source_change_advances_selection_source_anchor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_file_buffer(cx, "src/a.rs", "a\nworking\nc\n");
    let editor = cx.new(|cx| Editor::from_language_buffer(source.clone(), EditorMode::Full, cx));
    inject_file_diff(&editor, &source, Arc::from("a\nold\nc\n"), cx);

    editor.update(cx, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
    });
    assert_eq!(
        caret_source_range(&editor, cx),
        TextRange::new(ByteOffset::new(2), ByteOffset::new(2)).unwrap()
    );

    // 外部（未经本编辑器）在源开头插入 "prefix\n"，光标源位置应随源变更右移 7 字节。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("外部源编辑应成功");
        cx.notify();
    });
    cx.run_until_parked();

    assert_eq!(
        caret_source_range(&editor, cx),
        TextRange::new(ByteOffset::new(9), ByteOffset::new(9)).unwrap(),
        "外部源变更后选区源 Anchor 应按当前快照解析到同一逻辑位置"
    );
}
