use gpui::{AppContext as _, TestAppContext};

use zcv_buffer_diff::DiffHunkKind;
use zcv_text::{ByteOffset, Edit, Line, TransactionMetadata};

use super::{super::*, support::*};

#[gpui::test]
fn diff_expansion_survives_hunk_kind_changes(cx: &mut TestAppContext) {
    init_settings(cx);
    for expanded_by_default in [false, true] {
        let (source, combined) = singleton_with_diff(
            "src/a.rs",
            "a\nb\nc",
            "a\nold1\nold2\nb\nc",
            expanded_by_default,
            cx,
        );
        combined.update(cx, |b, cx| b.toggle_diff_hunk_at(0, cx));
        let expanded = !expanded_by_default;

        for (edit, kind, working_text) in [
            (
                Edit::insert(ByteOffset::new(2), "edited\n").unwrap(),
                DiffHunkKind::Modified,
                "a\nedited\nb\nc",
            ),
            (
                Edit::insert(ByteOffset::new(2), "more\n").unwrap(),
                DiffHunkKind::Modified,
                "a\nmore\nedited\nb\nc",
            ),
            (
                Edit::delete(byte_range(2, 14)),
                DiffHunkKind::Deleted,
                "a\nb\nc",
            ),
        ] {
            edit_source(&source, [edit], cx);
            cx.run_until_parked();
            combined.update(cx, |buffer, cx| {
                let snapshot = buffer.snapshot(cx);
                let hunks = diff_hunks(buffer, cx);
                assert_eq!(hunks.len(), 1);
                assert_eq!(hunks[0].kind, kind);
                assert_eq!(diff_hunk_expanded(buffer, cx), vec![expanded]);
                let expected = if expanded {
                    working_text.replacen("a\n", "a\nold1\nold2\n", 1)
                } else {
                    working_text.to_owned()
                };
                assert_eq!(String::from_utf8(snapshot.text_bytes()).unwrap(), expected);
            });
        }
    }
}

/// 同一起点的差异区块在刷新、合并、working 版本推进后保留显式展开；base 变化或 hunk 消失时丢弃展开。
#[gpui::test]
fn diff_expansion_lifecycle_across_refresh_base_change_and_disappearance(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 刷新、合并后保留显式展开状态。
    let base = "line0\nline1\nline2\nline3\n";
    let (source, combined) = singleton_with_diff(
        "tracked.txt",
        "line0\n改过\nline2\nline3\n",
        base,
        false,
        cx,
    );
    combined.update(cx, |b, cx| b.toggle_diff_hunk_at(0, cx));
    insert_source(&source, 13, "改过2\n", cx);
    cx.run_until_parked();
    let _ = snapshot_of(&combined, cx);
    cx.run_until_parked();
    // 模拟 GitStore 刷新期间加载态，再注入合并后的新结果。
    combined.update(cx, |buffer, cx| {
        assert!(!buffer.inject_diffs(None, cx));
        buffer.inject_diffs(
            Some(vec![test_diff(source.clone(), "tracked.txt", base)]),
            cx,
        );
    });
    cx.run_until_parked();
    let _ = snapshot_of(&combined, cx);
    cx.run_until_parked();
    let (hunks, expanded) =
        combined.update(cx, |b, cx| (diff_hunks(b, cx), diff_hunk_expanded(b, cx)));
    assert_eq!(hunks.len(), 1, "刷新后相邻改动应合并为一个 hunk");
    assert_eq!(hunks[0].old_range, 1..2);
    assert!(expanded.iter().all(|&e| e));

    // 2. 回归：working 版本推进、旧 DiffState 尚未重算时重新注入等价 hunk，展开状态必须保留。
    let (source, combined) = singleton_with_diff(
        "src/a.rs",
        "zero\nworking\ntwo\n",
        "zero\nbase\ntwo\n",
        false,
        cx,
    );
    combined.update(cx, |b, cx| b.toggle_diff_hunk_at(0, cx));
    assert!(combined.update(cx, diff_hunk_expanded).iter().all(|&e| e));
    insert_source(&source, 0, "pre\n", cx);
    combined.update(cx, |b, cx| {
        b.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "pre\nzero\nbase\ntwo\n",
            )]),
            cx,
        );
    });
    cx.run_until_parked();
    let _ = snapshot_of(&combined, cx);
    cx.run_until_parked();
    let (hunks, expanded) =
        combined.update(cx, |b, cx| (diff_hunks(b, cx), diff_hunk_expanded(b, cx)));
    assert_eq!(hunks.len(), 1);
    assert!(expanded.iter().all(|&e| e));

    // 3. base 变化重新定义 hunk 身份时，不得继承旧展开状态。
    let source = singleton("src/a.rs", "zero\none\ntwo\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    combined.update(cx, |b, cx| {
        b.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "zero\nold\ntwo\nthree\n",
            )]),
            cx,
        );
        b.toggle_diff_hunk_at(0, cx);
        b.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "zero\none\nold\nthree\n",
            )]),
            cx,
        );
    });
    assert!(combined.update(cx, diff_hunk_expanded).iter().all(|&e| !e));

    // 4. hunk 消失后再出现同位置新 hunk，不得继承旧展开状态。
    let source = singleton("src/lifecycle.rs", "a\nnew\nz", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        let file = test_diff_file(source.clone(), "src/lifecycle.rs", "a\nold\nz", cx);
        b.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    combined.update(cx, |b, cx| b.toggle_diff_hunk_at(0, cx));
    for replacement in ["old", "next"] {
        replace_source(&source, 2..5, replacement, cx);
        cx.run_until_parked();
        combined.update(cx, |b, cx| {
            assert_output_coordinates(&b.snapshot(cx));
            assert_eq!(
                diff_hunk_expanded(b, cx),
                if replacement == "old" {
                    Vec::new()
                } else {
                    vec![false]
                }
            );
        });
    }
}

#[gpui::test]
fn expanded_deleted_hunk_anchors_and_working_end_editing(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 删除块边界处的锚点分别归属旧侧与工作区文本。
    let source = singleton("src/a.rs", "a\nb\nc", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        let file = test_diff_file(source, "src/a.rs", "a\nold1\nold2\nb\nc", cx);
        b.set_diff_hunks_expanded_by_default(true, cx);
        b.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let snapshot = snapshot_of(&combined, cx);
    assert_eq!(snapshot.text_bytes(), b"a\nold1\nold2\nb\nc");
    for (offset, affinity) in [
        (2, Affinity::After),
        (12, Affinity::Before),
        (13, Affinity::After),
    ] {
        let anchor = snapshot.anchor_at(MultiBufferOffset::new(offset), affinity);
        assert_eq!(
            snapshot.anchor_offset(&anchor).unwrap(),
            MultiBufferOffset::new(offset)
        );
    }

    // 2. 整文件删除展开后，工作区末尾仍可编辑且增量可回放。
    let source = singleton("src/gone.rs", "", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        let file = test_diff_file(source.clone(), "src/gone.rs", "已删除🙂", cx);
        b.set_diff_hunks_expanded_by_default(true, cx);
        b.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let (subscription, before) = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
    assert_eq!(before.text_bytes(), "已删除🙂\n".as_bytes());
    assert_output_coordinates(&before);
    combined.update(cx, |b, cx| {
        assert_eq!(b.file_buffers(cx).len(), 1);
        b.edit(
            vec![Edit::insert(before.len_bytes().into(), "新内容").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
        assert!(b.is_dirty(cx));
    });
    let after = snapshot_of(&combined, cx);
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    assert_output_coordinates(&after);
    assert_eq!(read_source(&source, cx).len(), "新内容".len());
}

/// 末尾展开的删除块因无尾换行补出分隔换行时，文尾空行由工作区内容节点承接，行游标与缩进引导线不越界。
#[gpui::test]
fn trailing_line_after_expanded_deleted_hunk_maps_to_working_end_without_panic(
    cx: &mut TestAppContext,
) {
    init_settings(cx);
    for (working_text, base_text) in [
        (
            "fn main() {\n    keep();\n",
            "fn main() {\n    keep();\n    removed()\n}",
        ),
        ("", "fn main() {\n    removed()\n}"),
    ] {
        let (_, combined) = singleton_with_diff("src/a.rs", working_text, base_text, true, cx);
        let snapshot = snapshot_of(&combined, cx);
        assert_output_coordinates(&snapshot);

        let guides =
            snapshot.indent_guides_in_range(Line::ZERO..Line::new(snapshot.line_count()), true);
        assert!(!guides.is_empty());

        let last_line = Line::new(snapshot.line_count() - 1);
        let cursor = snapshot
            .line_cursor(last_line)
            .expect("文尾空行应可定位行游标");
        assert_eq!(
            cursor.line_content_range(),
            Some((snapshot.len_bytes().get(), 0))
        );
        assert_eq!(
            cursor
                .source()
                .expect("文尾空行应具备工作区源映射")
                .source_offset(),
            ByteOffset::new(working_text.len())
        );
        assert!(cursor.diff_row_status().is_none());
    }
}

#[gpui::test]
fn reordering_moves_expanded_deletions_with_their_files(cx: &mut TestAppContext) {
    init_settings(cx);
    let root = singleton("a.rs", "a\nb", cx);
    let nested = singleton("src/b.rs", "x\ny", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(false, cx);
        buffer.inject_diffs(
            Some(vec![
                test_diff(root, "a.rs", "a\ndeleted\nb"),
                test_diff(nested, "src/b.rs", "x\nremoved\ny"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        buffer.toggle_diff_hunk_at(0, cx);
        assert_eq!(diff_hunk_expanded(buffer, cx), [true, false]);
        buffer.set_path_order(PathOrder::Tree, cx);
        assert_eq!(diff_hunk_expanded(buffer, cx), [false, true]);
        buffer.set_path_order(PathOrder::Natural, cx);
        assert_eq!(diff_hunk_expanded(buffer, cx), [true, false]);
    });
}
