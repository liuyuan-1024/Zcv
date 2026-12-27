use std::path::Path;

use gpui::{AppContext as _, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, Line, TransactionMetadata};

use super::{super::*, support::*};

/// 范围查询返回当前快照的组合坐标；行游标与按字节查询共享源映射语义。
#[gpui::test]
fn source_range_projection_follows_the_queried_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/fragmented.rs", "a\nb\nc\nd\n", cx);
    let prefix = singleton("src/first.rs", "prefix\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(prefix, 0..1, cx)], cx);
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(source.clone(), 0..2, cx),
                ExcerptRange::line_range(source, 2..4, cx),
            ],
            cx,
        );
    });
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    // prefix(6) + 分隔换行(1) + "a\nb"(3) + 分隔换行(1) = 11；2..4 为 "c\nd" (4..7)。
    let source = snapshot.source_at(ByteOffset::new(11)).unwrap();
    let range = source
        .project_range(ByteOffset::new(4)..ByteOffset::new(7))
        .unwrap();
    assert_eq!(
        range,
        MultiBufferOffset::new(11)..MultiBufferOffset::new(14)
    );
    let cursor = snapshot.line_cursor(Line::new(3)).unwrap();
    let at_line = cursor.source().unwrap();
    assert_eq!(at_line.source_offset(), source.source_offset());
    assert_eq!(
        at_line.project_range(ByteOffset::new(4)..ByteOffset::new(7)),
        Some(range)
    );
}

/// 连续片段可以跨越删除投影；未展示的源文本不能被折叠范围跨过。
#[gpui::test]
fn source_range_projection_requires_contiguous_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working = singleton("src/fragmented.rs", "a\nb\nc\nd\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        let mut file = test_diff_file(working, "src/fragmented.rs", "a\nold\nb\nc\nd\n", cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(vec![0..2, 3..4]);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    // working "a\nb" (0..3) + deleted "old\n" -> "a\nold\nb" (0..7)。
    let source = snapshot.source_at(ByteOffset::new(6)).unwrap();
    let range = source
        .project_range(ByteOffset::new(0)..ByteOffset::new(3))
        .unwrap();
    assert_eq!(range, MultiBufferOffset::new(0)..MultiBufferOffset::new(7));
    let first = snapshot.source_at(ByteOffset::ZERO).unwrap();
    assert_eq!(
        first.project_range(ByteOffset::new(0)..ByteOffset::new(3)),
        Some(range)
    );
    assert!(
        source
            .project_range(ByteOffset::new(0)..ByteOffset::new(8))
            .is_none()
    );
    assert!(
        source
            .project_range(ByteOffset::new(2)..ByteOffset::new(2))
            .is_none()
    );
}

#[gpui::test]
fn source_range_projection_keeps_logical_identity_across_diff_windows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working = singleton("src/windows.rs", "a\ngap1\ngap2\np\nnew\nq\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        let mut file = test_diff_file(working, "src/windows.rs", "A\ngap1\ngap2\np\nold\nq\n", cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(vec![0..1, 3..6]);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(snapshot.text_bytes(), b"A\na\np\nold\nnew\nq");
    let source = snapshot.source_at(ByteOffset::new(10)).unwrap();
    assert_eq!(
        source.project_range(ByteOffset::new(12)..ByteOffset::new(19)),
        Some(MultiBufferOffset::new(4)..MultiBufferOffset::new(15))
    );
    assert_output_coordinates(&snapshot);
}

/// 源坐标和组合坐标只属于各自快照；后续编辑不能改变已持有快照的投影结果。
#[gpui::test]
fn source_range_projection_uses_its_snapshot_after_source_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/edited.rs", "a\nb\nc\n", cx);
    let buffer = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let before = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    source.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "前\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let after = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        before
            .source_at(ByteOffset::new(2))
            .unwrap()
            .project_range(ByteOffset::new(2)..ByteOffset::new(4)),
        Some(MultiBufferOffset::new(2)..MultiBufferOffset::new(4)),
    );
    let cursor = after.line_cursor(Line::new(2)).unwrap();
    let source = cursor.source().unwrap();
    assert_eq!(source.source_offset(), ByteOffset::new(6));
    assert_eq!(
        source.project_range(ByteOffset::new(6)..ByteOffset::new(8)),
        Some(MultiBufferOffset::new(6)..MultiBufferOffset::new(8)),
    );
}

#[gpui::test]
fn anchor_resolves_to_neighbor_path_after_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "a\n", cx);
    let second = singleton("src/b.rs", "b\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(second.clone(), 0..1, cx),
            ],
            cx,
        );
    });

    // b.rs 的组合起点是 2（a "a\n" 占 2 字节）。
    let anchor = cx.read_entity(&combined, |buffer, _| {
        buffer.anchor_at(ByteOffset::new(2), Affinity::After)
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/b.rs"), cx)
    });

    let resolved = cx.read_entity(&combined, |buffer, _| {
        buffer
            .anchor_offset(&anchor)
            .expect("移除路径后的组合 Anchor 必须能定位到结构边界")
    });
    assert_eq!(
        resolved,
        Into::into(ByteOffset::new(1)),
        "b.rs 消失后应回退到前驱 a.rs 的末尾"
    );
}

/// 结构性投影可以变为空；位置状态仍必须有确定的组合坐标。
#[gpui::test]
fn anchor_resolves_to_document_start_when_projection_becomes_empty(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "甲乙\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
    });
    let anchor = cx.read_entity(&combined, |buffer, _| {
        buffer.anchor_at(ByteOffset::new("甲".len()), Affinity::After)
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/a.rs"), cx);
        assert_eq!(
            buffer
                .anchor_offset(&anchor)
                .expect("空投影仍必须有文首结构边界"),
            MultiBufferOffset::ZERO
        );
        assert_eq!(
            buffer
                .projected_anchor_offset(&anchor)
                .expect("退出投影不是 Anchor 版本错误"),
            None,
            "附属状态不能迁移到空投影的文首"
        );
    });
}

#[gpui::test]
fn composite_anchor_resolves_in_the_same_file_after_excerpt_refresh(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "zero\none\ntwo\nthree\nfour\n", cx);
    let second = singleton("src/b.rs", "alpha\nbeta\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..2, cx),
                ExcerptRange::line_range(first.clone(), 3..5, cx),
                ExcerptRange::line_range(second, 0..2, cx),
            ],
            cx,
        );
    });
    let anchor = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let excerpt = &snapshot.excerpts().nth(1).unwrap();
        buffer.anchor_at(
            ByteOffset::new(excerpt.output_range().start().get() + 2),
            Affinity::After,
        )
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(first, 0..2, cx)], cx);
        let offset = buffer
            .anchor_offset(&anchor)
            .expect("同一文件仍有 excerpt 时应解析到最近位置");
        let snapshot = buffer.snapshot(cx);
        let excerpt = snapshot.excerpts().next().unwrap();
        assert_eq!(
            offset.get(),
            excerpt.output_range().start().get() + excerpt.source_range().len()
        );
    });
}

#[gpui::test]
fn source_anchor_at_excerpt_boundary_resolves_to_following_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\ntwo\nthree\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source, 1..3, cx),
            ],
            cx,
        );
        let snapshot = buffer.snapshot(cx);
        let boundary = snapshot.excerpts().nth(1).unwrap().output_range().start();
        let anchor = buffer.anchor_at(boundary, Affinity::After);
        assert_eq!(
            buffer.anchor_offset(&anchor).expect("共享源边界必须能解析"),
            boundary,
            "共享源边界必须归属后续 excerpt"
        );
    });
}

#[gpui::test]
fn anchor_at_previous_excerpt_content_end_stays_in_previous_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let lines = (0..10).map(|i| format!("line {i}\n")).collect::<String>();
    let source = singleton("src/a.rs", &lines, cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(source.clone(), 0..2, cx),
                ExcerptRange::line_range(source, 5..7, cx),
            ],
            cx,
        );
        let snapshot = buffer.snapshot(cx);
        let first_end = snapshot.excerpts().next().unwrap().output_range().end();
        let second_start = snapshot.excerpts().nth(1).unwrap().output_range().start();
        let content_end = ByteOffset::new(first_end.get() - 1);
        assert_eq!(content_end.get() + 1, second_start.get());

        let anchor_at_end = buffer.anchor_at(content_end, Affinity::After);
        assert_eq!(
            buffer
                .anchor_offset(&anchor_at_end)
                .expect("content_end 锚点必须可解析"),
            content_end.into(),
            "前一片段 content_end 必须停留在前一片段，不能跳到后一片段"
        );
        let anchor_at_next = buffer.anchor_at(second_start, Affinity::After);
        assert_eq!(
            buffer
                .anchor_offset(&anchor_at_next)
                .expect("后一片段起点必须可解析"),
            second_start,
            "后一片段起点必须仍归属后一片段"
        );
    });
}

#[gpui::test]
fn composite_anchor_falls_forward_when_its_file_leaves_the_diff(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let third = singleton("src/c.rs", "three\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
                ExcerptRange::line_range(third.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let anchor = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let excerpt = &snapshot.excerpts().next().unwrap();
        buffer.anchor_at(excerpt.output_range().start(), Affinity::After)
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(third, 0..1, cx)], cx);
        let offset = buffer
            .anchor_offset(&anchor)
            .expect("原文件消失后应解析到仍存在的后继文件");
        assert_eq!(
            offset,
            buffer
                .snapshot(cx)
                .excerpts()
                .next()
                .unwrap()
                .output_range()
                .start()
        );
    });
}

/// 源锚点版本晚于目标快照时，禁止落到邻近文件/坐标。
#[gpui::test]
fn invalid_source_anchor_does_not_fall_forward_to_another_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });
    let valid = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let excerpt = snapshot.excerpts().next().unwrap();
        buffer.anchor_at(excerpt.output_range().start(), Affinity::After)
    });
    let invalid = match valid {
        MultiBufferAnchor::Excerpt(anchor) => MultiBufferAnchor::Excerpt(ExcerptAnchor {
            path: anchor.path,
            source_id: anchor.source_id,
            text_anchor: Anchor::new(BufferVersion::new(u64::MAX), anchor.text_anchor.offset())
                .with_affinity(anchor.text_anchor.affinity()),
            ..anchor
        }),
        other => other,
    };

    cx.read_entity(&combined, |buffer, _| {
        assert!(buffer.anchor_offset(&valid).is_ok());
        assert!(
            buffer.anchor_offset(&invalid).is_err(),
            "版本失效的源锚点不得落到邻近文件/坐标"
        );
    });
}

/// 外部文本更新与普通编辑共用版本化坐标链，已有锚点自动跟随差异编辑。
#[gpui::test]
fn external_text_update_keeps_existing_anchor_mapped(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "alpha\ncharlie\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let anchor = cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
        // \"charlie\" 行首（源 offset 6）。
        buffer.anchor_at(ByteOffset::new(6), Affinity::After)
    });

    // 外部文本更新：在 \"alpha\" 后插入一整行 \"bravo\"。
    cx.update_entity(&source, |source, cx| {
        source
            .replace_text("alpha\nbravo\ncharlie\n".to_owned(), cx)
            .expect("外部 reload 应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            snapshot.anchor_offset(&anchor).expect("锚点应随源编辑推进"),
            MultiBufferOffset::new(12),
            "锚点应随插入行下移"
        );
    });
}

#[gpui::test]
fn anchor_from_empty_source_follows_the_end_after_window_refresh(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "", cx);
    let combined = cx.new(MultiBuffer::empty);
    let anchor = combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source.clone(), 0..1, cx)], cx);
        buffer
            .snapshot(cx)
            .anchor_at(MultiBufferOffset::ZERO, Affinity::After)
    });
    source.update(cx, |source, cx| {
        source.replace_text("one\ntwo\nthree\n".into(), cx).unwrap()
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source, 2..4, cx),
            ],
            cx,
        );
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            snapshot.anchor_offset(&anchor).unwrap(),
            snapshot.len_bytes()
        );
        assert_eq!(
            snapshot.projected_anchor_offset(&anchor).unwrap(),
            Some(snapshot.len_bytes())
        );
    });
}

#[gpui::test]
fn terminal_source_anchors_follow_prefix_and_suffix_after_window_refresh(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    let (start, end) = combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source.clone(), 0..3, cx)], cx);
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.anchor_at(MultiBufferOffset::ZERO, Affinity::Before),
            snapshot.anchor_at(snapshot.len_bytes(), Affinity::After),
        )
    });
    source.update(cx, |source, cx| {
        let snapshot = source.text_snapshot();
        source
            .edit(
                [
                    Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap(),
                    Edit::insert(snapshot.len_bytes(), "suffix\n").unwrap(),
                ],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source, 3..5, cx),
            ],
            cx,
        );
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            snapshot.anchor_offset(&start).unwrap(),
            MultiBufferOffset::ZERO
        );
        assert_eq!(
            snapshot.projected_anchor_offset(&start).unwrap(),
            Some(MultiBufferOffset::ZERO)
        );
        assert_eq!(snapshot.anchor_offset(&end).unwrap(), snapshot.len_bytes());
        assert_eq!(
            snapshot.projected_anchor_offset(&end).unwrap(),
            Some(snapshot.len_bytes())
        );
    });
}

#[gpui::test]
fn deleted_side_anchors_keep_order_and_detach_when_collapsed(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working = singleton("src/a.rs", "before\nnew\nafter\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(
            vec![test_diff_file(
                working,
                "src/a.rs",
                "before\nold\nafter\n",
                cx,
            )],
            cx,
        );
    });
    cx.run_until_parked();
    let (first, second) = combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let first = snapshot.anchor_at("before\n".len(), Affinity::After);
        let second = snapshot.anchor_at("before\nol".len(), Affinity::After);
        assert_eq!(first.cmp(&second, &snapshot), Ordering::Less);
        assert_eq!(
            snapshot.anchor_offset(&second).unwrap().get(),
            "before\nol".len()
        );
        let MultiBufferAnchor::Excerpt(mut invalid) = second else {
            panic!("删除侧必须生成源 Anchor")
        };
        let base = invalid.diff_base_anchor.as_mut().unwrap();
        base.text_anchor = Anchor::new(BufferVersion::new(u64::MAX), base.text_anchor.offset());
        assert!(
            snapshot
                .anchor_offset(&MultiBufferAnchor::Excerpt(invalid))
                .is_err(),
            "基线版本错误不能降级为脱离投影"
        );
        (first, second)
    });
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(false, cx);
        let snapshot = buffer.snapshot(cx);
        assert!(snapshot.projected_anchor_offset(&first).unwrap().is_none());
        assert!(snapshot.projected_anchor_offset(&second).unwrap().is_none());
        assert_eq!(
            snapshot.anchor_offset(&first).unwrap(),
            snapshot.anchor_offset(&second).unwrap()
        );
    });
}

#[gpui::test]
fn coordinate_cursor_anchors_match_snapshot_across_excerpt_boundaries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "甲乙", cx);
    let second = singleton("src/second.rs", "last", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    let mut cursor = MultiBufferCoordinateCursor::new(&snapshot);
    for offset in [0, 3, 6, 7, 8, snapshot.len_bytes().get()] {
        let offset = MultiBufferOffset::new(offset);
        for affinity in [Affinity::Before, Affinity::After] {
            assert_eq!(
                cursor.anchor_at(offset, affinity),
                snapshot.anchor_at(offset, affinity),
                "偏移 {offset:?} 的游标锚点必须与随机定位一致"
            );
        }
    }
}

#[gpui::test]
fn detached_anchor_keeps_source_identity_until_projection_returns(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a\n", cx);
    let b = singleton("src/b.rs", "b\n", cx);
    let multi = cx.new(MultiBuffer::empty);
    let anchor = multi.update(cx, |multi, cx| {
        multi.set_excerpts(
            vec![
                ExcerptRange::line_range(a, 0..1, cx),
                ExcerptRange::line_range(b.clone(), 0..1, cx),
            ],
            cx,
        );
        let snapshot = multi.snapshot(cx);
        let start = snapshot
            .excerpts()
            .find(|excerpt| excerpt.path() == Path::new("src/b.rs"))
            .unwrap()
            .output_range()
            .start()
            .get();
        snapshot.anchor_at(start + 1, Affinity::After)
    });
    multi.update(cx, |multi, cx| {
        multi.remove_excerpts_for_path(Path::new("src/b.rs"), cx);
        let snapshot = multi.snapshot(cx);
        assert_eq!(
            snapshot.source_path_for_anchor(&anchor),
            Some(Path::new("src/b.rs"))
        );
        assert!(snapshot.projected_anchor_offset(&anchor).unwrap().is_none());
        assert_eq!(
            snapshot.anchor_offset(&anchor).unwrap(),
            snapshot.len_bytes()
        );
        assert!(
            snapshot
                .source_path_for_anchor(&MultiBufferAnchor::Min)
                .is_none()
        );
        multi.set_excerpts_for_path(vec![ExcerptRange::line_range(b, 0..1, cx)], cx);
        assert!(
            multi
                .snapshot(cx)
                .projected_anchor_offset(&anchor)
                .unwrap()
                .is_some()
        );
    });
}

#[gpui::test]
fn reordering_keeps_source_edits_and_anchor_identity(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("a.rs", "abc", cx);
    let other = singleton("src/b.rs", "xyz", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        for item in [source.clone(), other] {
            buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(item, 0..1, cx)], cx);
        }
    });
    source.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(1), "!").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        let before = buffer.snapshot(cx);
        let anchor = before.anchor_at(ByteOffset::new(2), Affinity::After);
        buffer.set_path_order(crate::PathOrder::Tree, cx);
        let after = buffer.snapshot(cx);
        assert_eq!(
            after.excerpts().next().unwrap().path(),
            Path::new("src/b.rs")
        );
        assert_eq!(
            after.last_excerpt().unwrap().buffer_id(),
            source.read(cx).buffer_id()
        );
        assert!(source.read(cx).is_dirty());
        assert_eq!(after.anchor_offset(&anchor).unwrap().get(), 6);
        assert_eq!(before.anchor_offset(&anchor).unwrap().get(), 2);
        buffer.set_path_order(crate::PathOrder::Natural, cx);
        assert_eq!(buffer.snapshot(cx).anchor_offset(&anchor).unwrap().get(), 2);
    });
}
