use std::path::Path;

use gpui::{AppContext as _, TestAppContext};

use zcv_text::{ByteOffset, Edit, Line, TransactionMetadata};

use super::{super::*, support::*};

/// 范围查询返回当前快照的组合坐标；支持跨删除投影、多窗口与快照不可变性，拒绝跨未展示区间。
#[gpui::test]
fn source_range_projection_across_excerpts_diff_windows_and_edits(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 跟随被查询的 excerpt，行游标与按字节查询共享源映射。
    let source = singleton("src/fragmented.rs", "a\nb\nc\nd\n", cx);
    let prefix = singleton("src/first.rs", "prefix\n", cx);
    let buffer = composite_lines(
        &[(prefix, 0..1), (source.clone(), 0..2), (source, 2..4)],
        cx,
    );
    let snapshot = snapshot_of(&buffer, cx);
    let src = snapshot.source_at(ByteOffset::new(11)).unwrap();
    let range = src
        .project_range(ByteOffset::new(4)..ByteOffset::new(7))
        .unwrap();
    assert_eq!(
        range,
        MultiBufferOffset::new(11)..MultiBufferOffset::new(14)
    );
    let at_line = snapshot
        .line_cursor(Line::new(3))
        .unwrap()
        .source()
        .unwrap();
    assert_eq!(at_line.source_offset(), src.source_offset());
    assert_eq!(
        at_line.project_range(ByteOffset::new(4)..ByteOffset::new(7)),
        Some(range)
    );

    // 2. 连续片段可跨删除投影，未展示文本不可跨过。
    let working = singleton("src/fragmented.rs", "a\nb\nc\nd\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        let mut file = test_diff_file(working, "src/fragmented.rs", "a\nold\nb\nc\nd\n", cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(vec![0..2, 3..4]);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let snapshot = snapshot_of(&buffer, cx);
    let src = snapshot.source_at(ByteOffset::new(6)).unwrap();
    let range = src
        .project_range(ByteOffset::new(0)..ByteOffset::new(3))
        .unwrap();
    assert_eq!(range, MultiBufferOffset::new(0)..MultiBufferOffset::new(7));
    assert_eq!(
        snapshot
            .source_at(ByteOffset::ZERO)
            .unwrap()
            .project_range(ByteOffset::new(0)..ByteOffset::new(3)),
        Some(range)
    );
    assert!(
        src.project_range(ByteOffset::new(0)..ByteOffset::new(8))
            .is_none()
    );
    assert!(
        src.project_range(ByteOffset::new(2)..ByteOffset::new(2))
            .is_none()
    );

    // 3. 多 diff 窗口保持逻辑身份与输出坐标一致。
    let working = singleton("src/windows.rs", "a\ngap1\ngap2\np\nnew\nq\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        let mut file = test_diff_file(working, "src/windows.rs", "A\ngap1\ngap2\np\nold\nq\n", cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(vec![0..1, 3..6]);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let snapshot = snapshot_of(&buffer, cx);
    assert_eq!(snapshot.text_bytes(), b"A\na\np\nold\nnew\nq");
    assert_eq!(
        snapshot
            .source_at(ByteOffset::new(10))
            .unwrap()
            .project_range(ByteOffset::new(12)..ByteOffset::new(19)),
        Some(MultiBufferOffset::new(4)..MultiBufferOffset::new(15))
    );
    assert_output_coordinates(&snapshot);

    // 4. 后续编辑不改变已持有快照的投影结果。
    let source = singleton("src/edited.rs", "a\nb\nc\n", cx);
    let buffer = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let before = snapshot_of(&buffer, cx);
    insert_source(&source, 0, "前\n", cx);
    let after = snapshot_of(&buffer, cx);
    assert_eq!(
        before
            .source_at(ByteOffset::new(2))
            .unwrap()
            .project_range(ByteOffset::new(2)..ByteOffset::new(4)),
        Some(MultiBufferOffset::new(2)..MultiBufferOffset::new(4)),
    );
    let at_line = after.line_cursor(Line::new(2)).unwrap().source().unwrap();
    assert_eq!(at_line.source_offset(), ByteOffset::new(6));
    assert_eq!(
        at_line.project_range(ByteOffset::new(6)..ByteOffset::new(8)),
        Some(MultiBufferOffset::new(6)..MultiBufferOffset::new(8)),
    );
}

#[gpui::test]
fn anchor_fallback_and_detachment_on_path_removal_and_refresh(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 移除路径后回退到前驱末尾；投影变空后回退到文首且 projected_anchor_offset 为 None。
    let first = singleton("src/a.rs", "a\n", cx);
    let second = singleton("src/b.rs", "b\n", cx);
    let combined = composite_lines(&[(first, 0..1), (second, 0..1)], cx);
    let anchor = combined.read_with(cx, |b, _| b.anchor_at(ByteOffset::new(2), Affinity::After));
    combined.update(cx, |b, cx| {
        b.remove_excerpts_for_path(Path::new("src/b.rs"), cx)
    });
    assert_eq!(
        combined.read_with(cx, |b, _| b.anchor_offset(&anchor).unwrap()),
        Into::into(ByteOffset::new(1)),
        "b.rs 消失后应回退到前驱 a.rs 的末尾"
    );

    let source = singleton("src/a.rs", "甲乙\n", cx);
    let empty_proj = composite_lines(&[(source, 0..1)], cx);
    let anchor = empty_proj.read_with(cx, |b, _| {
        b.anchor_at(ByteOffset::new("甲".len()), Affinity::After)
    });
    empty_proj.update(cx, |b, cx| {
        b.remove_excerpts_for_path(Path::new("src/a.rs"), cx);
        assert_eq!(b.anchor_offset(&anchor).unwrap(), MultiBufferOffset::ZERO);
        assert_eq!(b.projected_anchor_offset(&anchor).unwrap(), None);
    });

    // 2. 同一文件刷新后解析到同文件最近位置；原文件消失后前向落到后继文件。
    let a = singleton("src/a.rs", "zero\none\ntwo\nthree\nfour\n", cx);
    let b = singleton("src/b.rs", "alpha\nbeta\n", cx);
    let combined = composite_lines(&[(a.clone(), 0..2), (a.clone(), 3..5), (b, 0..2)], cx);
    let anchor = combined.update(cx, |buf, cx| {
        let start = buf
            .snapshot(cx)
            .excerpts()
            .nth(1)
            .unwrap()
            .output_range()
            .start();
        buf.anchor_at(ByteOffset::new(start.get() + 2), Affinity::After)
    });
    combined.update(cx, |buf, cx| {
        buf.set_excerpts(vec![ExcerptRange::line_range(a, 0..2, cx)], cx);
        let excerpt = buf.snapshot(cx).excerpts().next().unwrap();
        assert_eq!(
            buf.anchor_offset(&anchor).unwrap().get(),
            excerpt.output_range().start().get() + excerpt.source_range().len()
        );
    });

    let f1 = singleton("src/a.rs", "one\n", cx);
    let f2 = singleton("src/b.rs", "two\n", cx);
    let f3 = singleton("src/c.rs", "three\n", cx);
    let combined = composite_lines(&[(f1, 0..1), (f2, 0..1), (f3.clone(), 0..1)], cx);
    let anchor = combined.update(cx, |buf, cx| {
        let start = buf
            .snapshot(cx)
            .excerpts()
            .next()
            .unwrap()
            .output_range()
            .start();
        buf.anchor_at(start, Affinity::After)
    });
    combined.update(cx, |buf, cx| {
        buf.set_excerpts(vec![ExcerptRange::line_range(f3, 0..1, cx)], cx);
        let expected = buf
            .snapshot(cx)
            .excerpts()
            .next()
            .unwrap()
            .output_range()
            .start();
        assert_eq!(buf.anchor_offset(&anchor).unwrap(), expected);
    });

    // 3. 脱离投影后仍保留源路径身份，文件重新进入投影时恢复映射。
    let a = singleton("src/a.rs", "a\n", cx);
    let b = singleton("src/b.rs", "b\n", cx);
    let multi = composite_lines(&[(a, 0..1), (b.clone(), 0..1)], cx);
    let anchor = multi.update(cx, |m, cx| {
        let s = m.snapshot(cx);
        let start = s
            .excerpts()
            .find(|e| e.path() == Path::new("src/b.rs"))
            .unwrap()
            .output_range()
            .start()
            .get();
        s.anchor_at(start + 1, Affinity::After)
    });
    multi.update(cx, |m, cx| {
        m.remove_excerpts_for_path(Path::new("src/b.rs"), cx);
        let s = m.snapshot(cx);
        assert_eq!(
            s.source_path_for_anchor(&anchor),
            Some(Path::new("src/b.rs"))
        );
        assert!(s.projected_anchor_offset(&anchor).unwrap().is_none());
        assert_eq!(s.anchor_offset(&anchor).unwrap(), s.len_bytes());
        assert!(s.source_path_for_anchor(&MultiBufferAnchor::Min).is_none());
        m.set_excerpts_for_path(vec![ExcerptRange::line_range(b, 0..1, cx)], cx);
        assert!(
            m.snapshot(cx)
                .projected_anchor_offset(&anchor)
                .unwrap()
                .is_some()
        );
    });
}

#[gpui::test]
fn anchor_at_excerpt_boundaries_and_coordinate_cursor(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 共享源边界归属后续 excerpt。
    let source = singleton("src/a.rs", "one\ntwo\nthree\n", cx);
    let combined = composite_lines(&[(source.clone(), 0..1), (source, 1..3)], cx);
    combined.update(cx, |buffer, cx| {
        let boundary = buffer
            .snapshot(cx)
            .excerpts()
            .nth(1)
            .unwrap()
            .output_range()
            .start();
        let anchor = buffer.anchor_at(boundary, Affinity::After);
        assert_eq!(buffer.anchor_offset(&anchor).unwrap(), boundary);
    });

    // 2. 前一片段 content_end 停留在前一片段，后一片段起点归属后一片段。
    let lines = (0..10).map(|i| format!("line {i}\n")).collect::<String>();
    let source = singleton("src/a.rs", &lines, cx);
    let combined = composite_lines(&[(source.clone(), 0..2), (source, 5..7)], cx);
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let first_end = snapshot.excerpts().next().unwrap().output_range().end();
        let second_start = snapshot.excerpts().nth(1).unwrap().output_range().start();
        let content_end = ByteOffset::new(first_end.get() - 1);
        assert_eq!(content_end.get() + 1, second_start.get());

        let anchor_end = buffer.anchor_at(content_end, Affinity::After);
        assert_eq!(
            buffer.anchor_offset(&anchor_end).unwrap(),
            content_end.into()
        );
        let anchor_next = buffer.anchor_at(second_start, Affinity::After);
        assert_eq!(buffer.anchor_offset(&anchor_next).unwrap(), second_start);
    });

    // 3. CoordinateCursor 锚点与随机定位一致。
    let first = singleton("src/first.rs", "甲乙", cx);
    let second = singleton("src/second.rs", "last", cx);
    let combined = composite_lines(&[(first, 0..1), (second, 0..1)], cx);
    let snapshot = snapshot_of(&combined, cx);
    let mut cursor = MultiBufferCoordinateCursor::new(&snapshot);
    for offset in [0, 3, 6, 7, 8, snapshot.len_bytes().get()] {
        let offset = MultiBufferOffset::new(offset);
        for affinity in [Affinity::Before, Affinity::After] {
            assert_eq!(
                cursor.anchor_at(offset, affinity),
                snapshot.anchor_at(offset, affinity)
            );
        }
    }
}

/// 源锚点版本晚于目标快照时，禁止落到邻近文件/坐标。
#[gpui::test]
fn invalid_source_anchor_does_not_fall_forward_to_another_file(cx: &mut TestAppContext) {
    init_settings(cx);
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let combined = composite_lines(&[(first, 0..1), (second, 0..1)], cx);
    let valid = combined.update(cx, |buf, cx| {
        let start = buf
            .snapshot(cx)
            .excerpts()
            .next()
            .unwrap()
            .output_range()
            .start();
        buf.anchor_at(start, Affinity::After)
    });
    let invalid = match valid {
        MultiBufferAnchor::Excerpt(anchor) => MultiBufferAnchor::Excerpt(ExcerptAnchor {
            text_anchor: Anchor::new(BufferVersion::new(u64::MAX), anchor.text_anchor.offset())
                .with_affinity(anchor.text_anchor.affinity()),
            ..anchor
        }),
        other => other,
    };
    combined.read_with(cx, |buffer, _| {
        assert!(buffer.anchor_offset(&valid).is_ok());
        assert!(buffer.anchor_offset(&invalid).is_err());
    });
}

/// 外部文本更新、空源首尾锚点以及窗口刷新后首尾锚点均保持正确跟随。
#[gpui::test]
fn source_updates_and_terminal_anchors_across_window_refreshes(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 外部 replace_text 更新保持锚点跟随。
    let source = singleton("src/a.rs", "alpha\ncharlie\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let anchor = combined.update(cx, |buf, cx| {
        buf.snapshot(cx);
        buf.anchor_at(ByteOffset::new(6), Affinity::After)
    });
    source.update(cx, |s, cx| {
        s.replace_text("alpha\nbravo\ncharlie\n".into(), cx)
            .unwrap()
    });
    cx.run_until_parked();
    assert_eq!(
        snapshot_of(&combined, cx).anchor_offset(&anchor).unwrap(),
        MultiBufferOffset::new(12)
    );

    // 2. 空源生成的锚点在填充并分窗后跟随文尾。
    let empty_src = singleton("src/a.rs", "", cx);
    let combined = composite_lines(&[(empty_src.clone(), 0..1)], cx);
    let anchor = snapshot_of(&combined, cx).anchor_at(MultiBufferOffset::ZERO, Affinity::After);
    empty_src.update(cx, |s, cx| {
        s.replace_text("one\ntwo\nthree\n".into(), cx).unwrap()
    });
    cx.run_until_parked();
    combined.update(cx, |buf, cx| {
        buf.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(empty_src.clone(), 0..1, cx),
                ExcerptRange::line_range(empty_src, 2..4, cx),
            ],
            cx,
        );
        let s = buf.snapshot(cx);
        assert_eq!(s.anchor_offset(&anchor).unwrap(), s.len_bytes());
        assert_eq!(
            s.projected_anchor_offset(&anchor).unwrap(),
            Some(s.len_bytes())
        );
    });

    // 3. 首尾锚点在前后插入并刷新窗口后仍分别落在文首与文尾。
    let src = singleton("src/a.rs", "one\ntwo\n", cx);
    let combined = composite_lines(&[(src.clone(), 0..3)], cx);
    let (start, end) = {
        let s = snapshot_of(&combined, cx);
        (
            s.anchor_at(MultiBufferOffset::ZERO, Affinity::Before),
            s.anchor_at(s.len_bytes(), Affinity::After),
        )
    };
    src.update(cx, |s, cx| {
        let len = s.text_snapshot().len_bytes();
        s.edit(
            [
                Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap(),
                Edit::insert(len, "suffix\n").unwrap(),
            ],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    combined.update(cx, |buf, cx| {
        buf.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(src.clone(), 0..1, cx),
                ExcerptRange::line_range(src, 3..5, cx),
            ],
            cx,
        );
        let s = buf.snapshot(cx);
        assert_eq!(s.anchor_offset(&start).unwrap(), MultiBufferOffset::ZERO);
        assert_eq!(
            s.projected_anchor_offset(&start).unwrap(),
            Some(MultiBufferOffset::ZERO)
        );
        assert_eq!(s.anchor_offset(&end).unwrap(), s.len_bytes());
        assert_eq!(
            s.projected_anchor_offset(&end).unwrap(),
            Some(s.len_bytes())
        );
    });
}

#[gpui::test]
fn deleted_side_anchors_keep_order_and_detach_when_collapsed(cx: &mut TestAppContext) {
    init_settings(cx);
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
                .is_err()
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
fn reordering_keeps_source_edits_and_anchor_identity(cx: &mut TestAppContext) {
    init_settings(cx);
    let source = singleton("a.rs", "abc", cx);
    let other = singleton("src/b.rs", "xyz", cx);
    let combined = composite_lines(&[(source.clone(), 0..1), (other, 0..1)], cx);
    insert_source(&source, 1, "!", cx);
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
