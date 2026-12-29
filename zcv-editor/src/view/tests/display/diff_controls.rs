use std::{path::PathBuf, sync::Arc};

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkKind, DiffHunkStaging};
use zcv_multi_buffer::{DiffExcerptRanges, DiffFile, MultiBuffer};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::Line;

use super::super::{
    test_support::{
        diff_hunk_expanded, diff_hunk_old_ranges, diff_hunk_word_diffs, diff_hunks,
        inject_editor_diff, inject_file_diff, test_buffer, test_file_buffer,
    },
    *,
};
use crate::display_map::{
    DisplayBlockKind, DisplayColumn, DisplayPoint, DisplayRow,
    test_support::{hunk_rendering, resolved_hunks},
};

struct OccludingHunkControls;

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

fn diff_window_editor<'a>(
    cx: &'a mut TestAppContext,
    working: &str,
    base: Option<&str>,
    with_controls: bool,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let buffer = test_file_buffer(cx, "src/a.rs", working);
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    if with_controls {
        editor.update(cx, |e, cx| {
            e.set_diff_hunk_delegate(Some(Arc::new(OccludingHunkControls)), cx);
        });
    }
    inject_editor_diff(&editor, &buffer, Vec::new(), base.map(Arc::from), cx);
    cx.run_until_parked();
    (editor, cx)
}

fn click_gutter_row(cx: &mut VisualTestContext, row: f32) {
    let (bounds, lh) = cx.update(|w, _| (w.bounds(), w.line_height()));
    cx.simulate_mouse_down(
        point(bounds.left() + px(1.), bounds.top() + lh * (row + 0.5)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
}

fn any_expanded(editor: &Entity<Editor>, cx: &TestAppContext) -> bool {
    cx.read_entity(editor, |e, cx| {
        diff_hunk_expanded(e, cx).into_iter().any(|b| b)
    })
}

fn line_count(editor: &Entity<Editor>, cx: &TestAppContext) -> usize {
    cx.read_entity(editor, |e, cx| e.display_snapshot(cx).line_count())
}

#[gpui::test]
fn viewport_diff_controls_and_excerpt_end_mapping(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 视口落在 hunk 内部时仍携带完整工作区源范围。
    let source = test_buffer(cx, "before\nnew one\nnew two\nnew three\nafter\n");
    let editor = cx.new(|cx| Editor::for_language_buffer(source.clone(), cx));
    inject_file_diff(
        &editor,
        &source,
        Arc::from("before\nold one\nold two\nold three\nafter\n"),
        cx,
    );
    cx.run_until_parked();
    editor.update(cx, |e, cx| e.set_diff_hunks_expanded_by_default(true, cx));
    cx.read_entity(&editor, |e, cx| {
        let display = e.display_snapshot(cx);
        let hunk = &display.buffer_snapshot().resolved_diff_hunks()[0].1;
        assert!(hunk.hunk.range.len() >= 3);
        let middle = display
            .line_to_display_row(Line::new(hunk.hunk.range.start + 1))
            .unwrap()
            .get();
        let viewport = middle..middle + 1;
        let controls = display
            .diff_decorations_for_viewport(viewport.clone())
            .visible_controls(&viewport);
        assert_eq!(controls.len(), 1, "视口在块内部时也必须保留操作栏目标");
        assert_eq!(controls[0].2, HunkControlTarget::Diff(hunk.source.clone()));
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

    // 视口末行落在 ExcerptEnd 上时仍保留 hunk 操作栏目标与 gutter 竖条。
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
    let path = PathBuf::from("src/a.rs");
    let source = test_file_buffer(cx, path.clone(), working);
    let registry = source.read_with(cx, |b, _| b.language_registry());
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from(base)),
                index_text: None,
                path: path.clone(),
                language_registry: registry,
                key: 0,
            },
            cx,
        )
    });
    let mb = cx.new(MultiBuffer::empty);
    let editor = cx.new(|cx| Editor::for_multi_buffer(mb, cx));
    editor.update(cx, |e, cx| {
        e.set_diff_hunks_expanded_by_default(true, cx);
        e.set_diff_files(
            vec![DiffFile {
                diff,
                display_path: path.clone(),
                excerpt_ranges: DiffExcerptRanges::Windows(std::iter::once(2..10).collect()),
            }],
            cx,
        );
    });
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let display = e.display_snapshot(cx);
        let mut rows = display.rows(DisplayRow::ZERO, display.line_count());
        let end_row = std::iter::from_fn(|| rows.next())
            .find_map(|r| {
                r.block()
                    .is_some_and(|b| b.kind == DisplayBlockKind::ExcerptEnd)
                    .then(|| r.index())
            })
            .expect("带未展示尾部的 excerpt 必须生成 ExcerptEnd 块");
        let excerpt_end = display
            .buffer_snapshot()
            .excerpts()
            .next()
            .unwrap()
            .output_range()
            .end();
        assert_eq!(
            display
                .display_point_to_offset(DisplayPoint::new(end_row, DisplayColumn::ZERO))
                .unwrap(),
            excerpt_end,
            "ExcerptEnd 显示行应映射到 excerpt 末尾而非起点"
        );
        let viewport = 0..(end_row.get() + 1);
        let decorations = display.diff_decorations_for_viewport(viewport.clone());
        assert_eq!(decorations.visible_controls(&viewport).len(), 1);
        assert_eq!(decorations.rendering_for_viewport(viewport).strips.len(), 1);
    });
}

#[gpui::test]
fn hunk_controls_hover_and_sticky_viewport_positioning(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 指针移入操作栏后悬停状态保持不失效。
    let (_, visual) = diff_window_editor(
        cx,
        "line0\nline1\nline2\n",
        Some("line0\nold\nline2\n"),
        true,
    );
    visual.refresh().unwrap();
    let (bounds, lh) = visual.update(|w, _| (w.bounds(), w.line_height()));
    visual.simulate_mouse_move(
        point(bounds.right() - px(120.), bounds.top() + lh * 1.5),
        None,
        Modifiers::default(),
    );
    visual.refresh().unwrap();
    let controls = visual
        .debug_bounds("test-hunk-controls")
        .expect("悬停 hunk 时应显示操作栏");
    visual.simulate_mouse_move(
        point(
            controls.left() + controls.size.width * 0.5,
            controls.top() + controls.size.height * 0.5,
        ),
        None,
        Modifiers::default(),
    );
    visual.refresh().unwrap();
    assert!(
        visual.debug_bounds("test-hunk-controls").is_some(),
        "操作栏自身的命中区域不能让 hunk 悬停状态失效"
    );

    // hunk 起点滚出视口后操作栏吸附在可见区顶部。
    let long = (0..80)
        .map(|i| format!("line{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (editor, visual) = diff_window_editor(cx, &long, None, true);
    visual.refresh().unwrap();
    let (bounds, lh) = visual.update(|w, _| (w.bounds(), w.line_height()));
    visual.update_entity(&editor, |e, cx| assert!(e.scroll_to(lh * 10., cx)));
    visual.run_until_parked();
    visual.refresh().unwrap();
    visual.simulate_mouse_move(
        point(bounds.right() - px(120.), bounds.top() + lh * 2.5),
        None,
        Modifiers::default(),
    );
    visual.refresh().unwrap();
    let controls = visual
        .debug_bounds("test-hunk-controls")
        .expect("hunk 起点滚出视口后，操作栏仍应显示");
    let top_offset = (controls.top() - bounds.top()).abs() / px(1.);
    assert!(
        top_offset <= 1.,
        "操作栏应吸附在可见区顶部，实际偏移 {top_offset}px"
    );
}

#[gpui::test]
fn gutter_diff_strip_expands_and_collapses_across_hunk_kinds(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // Deleted hunk：默认折叠，展开插入只读旧行，点击 gutter 折叠恢复。
    let (editor, visual) = diff_window_editor(cx, "a\nb\nc", Some("a\nold1\nold2\nb\nc"), false);
    assert_eq!(line_count(&editor, visual), 3);
    assert!(
        !any_expanded(&editor, visual),
        "普通编辑器的 hunk 应默认折叠"
    );
    editor.update(visual, |e, cx| e.toggle_diff_hunk_at(0, cx));
    assert_eq!(line_count(&editor, visual), 5, "展开后应增加 2 个被删除行");
    visual.refresh().unwrap();
    click_gutter_row(visual, 1.);
    assert_eq!(
        line_count(&editor, visual),
        3,
        "点击 gutter 折叠后应回到 3 行"
    );

    // Added hunk：多行色条的首行和末行均可点击展开/折叠。
    let (editor, visual) = diff_window_editor(cx, "a\nx1\nx2\nx3\nb", Some("a\nb"), false);
    click_gutter_row(visual, 1.);
    assert!(any_expanded(&editor, visual), "点击新增块首行应展开");
    click_gutter_row(visual, 1.);
    assert!(!any_expanded(&editor, visual), "再次点击首行应折叠");
    click_gutter_row(visual, 3.);
    assert!(any_expanded(&editor, visual), "点击新增块末行也应展开");

    // Added hunk 起点滚出视口后，可见色带仍可点击展开。
    let long = (0..80)
        .map(|i| format!("line{i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (editor, visual) = diff_window_editor(cx, &long, None, false);
    visual.refresh().unwrap();
    let lh = visual.update(|w, _| w.line_height());
    visual.update_entity(&editor, |e, cx| assert!(e.scroll_to(lh * 10., cx)));
    visual.run_until_parked();
    visual.refresh().unwrap();
    click_gutter_row(visual, 2.);
    assert!(
        any_expanded(&editor, visual),
        "起点滚出视口后，可见色带仍应可点击展开"
    );

    // Modified hunk：展开后保留旧侧删除色、新侧新增色和覆盖两侧的 gutter 色带与折叠点击区。
    let (editor, visual) = diff_window_editor(cx, "a\nnew\nc", Some("a\nold\nc"), false);
    editor.update(visual, |e, cx| e.toggle_diff_hunk_at(0, cx));
    visual.read_entity(&editor, |editor, cx| {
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
            ]
        );
        assert_eq!(
            rendering.strips,
            vec![(1..3, DiffHunkKind::Modified, DiffHunkStaging::NoStaging)]
        );
        assert_eq!(
            rendering.hit_regions,
            vec![(1..3, 0, DiffHunkKind::Modified)]
        );
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    click_gutter_row(visual, 1.);
    visual.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), "a\nnew\nc");
        assert!(!diff_hunk_expanded(e, cx).into_iter().any(|b| b));
    });
}
