use super::*;
use crate::display_map::{
    DisplayBias,
    test_support::{new_display_map, project_display_snapshot, resolved_hunks},
};
use gpui::{AppContext, Empty, TestAppContext, px};
use std::{iter, slice};
use zcv_multi_buffer::DisplayHunk;
use zcv_text::{Buffer, BufferConfig, BufferId};

impl DiffDecorationSnapshot {
    /// 由已解析的组合绝对坐标输入构建装饰快照（渲染单元测试入口）。
    pub(crate) fn from_resolved(
        snapshot: &DisplaySnapshot,
        resolved: Vec<ResolvedDiffHunk>,
        editor_hunks: &[EditorHunk],
    ) -> Self {
        let hunk_count = resolved.len();
        Self::from_indexed_resolved(
            snapshot,
            resolved.into_iter().enumerate().collect(),
            editor_hunks,
            hunk_count,
        )
    }
}

pub(crate) fn hunk_rendering(
    snapshot: &DisplaySnapshot,
    resolved: impl Iterator<Item = ResolvedDiffHunk>,
) -> HunkRendering {
    hunk_rendering_indexed(snapshot, resolved.enumerate())
}

impl SearchDecorationSnapshot {
    pub(crate) fn for_test(
        display: &DisplaySnapshot,
        ranges: &[MultiBufferRange],
        active_index: usize,
    ) -> Self {
        let projected_rows = ranges
            .iter()
            .flat_map(|range| display.project_text_range(*range).unwrap_or_default())
            .map(projected_row_range)
            .collect::<Arc<[_]>>();
        let projected_rows_lock = OnceLock::new();
        let _ = projected_rows_lock.set(projected_rows);
        Self {
            ranges: Arc::from(ranges),
            active_index,
            projected_rows: projected_rows_lock,
        }
    }

    pub(crate) fn projected_rows_for_test(&self) -> &[Range<usize>] {
        self.projected_rows.get().map_or(&[], |rows| rows.as_ref())
    }
}

fn snapshot_from_text(cx: &mut TestAppContext, text: &str) -> DisplaySnapshot {
    let buffer =
        Buffer::from_text(text.into(), BufferConfig::default()).expect("应创建测试 Buffer");
    project_display_snapshot(cx, buffer.snapshot())
}

fn hunk(
    range: Range<usize>,
    old_range: Range<usize>,
    kind: DiffHunkKind,
    staging: DiffHunkStaging,
) -> DisplayHunk {
    DisplayHunk {
        range,
        old_range,
        kind,
        staging,
    }
}

#[gpui::test]
fn folded_deleted_hunk_anchors_around_wrapped_rows(cx: &mut TestAppContext) {
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let text_system = window.text_system().clone();
            let font = window.text_style().font();
            let font_size = window.text_style().font_size.to_pixels(window.rem_size());
            let build_wrapped = |long_line: usize, cx: &mut gpui::App| {
                let lines = (0..24)
                    .map(|i| {
                        if i == long_line {
                            "x".repeat(120)
                        } else {
                            format!("line {i}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let buffer =
                    Buffer::from_text(lines, BufferConfig::default()).expect("应创建测试 Buffer");
                let map = new_display_map(cx, buffer.snapshot());
                assert!(
                    cx.update_entity(&map, |map, cx| map.set_wrap_width(
                        Some(px(100.)),
                        font.clone(),
                        font_size,
                        &text_system,
                        cx
                    )),
                    "第 {long_line} 行应产生软换行"
                );
                cx.update_entity(&map, |map, cx| map.snapshot(cx))
            };

            // 1. 删除点逻辑行本身软换行：锚点必须覆盖全部子行（三角落在删除点最后子行行尾）。
            let snapshot = build_wrapped(20, cx);
            let start = snapshot.line_to_display_row(Line::new(20)).unwrap().get();
            let end = snapshot.line_to_display_row(Line::new(21)).unwrap().get();
            assert!(end > start + 1, "软换行行应拆成多个子行");
            let del = hunk(
                20..20,
                20..21,
                DiffHunkKind::Deleted,
                DiffHunkStaging::NoStaging,
            );
            let rendered = hunk_rendering(
                &snapshot,
                resolved_hunks(slice::from_ref(&del), &[false], &[None], &[]).into_iter(),
            );
            assert_eq!(
                rendered.hit_regions,
                vec![(start..end, 0, DiffHunkKind::Deleted)],
                "折叠删除块锚点应覆盖软换行的全部子行"
            );

            // 2. 删除点在软换行之前：删除点行是单行，三角落在软换行第一子行行首。
            let snapshot = build_wrapped(16, cx);
            let del_start = snapshot.line_to_display_row(Line::new(15)).unwrap().get();
            let wrapped_first = snapshot.line_to_display_row(Line::new(16)).unwrap().get();
            let wrapped_next = snapshot.line_to_display_row(Line::new(17)).unwrap().get();
            assert!(wrapped_next > wrapped_first + 1, "第 16 行应拆成多个子行");
            assert_eq!(wrapped_first, del_start + 1, "删除点行应为单显示行");
            let del = hunk(
                15..15,
                15..16,
                DiffHunkKind::Deleted,
                DiffHunkStaging::NoStaging,
            );
            let rendered = hunk_rendering(
                &snapshot,
                resolved_hunks(slice::from_ref(&del), &[false], &[None], &[]).into_iter(),
            );
            assert_eq!(
                rendered.hit_regions,
                vec![(del_start..del_start + 1, 0, DiffHunkKind::Deleted)],
                "删除点在软换行之前时锚点应落在软换行第一子行行首"
            );
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn every_diff_hunk_exposes_a_control_anchor(cx: &mut TestAppContext) {
    let snapshot = snapshot_from_text(cx, "line0\nline1\nline2\nline3\nline4\n");
    let hunks = [
        hunk(0..1, 0..0, DiffHunkKind::Added, DiffHunkStaging::NoStaging),
        hunk(
            2..3,
            2..3,
            DiffHunkKind::Modified,
            DiffHunkStaging::NoStaging,
        ),
        hunk(
            4..4,
            4..5,
            DiffHunkKind::Deleted,
            DiffHunkStaging::NoStaging,
        ),
    ];
    let rendered = hunk_rendering(
        &snapshot,
        resolved_hunks(&hunks, &[false, false, false], &[None, None, None], &[]).into_iter(),
    );
    assert_eq!(
        rendered
            .controls
            .iter()
            .map(|(rows, target)| {
                let HunkControlTarget::Diff(hunk) = target else {
                    unreachable!("普通 diff 渲染不应产生自定义 hunk")
                };
                (rows.start, hunk.buffer_id)
            })
            .collect::<Vec<_>>(),
        vec![
            (0, BufferId::new(0)),
            (2, BufferId::new(1)),
            (4, BufferId::new(2)),
        ]
    );
    assert!(
        rendered
            .hit_regions
            .iter()
            .any(|(_, index, kind)| *index == 0 && *kind == DiffHunkKind::Added),
        "纯新增块应可点击展开"
    );
}

#[gpui::test]
fn materialized_modified_hunk_uses_real_old_and_new_document_rows(cx: &mut TestAppContext) {
    let snapshot = snapshot_from_text(cx, "context\nold\nnew\nafter\n");
    let modified = hunk(
        2..3,
        10..11,
        DiffHunkKind::Modified,
        DiffHunkStaging::NoStaging,
    );
    let rendered = hunk_rendering(
        &snapshot,
        resolved_hunks(slice::from_ref(&modified), &[true], &[Some(1..2)], &[]).into_iter(),
    );
    assert_eq!(
        rendered.scrollbar_rows,
        vec![
            (1..2, DiffHunkKind::Deleted, DiffHunkStaging::NoStaging),
            (2..3, DiffHunkKind::Added, DiffHunkStaging::NoStaging)
        ]
    );
    assert_eq!(
        rendered.strips,
        vec![(1..3, DiffHunkKind::Modified, DiffHunkStaging::NoStaging)]
    );
    assert_eq!(
        rendered.controls,
        vec![(
            1..3,
            HunkControlTarget::Diff(DiffHunkSource {
                buffer_id: BufferId::new(0),
                range: None,
            })
        )]
    );
    assert_eq!(
        rendered.hit_regions,
        vec![(1..3, 0, DiffHunkKind::Modified)],
        "物化旧侧与普通编辑器共用 gutter 折叠入口"
    );
}

#[gpui::test]
fn word_diff_highlights_require_expanded_and_stay_on_side_across_wraps(cx: &mut TestAppContext) {
    // 1. 词级背景只在展开态出现。
    let snapshot = snapshot_from_text(cx, "old\nnew\n");
    let hunks = [hunk(
        1..2,
        0..1,
        DiffHunkKind::Modified,
        DiffHunkStaging::NoStaging,
    )];
    let word_diffs = [vec![
        (DiffHunkKind::Deleted, 0..3),
        (DiffHunkKind::Added, 4..7),
    ]];
    let collapsed = hunk_rendering(
        &snapshot,
        resolved_hunks(&hunks, &[false], &[Some(0..1)], &word_diffs).into_iter(),
    );
    assert!(collapsed.word_diff_highlights.is_empty());
    let expanded = hunk_rendering(
        &snapshot,
        resolved_hunks(&hunks, &[true], &[Some(0..1)], &word_diffs).into_iter(),
    );
    assert_eq!(expanded.word_diff_highlights, word_diffs[0]);

    // 2. 软换行下词级背景保持在各自一侧，不延伸到上下文行。
    let text = "context\n    old_alpha beta gamma delta epsilon zeta eta theta\nold_tail\n    new_alpha beta gamma delta epsilon zeta eta theta\nnew_tail\ncontext_after\n";
    let buffer = Buffer::from_text(text.into(), BufferConfig::default()).unwrap();
    let map = new_display_map(cx, buffer.snapshot());
    map.update(cx, |map, cx| {
        map.set_wrap_width(
            Some(px(100.)),
            gpui::font("Helvetica"),
            px(16.),
            &cx.text_system().clone(),
            cx,
        );
    });
    cx.run_until_parked();
    let snapshot = map.update(cx, |map, cx| map.snapshot(cx));
    let old = text.find("old_alpha").unwrap()..text.find("old_tail").unwrap() + "old_tail".len();
    let new = text.find("new_alpha").unwrap()..text.find("new_tail").unwrap() + "new_tail".len();
    let highlights = vec![(DiffHunkKind::Deleted, old), (DiffHunkKind::Added, new)];
    let modified = hunk(3..5, 1..3, DiffHunkKind::Modified, DiffHunkStaging::Staged);
    let decorations = DiffDecorationSnapshot::from_resolved(
        &snapshot,
        resolved_hunks(
            &[modified],
            &[true],
            &[Some(1..3)],
            slice::from_ref(&highlights),
        ),
        &[],
    );
    let actual: Vec<_> = decorations
        .visible_word_diff_highlights(&(0..snapshot.line_count()))
        .collect();
    let expected: Vec<_> = highlights
        .iter()
        .map(|(kind, range)| {
            let pt = |off| {
                snapshot
                    .offset_to_display_point_with_bias(
                        MultiBufferOffset::new(off),
                        DisplayBias::Right,
                    )
                    .unwrap()
            };
            (*kind, DisplayRange::new(pt(range.start), pt(range.end)))
        })
        .collect();
    assert_eq!(actual, expected, "词级范围不能延伸到另一侧或上下文行");
    let context_row = snapshot.line_to_display_row(Line::new(5)).unwrap().get();
    assert_eq!(
        decorations
            .visible_word_diff_highlights(&(context_row..snapshot.line_count()))
            .count(),
        0,
        "上下文行不能继承旧侧的词级删除背景"
    );
}

#[gpui::test]
fn staging_drives_hollow_blocks_and_not_click_regions(cx: &mut TestAppContext) {
    let snapshot = snapshot_from_text(cx, "a\nb\nc\n");

    // 暂存语义透传到行标记与 gutter 竖条，多行已暂存/待暂存合并为单个 hollow 块；未暂存无 hollow 块。
    for (staging, expect_hollow) in [
        (DiffHunkStaging::Staged, true),
        (DiffHunkStaging::StagingPending, true),
        (DiffHunkStaging::NoStaging, false),
    ] {
        let added = hunk(1..3, 1..3, DiffHunkKind::Added, staging);
        let rendered = hunk_rendering(
            &snapshot,
            resolved_hunks(&[added], &[true], &[None], &[]).into_iter(),
        );
        assert_eq!(
            rendered.scrollbar_rows,
            vec![(1..3, DiffHunkKind::Added, staging)]
        );
        assert_eq!(rendered.strips, vec![(1..3, DiffHunkKind::Added, staging)]);
        assert_eq!(
            rendered.hollow_blocks,
            if expect_hollow {
                iter::once(1..3).collect::<Vec<_>>()
            } else {
                Vec::new()
            }
        );
    }

    // 点击区域不随暂存语义变化。
    for staging in [
        DiffHunkStaging::Staged,
        DiffHunkStaging::Unstaged,
        DiffHunkStaging::NoStaging,
    ] {
        let added = hunk(0..1, 0..0, DiffHunkKind::Added, staging);
        let rendered = hunk_rendering(
            &snapshot,
            resolved_hunks(&[added], &[true], &[None], &[]).into_iter(),
        );
        assert_eq!(
            rendered.hit_regions,
            vec![(0..1, 0, DiffHunkKind::Added)],
            "点击区域不应随暂存语义变化：{staging:?}"
        );
    }
}
