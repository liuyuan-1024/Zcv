use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, Entity, TestAppContext};

use zcv_language::LanguageBuffer;

use super::{super::*, support::*};
use crate::{DiffFile, DisplayHunk};

fn diff_paths_and_hunks(
    buffer: &Entity<MultiBuffer>,
    cx: &mut TestAppContext,
) -> (Vec<String>, Vec<DisplayHunk>) {
    buffer.update(cx, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            diff_hunks(buffer, cx),
        )
    })
}

/// 读取投影的可观察状态（源路径、显示标签顺序与显示 hunk）。
fn read_diff_state(
    buffer: &Entity<MultiBuffer>,
    cx: &mut TestAppContext,
) -> (Vec<String>, Vec<PathBuf>, Vec<DisplayHunk>) {
    buffer.update(cx, |buffer, cx| {
        let mut labels: Vec<_> = buffer
            .snapshot(cx)
            .excerpts()
            .map(|e| e.display_path().to_path_buf())
            .collect();
        labels.dedup();
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            labels,
            diff_hunks(buffer, cx),
        )
    })
}

fn build_diffs(
    files: Vec<(Entity<LanguageBuffer>, &str, &str)>,
    cx: &mut TestAppContext,
) -> Entity<MultiBuffer> {
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let diffs = files
            .into_iter()
            .map(|(src, path, base)| test_diff(src, path, base))
            .collect();
        buffer.inject_diffs(Some(diffs), cx);
    });
    cx.run_until_parked();
    combined
}

fn assert_toggle_matches(
    incremental: &Entity<MultiBuffer>,
    fresh: &Entity<MultiBuffer>,
    index: usize,
    cx: &mut TestAppContext,
) {
    let before = snapshot_of(incremental, cx).text_bytes();
    incremental.update(cx, |b, cx| b.toggle_diff_hunk_at(index, cx));
    fresh.update(cx, |b, cx| b.toggle_diff_hunk_at(index, cx));
    let inc_text = snapshot_of(incremental, cx).text_bytes();
    let fresh_text = snapshot_of(fresh, cx).text_bytes();
    assert_ne!(inc_text, before, "应确实切换变更块 {index}");
    assert_eq!(inc_text, fresh_text, "序号 {index} 必须指向同一变更块");
}

/// 文件插入顺序与后台结果就绪顺序独立；就绪文件不能被重复计作新增映射。
#[gpui::test]
fn diff_materialization_handles_insertion_before_a_pending_file(cx: &mut TestAppContext) {
    init_settings(cx);
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);
    let d = singleton("src/d.rs", "d1\nd2\n", cx);
    let ready_a = test_diff_entity(a, "src/a.rs", Some("a1\naX\n"), None, cx);
    let ready_d = test_diff_entity(d, "src/d.rs", Some("d1\ndX\n"), None, cx);
    cx.run_until_parked();

    let pending_c = test_diff_entity(c, "src/c.rs", Some("c1\ncX\n"), None, cx);
    let combined = cx.new(MultiBuffer::empty);
    let (subscription, before) = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
    combined.update(cx, |buffer, cx| {
        for (diff, path) in [
            (pending_c, "src/c.rs"),
            (ready_a, "src/a.rs"),
            (ready_d, "src/d.rs"),
        ] {
            buffer.add_diff(
                DiffFile {
                    diff,
                    display_path: PathBuf::from(path),
                    excerpt_ranges: DiffExcerptRanges::FullFile,
                },
                cx,
            );
        }
        assert_eq!(
            String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap(),
            "a1\na2\n\nd1\nd2\n",
            "后面的就绪文件不应等待前面的后台计算"
        );
    });
    cx.run_until_parked();

    let snapshot = snapshot_of(&combined, cx);
    assert_eq!(
        String::from_utf8(snapshot.text_bytes()).unwrap(),
        "a1\na2\n\nc1\nc2\n\nd1\nd2\n"
    );
    assert_eq!(snapshot.excerpts().count(), 3);
    assert_eq!(snapshot.resolved_diff_hunks().len(), 3);
    assert_output_coordinates(&snapshot);
    assert_projection_patch_replays_snapshot(&before, &snapshot, &subscription.consume());
}

#[gpui::test]
fn tree_ordered_diff_keeps_directory_first_order_during_out_of_order_arrival(
    cx: &mut TestAppContext,
) {
    init_settings(cx);
    let entries = [
        ("a.rs", "a\n"),
        ("src/file10.rs", "ten\n"),
        ("src/File2.rs", "two\n"),
        ("src/sub/child.rs", "child\n"),
    ];
    let sources: Vec<_> = entries
        .iter()
        .map(|(path, text)| (singleton(path, text, cx), *path))
        .collect();
    let combined = cx.new(MultiBuffer::empty_tree_ordered);
    let files = combined.update(cx, |buffer, cx| {
        let files: Vec<_> = sources
            .into_iter()
            .map(|(source, path)| test_diff_file(source, path, "old\n", cx))
            .collect();
        for file in &files {
            buffer.add_diff(file.clone(), cx);
        }
        files
    });
    cx.run_until_parked();
    let paths = excerpt_paths(&snapshot_of(&combined, cx));
    assert_eq!(
        paths,
        [
            PathBuf::from("src/sub/child.rs"),
            PathBuf::from("src/File2.rs"),
            PathBuf::from("src/file10.rs"),
            PathBuf::from("a.rs"),
        ]
    );

    let rebuilt = cx.new(MultiBuffer::empty_tree_ordered);
    rebuilt.update(cx, |b, cx| b.set_diff_files(files, cx));
    cx.run_until_parked();
    assert_eq!(excerpt_paths(&snapshot_of(&rebuilt, cx)), paths);
}

/// 整体替换时保留仍有效的就绪映射；移除尚未就绪的文件后，其结果不能重新进入投影。
#[gpui::test]
fn diff_materialization_tracks_pending_replacement_and_removal(cx: &mut TestAppContext) {
    init_settings(cx);
    for remove_pending in [false, true] {
        let a = singleton("src/a.rs", "a1\na2\n", cx);
        let b = singleton("src/b.rs", "b1\nb2\n", cx);
        let c = singleton("src/c.rs", "c1\nc2\n", cx);
        let d = singleton("src/d.rs", "d1\nd2\n", cx);
        let ready = [
            (a, "src/a.rs", "a1\naX\n"),
            (b, "src/b.rs", "b1\nbX\n"),
            (d, "src/d.rs", "d1\ndX\n"),
        ]
        .map(|(source, path, base)| DiffFile {
            diff: test_diff_entity(source, path, Some(base), None, cx),
            display_path: PathBuf::from(path),
            excerpt_ranges: DiffExcerptRanges::FullFile,
        });
        cx.run_until_parked();
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |b, cx| {
            assert!(b.set_diff_files(vec![ready[0].clone(), ready[1].clone()], cx));
        });
        let (subscription, before) = combined.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
        let anchor = before.anchor_at(ByteOffset::new(1), Affinity::Before);
        let pending_c = DiffFile {
            diff: test_diff_entity(c, "src/c.rs", Some("c1\ncX\n"), None, cx),
            display_path: PathBuf::from("src/c.rs"),
            excerpt_ranges: DiffExcerptRanges::FullFile,
        };
        let immediate = combined.update(cx, |buffer, cx| {
            assert!(!buffer.set_diff_files(vec![ready[0].clone(), pending_c], cx));
            assert_eq!(buffer.snapshot(cx).text_bytes(), b"a1\na2\n");
            if remove_pending {
                assert!(buffer.remove_diff(Path::new("src/c.rs"), cx));
                assert!(buffer.add_diff(ready[2].clone(), cx));
            }
            buffer.snapshot(cx)
        });
        assert_projection_patch_replays_snapshot(&before, &immediate, &subscription.consume());
        cx.run_until_parked();
        let after = snapshot_of(&combined, cx);
        assert_eq!(
            after.text_bytes(),
            if remove_pending {
                b"a1\na2\n\nd1\nd2\n"
            } else {
                b"a1\na2\n\nc1\nc2\n"
            }
        );
        assert_eq!(after.excerpts().count(), 2);
        assert_eq!(after.resolved_diff_hunks().len(), 2);
        assert_eq!(
            after.anchor_offset(&anchor).unwrap(),
            MultiBufferOffset::new(1)
        );
        assert_projection_patch_replays_snapshot(&immediate, &after, &subscription.consume());
        assert_output_coordinates(&after);
    }
}

/// 增量中段插入、中段移除、末尾移除、单文件版本更新均与全新构建等价。
#[gpui::test]
fn incremental_diff_mutations_match_fresh_builds(cx: &mut TestAppContext) {
    init_settings(cx);
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let b = singleton("src/b.rs", "b1\nb2\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);

    // 1. 中段插入与全新三文件构建一致。
    let inserted = build_diffs(
        vec![
            (a.clone(), "src/a.rs", "a1\naX\n"),
            (c.clone(), "src/c.rs", "c1\ncX\n"),
        ],
        cx,
    );
    inserted.update(cx, |buf, cx| {
        buf.add_diff(test_diff_file(b.clone(), "src/b.rs", "b1\nbX\n", cx), cx);
    });
    cx.run_until_parked();
    let fresh_three = build_diffs(
        vec![
            (a.clone(), "src/a.rs", "a1\naX\n"),
            (b.clone(), "src/b.rs", "b1\nbX\n"),
            (c.clone(), "src/c.rs", "c1\ncX\n"),
        ],
        cx,
    );
    assert_eq!(
        diff_paths_and_hunks(&inserted, cx),
        diff_paths_and_hunks(&fresh_three, cx)
    );
    assert_toggle_matches(&inserted, &fresh_three, 1, cx);

    // 2. 移除中段文件与全新两文件构建一致。
    let three = build_diffs(
        vec![
            (a.clone(), "src/a.rs", "a1\naX\n"),
            (b.clone(), "src/b.rs", "b1\nbX\n"),
            (c.clone(), "src/c.rs", "c1\ncX\n"),
        ],
        cx,
    );
    let fresh_two = build_diffs(
        vec![
            (a.clone(), "src/a.rs", "a1\naX\n"),
            (c.clone(), "src/c.rs", "c1\ncX\n"),
        ],
        cx,
    );
    assert!(three.update(cx, |buf, cx| buf.remove_diff(Path::new("src/b.rs"), cx)));
    assert_eq!(
        diff_paths_and_hunks(&three, cx),
        diff_paths_and_hunks(&fresh_two, cx)
    );
    assert_toggle_matches(&three, &fresh_two, 1, cx);

    // 3. 移除末尾文件后不再补分隔换行，与全新单文件一致。
    let a_no_nl = singleton("src/a.rs", "a1\na2", cx);
    let c_no_nl = singleton("src/c.rs", "c1\nc2", cx);
    let two = build_diffs(
        vec![
            (a_no_nl.clone(), "src/a.rs", "a1\naX\n"),
            (c_no_nl, "src/c.rs", "c1\ncX\n"),
        ],
        cx,
    );
    let one = build_diffs(vec![(a_no_nl, "src/a.rs", "a1\naX\n")], cx);
    assert!(two.update(cx, |buf, cx| buf.remove_diff(Path::new("src/c.rs"), cx)));
    cx.run_until_parked();
    assert_eq!(snapshot_text(&two, cx), snapshot_text(&one, cx));

    // 4. 单个文件的 diff 版本变化原地重物化，与全新三文件一致。
    let b3 = singleton("src/b.rs", "b1\nb2\nb3\n", cx);
    let versioned = build_diffs(
        vec![
            (a.clone(), "src/a.rs", "a1\naX\n"),
            (b3.clone(), "src/b.rs", "b1\nb2\n"),
            (c.clone(), "src/c.rs", "c1\ncX\n"),
        ],
        cx,
    );
    replace_source(&b3, 3..5, "bX", cx);
    b3.update(cx, |s, cx| s.did_save(&s.text_snapshot(), cx));
    cx.run_until_parked();
    let _ = snapshot_of(&versioned, cx);
    let fresh_versioned = build_diffs(
        vec![
            (a, "src/a.rs", "a1\naX\n"),
            (b3, "src/b.rs", "b1\nb2\n"),
            (c, "src/c.rs", "c1\ncX\n"),
        ],
        cx,
    );
    let _ = snapshot_of(&versioned, cx);
    cx.run_until_parked();
    assert_eq!(
        diff_paths_and_hunks(&versioned, cx),
        diff_paths_and_hunks(&fresh_versioned, cx)
    );
}

/// 显示标签不承担身份；绝对源路径 + 相对显示路径的增删与重名标签均保持源身份隔离。
#[gpui::test]
fn diff_display_paths_do_not_identify_or_replace_source_documents(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 相对显示标签不能移除源；源路径移除并插回后与初始三文件一致。
    let a = singleton("/repo/src/a.rs", "a1\na2\n", cx);
    let b = singleton("/repo/src/b.rs", "b1\nb2\n", cx);
    let c = singleton("/repo/src/c.rs", "c1\nc2\n", cx);
    let diff = |working, display: &str, base: &str| TestDiff {
        working,
        path: PathBuf::from(format!("/repo/{display}")),
        base_text: Some(Arc::from(base)),
        index_text: None,
        operations: None,
        display_path: PathBuf::from(display),
    };
    let three = cx.new(MultiBuffer::empty);
    three.update(cx, |buf, cx| {
        buf.inject_diffs(
            Some(vec![
                diff(a.clone(), "src/a.rs", "a1\naX\n"),
                diff(b.clone(), "src/b.rs", "b1\nbX\n"),
                diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    let expected = read_diff_state(&three, cx);

    three.update(cx, |buf, cx| {
        assert!(!buf.remove_diff(Path::new("src/b.rs"), cx));
        assert!(buf.remove_diff(Path::new("/repo/src/b.rs"), cx));
    });
    cx.run_until_parked();
    let two = cx.new(MultiBuffer::empty);
    two.update(cx, |buf, cx| {
        buf.inject_diffs(
            Some(vec![
                diff(a, "src/a.rs", "a1\naX\n"),
                diff(c, "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(read_diff_state(&three, cx), read_diff_state(&two, cx));

    let b_diff = DiffFile {
        diff: test_diff_entity(b, "/repo/src/b.rs", Some("b1\nbX\n"), None, cx),
        display_path: PathBuf::from("src/b.rs"),
        excerpt_ranges: DiffExcerptRanges::FullFile,
    };
    three.update(cx, |buf, cx| assert!(buf.add_diff(b_diff, cx)));
    cx.run_until_parked();
    assert_eq!(read_diff_state(&three, cx), expected);

    // 2. 相同显示标签不能替换不同源文档。
    let first = singleton("/repo/a.rs", "new a\n", cx);
    let second = singleton("/repo/b.rs", "new b\n", cx);
    let multi = cx.new(MultiBuffer::empty);
    multi.update(cx, |multi, cx| {
        for (src, path, base) in [
            (first.clone(), "/repo/a.rs", "old a\n"),
            (second.clone(), "/repo/b.rs", "old b\n"),
        ] {
            let mut file = test_diff_file(src, path, base, cx);
            file.display_path = PathBuf::from("shared.rs");
            multi.add_diff(file, cx);
        }
    });
    cx.run_until_parked();
    multi.update(cx, |multi, cx| {
        assert_eq!(multi.diff_paths(cx).len(), 2);
        let file = DiffFile {
            diff: multi
                .diffs
                .iter()
                .find(|f| f.diff.read(cx).path() == Path::new("/repo/a.rs"))
                .unwrap()
                .diff
                .clone(),
            display_path: PathBuf::from("renamed-label.rs"),
            excerpt_ranges: DiffExcerptRanges::FullFile,
        };
        multi.add_diff(file, cx);
        assert_eq!(multi.diff_paths(cx).len(), 2);
        let source_ids: HashSet<_> = multi
            .snapshot(cx)
            .excerpts()
            .map(|e| e.buffer_id())
            .collect();
        assert!(source_ids.contains(&first.read(cx).buffer_id()));
        assert!(source_ids.contains(&second.read(cx).buffer_id()));
        assert!(multi.remove_diff(Path::new("/repo/a.rs"), cx));
        assert_eq!(multi.diff_paths(cx), vec![PathBuf::from("/repo/b.rs")]);
    });
}

/// 回归：某个文件尚未算完时，不能清空其他文件已经就绪的 diff 高亮。
#[gpui::test]
fn pending_new_file_does_not_hide_ready_diff_hunks(cx: &mut TestAppContext) {
    init_settings(cx);
    let (source_a, combined) = singleton_with_diff("src/a.rs", "a\nb\nc\n", "a\nB\nc\n", false, cx);
    assert_eq!(combined.update(cx, |b, cx| diff_hunks(b, cx).len()), 1);

    let source_c = singleton("src/c.rs", "x\ny\nz\n", cx);
    combined.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(source_a, "src/a.rs", "a\nB\nc\n"),
                test_diff(source_c, "src/c.rs", "x\nY\nz\n"),
            ]),
            cx,
        );
    });
    assert!(
        !combined.update(cx, |b, cx| diff_hunks(b, cx).is_empty()),
        "新文件未就绪不能清空已有文件的 diff 高亮"
    );
}
