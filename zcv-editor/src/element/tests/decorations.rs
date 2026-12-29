use std::{iter, path::PathBuf, slice, sync::Arc};

use gpui::{AppContext, Empty, TestAppContext};

use zcv_buffer_diff::DiffHunkStaging;
use zcv_language::LanguageRegistry;
use zcv_multi_buffer::{
    DisplayHunk, ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange,
    MultiBufferSnapshot,
};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Line, TextRange};

use super::{super::*, support::*};
use crate::{
    display_map::{
        DiffDecorationSnapshot, DisplayRowEvent, DisplaySnapshot, FoldPlaceholder,
        SearchDecorationInput, SearchDecorationSnapshot,
        decorations::HunkRendering,
        test_support::{
            WrapRowKind, new_display_map, project_display_snapshot, projected_line_text,
            resolved_hunks,
        },
    },
    element::diff::deleted_hunk_triangle_points,
};

fn render_hunks(
    snapshot: &DisplaySnapshot,
    hunks: &[DisplayHunk],
    expanded: &[bool],
    old_display_ranges: &[Option<Range<usize>>],
) -> HunkRendering {
    let resolved = resolved_hunks(hunks, expanded, old_display_ranges, &[]);
    DiffDecorationSnapshot::from_resolved(snapshot, resolved, &[])
        .rendering_for_viewport(0..usize::MAX)
}

fn scrollbar_rows(rendered: &HunkRendering) -> Vec<(Range<usize>, DiffHunkKind)> {
    rendered
        .scrollbar_rows
        .iter()
        .map(|(rows, kind, _)| (rows.clone(), *kind))
        .collect()
}

fn strip_rows(rendered: &HunkRendering) -> Vec<(Range<usize>, DiffHunkKind)> {
    rendered
        .strips
        .iter()
        .map(|(rows, kind, _)| (rows.clone(), *kind))
        .collect()
}

fn hunk(range: Range<usize>, old_range: Range<usize>, kind: DiffHunkKind) -> DisplayHunk {
    DisplayHunk {
        range,
        old_range,
        kind,
        staging: DiffHunkStaging::NoStaging,
    }
}

fn buf_snapshot(text: &str) -> MultiBufferSnapshot {
    Buffer::from_text(text.to_owned(), BufferConfig::default())
        .expect("应创建 Buffer")
        .snapshot()
        .into()
}

#[test]
fn collapsed_deleted_hunk_triangle_is_centered_on_the_deletion_boundary() {
    let bounds = Bounds::from_corners(point(px(0.), px(20.)), point(px(5.), px(60.)));
    assert_eq!(
        deleted_hunk_triangle_points(bounds, px(5.)),
        [
            point(px(0.), px(16.)),
            point(px(0.), px(24.)),
            point(px(5.), px(20.)),
        ]
    );
}

#[gpui::test]
fn scrollbar_markers_for_search_diff_and_annotations(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let track = Bounds::new(point(px(0.), px(0.)), size(px(15.), px(200.)));

    // 1. 搜索范围到显示行的投影。
    let display = project_display_snapshot(cx, buf_snapshot("first\nmiddle\n项目"));
    let ranges = [
        MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(5)).unwrap(),
        MultiBufferRange::new(MultiBufferOffset::new(13), MultiBufferOffset::new(19)).unwrap(),
    ];
    assert_eq!(
        SearchDecorationSnapshot::for_test(&display, &ranges, 0).projected_rows_for_test(),
        vec![0..1, 2..3]
    );

    // 2. 组合文档上的搜索滚动条标记。
    let source = lang_buffer(
        None,
        "first\n项目\nlast",
        Arc::new(LanguageRegistry::new()),
        cx,
    );
    let source_len = cx.read_entity(&source, |s, _| s.text_snapshot().len_bytes());
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(
                source,
                TextRange::new(ByteOffset::ZERO, source_len).unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });
    let snap = combined.update(cx, |b, cx| b.snapshot(cx));
    let map = new_display_map(cx, snap);
    let range = MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(5)).unwrap();
    map.update(cx, |map, cx| {
        map.set_search_decorations(Some(SearchDecorationInput::new(vec![range].into(), 0)), cx);
    });
    let groups = map
        .update(cx, |map, cx| map.snapshot(cx))
        .scrollbar_marker_groups(track, 1.0, px(20.));
    assert!(groups[1].as_ref().is_some_and(|m| !m.is_empty()));

    // 3. Diff 注入 hunk 的滚动条标记。
    let snapshot = buf_snapshot("line0\nline1\nline2\nline3\n");
    let map = new_display_map(cx, snapshot.clone());
    let conflict =
        crate::display_map::EditorHunk::conflict("marker-test", &snapshot, 6..12, 9, |o| o)
            .expect("冲突 hunk 范围应有效");
    map.update(cx, |map, cx| {
        map.set_editor_hunks(Arc::from(vec![conflict]), cx)
    });
    let groups = map
        .update(cx, |map, cx| map.snapshot(cx))
        .scrollbar_marker_groups(track, 1.0, px(20.));
    assert!(groups[0].as_ref().is_some_and(|m| !m.is_empty()));

    // 4. 标注滚动条标记渲染与清空。
    let range =
        MultiBufferRange::new(MultiBufferOffset::new(6), MultiBufferOffset::new(11)).unwrap();
    let color = gpui::rgba(0x336699ff);
    map.update(cx, |map, cx| {
        map.set_annotation_decorations(
            Arc::from([crate::display_map::AnnotationDecoration {
                range,
                start_line: Line::new(1),
                end_line: Line::new(1),
                color,
                expanded: false,
            }]),
            cx,
        );
    });
    let groups = map
        .update(cx, |map, cx| map.snapshot(cx))
        .scrollbar_marker_groups(track, 1.0, px(20.));
    let annotation_markers = groups[2].as_ref().expect("应存在滚动条标注标记分组");
    assert_eq!(annotation_markers.len(), 1);
    assert_eq!(
        annotation_markers[0].kind,
        ScrollbarMarkerKind::Annotation(color)
    );
    map.update(cx, |map, cx| {
        map.set_annotation_decorations(Arc::from([]), cx)
    });
    let groups = map
        .update(cx, |map, cx| map.snapshot(cx))
        .scrollbar_marker_groups(track, 1.0, px(20.));
    assert!(groups[2].is_none(), "清空标注装饰后应移除滚动条标注分组");
}

#[gpui::test]
fn wrapped_unicode_markdown_queries_highlights_from_source_chunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "> **The reconstructed Functionally Equivalent Scene（功能等价场景）can be directly imported into ROS（机器人操作系统）to support interactive simulation（交互式仿真）and long-horizon robot task execution（长时序机器人任务执行）.**\n";
    let language_buffer = lang_buffer(
        Some(PathBuf::from("README.md")),
        text,
        crate::test_support::test_registry(),
        cx,
    );
    cx.run_until_parked();
    let snapshot: MultiBufferSnapshot = cx
        .read_entity(&language_buffer, |lb, _| lb.text_snapshot())
        .into();
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(language_buffer, cx));
    cx.run_until_parked();
    let multi_snapshot = multi_buffer.update(cx, |mb, cx| mb.snapshot(cx));
    assert!(!multi_snapshot.highlights(0..text.len()).is_empty());

    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let text_system = window.text_system().clone();
            let font = window.text_style().font();
            let font_size = window.text_style().font_size.to_pixels(window.rem_size());
            let map = new_display_map(cx, multi_snapshot.clone());

            // 找到“片段长度不是行首 UTF-8 边界”的续行，验证从源片段查询高亮不越界。
            let mut offending_row = None;
            for width in [px(320.), px(400.), px(480.), px(560.), px(640.)] {
                cx.update_entity(&map, |map, cx| {
                    map.set_wrap_width(Some(width), font.clone(), font_size, &text_system, cx)
                });
                let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
                let mut cursor = display.rows(DisplayRow::ZERO, display.line_count());
                let viewport: Vec<_> = iter::from_fn(|| cursor.next()).collect();
                offending_row = viewport.iter().find_map(|row| {
                    let WrapRowKind::Text {
                        byte_range,
                        projected_line,
                        ..
                    } = row.text_kind()?;
                    let text = projected_line_text(&display, *projected_line)?;
                    (!text.is_char_boundary(byte_range.len())).then_some(row.index())
                });
                if offending_row.is_some() {
                    break;
                }
            }
            let offending_row = offending_row.expect("测试文本应产生目标 UTF-8 续行");
            let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
            let layout = layout_simple(
                display,
                &snapshot,
                None,
                SimpleLayoutViewport::new(
                    simple_geometry(0., 700., 80.),
                    offending_row.get(),
                    point(px(0.), px(0.)),
                ),
                window,
                cx,
            );
            assert_eq!(layout.lines.first().map(|l| l.row), Some(offending_row));
            assert!(!layout.lines[0].line.text.is_empty());
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn scrollbar_hunk_rows_map_logical_rows_to_display_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let text_system = window.text_system().clone();
            let font = window.text_style().font();
            let font_size = window.text_style().font_size.to_pixels(window.rem_size());

            // 无 wrap：折叠删除块行内无标记。
            let snapshot = project_display_snapshot(
                cx,
                buf_snapshot("line 0\nline 1\nline 2\nline 3\nline 4\n"),
            );
            let rendered = render_hunks(
                &snapshot,
                &[
                    hunk(1..2, 1..2, DiffHunkKind::Modified),
                    hunk(3..3, 2..3, DiffHunkKind::Deleted),
                    hunk(4..5, 4..4, DiffHunkKind::Added),
                ],
                &[false, false, false],
                &[],
            );
            assert_eq!(
                scrollbar_rows(&rendered),
                vec![(1..2, DiffHunkKind::Modified), (4..5, DiffHunkKind::Added)]
            );

            // wrap：宽行拆成多个显示行，marker 覆盖全部片段；越界 hunk 用 line_count 收尾。
            let map = new_display_map(
                cx,
                buf_snapshot(&("aaaa bbbb cccc dddd eeee ".repeat(10) + "\nline 1\n")),
            );
            assert!(cx.update_entity(&map, |map, cx| map.set_wrap_width(
                Some(px(100.)),
                font.clone(),
                font_size,
                &text_system,
                cx
            )));
            let snapshot = cx.update_entity(&map, |map, cx| map.snapshot(cx));
            let line_count = snapshot.line_count();
            assert!(line_count > 2);
            let row_1 = snapshot.line_to_display_row(Line::new(1)).unwrap().get();
            assert_eq!(
                scrollbar_rows(&render_hunks(
                    &snapshot,
                    &[hunk(0..1, 0..1, DiffHunkKind::Modified)],
                    &[false],
                    &[],
                )),
                vec![(0..row_1, DiffHunkKind::Modified)]
            );
            assert_eq!(
                scrollbar_rows(&render_hunks(
                    &snapshot,
                    &[hunk(1..10, 1..10, DiffHunkKind::Modified)],
                    &[false],
                    &[],
                )),
                vec![(row_1..line_count, DiffHunkKind::Modified)]
            );
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn materialized_hunk_markers_strips_and_hit_regions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 删除块折叠与展开。
    let collapsed = project_display_snapshot(cx, buf_snapshot("line 0\nline 1\nline 2\n"));
    let del = hunk(1..1, 1..3, DiffHunkKind::Deleted);
    let r = render_hunks(&collapsed, slice::from_ref(&del), &[false], &[None]);
    assert_eq!(scrollbar_rows(&r), vec![]);
    assert_eq!(r.hit_regions, vec![(1..2, 0, DiffHunkKind::Deleted)]);

    let expanded =
        project_display_snapshot(cx, buf_snapshot("line 0\nline 1\nold 1\nold 2\nline 2\n"));
    let del = hunk(4..4, 1..3, DiffHunkKind::Deleted);
    let r = render_hunks(&expanded, slice::from_ref(&del), &[true], &[Some(2..4)]);
    assert_eq!(scrollbar_rows(&r), vec![(2..4, DiffHunkKind::Deleted)]);
    assert_eq!(r.hit_regions, vec![(2..4, 0, DiffHunkKind::Deleted)]);

    // 2. 展开修改块：滚动条分标旧/新行，竖条与点击区合并覆盖 1..3 且竖条保持 Modified。
    let modified_snap =
        project_display_snapshot(cx, buf_snapshot("line 0\nold 1\nnew 1\nline 2\n"));
    let modified = hunk(2..3, 1..2, DiffHunkKind::Modified);
    let r = render_hunks(
        &modified_snap,
        slice::from_ref(&modified),
        &[true],
        &[Some(1..2)],
    );
    assert_eq!(
        scrollbar_rows(&r),
        vec![(1..2, DiffHunkKind::Deleted), (2..3, DiffHunkKind::Added)]
    );
    assert_eq!(r.hit_regions, vec![(1..3, 0, DiffHunkKind::Modified)]);
    assert_eq!(strip_rows(&r), vec![(1..3, DiffHunkKind::Modified)]);
}

/// 水平窗口部分覆盖折叠占位符时，chunk 仍携带渲染描述，布局仍生成元素片段。
#[gpui::test]
fn windowed_placeholder_chunk_keeps_renderer_and_element(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let snapshot = buf_snapshot(&format!("{}\nhidden\ntail", "a".repeat(200)));
    let map = new_display_map(cx, snapshot.clone());
    fold_offsets(
        &map,
        200,
        207,
        FoldPlaceholder {
            collapsed_text: Some("....".into()),
            ..FoldPlaceholder::default()
        },
        cx,
    );

    let display = map.update(cx, |map, cx| map.snapshot(cx));
    let mut clipped_has_renderer = None;
    let mut chunks = display.chunks(
        DisplayRow::ZERO..DisplayRow::new(1),
        HighlightStyles::default(),
        Some((202, 400)),
    );
    chunks.for_each_row(|event| {
        if let DisplayRowEvent::Text { chunks, .. } = event {
            for chunk in chunks {
                if chunk.is_placeholder {
                    clipped_has_renderer = Some(chunk.renderer.is_some());
                }
            }
        }
    });
    assert_eq!(clipped_has_renderer, Some(true));

    cx.add_empty_window().draw(
        point(px(0.), px(0.)),
        size(px(400.), px(100.)),
        |window, cx| {
            let text_style = window.text_style();
            let font_size = text_style.font_size.to_pixels(window.rem_size());
            let em_advance = window
                .text_system()
                .em_advance(
                    window.text_system().resolve_font(&text_style.font()),
                    font_size,
                )
                .unwrap();
            let layout = layout_simple(
                map.update(cx, |map, cx| map.snapshot(cx)),
                &snapshot,
                None,
                SimpleLayoutViewport::new(
                    simple_geometry(0., 300., 40.),
                    0,
                    point(em_advance * 266., px(0.)),
                ),
                window,
                cx,
            );
            assert!(
                layout.lines.iter().any(|line| line
                    .line
                    .fragments
                    .iter()
                    .any(|f| matches!(f, LineFragment::Element { .. }))),
                "被窗口裁剪的占位符仍必须生成元素片段"
            );
            Empty
        },
    );
}
