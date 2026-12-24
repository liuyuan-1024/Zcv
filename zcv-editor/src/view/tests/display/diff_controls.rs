use std::{path::PathBuf, sync::Arc};

use gpui::{Modifiers, MouseButton, TestAppContext, point, px};

use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkKind, DiffHunkStaging};
use zcv_multi_buffer::{DiffExcerptRanges, DiffFile, DisplayHunk, MultiBuffer};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::Line;

use super::super::{
    test_support::{
        diff_hunk_expanded, diff_hunk_old_ranges, diff_hunk_word_diffs, diff_hunks,
        inject_editor_diff, inject_file_diff, test_buffer, test_file,
    },
    *,
};
use crate::display_map::{
    DisplayBlockKind, DisplayColumn, DisplayPoint, DisplayRow,
    test_support::{hunk_rendering, resolved_hunks},
};

impl DiffHunkDelegate for OccludingHunkControls {
    fn render_hunk_controls(
        &self,
        _target: &HunkControlTarget,
        _row: usize,
        _line_height: Pixels,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        Some(
            div()
                .id("test-hunk-controls")
                .debug_selector(|| "test-hunk-controls".into())
                .occlude()
                .into_any_element(),
        )
    }
}

struct OccludingHunkControls;

#[gpui::test]
fn viewport_controls_carry_the_working_source_range(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "before\nnew one\nnew two\nnew three\nafter\n");
    let editor = cx.new(|cx| Editor::for_language_buffer(source.clone(), cx));
    inject_file_diff(
        &editor,
        &source,
        Arc::from("before\nold one\nold two\nold three\nafter\n"),
        cx,
    );
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        editor.set_diff_hunks_expanded_by_default(true, cx)
    });
    cx.read_entity(&editor, |editor, cx| {
        let display = editor.display_snapshot(cx);
        let hunks = display.buffer_snapshot().resolved_diff_hunks();
        let hunk = &hunks[0].1;
        let expected = hunk.source.clone();
        assert!(hunk.hunk.range.len() >= 3);
        let middle = display
            .line_to_display_row(Line::new(hunk.hunk.range.start + 1))
            .expect("新侧块内部必须有显示行")
            .get();
        let viewport = middle..middle + 1;
        let decorations = display.diff_decorations_for_viewport(viewport.clone());
        let controls = decorations.visible_controls(&viewport);
        assert_eq!(controls.len(), 1, "视口在块内部时也必须保留操作栏目标");
        assert_eq!(controls[0].2, HunkControlTarget::Diff(expected));
        let HunkControlTarget::Diff(target) = &controls[0].2 else {
            panic!("应提供源 diff 目标");
        };
        assert_eq!(target.buffer_id, source.read(cx).buffer_id());
        let text = source.read(cx).text_snapshot();
        let range = target.range.as_ref().expect("应携带完整工作区范围");
        assert_eq!(
            range.start.resolve_in(&text).unwrap().get(),
            "before\n".len()
        );
        assert_eq!(
            range.end.resolve_in(&text).unwrap().get(),
            "before\nnew one\nnew two\nnew three\n".len()
        );
    });
}

#[gpui::test]
fn hunk_controls_remain_visible_when_pointer_enters_controls(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "line0\nline1\nline2\n");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    editor.update(cx, |editor, cx| {
        editor.set_diff_hunk_delegate(Some(Arc::new(OccludingHunkControls)), cx);
    });
    inject_file_diff(&editor, &source, Arc::from("line0\nold\nline2\n"), cx);
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    let (window_bounds, line_height) =
        cx.update(|window, _| (window.bounds(), window.line_height()));
    let hunk_point = point(
        window_bounds.right() - px(120.),
        window_bounds.top() + line_height * 1.5,
    );
    cx.simulate_mouse_move(hunk_point, None, Modifiers::default());
    cx.refresh().expect("进入 hunk 后应刷新");
    let controls = cx
        .debug_bounds("test-hunk-controls")
        .expect("悬停 hunk 时应显示操作栏");

    let controls_center = point(
        controls.left() + controls.size.width * 0.5,
        controls.top() + controls.size.height * 0.5,
    );
    cx.simulate_mouse_move(controls_center, None, Modifiers::default());
    cx.refresh().expect("进入操作栏后应刷新");
    assert!(
        cx.debug_bounds("test-hunk-controls").is_some(),
        "操作栏自身的命中区域不能让 hunk 悬停状态失效"
    );
}

#[gpui::test]
fn hunk_controls_stick_to_viewport_while_hunk_start_is_scrolled_out(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = (0..80)
        .map(|line| format!("line{line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let buffer = test_buffer(cx, text);
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    editor.update(cx, |editor, cx| {
        editor.set_diff_hunk_delegate(Some(Arc::new(OccludingHunkControls)), cx);
    });
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..50,
            old_range: 1..1,
            kind: DiffHunkKind::Added,
            staging: DiffHunkStaging::NoStaging,
        }],
        None,
        cx,
    );
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    let (window_bounds, line_height) =
        cx.update(|window, _| (window.bounds(), window.line_height()));
    cx.update_entity(&editor, |editor, cx| {
        assert!(editor.scroll_to(line_height * 10., cx));
    });
    cx.run_until_parked();
    cx.refresh().expect("滚动后测试窗口应可刷新");

    let visible_hunk_point = point(
        window_bounds.right() - px(120.),
        window_bounds.top() + line_height * 2.5,
    );
    cx.simulate_mouse_move(visible_hunk_point, None, Modifiers::default());
    cx.refresh().expect("悬停可见 hunk 后应刷新");

    let controls = cx
        .debug_bounds("test-hunk-controls")
        .expect("hunk 起点滚出视口后，操作栏仍应显示");
    let top_offset = (controls.top() - window_bounds.top()).abs() / px(1.);
    assert!(
        top_offset <= 1.,
        "操作栏应吸附在可见区顶部，实际偏移 {top_offset}px"
    );
}

#[gpui::test]
fn deleted_hunk_expands_and_collapses_readonly_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    cx.run_until_parked();
    let base_rows = cx.read_entity(&editor, |editor, cx| {
        editor.display_snapshot(cx).line_count()
    });
    assert_eq!(base_rows, 3);

    // 注入 Deleted hunk（新侧行 1 处删除了 HEAD 的 1..3 行）+ HEAD 全文。
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..1,
            old_range: 1..3,
            kind: DiffHunkKind::Deleted,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("a\nold1\nold2\nb\nc")),
        cx,
    );
    // 未展开：行数不变。
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .line_count()),
        3
    );
    assert!(
        cx.read_entity(&editor, |editor, cx| {
            !diff_hunk_expanded(editor, cx)
                .iter()
                .any(|&expanded| expanded)
        }),
        "普通编辑器的 hunk 应默认折叠"
    );

    // 展开删除块：HEAD 的 1..3 行（old1/old2）作为只读 excerpt 插入。
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .line_count()),
        5,
        "展开后应增加 2 个被删除行"
    );

    // 点击展开块的 gutter 色带折叠：回到 3 行。
    cx.refresh().expect("展开删除块后应能刷新");
    let (window_bounds, line_height) =
        cx.update(|window, _| (window.bounds(), window.line_height()));
    cx.simulate_mouse_down(
        point(
            window_bounds.left() + px(1.),
            window_bounds.top() + line_height * 1.5,
        ),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| editor
            .display_snapshot(cx)
            .line_count()),
        3,
        "点击 gutter 折叠后应回到 3 行"
    );
}

#[gpui::test]
fn added_hunk_strip_expands_from_any_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 普通文档中的纯新增块：多行色条的每一行都应可点击展开 / 折叠。
    let buffer = test_buffer(cx, "a\nx1\nx2\nx3\nb");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    cx.run_until_parked();
    inject_editor_diff(&editor, &source, Vec::new(), Some(Arc::from("a\nb")), cx);
    cx.run_until_parked();

    let (window_bounds, line_height) =
        cx.update(|window, _| (window.bounds(), window.line_height()));
    let strip_x = window_bounds.left() + px(1.);
    let row_y = |row: f32| window_bounds.top() + line_height * (row + 0.5);
    let expanded = |cx: &mut TestAppContext| {
        cx.read_entity(&editor, |editor, cx| {
            diff_hunk_expanded(editor, cx)
                .first()
                .copied()
                .unwrap_or(false)
        })
    };

    // 首行展开，再点击首行折叠。
    cx.simulate_mouse_down(
        point(strip_x, row_y(1.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(expanded(cx), "点击新增块首行应展开");
    cx.simulate_mouse_down(
        point(strip_x, row_y(1.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(!expanded(cx), "再次点击首行应折叠");

    // 点击末行同样应展开。
    cx.simulate_mouse_down(
        point(strip_x, row_y(3.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(expanded(cx), "点击新增块末行也应展开");
}

#[gpui::test]
fn added_hunk_strip_clickable_when_start_scrolled_out(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 起点滚出视口后，可见部分仍应有 hitbox（与绘制侧 visible_block_extent 一致）。
    let text = (0..80)
        .map(|line| format!("line{line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let buffer = test_buffer(cx, text);
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    inject_editor_diff(&editor, &source, Vec::new(), None, cx);
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    let (window_bounds, line_height) =
        cx.update(|window, _| (window.bounds(), window.line_height()));
    cx.update_entity(&editor, |editor, cx| {
        assert!(editor.scroll_to(line_height * 10., cx));
    });
    cx.run_until_parked();
    cx.refresh().expect("滚动后测试窗口应可刷新");

    cx.simulate_mouse_down(
        point(
            window_bounds.left() + px(1.),
            window_bounds.top() + line_height * 2.5,
        ),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(
        cx.read_entity(&editor, |editor, cx| diff_hunk_expanded(editor, cx)
            .iter()
            .any(|&expanded| expanded)),
        "起点滚出视口后，可见色带仍应可点击展开"
    );
}

/// 回归：普通编辑器把修改块旧侧物化为 MultiBuffer excerpt 后，必须与多文件编辑器
/// 消费同一份物化 hunk 映射；旧侧行是删除色，新侧行是新增色，gutter 色带覆盖两侧。
#[gpui::test]
fn plain_editor_expanded_modified_hunk_keeps_old_rows_and_gutter_strip(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nnew\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..2,
            old_range: 1..2,
            kind: DiffHunkKind::Modified,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("a\nold\nc")),
        cx,
    );
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));

    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nold\nnew\nc");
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
            rendering.scrollbar_rows,
            vec![
                (1..2, DiffHunkKind::Deleted, DiffHunkStaging::NoStaging),
                (2..3, DiffHunkKind::Added, DiffHunkStaging::NoStaging),
            ],
            "展开的普通编辑器修改块应保留旧侧红色行和新侧绿色行"
        );
        assert_eq!(
            rendering.strips,
            vec![(1..3, DiffHunkKind::Modified, DiffHunkStaging::NoStaging)],
            "gutter 色带应覆盖修改块的旧侧与新侧"
        );
        assert_eq!(
            rendering.hit_regions,
            vec![(1..3, 0, DiffHunkKind::Modified)],
            "展开的修改块仍应暴露 gutter 折叠点击区"
        );
    });

    cx.run_until_parked();
    cx.refresh().expect("展开修改块后应能刷新");
    let (window_bounds, line_height) =
        cx.update(|window, _| (window.bounds(), window.line_height()));
    cx.simulate_mouse_down(
        point(
            window_bounds.left() + px(1.),
            window_bounds.top() + line_height * 1.5,
        ),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nnew\nc");
        assert!(
            !diff_hunk_expanded(editor, cx)
                .iter()
                .any(|&expanded| expanded),
            "点击展开块的 gutter 色带应折叠 hunk"
        );
    });
}

#[gpui::test]
fn viewport_ending_on_excerpt_end_keeps_diff_hunk_controls_and_strips(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let base: String = (0..20).map(|i| format!("line{i}\n")).collect();
    let working: String = (0..20)
        .map(|i| {
            if i == 5 {
                "changed\n".to_owned()
            } else {
                format!("line{i}\n")
            }
        })
        .collect();
    let source = test_buffer(cx, working);
    let path = PathBuf::from("src/a.rs");
    source.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(path.clone()), cx);
    });
    let language_registry = source.read_with(cx, |buffer, _| buffer.language_registry());
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from(base)),
                index_text: None,
                path: path.clone(),
                language_registry,
                key: 0,
            },
            cx,
        )
    });
    let multi_buffer = cx.new(MultiBuffer::empty);
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi_buffer, cx));
    editor.update(cx, |editor, cx| {
        editor.set_diff_hunks_expanded_by_default(true, cx);
        editor.set_diff_files(
            vec![DiffFile {
                diff,
                display_path: path.clone(),
                excerpt_ranges: DiffExcerptRanges::Windows(std::iter::once(2..10).collect()),
            }],
            cx,
        );
    });
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        let display = editor.display_snapshot(cx);
        let mut rows = display.rows(DisplayRow::ZERO, display.line_count());
        let end_row = std::iter::from_fn(|| rows.next())
            .enumerate()
            .find_map(|(index, row)| {
                row.block()
                    .is_some_and(|block| block.kind == DisplayBlockKind::ExcerptEnd)
                    .then(|| DisplayRow::new(index))
            })
            .expect("带未展示尾部的 excerpt 必须生成 ExcerptEnd 块");
        let excerpt_end = display
            .buffer_snapshot()
            .excerpts()
            .next()
            .expect("应存在一个 excerpt")
            .output_range()
            .end();
        let resolved_end = display
            .display_point_to_offset(DisplayPoint::new(end_row, DisplayColumn::ZERO))
            .expect("ExcerptEnd 显示行应能反向解析");
        assert_eq!(
            resolved_end, excerpt_end,
            "ExcerptEnd 显示行应映射到 excerpt 末尾而非起点"
        );

        let viewport = 0..(end_row.get() + 1);
        let decorations = display.diff_decorations_for_viewport(viewport.clone());
        let controls = decorations.visible_controls(&viewport);
        assert_eq!(
            controls.len(),
            1,
            "视口末行落在 ExcerptEnd 上时仍应保留 hunk 操作栏目标"
        );
        let rendering = decorations.rendering_for_viewport(viewport);
        assert_eq!(
            rendering.strips.len(),
            1,
            "视口末行落在 ExcerptEnd 上时仍应保留 gutter diff 竖条"
        );
    });
}
