use std::{
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, Entity, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TextRange, TransactionMetadata};

use super::{super::*, support::*};
use crate::{DiffFile, DisplayHunk};

/// 读取投影的可观察状态（源路径、显示标签顺序与显示 hunk）。
fn read_diff_state(
    buffer: &Entity<MultiBuffer>,
    cx: &mut TestAppContext,
) -> (Vec<String>, Vec<PathBuf>, Vec<DisplayHunk>) {
    cx.update_entity(buffer, |buffer, cx| {
        let mut labels = buffer
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.display_path().to_path_buf())
            .collect::<Vec<_>>();
        labels.dedup();
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            labels,
            diff_hunks(buffer, cx),
        )
    })
}

/// 文件插入顺序与后台结果就绪顺序独立；就绪文件不能被重复计作新增映射。
#[gpui::test]
fn diff_materialization_handles_insertion_before_a_pending_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);
    let d = singleton("src/d.rs", "d1\nd2\n", cx);
    let ready_a = test_diff_entity(a, "src/a.rs", Some("a1\naX\n"), None, cx);
    let ready_d = test_diff_entity(d, "src/d.rs", Some("d1\ndX\n"), None, cx);
    cx.run_until_parked();

    let pending_c = test_diff_entity(c, "src/c.rs", Some("c1\ncX\n"), None, cx);
    let combined = cx.new(MultiBuffer::empty);
    let (subscription, before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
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
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "a1\na2\n\nd1\nd2\n",
            "后面的就绪文件不应等待前面的后台计算"
        );
    });
    cx.run_until_parked();

    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "a1\na2\n\nc1\nc2\n\nd1\nd2\n",
            "插入和异步物化应各保留一份文件映射"
        );
        assert_eq!(snapshot.excerpts().count(), 3);
        assert_eq!(snapshot.resolved_diff_hunks().len(), 3);
        assert_output_coordinates(&snapshot);
        assert_projection_patch_replays_snapshot(&before, &snapshot, &subscription.consume());
    });
}

#[gpui::test]
fn tree_ordered_diff_keeps_directory_first_order_during_out_of_order_arrival(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let sources = [
        singleton("a.rs", "a\n", cx),
        singleton("src/file10.rs", "ten\n", cx),
        singleton("src/File2.rs", "two\n", cx),
        singleton("src/sub/child.rs", "child\n", cx),
    ];
    let combined = cx.new(MultiBuffer::empty_tree_ordered);
    let files = combined.update(cx, |buffer, cx| {
        let files = sources
            .into_iter()
            .zip(["a.rs", "src/file10.rs", "src/File2.rs", "src/sub/child.rs"])
            .map(|(source, path)| test_diff_file(source, path, "old\n", cx))
            .collect::<Vec<_>>();
        for file in &files {
            buffer.add_diff(file.clone(), cx);
        }
        files
    });
    cx.run_until_parked();
    let paths = combined.update(cx, |buffer, cx| {
        buffer
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.path().to_path_buf())
            .collect::<Vec<_>>()
    });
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
    rebuilt.update(cx, |buffer, cx| {
        buffer.set_diff_files(files, cx);
    });
    cx.run_until_parked();
    let rebuilt_paths = rebuilt.update(cx, |buffer, cx| {
        buffer
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.path().to_path_buf())
            .collect::<Vec<_>>()
    });
    assert_eq!(rebuilt_paths, paths);
}

/// 整体替换时保留仍有效的就绪映射；移除尚未就绪的文件后，其结果不能重新进入投影。
#[gpui::test]
fn diff_materialization_tracks_pending_replacement_and_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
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
        combined.update(cx, |buffer, cx| {
            assert!(buffer.set_diff_files(vec![ready[0].clone(), ready[1].clone()], cx));
        });
        let (subscription, before) =
            combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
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
        let after = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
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

/// 移除中间文件后的投影必须与"从一开始就没有该文件"完全一致（含增量下标顺延）。
/// 中段插入文件后的投影必须与"一开始就包含该文件"完全一致（含增量下标顺延）。
#[gpui::test]
fn inserting_middle_diff_file_matches_fresh_three_file_build(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let b = singleton("src/b.rs", "b1\nb2\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);

    let incremental = cx.new(MultiBuffer::empty);
    incremental.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    incremental.update(cx, |buffer, cx| {
        buffer.add_diff(test_diff_file(b.clone(), "src/b.rs", "b1\nbX\n", cx), cx);
    });
    cx.run_until_parked();

    let fresh = cx.new(MultiBuffer::empty);
    fresh.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(b.clone(), "src/b.rs", "b1\nbX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&incremental, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let incremental_state = cx.update_entity(&incremental, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    let fresh_state = cx.update_entity(&fresh, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    assert_eq!(incremental_state, fresh_state);

    let before_toggle = incremental.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    incremental.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(1, cx));
    fresh.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(1, cx));
    let incremental_text = incremental.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    let fresh_text = fresh.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    assert_ne!(incremental_text, before_toggle, "应确实切换中段变更块");
    assert_eq!(
        incremental_text, fresh_text,
        "中段插入后序号 1 必须指向同一变更块"
    );
}

#[gpui::test]
fn removing_middle_diff_file_matches_fresh_two_file_build(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let b = singleton("src/b.rs", "b1\nb2\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);

    let three = cx.new(MultiBuffer::empty);
    three.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(b.clone(), "src/b.rs", "b1\nbX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    let two = cx.new(MultiBuffer::empty);
    two.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    let removed = three.update(cx, |buffer, cx| {
        buffer.remove_diff(Path::new("src/b.rs"), cx)
    });
    assert!(removed);

    let incremental = cx.update_entity(&three, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    let fresh = cx.update_entity(&two, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    assert_eq!(incremental, fresh);

    let before_toggle = three.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    three.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(1, cx));
    two.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(1, cx));
    let incremental_text = three.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    let fresh_text = two.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    assert_ne!(incremental_text, before_toggle, "应确实切换剩余变更块");
    assert_eq!(
        incremental_text, fresh_text,
        "移除中段后序号 1 必须指向同一变更块"
    );
}

/// 移除路径顺序末尾的文件后，前一个文件不再需要分隔合成换行，投影必须与全新单文件构建一致。
#[gpui::test]
fn removing_last_diff_file_matches_fresh_single_file_build(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2", cx);
    let c = singleton("src/c.rs", "c1\nc2", cx);

    let two = cx.new(MultiBuffer::empty);
    two.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    let one = cx.new(MultiBuffer::empty);
    one.update(cx, |buffer, cx| {
        buffer.inject_diffs(Some(vec![test_diff(a.clone(), "src/a.rs", "a1\naX\n")]), cx);
    });
    cx.run_until_parked();

    let removed = two.update(cx, |buffer, cx| {
        buffer.remove_diff(Path::new("src/c.rs"), cx)
    });
    assert!(removed);
    cx.run_until_parked();

    let incremental = cx.update_entity(&two, |buffer, cx| {
        String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("投影应为 UTF-8")
    });
    let fresh = cx.update_entity(&one, |buffer, cx| {
        String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("投影应为 UTF-8")
    });
    assert_eq!(incremental, fresh);
}

/// 单个文件的 diff 版本变化必须只原地重物化该路径，其余文件与全新构建一致。
#[gpui::test]
fn single_file_version_change_matches_fresh_three_file_build(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let b = singleton("src/b.rs", "b1\nb2\nb3\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);

    let incremental = cx.new(MultiBuffer::empty);
    incremental.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(b.clone(), "src/b.rs", "b1\nb2\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    // 编辑 b 的 working 文本，只触发 b 的 diff 版本变化（既有 Added hunk 变为 Modified + Added）；
    // 保存使 b 不再是 dirty 源，diff 结果回合时投影必须跟随新快照重物化。
    cx.update_entity(&b, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(3), ByteOffset::new(5)).unwrap(),
                    "bX",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        source.did_save(&source.text_snapshot(), cx);
    });
    cx.run_until_parked();

    cx.update_entity(&incremental, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let fresh = cx.new(MultiBuffer::empty);
    fresh.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(b.clone(), "src/b.rs", "b1\nb2\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&incremental, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();
    cx.update_entity(&incremental, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let incremental_state = cx.update_entity(&incremental, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    let fresh_state = cx.update_entity(&fresh, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    assert_eq!(incremental_state, fresh_state);
}

/// DiffView 形态：源路径为绝对路径、显示路径为相对路径。
/// 显示标签不承担身份；中间插入、源路径移除和显示元数据必须保持一致。
#[gpui::test]
fn relative_display_paths_stay_consistent_across_middle_edit(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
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
    three.update(cx, |buffer, cx| {
        buffer.inject_diffs(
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

    // 相对显示标签不能移除源；显式源路径移除不能误伤相邻文件。
    three.update(cx, |buffer, cx| {
        assert!(!buffer.remove_diff(Path::new("src/b.rs"), cx));
        assert!(buffer.remove_diff(Path::new("/repo/src/b.rs"), cx));
    });
    cx.run_until_parked();
    let two = cx.new(MultiBuffer::empty);
    two.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                diff(a.clone(), "src/a.rs", "a1\naX\n"),
                diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(read_diff_state(&three, cx), read_diff_state(&two, cx));

    // 使用同一源身份和相对显示标签插回中间，投影必须与初始三文件一致。
    let b_diff = DiffFile {
        diff: test_diff_entity(b.clone(), "/repo/src/b.rs", Some("b1\nbX\n"), None, cx),
        display_path: PathBuf::from("src/b.rs"),
        excerpt_ranges: DiffExcerptRanges::Windows(iter::once(0..2).collect()),
    };
    three.update(cx, |buffer, cx| {
        assert!(buffer.add_diff(b_diff, cx));
    });
    cx.run_until_parked();
    assert_eq!(read_diff_state(&three, cx), expected);
}

/// 回归：某个文件尚未算完时，不能清空其他文件已经就绪的 diff 高亮。
#[gpui::test]
fn pending_new_file_does_not_hide_ready_diff_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source_a = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source_a.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source_a.clone(),
                base_text: Some(Arc::from("a\nB\nc\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1
    );

    // 加入第二个文件；不 park，使它的 diff 仍在计算中（add_diff 因而提前返回）。
    let source_c = singleton("src/c.rs", "x\ny\nz\n", cx);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                TestDiff {
                    working: source_a.clone(),
                    base_text: Some(Arc::from("a\nB\nc\n")),
                    index_text: None,
                    path: PathBuf::from("src/a.rs"),
                    operations: None,
                    display_path: PathBuf::from("src/a.rs"),
                },
                TestDiff {
                    working: source_c.clone(),
                    base_text: Some(Arc::from("x\nY\nz\n")),
                    index_text: None,
                    path: PathBuf::from("src/c.rs"),
                    operations: None,
                    display_path: PathBuf::from("src/c.rs"),
                },
            ]),
            cx,
        );
    });
    assert!(
        !cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).is_empty()),
        "新文件未就绪不能清空已有文件的 diff 高亮"
    );
}

#[gpui::test]
fn diff_labels_do_not_identify_or_replace_source_documents(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("/repo/a.rs", "new a\n", cx);
    let second = singleton("/repo/b.rs", "new b\n", cx);
    let multi = cx.new(MultiBuffer::empty);
    multi.update(cx, |multi, cx| {
        let mut a = test_diff_file(first.clone(), "/repo/a.rs", "old a\n", cx);
        a.display_path = PathBuf::from("shared.rs");
        let mut b = test_diff_file(second.clone(), "/repo/b.rs", "old b\n", cx);
        b.display_path = PathBuf::from("shared.rs");
        multi.add_diff(a, cx);
        multi.add_diff(b, cx);
    });
    cx.run_until_parked();
    multi.update(cx, |multi, cx| {
        assert_eq!(
            multi.diff_paths(cx).len(),
            2,
            "相同显示标签不能替换不同源文档"
        );
        let file = DiffFile {
            diff: multi
                .diffs
                .iter()
                .find(|file| file.diff.read(cx).path() == Path::new("/repo/a.rs"))
                .unwrap()
                .diff
                .clone(),
            display_path: PathBuf::from("renamed-label.rs"),
            excerpt_ranges: DiffExcerptRanges::FullFile,
        };
        multi.add_diff(file, cx);
        assert_eq!(multi.diff_paths(cx).len(), 2);
        let source_ids = multi
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.buffer_id())
            .collect::<HashSet<_>>();
        assert!(source_ids.contains(&first.read(cx).buffer_id()));
        assert!(source_ids.contains(&second.read(cx).buffer_id()));
        assert!(multi.remove_diff(Path::new("/repo/a.rs"), cx));
        assert_eq!(multi.diff_paths(cx), vec![PathBuf::from("/repo/b.rs")]);
    });
}
