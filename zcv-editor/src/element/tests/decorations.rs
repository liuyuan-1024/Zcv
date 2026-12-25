use std::{iter, path::PathBuf, sync::Arc};

use gpui::{AppContext, Empty, TestAppContext};

use zcv_buffer_diff::DiffHunkStaging;
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{
    DisplayHunk, ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange,
    MultiBufferSnapshot,
};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Affinity, Buffer, BufferConfig, ByteOffset, Line, TextRange};

use super::{super::*, support::*};
use crate::{
    display_map::{
        DiffDecorationSnapshot, DisplayRowEvent, DisplaySnapshot, FoldPlaceholder,
        SearchDecorationInput, SearchDecorationSnapshot,
        test_support::{
            WrapRowKind, new_display_map, project_display_snapshot, projected_line_text,
            resolved_hunks,
        },
    },
    element::diff::deleted_hunk_triangle_points,
    view::EditorPresentation,
};

/// 可点击的 hunk 色带区域（测试专用）。
fn hunk_hit_regions(
    snapshot: &DisplaySnapshot,
    hunks: &[DisplayHunk],
    expanded: &[bool],
    old_display_ranges: &[Option<Range<usize>>],
) -> Vec<(Range<usize>, usize, DiffHunkKind)> {
    test_hunk_rendering(snapshot, hunks, expanded, old_display_ranges)
        .rendering_for_viewport(0..usize::MAX)
        .hit_regions
}

/// hunk 竖条范围与状态色（测试专用）。
fn hunk_strip_rows(
    snapshot: &DisplaySnapshot,
    hunks: &[DisplayHunk],
    expanded: &[bool],
    old_display_ranges: &[Option<Range<usize>>],
) -> Vec<(Range<usize>, DiffHunkKind)> {
    test_hunk_rendering(snapshot, hunks, expanded, old_display_ranges)
        .rendering_for_viewport(0..usize::MAX)
        .strips
        .into_iter()
        .map(|(rows, kind, _)| (rows, kind))
        .collect()
}

/// 滚动条差异标记的显示行区间（测试专用）。
fn scrollbar_hunk_rows(
    snapshot: &DisplaySnapshot,
    hunks: &[DisplayHunk],
    expanded: &[bool],
    old_display_ranges: &[Option<Range<usize>>],
) -> Vec<(Range<usize>, DiffHunkKind)> {
    test_hunk_rendering(snapshot, hunks, expanded, old_display_ranges)
        .rendering_for_viewport(0..usize::MAX)
        .scrollbar_rows
        .into_iter()
        .map(|(rows, kind, _)| (rows, kind))
        .collect()
}

/// 由绝对坐标切片构造完整视口的 diff 装饰快照。
fn test_hunk_rendering(
    snapshot: &DisplaySnapshot,
    hunks: &[DisplayHunk],
    expanded: &[bool],
    old_display_ranges: &[Option<Range<usize>>],
) -> DiffDecorationSnapshot {
    let resolved = resolved_hunks(hunks, expanded, old_display_ranges, &[]);
    DiffDecorationSnapshot::from_resolved(snapshot, resolved, &[])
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
fn search_marker_rows_cover_every_current_search_range(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = Buffer::from_text("first\nmiddle\n项目".to_owned(), BufferConfig::default())
        .expect("应创建搜索 marker 测试 Buffer");
    let snapshot = buffer.snapshot();
    let display = project_display_snapshot(cx, snapshot.clone());
    let ranges = [
        MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(5)).unwrap(),
        MultiBufferRange::new(MultiBufferOffset::new(13), MultiBufferOffset::new(19)).unwrap(),
    ];
    let decorations = SearchDecorationSnapshot::for_test(&display, &ranges, 0);

    assert_eq!(
        decorations.projected_rows_for_test(),
        vec![0..1, 2..3],
        "每个当前搜索范围都应转换为滚动栏 marker 的显示行范围"
    );
}

#[gpui::test]
fn search_scrollbar_markers_render_from_search_decorations(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 搜索标记按显示链实际持有的搜索装饰投影，与文档形态无关：
    // 组合文档同样应得到搜索滚动条标记。
    let source = cx.new(|cx| {
        let buffer = Buffer::from_text("first\n项目\nlast".to_owned(), BufferConfig::default())
            .expect("应创建组合文档搜索 marker 测试 Buffer");
        LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx)
    });
    let combined = cx.new(MultiBuffer::empty);
    let source_len = cx.read_entity(&source, |source, _| source.text_snapshot().len_bytes());
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(
                source.clone(),
                TextRange::new(ByteOffset::ZERO, source_len).expect("整文件范围应合法"),
                Vec::new(),
            )],
            cx,
        );
    });
    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let map = new_display_map(cx, snapshot);
    let range = MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(5))
        .expect("搜索范围应合法");
    cx.update_entity(&map, |map, cx| {
        map.set_search_decorations(Some(SearchDecorationInput::new(vec![range].into(), 0)), cx);
    });
    let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
    let track = Bounds::new(point(px(0.), px(0.)), size(px(15.), px(200.)));
    let groups = display.scrollbar_marker_groups(track, 1.0, px(20.));
    assert!(
        groups[1]
            .as_ref()
            .is_some_and(|markers| !markers.is_empty()),
        "持有搜索装饰的组合文档必须投影搜索滚动条标记"
    );
}

#[gpui::test]
fn wrapped_unicode_markdown_queries_highlights_from_source_chunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "> **The reconstructed Functionally Equivalent Scene（功能等价场景）can be directly imported into ROS（机器人操作系统）to support interactive simulation（交互式仿真）and long-horizon robot task execution（长时序机器人任务执行）.**\n";
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建 Buffer");
    let language_buffer = cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from("README.md"),
                FileDiskState::Historic,
            )),
            crate::test_support::test_registry(),
            cx,
        )
    });
    cx.run_until_parked();
    let snapshot = cx.read_entity(&language_buffer, |language_buffer, _| {
        language_buffer.text_snapshot()
    });
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(language_buffer, cx));
    cx.run_until_parked();
    let multi_snapshot =
        cx.update_entity(&multi_buffer, |multi_buffer, cx| multi_buffer.snapshot(cx));
    assert!(
        !multi_snapshot.highlights(0..text.len()).is_empty(),
        "组合文档应从源片段查询 Markdown 高亮"
    );

    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let text_system = window.text_system().clone();
            let font = window.text_style().font();
            let font_size = window.text_style().font_size.to_pixels(window.rem_size());
            let map = new_display_map(cx, multi_snapshot.clone());

            // 选择一个“片段长度不是行首 UTF-8 边界”的续行。旧实现把这个长度
            // 拼到行首上查询高亮，正好会制造落在中文编码内部的 capture 端点。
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
                    let text =
                        projected_line_text(&display, *projected_line).expect("显示行文本应可解析");
                    (!text.is_char_boundary(byte_range.len())).then_some(row.index())
                });
                if offending_row.is_some() {
                    break;
                }
            }
            let offending_row = offending_row.expect("测试文本应产生目标 UTF-8 续行");
            let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
            let layout = layout_visible_lines(
                display,
                None,
                EditorPresentation::new(&snapshot.clone().into(), None),
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(point(px(0.), px(0.)), size(px(700.), px(80.))),
                        text_clip_bounds: Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(700.), px(80.)),
                        ),
                        gutter: None,
                    },
                    active_lines: &BTreeSet::new(),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: offending_row,
                    scroll_offset: point(px(0.), px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );
            assert_eq!(
                layout.lines.first().map(|line| line.row),
                Some(offending_row)
            );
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

            // 无 wrap：逻辑行 == 显示行；纯删除空范围锚定一个显示行。
            let buffer = Buffer::from_text(
                "line 0\nline 1\nline 2\nline 3\nline 4\n".to_owned(),
                BufferConfig::default(),
            )
            .expect("应创建 Buffer");
            let snapshot = project_display_snapshot(cx, buffer.snapshot());
            assert_eq!(
                scrollbar_hunk_rows(
                    &snapshot,
                    &[
                        DisplayHunk {
                            range: 1..2,
                            old_range: 1..2,
                            kind: DiffHunkKind::Modified,
                            staging: DiffHunkStaging::NoStaging,
                        },
                        DisplayHunk {
                            range: 3..3,
                            old_range: 2..3,
                            kind: DiffHunkKind::Deleted,
                            staging: DiffHunkStaging::NoStaging,
                        },
                        DisplayHunk {
                            range: 4..5,
                            old_range: 4..4,
                            kind: DiffHunkKind::Added,
                            staging: DiffHunkStaging::NoStaging,
                        },
                    ],
                    &[false, false, false],
                    &[],
                ),
                vec![
                    (1..2, DiffHunkKind::Modified),
                    // 折叠的删除块行内不做标记（gutter 红色胶囊提示）。
                    (4..5, DiffHunkKind::Added),
                ]
            );

            // wrap：宽行拆成多个显示行，marker 覆盖全部片段。
            let buffer = Buffer::from_text(
                "aaaa bbbb cccc dddd eeee ".repeat(10) + "\nline 1\n",
                BufferConfig::default(),
            )
            .expect("应创建 Buffer");
            let map = new_display_map(cx, buffer.snapshot());
            assert!(
                cx.update_entity(&map, |map, cx| map.set_wrap_width(
                    Some(px(100.)),
                    font.clone(),
                    font_size,
                    &text_system,
                    cx
                )),
                "宽行应产生换行"
            );
            let snapshot = cx.update_entity(&map, |map, cx| map.snapshot(cx));
            let line_count = snapshot.line_count();
            assert!(line_count > 2, "宽行应拆成多个显示行");
            let row_1 = snapshot
                .line_to_display_row(Line::new(1))
                .expect("行 1 应可映射")
                .get();

            // 行 0 wrap 成 N 段：marker 覆盖 [0, N)，N = 行 1 的行首显示行。
            assert_eq!(
                scrollbar_hunk_rows(
                    &snapshot,
                    &[DisplayHunk {
                        range: 0..1,
                        old_range: 0..1,
                        kind: DiffHunkKind::Modified,
                        staging: DiffHunkStaging::NoStaging,
                    }],
                    &[false, false, false],
                    &[],
                ),
                vec![(0..row_1, DiffHunkKind::Modified)]
            );

            // 越界 hunk（超出文件末尾）用 line_count 收尾。
            assert_eq!(
                scrollbar_hunk_rows(
                    &snapshot,
                    &[DisplayHunk {
                        range: 1..10,
                        old_range: 1..10,
                        kind: DiffHunkKind::Modified,
                        staging: DiffHunkStaging::NoStaging,
                    }],
                    &[false, false, false],
                    &[],
                ),
                vec![(row_1..line_count, DiffHunkKind::Modified)]
            );
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn scrollbar_hunk_rows_mark_materialized_deleted_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let collapsed = project_display_snapshot(
        cx,
        Buffer::from_text(
            "line 0\nline 1\nline 2\n".to_owned(),
            BufferConfig::default(),
        )
        .expect("应创建 Buffer")
        .snapshot(),
    );
    let collapsed_hunk = DisplayHunk {
        range: 1..1,
        old_range: 1..3,
        kind: DiffHunkKind::Deleted,
        staging: DiffHunkStaging::NoStaging,
    };
    // 未展开：行内无标记（删除点由 gutter 红色三角提示）。
    assert_eq!(
        scrollbar_hunk_rows(
            &collapsed,
            std::slice::from_ref(&collapsed_hunk),
            &[false],
            &[None]
        ),
        vec![]
    );
    assert_eq!(
        hunk_hit_regions(
            &collapsed,
            std::slice::from_ref(&collapsed_hunk),
            &[false],
            &[None]
        ),
        vec![(1..2, 0, DiffHunkKind::Deleted)]
    );

    let expanded = project_display_snapshot(
        cx,
        Buffer::from_text(
            "line 0\nline 1\nold 1\nold 2\nline 2\n".to_owned(),
            BufferConfig::default(),
        )
        .expect("应创建 Buffer")
        .snapshot(),
    );
    let expanded_hunk = DisplayHunk {
        range: 4..4,
        old_range: 1..3,
        kind: DiffHunkKind::Deleted,
        staging: DiffHunkStaging::NoStaging,
    };
    assert_eq!(
        scrollbar_hunk_rows(
            &expanded,
            std::slice::from_ref(&expanded_hunk),
            &[true],
            &[Some(2..4)]
        ),
        vec![(2..4, DiffHunkKind::Deleted)]
    );
    assert_eq!(
        hunk_hit_regions(&expanded, &[expanded_hunk], &[true], &[Some(2..4)]),
        vec![(2..4, 0, DiffHunkKind::Deleted)]
    );
}

#[gpui::test]
fn modified_hunk_expansion_marks_old_and_new_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let snapshot = project_display_snapshot(
        cx,
        Buffer::from_text(
            "line 0\nold 1\nnew 1\nline 2\n".to_owned(),
            BufferConfig::default(),
        )
        .expect("应创建 Buffer")
        .snapshot(),
    );
    let hunk = DisplayHunk {
        range: 2..3,
        old_range: 1..2,
        kind: DiffHunkKind::Modified,
        staging: DiffHunkStaging::NoStaging,
    };
    assert_eq!(
        scrollbar_hunk_rows(
            &snapshot,
            std::slice::from_ref(&hunk),
            &[true],
            &[Some(1..2)]
        ),
        vec![(1..2, DiffHunkKind::Deleted), (2..3, DiffHunkKind::Added),]
    );
    assert_eq!(
        hunk_hit_regions(&snapshot, &[hunk], &[true], &[Some(1..2)]),
        vec![(1..3, 0, DiffHunkKind::Modified)]
    );
}

#[gpui::test]
fn modified_hunk_strip_stays_yellow_when_expanded(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 竖条色不随展开变化：展开的修改块竖条保持黄色并覆盖旧行 + 修改行。
    let snapshot = project_display_snapshot(
        cx,
        Buffer::from_text(
            "line 0\nold 1\nnew 1\nline 2\n".to_owned(),
            BufferConfig::default(),
        )
        .expect("应创建 Buffer")
        .snapshot(),
    );
    let hunk = DisplayHunk {
        range: 2..3,
        old_range: 1..2,
        kind: DiffHunkKind::Modified,
        staging: DiffHunkStaging::NoStaging,
    };
    // 展开：竖条仍黄，覆盖旧行 + 修改行（显示行 1..3）。
    assert_eq!(
        hunk_strip_rows(&snapshot, &[hunk], &[true], &[Some(1..2)]),
        vec![(1..3, DiffHunkKind::Modified)]
    );
}

/// 水平窗口部分覆盖折叠占位符时，chunk 仍携带渲染描述，布局仍生成元素片段。
#[gpui::test]
fn windowed_placeholder_chunk_keeps_renderer_and_element(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let snapshot = Buffer::from_text(
        format!("{}\nhidden\ntail", "a".repeat(200)),
        BufferConfig::default(),
    )
    .expect("测试 Buffer 应能创建")
    .snapshot();
    let map = new_display_map(cx, snapshot.clone());
    let placeholder = FoldPlaceholder {
        collapsed_text: Some("....".into()),
        ..FoldPlaceholder::default()
    };
    cx.update_entity(&map, |map, cx| {
        let range = {
            let display = map.snapshot(cx);
            let snapshot = display.buffer_snapshot();
            snapshot.anchor_at(MultiBufferOffset::new(200), Affinity::Before)
                ..snapshot.anchor_at(MultiBufferOffset::new(207), Affinity::After)
        };
        map.fold_range(range, placeholder, cx)
    })
    .expect("折叠应成功");

    // chunk 层：窗口起点落在占位符内部（列 200..204），仍必须携带渲染描述。
    let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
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
    assert_eq!(
        clipped_has_renderer,
        Some(true),
        "被水平窗口裁剪的占位符 chunk 仍必须携带渲染描述"
    );

    // 布局层：同一窗口下仍必须生成占位符元素片段。
    let visual = cx.add_empty_window();
    visual.draw(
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
                .expect("测试字体必须包含拉丁字形");
            let layout = layout_visible_lines(
                map.update(cx, |map, cx| map.snapshot(cx)),
                None,
                EditorPresentation::new(&snapshot.clone().into(), None),
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(point(px(0.), px(0.)), size(px(300.), px(40.))),
                        text_clip_bounds: Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(300.), px(40.)),
                        ),
                        gutter: None,
                    },
                    active_lines: &BTreeSet::new(),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::ZERO,
                    scroll_offset: point(em_advance * 266., px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );
            assert!(
                layout.lines.iter().any(|line| line
                    .line
                    .fragments
                    .iter()
                    .any(|fragment| matches!(fragment, LineFragment::Element { .. }))),
                "被窗口裁剪的占位符仍必须生成元素片段"
            );
            Empty
        },
    );
}

/// diff 滚动条标记按显示链实际持有的 diff 装饰投影，与文档形态无关。
#[gpui::test]
fn diff_scrollbar_markers_render_from_diff_decorations(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let snapshot: MultiBufferSnapshot = Buffer::from_text(
        "line0\nline1\nline2\nline3\n".to_owned(),
        BufferConfig::default(),
    )
    .expect("测试 Buffer 应能创建")
    .snapshot()
    .into();
    let map = new_display_map(cx, snapshot.clone());
    let hunk =
        crate::display_map::EditorHunk::conflict("marker-test", &snapshot, 6..12, 9, |offset| {
            offset
        })
        .expect("冲突 hunk 范围应有效");
    cx.update_entity(&map, |map, cx| {
        map.set_editor_hunks(Arc::from(vec![hunk]), cx)
    });
    let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
    let track = Bounds::new(point(px(0.), px(0.)), size(px(15.), px(200.)));
    let groups = display.scrollbar_marker_groups(track, 1.0, px(20.));
    assert!(
        groups[0]
            .as_ref()
            .is_some_and(|markers| !markers.is_empty()),
        "持有 diff 装饰的文档必须投影注入 hunk 的滚动条标记"
    );
}

#[gpui::test]
fn annotation_scrollbar_markers_render_and_clear_from_display_decorations(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let snapshot: MultiBufferSnapshot = Buffer::from_text(
        "line0\nline1\nline2\nline3\n".to_owned(),
        BufferConfig::default(),
    )
    .expect("测试 Buffer 应能创建")
    .snapshot()
    .into();
    let map = new_display_map(cx, snapshot);
    let range = MultiBufferRange::new(MultiBufferOffset::new(6), MultiBufferOffset::new(11))
        .expect("标注范围应有效");
    let color = gpui::rgba(0x336699ff);
    cx.update_entity(&map, |map, cx| {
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
    let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
    let track = Bounds::new(point(px(0.), px(0.)), size(px(15.), px(200.)));
    let groups = display.scrollbar_marker_groups(track, 1.0, px(20.));
    let annotation_markers = groups[2].as_ref().expect("应存在滚动条标注标记分组");
    assert_eq!(annotation_markers.len(), 1);
    assert_eq!(
        annotation_markers[0].kind,
        ScrollbarMarkerKind::Annotation(color)
    );

    cx.update_entity(&map, |map, cx| {
        map.set_annotation_decorations(Arc::from([]), cx);
    });
    let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
    let groups = display.scrollbar_marker_groups(track, 1.0, px(20.));
    assert!(groups[2].is_none(), "清空标注装饰后应移除滚动条标注分组");
}
