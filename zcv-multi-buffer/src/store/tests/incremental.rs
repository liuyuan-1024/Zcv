use std::{
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, TestAppContext};

use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_text::{ByteOffset, CharOffset, Edit, Utf16Offset};

use super::{super::*, support::*};

trait MultiBufferMatchRanges {
    fn match_ranges_from_tree(&self) -> Vec<MultiBufferRange>;
}

impl MultiBufferMatchRanges for MultiBuffer {
    fn match_ranges_from_tree(&self) -> Vec<MultiBufferRange> {
        self.project_match_ranges(None)
    }
}
use crate::{DiffFile, DisplayHunk};

fn char_boundaries(text: &str) -> Vec<usize> {
    text.char_indices()
        .map(|(byte, _)| byte)
        .chain(iter::once(text.len()))
        .collect()
}

fn lcg_next(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
    *seed
}

#[gpui::test]
fn singleton_source_updates_the_display_stream_incrementally(cx: &mut TestAppContext) {
    init_settings(cx);
    let source = singleton("src/main.rs", "fn main() {}\n", cx);
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    multi_buffer.update(cx, |buffer, cx| {
        assert_eq!(buffer.file_path(cx), Some(PathBuf::from("src/main.rs")));
        assert!(buffer.singleton_source().is_some());
    });
    let subscription = multi_buffer.update(cx, |b, cx| b.subscribe_and_snapshot(cx).0);
    let source_subscription = source.read_with(cx, |s, _| s.subscribe());

    insert_source(&source, 3, "async ", cx);
    cx.run_until_parked();

    let updated = snapshot_of(&multi_buffer, cx);
    let source_changes = source_subscription.consume();
    let projection_changes = subscription.consume();
    assert_eq!(
        projection_changes.transaction_id(),
        source_changes.transaction_id()
    );
    assert_eq!(projection_changes.patch(), source_changes.patch());
    assert_eq!(
        String::from_utf8(updated.text_bytes()).unwrap(),
        "fn async main() {}\n"
    );
    assert!(updated.metadata_version() > 0);

    multi_buffer.update(cx, |b, cx| b.undo(cx).unwrap());
    assert_eq!(snapshot_text(&multi_buffer, cx), "fn main() {}\n");
    let _ = subscription.consume();
}

#[gpui::test]
fn source_edits_publish_incremental_composite_batches(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 仅更新所属 excerpt。
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = composite_lines(&[(first, 0..1), (second.clone(), 0..1)], cx);
    let sub = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx).0);
    insert_source(&second, 0, "changed ", cx);
    cx.run_until_parked();
    let _ = snapshot_of(&combined, cx);
    assert!(!sub.consume().patch().is_empty());
    assert_eq!(snapshot_text(&combined, cx), "first\nchanged second");

    // 2. 读取前两个源各编辑一次，合并为一个增量批次。
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = composite_lines(&[(first.clone(), 0..1), (second.clone(), 0..1)], cx);
    let sub = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx).0);
    insert_source(&first, 0, "a ", cx);
    insert_source(&second, 0, "b ", cx);
    cx.run_until_parked();
    let _ = snapshot_of(&combined, cx);
    assert_eq!(sub.consume().patch().edits().len(), 2);
    assert_eq!(snapshot_text(&combined, cx), "a first\nb second");

    // 3. 未展示区域的源编辑发布空批次。
    let partial = singleton("src/partial.rs", "shown\nhidden\n", cx);
    let combined = composite_lines(&[(partial.clone(), 0..1)], cx);
    let sub = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx).0);
    insert_source(&partial, 12, "more ", cx);
    cx.run_until_parked();
    let _ = snapshot_of(&combined, cx);
    assert!(sub.consume().patch().edits().is_empty());
    assert_eq!(snapshot_text(&combined, cx), "shown");

    // 4. 同一源在多个可见 excerpt 中均增量更新。
    let repeated = singleton("src/repeated.rs", "line\n", cx);
    let combined = composite_lines(&[(repeated.clone(), 0..1), (repeated.clone(), 0..1)], cx);
    let sub = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx).0);
    insert_source(&repeated, 0, "changed ", cx);
    cx.run_until_parked();
    let _ = snapshot_of(&combined, cx);
    assert_eq!(sub.consume().patch().edits().len(), 2);
    assert_eq!(snapshot_text(&combined, cx), "changed line\nchanged line");
}

#[gpui::test]
fn output_coordinates_and_synthetic_newline_metrics(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 跨逻辑片段（含中文、emoji、组合重音、CRLF、空文件）输出坐标一致。
    let first = singleton("src/a.rs", "前缀甲🙂尾\n跳过\n乙e\u{301}z\r\n最后", cx);
    let empty = singleton("src/b.rs", "", cx);
    let tail = singleton("src/c.rs", "尾🙂\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                byte_excerpt(first.clone(), "前缀".len().."前缀甲🙂".len()),
                ExcerptRange::line_range(first, 2..4, cx),
                ExcerptRange::line_range(empty, 0..1, cx),
                ExcerptRange::line_range(tail, 0..2, cx),
            ],
            cx,
        );
    });
    let snapshot = snapshot_of(&combined, cx);
    assert_eq!(
        snapshot.text_bytes(),
        "甲🙂\n乙e\u{301}z\n最后\n\n尾🙂\n".as_bytes()
    );
    assert_eq!(snapshot.excerpts().count(), 4);
    assert_output_coordinates(&snapshot);

    // 2. excerpt 间合成换行计入 char 与 UTF-16 坐标。
    let a = singleton("src/first.rs", "αβ", cx);
    let b = singleton("src/second.rs", "γ\n", cx);
    let combined = composite_lines(&[(a, 0..1), (b, 0..1)], cx);
    let snapshot = snapshot_of(&combined, cx);
    assert_eq!(snapshot.len_bytes(), MultiBufferOffset::new(7));
    for (byte, count) in [(0, 0), (4, 2), (5, 3), (7, 4)] {
        let mb = MultiBufferOffset::new(byte);
        assert_eq!(snapshot.byte_to_char(mb).unwrap(), CharOffset::new(count));
        assert_eq!(snapshot.char_to_byte(CharOffset::new(count)).unwrap(), mb);
        assert_eq!(
            snapshot.byte_to_utf16_cu(mb).unwrap(),
            Utf16Offset::new(count)
        );
        assert_eq!(
            snapshot.utf16_cu_to_byte(Utf16Offset::new(count)).unwrap(),
            mb
        );
    }
}

#[gpui::test]
fn diff_incremental_edits_keep_output_coordinates_and_patch_replay(cx: &mut TestAppContext) {
    init_settings(cx);
    let source = singleton("src/a.rs", "甲🙂\nworking\r\n尾", cx);
    let tail = singleton("src/b.rs", "下一文件🙂", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        let first = test_diff_file(source.clone(), "src/a.rs", "甲🙂\nold\r\n尾", cx);
        let second = test_diff_file(tail, "src/b.rs", "下一文件🙂", cx);
        buffer.set_diff_files(vec![first, second], cx);
    });
    cx.run_until_parked();
    let (subscription, mut before) = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
    let frozen = before.clone();
    let frozen_text = before.text_bytes();
    let mut seed = 0x3bc8_4291u64;
    let replacements = ["界", "🙂", "x", "", "\n", "e\u{301}", "\r\n", "\t"];
    for step in 0..160 {
        let boundaries = char_boundaries(&read_source(&source, cx));
        let start = lcg_next(&mut seed) as usize % boundaries.len();
        let next = lcg_next(&mut seed);
        let end = (start + (next as usize % 4)).min(boundaries.len() - 1);
        let replacement = replacements[(next >> 32) as usize % replacements.len()];
        replace_source(&source, boundaries[start]..boundaries[end], replacement, cx);

        let immediate = snapshot_of(&combined, cx);
        assert_projection_patch_replays_snapshot(&before, &immediate, &subscription.consume());
        assert_output_coordinates(&immediate);
        cx.run_until_parked();
        let calculated = snapshot_of(&combined, cx);
        assert_projection_patch_replays_snapshot(&immediate, &calculated, &subscription.consume());
        assert_output_coordinates(&calculated);
        before = calculated;

        if step % 19 == 0 {
            for redo in [false, true] {
                source.update(cx, |s, cx| {
                    if redo {
                        s.redo(cx).unwrap()
                    } else {
                        s.undo(cx).unwrap()
                    }
                });
                cx.run_until_parked();
                let after = snapshot_of(&combined, cx);
                assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
                assert_output_coordinates(&after);
                before = after;
            }
        }
        if step % 13 == 0 {
            let after = combined.update(cx, |b, cx| {
                b.set_diff_hunks_expanded_by_default(step % 26 == 0, cx);
                b.snapshot(cx)
            });
            assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
            assert_output_coordinates(&after);
            before = after;
        }
        assert_eq!(before.excerpts().count(), 2);
        assert_eq!(frozen.text_bytes(), frozen_text, "旧快照必须保持不可变");
    }
}

#[gpui::test]
fn diff_incremental_multi_window_edits_preserve_projection(cx: &mut TestAppContext) {
    init_settings(cx);
    let path = "src/a.rs";
    let working = singleton(path, "前\nnew\nkeep\nhidden\n保持\nnext\n尾", cx);
    let tail = singleton("src/b.rs", "", cx);
    let combined = cx.new(MultiBuffer::empty);
    let diff = test_diff_entity(
        working.clone(),
        path,
        Some("前\nold\nkeep\nhidden\n保持\ndeleted\nnext\n尾"),
        None,
        cx,
    );
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.add_diff(
            DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from(path),
                excerpt_ranges: DiffExcerptRanges::Windows(vec![0..3, 4..7]),
            },
            cx,
        );
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(tail, 0..1, cx)], cx);
    });

    let (subscription, mut before) = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
    let mut seed = 0x4ec2_914bu64;
    let mut random = |limit: usize| (lcg_next(&mut seed) >> 32) as usize % limit;
    for step in 0..100 {
        let boundaries = char_boundaries(&read_source(&working, cx));
        let edits = if boundaries.len() >= 4 {
            let mid = boundaries.len() / 2;
            let s1 = random(mid - 1);
            let e1 = s1 + 1 + random(mid - s1 - 1);
            let s2 = mid + random(boundaries.len() - mid);
            let e2 = s2 + random(boundaries.len() - s2);
            vec![
                Edit::replace(
                    byte_range(boundaries[s1], boundaries[e1]),
                    ["", "界", "左\n"][random(3)],
                ),
                Edit::replace(
                    byte_range(boundaries[s2], boundaries[e2]),
                    ["x", "🙂", "\n右"][random(3)],
                ),
            ]
        } else {
            vec![Edit::insert(ByteOffset::ZERO, "前\n中\n尾").unwrap()]
        };
        edit_source(&working, edits, cx);

        let immediate = snapshot_of(&combined, cx);
        assert_projection_patch_replays_snapshot(&before, &immediate, &subscription.consume());
        assert_output_coordinates(&immediate);
        if step % 9 == 0 {
            let base = [
                "前\nOLD\nkeep\nhidden\n保持\nnext\n尾",
                "前\nold\nhidden\ndeleted\n尾",
            ][random(2)];
            diff.update(cx, |d, cx| d.set_revisions(Some(Arc::from(base)), None, cx));
        }
        cx.run_until_parked();
        let refreshed = snapshot_of(&combined, cx);
        assert_projection_patch_replays_snapshot(&immediate, &refreshed, &subscription.consume());
        assert_output_coordinates(&refreshed);
        before = refreshed;
    }
}

/// 源末尾换行、合成分隔换行、多片段分隔与文尾无合成换行均遵守组合增量协议。
#[gpui::test]
fn source_edits_project_excerpt_separator_changes(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 表驱动验证单片段各种末尾换行编辑及 undo/redo 回放。
    for (original, edits, expected) in [
        ("甲\n", vec![(3..4, "")], "甲"),
        ("甲", vec![(3..3, "\n")], "甲\n"),
        ("甲\n", vec![(0..4, "")], ""),
        ("", vec![(0..0, "甲\n")], "甲\n"),
        ("甲\n乙\n", vec![(0..3, "丙丁"), (7..8, "")], "丙丁\n乙"),
        ("甲", vec![(0..3, "乙")], "乙"),
    ] {
        let source = singleton("src/first.rs", original, cx);
        let tail = singleton("src/tail.rs", "尾", cx);
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |buffer, cx| {
            buffer.set_excerpts(
                vec![
                    byte_excerpt(source.clone(), 0..original.len()),
                    ExcerptRange::line_range(tail, 0..1, cx),
                ],
                cx,
            );
        });
        let (sub, before) = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
        edit_source(
            &source,
            edits
                .into_iter()
                .map(|(r, t)| Edit::replace(byte_range(r.start, r.end), t)),
            cx,
        );
        cx.run_until_parked();
        let after = snapshot_of(&combined, cx);
        assert_eq!(after.text_bytes(), format!("{expected}\n尾").as_bytes());
        assert_projection_patch_replays_snapshot(&before, &after, &sub.consume());

        source.update(cx, |s, cx| s.undo(cx).unwrap());
        cx.run_until_parked();
        let undone = snapshot_of(&combined, cx);
        assert_eq!(undone.text_bytes(), before.text_bytes());
        assert_projection_patch_replays_snapshot(&after, &undone, &sub.consume());

        source.update(cx, |s, cx| s.redo(cx).unwrap());
        cx.run_until_parked();
        let redone = snapshot_of(&combined, cx);
        assert_eq!(redone.text_bytes(), after.text_bytes());
        assert_projection_patch_replays_snapshot(&undone, &redone, &sub.consume());
    }

    // 2. 同一源多个非相邻可见片段同时删除末尾换行：不可合并未展示区间。
    let source = singleton("src/first.rs", "甲\n乙\n丙\n", cx);
    let tail = singleton("src/tail.rs", "尾", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                byte_excerpt(source.clone(), 0..4),
                byte_excerpt(source.clone(), 8..12),
                ExcerptRange::line_range(tail, 0..1, cx),
            ],
            cx,
        );
    });
    let (sub, before) = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
    edit_source(
        &source,
        [
            Edit::delete(byte_range(3, 4)),
            Edit::delete(byte_range(11, 12)),
        ],
        cx,
    );
    cx.run_until_parked();
    let after = snapshot_of(&combined, cx);
    assert_eq!(after.text_bytes(), "甲\n丙\n尾".as_bytes());
    let changes = sub.consume();
    assert_eq!(changes.patch().edits().len(), 2);
    assert_projection_patch_replays_snapshot(&before, &after, &changes);

    // 3. 单文件文尾删除换行不补合成换行，undo 恢复原状。
    let tail_src = singleton("src/tail.rs", "甲\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(tail_src.clone(), cx));
    let (sub, before) = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
    edit_source(&tail_src, [Edit::delete(byte_range(3, 4))], cx);
    cx.run_until_parked();
    let after = snapshot_of(&combined, cx);
    assert_eq!(after.text_bytes(), "甲".as_bytes());
    assert_projection_patch_replays_snapshot(&before, &after, &sub.consume());
    tail_src.update(cx, |s, cx| s.undo(cx).unwrap());
    cx.run_until_parked();
    let undone = snapshot_of(&combined, cx);
    assert_eq!(undone.text_bytes(), before.text_bytes());
    assert_projection_patch_replays_snapshot(&after, &undone, &sub.consume());
}

#[gpui::test]
fn excerpt_topology_changes_and_match_mapping(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 新增路径与移除中段路径均发布单条 output edit。
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = composite_lines(&[(first, 0..1)], cx);
    let sub = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx).0);
    combined.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 0..1, cx)], cx);
    });
    let changes = sub.consume();
    assert_eq!(changes.patch().edits().len(), 1);
    assert_eq!(changes.patch().edits()[0].old_range(), byte_range(5, 5));
    assert_eq!(changes.patch().edits()[0].new_range(), byte_range(5, 12));

    let a = singleton("src/first.rs", "a\n", cx);
    let b = singleton("src/second.rs", "b\n", cx);
    let c = singleton("src/third.rs", "c\n", cx);
    let combined = composite_lines(&[(a, 0..1), (b, 0..1), (c, 0..1)], cx);
    let sub = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx).0);
    combined.update(cx, |b, cx| {
        b.remove_excerpts_for_path(Path::new("src/second.rs"), cx)
    });
    let changes = sub.consume();
    assert_eq!(changes.patch().edits().len(), 1);
    assert_eq!(changes.patch().edits()[0].old_range(), byte_range(2, 4));
    assert_eq!(changes.patch().edits()[0].new_range(), byte_range(2, 2));

    // 2. 插入路径后返回更新后的匹配坐标，且增量可回放。
    let a = singleton("src/a.rs", "甲", cx);
    let b = singleton("src/b.rs", "🙂乙", cx);
    let combined = composite_lines(&[(a, 0..1)], cx);
    let (sub, before) = combined.update(cx, |buf, cx| buf.subscribe_and_snapshot(cx));
    let (matches, after) = combined.update(cx, |buf, cx| {
        let matches = buf.set_excerpts_for_path(vec![matched_excerpt(b, 0..7, 4..7)], cx);
        (matches, buf.snapshot(cx))
    });
    assert_eq!(matches, vec![byte_range(8, 11)]);
    assert_eq!(after.text_bytes(), "甲\n🙂乙".as_bytes());
    assert_projection_patch_replays_snapshot(&before, &after, &sub.consume());
    assert_output_coordinates(&after);

    // 3. 多 excerpt 保持顺序、源行号、location_for_range 与 match_ranges 映射。
    let first = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let second = singleton("src/b.rs", "alpha\nbeta\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                matched_excerpt(first, 5..9, 5..8),
                matched_excerpt(second, 6..11, 6..10),
            ],
            cx,
        );
    });
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_output_coordinates(&snapshot);
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert_eq!(text, "one\n\nbeta\n");
        let excerpts: Vec<_> = snapshot.excerpts().collect();
        assert_eq!(excerpts.len(), 2);
        assert_eq!(excerpts[0].display_path(), Path::new("src/a.rs"));
        assert_eq!(excerpts[1].display_path(), Path::new("src/b.rs"));
        assert_eq!(
            (
                excerpts[0].source_start_line(),
                excerpts[1].source_start_line()
            ),
            (2, 2)
        );
        assert_eq!(
            (
                excerpts[0].output_start_line(),
                excerpts[1].output_start_line()
            ),
            (0, 2)
        );
        assert_eq!(
            excerpts[1].output_range().start(),
            MultiBufferOffset::new(5)
        );

        let first_off = text.find("one").unwrap();
        let second_off = text.find("beta").unwrap();
        let loc1 = buffer
            .location_for_range(byte_range(first_off, first_off + 3).into())
            .unwrap();
        let loc2 = buffer
            .location_for_range(
                MultiBufferRange::new(ByteOffset::new(second_off), ByteOffset::new(second_off))
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(
            (loc1.path, loc1.source_range),
            (PathBuf::from("src/a.rs"), byte_range(5, 8))
        );
        assert_eq!(
            (loc2.path, loc2.source_range.start()),
            (PathBuf::from("src/b.rs"), ByteOffset::new(6))
        );
        let matches = buffer.match_ranges_from_tree();
        assert_eq!(matches.len(), 2);
        assert_eq!(
            (matches[0].start().get(), matches[1].start().get()),
            (first_off, second_off)
        );
    });
}

/// 回归：前一个整文件投影以换行结尾时，后续文件的 hunk 坐标必须来自实际 excerpt 映射，不能发生偏移。
#[gpui::test]
fn diff_hunk_coordinates_follow_materialized_excerpts_across_files(cx: &mut TestAppContext) {
    init_settings(cx);
    let created = singleton("created.txt", "created\n", cx);
    let modified = singleton("modified.txt", "before\nnew\nafter\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.inject_diffs(
            Some(vec![
                test_diff_with(created, "created.txt", None, None),
                test_diff(modified, "modified.txt", "before\nold\nafter\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "created\n\nbefore\nold\nnew\nafter\n"
        );
        assert_eq!(diff_hunk_old_ranges(buffer, cx), &[None, Some(3..4)]);
        assert_eq!(
            diff_hunks(buffer, cx),
            &[
                DisplayHunk {
                    range: 0..1,
                    old_range: 0..0,
                    kind: DiffHunkKind::Added,
                    staging: DiffHunkStaging::NoStaging,
                },
                DisplayHunk {
                    range: 4..5,
                    old_range: 1..2,
                    kind: DiffHunkKind::Modified,
                    staging: DiffHunkStaging::NoStaging,
                },
            ]
        );
        assert_eq!(diff_hunk_expanded(buffer, cx), &[true, true]);
        assert_eq!(snapshot.diff_hunks_in_lines(0..1).len(), 1);
        assert!(snapshot.diff_hunks_in_lines(1..2).is_empty());
        assert_eq!(
            snapshot.diff_hunks_in_lines(3..4)[0].1.hunk.kind,
            DiffHunkKind::Modified
        );
        assert!(snapshot.resolved_diff_hunks()[0].1.source.range.is_none());
        assert!(snapshot.resolved_diff_hunks()[1].1.source.range.is_some());
    });
}
