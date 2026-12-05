use std::{path::PathBuf, sync::Arc};

use gpui::{Modifiers, TestAppContext, point, px};

use zcv_language::LanguageRegistry;
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, SoftWrapMode, UserSettings};
use zcv_text::{Buffer, BufferConfig, Edit, Line, TransactionMetadata};

use super::{
    super::{
        test_support::{diff_hunks, inject_editor_diff, test_buffer, test_file},
        *,
    },
    support::*,
};
use crate::display_map::{DisplayColumn, DisplayPoint, DisplayRow, test_support::TextBlockSource};

/// 压力回归：软换行 + Git diff 投影反复重建时，Wrap 变换输入必须始终等于 Tab 行数。
///
/// 每次工作区编辑都会触发 BufferDiff 重算与 diff 投影重建，产生一批结构编辑；
/// 这正是应用里"编辑带 diff 的文件"反复触发 canary 断言的路径。
#[gpui::test]
fn soft_wrap_diff_rebuild_keeps_wrap_input_coverage(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text: String = (0..200).map(|row| format!("s{row:03}\n")).collect();
    let buffer = test_buffer(cx, &text);
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    let source = buffer.clone();
    editor.update(cx, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    // base 与 working 在多处不同，产生多个 hunk，覆盖 diff 投影的结构增删。
    let base: String = (0..200)
        .map(|row| {
            if row % 13 == 0 {
                format!("b{row:03}\n")
            } else {
                format!("s{row:03}\n")
            }
        })
        .collect();
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from(base.as_str())),
        cx,
    );
    cx.run_until_parked();

    let mut len = text.len();
    for round in 0..200usize {
        let offset = (round * 13) % len.max(1);
        editor.update(cx, |editor, cx| {
            editor.multi_buffer.update(cx, |buffer, cx| {
                buffer
                    .edit(
                        vec![Edit::insert(MultiBufferOffset::new(offset).into(), "n\n").unwrap()],
                        TransactionMetadata::default(),
                        cx,
                    )
                    .expect("测试编辑应成功");
            });
        });
        len += 2;
        cx.run_until_parked();
    }
    cx.refresh().expect("压力编辑后的软换行帧应能完成布局");
}

#[gpui::test]
fn soft_wrap_renders_continuation_rows_and_click_hits_fragment(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 超长行（超出测试窗口宽度）在 editor-width 模式下拆成多个显示行。
    let buffer = test_buffer(cx, "    aaaa bbbb cccc dddd eeee ".repeat(10));
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    editor.update(cx, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
    });
    cx.run_until_parked();

    let (line_count, continuation_offset) = cx.read_entity(&editor, |editor, cx| {
        let line_count = editor.display_snapshot(cx).line_count();
        assert!(line_count > 1, "宽行应拆成多个显示行");
        let continuation = editor
            .display_snapshot(cx)
            .display_point_to_offset(DisplayPoint::new(DisplayRow::new(1), DisplayColumn::ZERO))
            .expect("续行行首应可映射");
        (line_count, continuation)
    });

    // 点击第二个显示行（行高约 26px），光标应落在续行片段起点。
    // x 越过 gutter（约 60px）进入文本区，落在第二个显示行内。
    cx.simulate_click(point(px(80.), px(30.)), Modifiers::default());
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            continuation_offset,
            "点击续行应把光标放到片段起点"
        );
    });
    assert!(line_count > 0);
}

#[gpui::test]
fn single_line_editor_never_wraps_and_follows_caret_horizontally(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let (_host, cx) = cx.add_window_view({
        let editor = editor.clone();
        |_, _| NarrowSingleLineHost { editor }
    });
    // 真实环境全局默认为 editor-width；单行输入必须免疫，否则长名称被切到可见范围外。
    editor.update(cx, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
        editor.set_text("抗突发错误光子太赫兹通信.md", cx);
    });
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.display_snapshot(cx).line_count(),
            1,
            "单行输入不应拆成多个显示行"
        );
        assert!(
            editor.scroll_offset().x > Pixels::ZERO,
            "超宽文本应水平滚动让光标可见，而不是换行隐藏前段"
        );
    });
}

#[gpui::test]
fn multibuffer_soft_wrap_uses_the_regular_display_map_pipeline(cx: &mut TestAppContext) {
    let settings = UserSettings {
        soft_wrap: SoftWrapMode::None,
        ..UserSettings::default()
    };
    cx.set_global(SettingsStore::new(settings));
    let source = test_buffer(
        cx,
        "    引擎内容很长，需要在多文件编辑器中正常软换行。".repeat(30),
    );
    source.update(cx, |source, cx| {
        source.file_updated(test_file(PathBuf::from("文档/引擎.md")), cx)
    });
    let source_end = cx.read_entity(&source, |source, _| source.len_bytes());
    let source_path = cx.read_entity(&source, |source, _| source.file_path().unwrap());
    let source_multi = source.clone();
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![ExcerptRange::new(
                source_multi,
                MultiBufferRange::new(MultiBufferOffset::ZERO, source_end)
                    .expect("完整片段范围应有效")
                    .into(),
                Vec::new(),
            )],
            cx,
        );
    });

    let (editor, cx) = cx.add_window_view({
        let combined = combined.clone();
        move |_, cx| Editor::for_multi_buffer(combined, cx)
    });
    cx.run_until_parked();
    let unwrapped_rows = cx.read_entity(&editor, |editor, cx| {
        editor.display_snapshot(cx).line_count()
    });

    editor.update(cx, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
    });
    cx.run_until_parked();
    let wrapped_rows = cx.read_entity(&editor, |editor, cx| {
        editor.display_snapshot(cx).line_count()
    });

    assert!(
        wrapped_rows > unwrapped_rows,
        "MultiBuffer 应经过与普通 Editor 相同的 WrapMap；{unwrapped_rows} -> {wrapped_rows}"
    );

    editor.update(cx, |editor, cx| editor.toggle_file_fold(&source_path, cx));
    let folded_rows = cx.read_entity(&editor, |editor, cx| {
        editor.display_snapshot(cx).line_count()
    });
    assert_eq!(folded_rows, 2, "整文件折叠后只保留两行高的 BufferHeader");

    editor.update(cx, |editor, cx| editor.toggle_file_fold(&source_path, cx));
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .line_count()),
        wrapped_rows,
        "再次点击 header chevron 应完整恢复 excerpts"
    );
}

#[gpui::test]
fn wrapped_multibuffer_reuses_block_rows_across_within_line_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = test_buffer(cx, "let alpha = 1;\nlet beta = 2;\n");
    first.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("a.rs")), cx)
    });
    let second = test_buffer(cx, "let gamma = 3;\n");
    second.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("b.rs")), cx)
    });

    let combined = cx.new(MultiBuffer::empty);
    let first_len = cx.read_entity(&first, |buffer, _| buffer.len_bytes());
    let second_len = cx.read_entity(&second, |buffer, _| buffer.len_bytes());
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![ExcerptRange::new(
                first.clone(),
                MultiBufferRange::new(MultiBufferOffset::ZERO, first_len)
                    .expect("完整片段范围应有效")
                    .into(),
                Vec::new(),
            )],
            cx,
        );
        combined.set_excerpts_for_path(
            vec![ExcerptRange::new(
                second.clone(),
                MultiBufferRange::new(MultiBufferOffset::ZERO, second_len)
                    .expect("完整片段范围应有效")
                    .into(),
                Vec::new(),
            )],
            cx,
        );
    });

    let (editor, cx) = cx.add_window_view({
        let combined = combined.clone();
        move |_, cx| Editor::for_multi_buffer(combined, cx)
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
    });
    cx.run_until_parked();

    let before = cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let mut rows = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
        let mut result = Vec::new();
        while let Some(row) = rows.next() {
            if let Some(block) = row.block() {
                result.push((
                    row.index().get(),
                    block.source.text_excerpt().path().to_path_buf(),
                ));
            }
        }
        result
    });
    assert_eq!(before.len(), 2, "两个文件各有一个 BufferHeader 块");

    // 同宽行内替换：断行结果不变，块布局应保持原样，只刷新片段视图。
    cx.update_entity(&first, |source, cx| {
        source
            .edit(
                [Edit::replace(
                    MultiBufferRange::new(MultiBufferOffset::new(4), MultiBufferOffset::new(9))
                        .expect("替换范围应有效")
                        .into(),
                    "ALPHA",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    let after = cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let mut rows = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
        let mut result = Vec::new();
        while let Some(row) = rows.next() {
            if let Some(block) = row.block() {
                result.push((
                    row.index().get(),
                    block.source.text_excerpt().path().to_path_buf(),
                ));
            }
        }
        result
    });
    assert_eq!(after, before);
}

#[gpui::test]
fn wrapped_multibuffer_relocates_blocks_when_wrap_rows_change(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = test_buffer(cx, "let alpha = 1;\nlet beta = 2;\n");
    first.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("a.rs")), cx)
    });
    let second = test_buffer(cx, "let gamma = 3;\n");
    second.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("b.rs")), cx)
    });

    let combined = cx.new(MultiBuffer::empty);
    let first_len = cx.read_entity(&first, |buffer, _| buffer.len_bytes());
    let second_len = cx.read_entity(&second, |buffer, _| buffer.len_bytes());
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![ExcerptRange::new(
                first.clone(),
                MultiBufferRange::new(MultiBufferOffset::ZERO, first_len)
                    .expect("完整片段范围应有效")
                    .into(),
                Vec::new(),
            )],
            cx,
        );
        combined.set_excerpts_for_path(
            vec![ExcerptRange::new(
                second.clone(),
                MultiBufferRange::new(MultiBufferOffset::ZERO, second_len)
                    .expect("完整片段范围应有效")
                    .into(),
                Vec::new(),
            )],
            cx,
        );
    });

    let (editor, cx) = cx.add_window_view({
        let combined = combined.clone();
        move |_, cx| Editor::for_multi_buffer(combined, cx)
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
    });
    cx.run_until_parked();

    let before = cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let mut rows = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
        let mut result = Vec::new();
        while let Some(row) = rows.next() {
            if let Some(block) = row.block() {
                result.push((
                    row.index().get(),
                    block.source.text_excerpt().path().to_path_buf(),
                ));
            }
        }
        result
    });
    assert_eq!(
        before,
        vec![(0, PathBuf::from("a.rs")), (5, PathBuf::from("b.rs"))]
    );

    // 在第一个文件首行后插入换行：a.rs 标题不动，b.rs 标题整体后移一行。
    cx.update_entity(&first, |source, cx| {
        source
            .edit(
                [Edit::insert(MultiBufferOffset::new(14).into(), "\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    let after = cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let mut rows = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
        let mut result = Vec::new();
        while let Some(row) = rows.next() {
            if let Some(block) = row.block() {
                result.push((
                    row.index().get(),
                    block.source.text_excerpt().path().to_path_buf(),
                ));
            }
        }
        result
    });
    assert_eq!(
        after,
        vec![(0, PathBuf::from("a.rs")), (6, PathBuf::from("b.rs"))]
    );
}

/// 回归：软换行开启、暂存 hunk 触发结构变更时，Wrap 的 Tab 点输入边界必须保持自洽。
#[gpui::test]
fn staging_a_hunk_with_soft_wrap_keeps_wrap_map_invariant(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let fill = "x".repeat(120);
    let mut working = String::new();
    let mut base = String::new();
    for index in 0..1500 {
        let (working_marker, base_marker) = if index == 750 {
            ("new", "old")
        } else {
            ("line", "line")
        };
        working.push_str(&format!("{working_marker} {index} {fill}\r\n"));
        base.push_str(&format!("{base_marker} {index} {fill}\r\n"));
    }
    let buffer = test_buffer(cx, &working);
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
    });
    cx.run_until_parked();
    cx.refresh().expect("软换行模式下的首帧应能完成布局");
    assert!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .is_wrapped()),
        "软换行模式必须让 WrapMap 进入带测量宽度的同步路径"
    );
    let source = buffer.clone();
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from(base)), cx);
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    cx.refresh().expect("展开 hunk 后的软换行帧应能完成布局");
    assert!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .is_wrapped()),
        "展开 hunk 后软换行必须保留"
    );
    // 暂存后重新注入：旧侧 excerpt 被移除，工作区与 index 基线一致。
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from(working)), cx);
    cx.run_until_parked();
    cx.refresh()
        .expect("暂存刷新后的软换行 diff 视图应能完成布局");
    assert!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .is_wrapped()),
        "暂存 hunk 后组合文档的软换行必须保留"
    );
}

/// 中文 CRLF 输入进入源文档与 diff 后统一为 LF；切换 hunk 时显示坐标仍落在行内容内。
#[gpui::test]
fn soft_wrap_cjk_normalized_input_stays_inside_line_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let fill = "中文注释内容".repeat(160);
    let mut working = String::new();
    let mut base = String::new();
    for index in 0..60 {
        if index == 30 {
            working.push_str("新增\t中文交内容\r\n");
            base.push_str("旧\t中文交内容\r\n");
        } else {
            working.push_str(&format!("行 {index} {fill}\r\n"));
            base.push_str(&format!("行 {index} {fill}\r\n"));
        }
    }
    let buffer = test_buffer(cx, &working);
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
    });
    cx.run_until_parked();
    cx.refresh().expect("首帧");
    let source = buffer.clone();
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from(base)), cx);
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    cx.refresh().expect("展开 hunk 后");
    cx.read_entity(&editor, |editor, cx| {
        let display = editor.display_snapshot(cx);
        let len = display.buffer_snapshot().len_bytes().get();
        for offset in 0..len {
            let _ = display.offset_to_display_point(MultiBufferOffset::new(offset));
            if let Ok(range) = MultiBufferRange::new(
                MultiBufferOffset::new(offset),
                MultiBufferOffset::new((offset + 1).min(len)),
            ) {
                let _ = display.project_text_range(range);
            }
        }
    });
}

/// 回归：暂存"删除型" hunk 会移除旧侧 excerpt、让组合文档行数减少，
/// 软换行下的 Wrap 变换树必须跟着收缩，不能保留旧覆盖。
#[gpui::test]
fn staging_a_deleted_hunk_with_soft_wrap_keeps_wrap_map_invariant(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let fill = "x".repeat(120);
    let mut working = String::new();
    let mut base = String::new();
    for index in 0..1500 {
        if index == 750 {
            // 只有 base / index 有这一行；工作区删除了它。
            base.push_str(&format!("deleted {index} {fill}\r\n"));
        } else {
            working.push_str(&format!("line {index} {fill}\r\n"));
            base.push_str(&format!("line {index} {fill}\r\n"));
        }
    }
    let buffer = test_buffer(cx, &working);
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
    });
    cx.run_until_parked();
    cx.refresh().expect("软换行模式下的首帧应能完成布局");
    let source = buffer.clone();
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from(base)), cx);
    assert!(
        cx.read_entity(&editor, |editor, cx| !diff_hunks(editor, cx).is_empty()),
        "必须先出现删除型 hunk"
    );
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    cx.refresh().expect("展开 hunk 后的软换行帧应能完成布局");
    // 暂存：旧侧 excerpt 被移除，组合文档行数减少 1。
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from(working)), cx);
    cx.run_until_parked();
    cx.refresh()
        .expect("暂存删除型 hunk 后的软换行 diff 视图应能完成布局");
}

#[gpui::test]
fn folding_a_section_with_soft_wrap_enabled_keeps_wrap_map_invariant(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 软换行先开启、再折叠：结构编辑必须让 Wrap 变换树的 input 行数等于折叠后的 tab 行数。
    let text = "# 架构决策记录\n\n第一段正文。\n\n第二段正文。\n\n第三段正文。\n";
    let buffer = Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("Buffer");
    let source = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("docs/架构决策记录.md"))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let source = source.clone();
        move |_, cx| Editor::from_language_buffer(source, EditorMode::Full, cx)
    });
    cx.run_until_parked();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx);
    });
    cx.run_until_parked();
    cx.update_entity(&editor, |editor, cx| {
        editor.toggle_fold_at_line(Line::ZERO, cx);
    });
    cx.run_until_parked();
    assert!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .fold_anchor_lines()
            .contains(&Line::ZERO)),
        "折叠入口行应保持折叠"
    );
}
