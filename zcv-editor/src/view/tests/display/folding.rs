use std::{path::PathBuf, sync::Arc};

use gpui::{Modifiers, TestAppContext, point, px};

use zcv_buffer_diff::DiffHunkKind;
use zcv_multi_buffer::{MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, Edit, Line, TransactionMetadata};

use super::super::{
    test_support::{
        buffer_text, diff_hunk_expanded, diff_hunk_old_ranges, diff_hunk_word_diffs, diff_hunks,
        focus_editor, inject_editor_diff, test_buffer, test_file,
    },
    *,
};
use crate::display_map::{
    DisplayColumn, DisplayPoint, DisplayRow, DisplayRowEvent, HighlightStyles,
    test_support::{WrapRowKind, hunk_rendering, projected_line_text, resolved_hunks},
};
use crate::test_support::test_registry;

/// 折叠占位符的渲染描述：取首个占位符 chunk 的 renderer。
fn first_placeholder_renderer(
    display: &DisplaySnapshot,
) -> Option<crate::display_map::ChunkRenderer> {
    let mut renderer = None;
    display
        .chunks(
            DisplayRow::ZERO..DisplayRow::new(display.line_count()),
            HighlightStyles::default(),
            None,
        )
        .for_each_row(|event| {
            if let DisplayRowEvent::Text { chunks, .. } = event {
                for chunk in chunks {
                    if chunk.is_placeholder && renderer.is_none() {
                        renderer = chunk.renderer.clone();
                    }
                }
            }
        });
    renderer
}

#[gpui::test]
fn clicking_deep_after_fold_preserves_the_visual_column(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let mut text = String::from(
        "[\n  {\n    \"context\": \"menu\",\n    \"bindings\": {\n      \"up\": \"menu::SelectPrevious\",\n      \"down\": \"menu::SelectNext\",\n      \"enter\": \"menu::Confirm\",\n      \"escape\": \"menu::Cancel\"\n    }\n  },\n  {\n    \"context\": \"Editor\",\n    \"bindings\": {\n",
    );
    for i in 0..60 {
        text.push_str(&format!("      \"key-{i}\": \"editor::Action{i}\",\n"));
    }
    text.push_str(
        "      \"alt-cmd-right\": \"结构化选择：选择更大的或更小的语法节点\"\n    }\n  }\n]\n",
    );
    let raw_buffer =
        Buffer::from_text(text.clone(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw_buffer,
            Some(test_file(PathBuf::from("fixture.json"))),
            test_registry(),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let language_buffer = language_buffer.clone();
        move |_, cx| Editor::from_language_buffer(language_buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();

    editor.update(cx, |editor, cx| {
        editor.toggle_fold_at_line(Line::new(1), cx)
    });
    cx.refresh().expect("折叠后的编辑器应能刷新");

    let target_offset =
        MultiBufferOffset::new(text.find("结构化选择").expect("测试文本应包含 结构化选择"));
    let target_end = MultiBufferOffset::new(target_offset.get() + "结构化选择".len());
    // 目标文本可能仍在视口外（折叠块较小时）；
    // 显式滚动到目标行，不依赖"折叠大块恰好把目标拉进视口"的偶然布局。
    let target_top = cx.read_entity(&editor, |editor, cx| {
        let row = editor
            .display_snapshot(cx)
            .offset_to_display_point_with_bias(target_end, crate::display_map::DisplayBias::Right)
            .expect("目标文本应有显示位置")
            .row()
            .get();
        let line_height = editor
            .input_layout
            .as_ref()
            .expect("刷新后应有输入命中布局")
            .line_height();
        line_height * row as f32
    });
    editor.update(cx, |editor, cx| editor.scroll_to(target_top, cx));
    cx.refresh().expect("滚动后的编辑器应能刷新");

    let (click, line_height) = cx.read_entity(&editor, |editor, _| {
        let layout = editor
            .input_layout
            .as_ref()
            .expect("刷新后应有输入命中布局");
        (
            layout
                .caret_position_for_offset(target_end)
                .expect("折叠块后的目标文本应有可见位置"),
            layout.line_height(),
        )
    });
    cx.simulate_click(
        point(click.x + px(1.), click.y + line_height * 0.5),
        Modifiers::default(),
    );

    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            target_end,
            "折叠块后的点击必须保持视觉列，不能把 结构化选择 命中到 选择 后面"
        );
    });
}

#[gpui::test]
fn indent_guides_follow_the_editor_fold_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "fn main() {\n    if true {\n        let x = 1;\n    }\n}\n";
    let raw =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx));
    cx.run_until_parked();

    let guides = cx.read_entity(&editor, |editor, cx| {
        editor.indent_guides(Line::ZERO..Line::new(6), cx)
    });
    assert_eq!(guides.len(), 2);
    assert!(guides.iter().any(|guide| guide.depth == 1));

    editor.update(cx, |editor, cx| editor.toggle_fold_at_line(Line::ZERO, cx));
    cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let guides = editor.indent_guides(Line::ZERO..Line::new(6), cx);
        assert!(snapshot.line_count() < 6, "折叠必须改变显示行数");
        assert!(
            guides.iter().all(|guide| guide.depth == 0),
            "折叠后引导线：{guides:?}"
        );
    });
}

#[gpui::test]
fn toggling_crease_renders_ellipsis_element(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "fn main() {\n    let x = 1;\n}\n";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let language_buffer = language_buffer.clone();
        move |_, cx| Editor::from_language_buffer(language_buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();

    editor.update(cx, |editor, cx| editor.toggle_fold_at_line(Line::ZERO, cx));
    let crease_renderer = cx.read_entity(&editor, |editor, cx| {
        first_placeholder_renderer(&editor.display_snapshot(cx))
    });
    let crease_renderer = crease_renderer.expect("crease 折叠必须产生占位符元素片段");
    let crease_is_ellipsis = cx.update(|_window, cx| {
        (crease_renderer.render)(cx)
            .downcast_mut::<gpui::Div>()
            .is_some()
    });
    assert!(crease_is_ellipsis, "折叠指示触发的折叠应渲染省略号元素");
}

#[gpui::test]
fn clicking_the_crease_toggles_fold_without_selecting_the_line(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let language_buffer = language_buffer.clone();
        move |_, cx| Editor::from_language_buffer(language_buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();

    let initial_selection = SelectionSet::caret(MultiBufferOffset::new(3));
    editor.update(cx, |editor, cx| {
        editor.set_selections(initial_selection.clone(), cx);
    });

    // 默认测试字体下，首行 crease 位于 gutter 右侧的折叠指示列中心。
    cx.simulate_click(point(px(54.), px(12.)), Modifiers::default());

    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.display_snapshot(cx).line_count(),
            4,
            "点击 crease 应折叠首个函数"
        );
        assert_eq!(
            editor.selections(cx),
            initial_selection,
            "crease 点击不应继续冒泡成 gutter 整行选择"
        );
    });
}

#[gpui::test]
fn expanding_diff_hunk_preserves_code_fold(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 展开 diff hunk 只是重排组合文本，不得把已折叠的代码展开。
    let working = "fn main() {\n    let a = 1;\n    let b = 2;\n}\nfn other() {\n    let x = 1;\n    let y = 2;\n}\n";
    let base = "fn main() {\n    let a = 1;\n    let b = 99;\n}\nfn other() {\n    let x = 1;\n    let y = 2;\n}\n";
    let buffer = test_buffer(cx, working);
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/main.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from(base)), cx);
    cx.run_until_parked();

    editor.update(cx, |editor, cx| {
        editor.toggle_fold_at_line(Line::new(4), cx)
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .fold_anchor_lines()),
        vec![Line::new(4)]
    );

    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .fold_anchor_lines()),
        vec![Line::new(5)],
        "展开 hunk 后已折叠代码应保持折叠，锚点随插入的旧侧行下移"
    );
}

#[gpui::test]
fn expanding_diff_hunk_keeps_crease_of_enclosing_fold(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 折叠范围包含 diff hunk 时，展开 hunk 会把工作区 excerpt 切开，
    // crease 用的 fold_ranges 仍必须跨连续的同类 excerpt 投影出来。
    let working = "fn main() {\n    let a = 1;\n    let b = 2;\n    let c = 3;\n}\n";
    let base = "fn main() {\n    let a = 1;\n    let b = 99;\n    let c = 3;\n}\n";
    let buffer = test_buffer(cx, working);
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/main.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from(base)), cx);
    cx.run_until_parked();
    assert!(
        cx.read_entity(&editor, |editor, cx| {
            editor
                .display_snapshot(cx)
                .crease_at_line(Line::ZERO)
                .is_some()
        }),
        "fn main 展开前应有折叠范围"
    );

    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    assert!(
        cx.read_entity(&editor, |editor, cx| {
            editor
                .display_snapshot(cx)
                .crease_at_line(Line::ZERO)
                .is_some()
        }),
        "展开 hunk 后，包含 hunk 的折叠按钮必须保留"
    );
}

#[gpui::test]
fn fold_ranges_survive_edits_and_folded_state_follows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 回归：编辑后折叠范围与折叠状态必须保持（crease 箭头显示依赖 fold_ranges / fold_anchor_lines）。
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let editor =
        cx.new(|cx| Editor::from_language_buffer(language_buffer.clone(), EditorMode::Full, cx));
    cx.run_until_parked();

    // 编辑 buffer：在首行后插入一行注释。
    cx.update_entity(&language_buffer, |language_buffer, cx| {
        language_buffer
            .edit(
                [Edit::insert(MultiBufferOffset::new(7).into(), "// 注释\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("插入应成功");
    });
    cx.run_until_parked();

    // 编辑后按行查询的语言折叠仍可用（插值树版本与 buffer 同步）。
    assert!(
        cx.read_entity(&editor, |editor, cx| {
            editor
                .display_snapshot(cx)
                .crease_at_line(Line::new(1))
                .is_some()
        }),
        "编辑后首个函数折叠应保持可用"
    );
    assert!(
        cx.read_entity(&editor, |editor, cx| {
            editor
                .display_snapshot(cx)
                .crease_at_line(Line::new(4))
                .is_some()
        }),
        "编辑后第二个函数折叠应保持可用"
    );

    // 注释行插入后 `{` 落到行 1（fold 范围起点行随编辑推进），入口行折叠仍可用。
    editor.update(cx, |editor, cx| {
        editor.toggle_fold_at_line(Line::new(1), cx)
    });
    assert!(cx.read_entity(&editor, |editor, cx| {
        editor
            .display_snapshot(cx)
            .fold_anchor_lines()
            .contains(&Line::new(1))
    }));
}

#[gpui::test]
fn folded_bracket_highlight_lands_on_merged_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 回归：折叠块后光标在入口行 `{` 上，另一半括号高亮投影到合并行的真实 `}` 列。
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    cx.run_until_parked();
    editor.update(cx, |editor, cx| editor.toggle_fold_at_line(Line::ZERO, cx));

    // 光标在 `{` 上（字节 10；字节 8/9 会命中 `()` 对）。
    let close_range = cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(10)), cx);
        let pair = editor
            .matching_bracket_pair(cx)
            .expect("光标旁的括号应由 tree-sitter query 匹配");
        pair.close.clone()
    });
    // 合并行文本：anchor + 占位符 + 真实 `}`。
    let snapshot = cx.read_entity(&editor, |editor, cx| editor.display_snapshot(cx));
    let mut cursor = snapshot.rows(DisplayRow::ZERO, 1);
    let row = cursor.next().expect("视口应可读取");
    let WrapRowKind::Text { projected_line, .. } = row.text_kind().expect("首行应为文本行");
    assert_eq!(
        projected_line_text(&snapshot, *projected_line)
            .unwrap()
            .as_ref(),
        "fn main() {⋯}\n"
    );
    // 真实 `}` 范围投影到合并行占位符之后的列（anchor 11 字符 + 占位符 1 列 = 12）。
    let projected = snapshot
        .project_text_range(
            MultiBufferRange::new(
                MultiBufferOffset::new(close_range.start),
                MultiBufferOffset::new(close_range.end),
            )
            .expect("`}` 范围应合法"),
        )
        .expect("投影应成功");
    assert_eq!(projected.len(), 1);
    assert_eq!(
        projected[0].start(),
        DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(12))
    );
    assert_eq!(
        projected[0].end(),
        DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(13))
    );
}

#[gpui::test]
fn horizontal_movement_jumps_over_folded_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 折叠在显示上占一个字符：右箭头从折叠起点一步跨到闭合括号，左箭头回到折叠起点。
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let language_buffer = language_buffer.clone();
        move |_, cx| Editor::from_language_buffer(language_buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| editor.toggle_fold_at_line(Line::ZERO, cx));

    // 光标在折叠起点（anchor 行行尾，字节 11）。
    editor.update(cx, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(11)), cx);
    });
    focus_editor(&editor, cx);
    cx.dispatch_action(MoveRight);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(27),
            "右箭头应一步跨过折叠，落在闭合括号"
        );
    });
    cx.dispatch_action(MoveLeft);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(11),
            "左箭头应回到折叠起点"
        );
    });

    // 选区扩展也把折叠视为一个显示单元；跨过占位符后，下一次扩展必须继续进入可见尾段。
    editor.update(cx, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(11)), cx);
    });
    cx.dispatch_action(SelectRight);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary(),
            &Selection::new(MultiBufferOffset::new(11), MultiBufferOffset::new(27)),
            "第一次向右扩展应一次选中折叠源范围"
        );
    });
    cx.dispatch_action(SelectRight);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary(),
            &Selection::new(MultiBufferOffset::new(11), MultiBufferOffset::new(28)),
            "选中折叠后仍应能继续向右扩展"
        );
    });
}

#[gpui::test]
fn folded_rows_keep_the_following_line_clickable_and_editable(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "before\nfn folded() {\n  let value = 1;\n}\nafter\n";
    let raw_buffer = Buffer::from_text(text.to_owned(), BufferConfig::default())
        .expect("Rust 测试 Buffer 应能创建");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw_buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();

    // 折叠第 1 行的对象，显示上应只保留合并行、前后可见行和末尾行。
    editor.update(cx, |editor, cx| {
        editor.toggle_fold_at_line(Line::new(1), cx)
    });
    let after_offset = MultiBufferOffset::new(text.find("after").expect("测试文本应包含 after"));

    focus_editor(&editor, cx);
    editor.update(cx, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(7)), cx);
    });
    cx.dispatch_action(MoveDown);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            after_offset,
            "折叠后的下一行应能通过向下移动到达；显示行数={}，光标位置={:?}",
            editor.display_snapshot(cx).line_count(),
            editor
                .text_snapshot(cx)
                .byte_to_position(editor.selections(cx).primary().head())
        );
    });

    cx.refresh().expect("折叠后的编辑器应能刷新");
    let click_offset = MultiBufferOffset::new(after_offset.get() + 3);
    let next_offset = MultiBufferOffset::new(click_offset.get() + 1);
    let (click, next, line_height) = cx.read_entity(&editor, |editor, _| {
        let layout = editor.input_layout.as_ref().expect("刷新后应有输入布局");
        (
            layout
                .caret_position_for_offset(click_offset)
                .expect("折叠后的目标字符应可见"),
            layout
                .caret_position_for_offset(next_offset)
                .expect("折叠后的下一字符应可见"),
            layout.line_height(),
        )
    });
    cx.simulate_click(
        point(
            click.x + (next.x - click.x) * 0.25,
            click.y + line_height * 0.5,
        ),
        Modifiers::default(),
    );
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            click_offset,
            "折叠后的下一行应能通过点击定位到目标字符"
        );
    });

    cx.simulate_input("!");
    assert_eq!(buffer_text(&buffer, cx), text.replace("after", "aft!er"));
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.display_snapshot(cx).line_count(),
            4,
            "编辑后折叠应保持；折叠入口={:?}",
            editor.display_snapshot(cx).fold_anchor_lines(),
        );
    });
}

#[gpui::test]
fn unfold_all_expands_every_fold(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    cx.run_until_parked();

    // 手动折叠两个块体（各自隐藏 2 行，无占位行）：总行数 6 → 2。
    editor.update(cx, |editor, cx| editor.toggle_fold_at_line(Line::ZERO, cx));
    editor.update(cx, |editor, cx| {
        editor.toggle_fold_at_line(Line::new(3), cx)
    });
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .line_count()),
        2
    );

    // 全部展开：恢复 6 行。
    editor.update(cx, |editor, cx| editor.unfold_all_ranges(cx));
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

/// 折叠的删除块三角锚点：删除第 17 行（1-based，0-based 16）后，锚点行必须是组合 0-based 16 行（16/17 行边界），不能是 15 或 17。
#[gpui::test]
fn folded_deleted_hunk_anchor_is_at_the_deletion_row_boundary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 工作区已删除第 17 行（1-based）：新侧 19 行，base 20 行。
    let working_text = (1..=20)
        .filter(|line| *line != 17)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let base_text = (1..=20)
        .map(|line| format!("line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let buffer = test_buffer(cx, working_text.clone());
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from(base_text)), cx);
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        // 折叠态：组合保持新侧 19 行（普通编辑器整文件模式）。
        assert_eq!(editor.text(cx), working_text);
        let snapshot = editor.display_snapshot(cx);
        let rendering = hunk_rendering(
            &snapshot,
            resolved_hunks(
                &diff_hunks(editor, cx),
                &diff_hunk_expanded(editor, cx),
                &diff_hunk_old_ranges(editor, cx),
                &diff_hunk_word_diffs(editor, cx),
            )
            .into_iter(),
        );
        assert_eq!(
            rendering.hit_regions,
            vec![(16..17, 0, DiffHunkKind::Deleted)],
            "折叠删除块锚点应在组合 0-based 16 行（16/17 行边界）"
        );
    });
}
