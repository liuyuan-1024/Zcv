use std::{
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, TestAppContext};

use zcv_buffer_diff::DiffHunkKind;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::{super::*, support::*};
use crate::DiffFile;

#[gpui::test]
fn clearing_buffer_diffs_removes_previous_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source,
                path: PathBuf::from("src/a.rs"),
                base_text: Some(Arc::from("one\nhead\nthree\n")),
                index_text: None,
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

    cx.update_entity(&combined, |buffer, cx| {
        buffer.clear_diffs(cx);
    });
    assert!(cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).is_empty()));
}

#[gpui::test]
fn text_chunks_stream_excerpt_sources_and_inserted_boundary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "first", cx);
    let second = singleton("src/second.rs", "second\n", cx);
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

    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let chunks = snapshot
        .bytes_in_range(ByteOffset::ZERO.into()..snapshot.len_bytes())
        .collect::<Vec<_>>();

    assert_eq!(
        chunks.iter().map(|chunk| chunk.text).collect::<String>(),
        "first\nsecond\n"
    );
    assert_eq!(
        chunks[0].output_range,
        MultiBufferOffset::new(0)..MultiBufferOffset::new(5)
    );
    assert_eq!(chunks[1].text, "\n");
    assert_eq!(
        chunks[1].output_range,
        MultiBufferOffset::new(5)..MultiBufferOffset::new(6)
    );
    assert_eq!(
        chunks
            .last()
            .expect("第二个 excerpt 必须有文本")
            .output_range
            .end,
        snapshot.len_bytes()
    );
    assert_eq!(snapshot.text_bytes(), b"first\nsecond\n");
    assert_eq!(snapshot.line_count(), 3);
    assert_eq!(
        snapshot.byte_to_line(ByteOffset::new(6).into()).unwrap(),
        Line::new(1)
    );
    assert_eq!(
        snapshot.line_start_byte(Line::new(1)).unwrap(),
        MultiBufferOffset::new(6)
    );
    assert_eq!(
        snapshot
            .byte_to_position(ByteOffset::new(9).into())
            .unwrap(),
        zcv_text::Position::new(Line::new(1), zcv_text::LogicalColumn::new(3))
    );
    assert_eq!(
        snapshot.line_start_byte(Line::new(2)).unwrap(),
        snapshot.len_bytes()
    );
    assert_eq!(
        snapshot.byte_to_line(snapshot.len_bytes()).unwrap(),
        Line::new(2)
    );
    assert!(snapshot.line_start_byte(Line::new(3)).is_err());
}

#[gpui::test]
fn removing_excerpt_preserves_deleted_hunk_at_next_excerpt_start(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for remaining in ["remaining\n", ""] {
        let first = singleton("src/a.rs", "first", cx);
        let working = singleton("src/b.rs", remaining, cx);
        let diff = test_diff_entity(
            working,
            "src/b.rs",
            Some(&format!("deleted\n{remaining}")),
            None,
            cx,
        );
        cx.run_until_parked();
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(true, cx);
            buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
            buffer.add_diff(
                DiffFile {
                    diff,
                    display_path: PathBuf::from("src/b.rs"),
                    excerpt_ranges: DiffExcerptRanges::FullFile,
                },
                cx,
            );
        });
        let (subscription, before) =
            combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
        assert_eq!(
            before.text_bytes(),
            format!("first\ndeleted\n{remaining}").as_bytes()
        );

        let after = combined.update(cx, |buffer, cx| {
            assert!(buffer.remove_excerpts_for_path(Path::new("src/a.rs"), cx));
            buffer.snapshot(cx)
        });
        assert_eq!(
            after.text_bytes(),
            format!("deleted\n{remaining}").as_bytes()
        );
        assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    }
}

#[gpui::test]
fn diff_hunk_at_shared_source_boundary_belongs_to_following_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = "src/a.rs";
    let working = singleton(path, "keep\nlater\n", cx);
    let diff = test_diff_entity(working, path, Some("keep\ndeleted\nlater\n"), None, cx);
    cx.run_until_parked();
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.add_diff(
            DiffFile {
                diff,
                display_path: PathBuf::from(path),
                excerpt_ranges: DiffExcerptRanges::Windows(vec![0..1, 1..2]),
            },
            cx,
        );
    });
    let (subscription, before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    assert_eq!(before.excerpts().count(), 2);
    assert_eq!(before.text_bytes(), b"keep\n\ndeleted\nlater\n");

    let after = combined.update(cx, |buffer, cx| {
        buffer.toggle_diff_hunk_at(0, cx);
        buffer.snapshot(cx)
    });
    assert_eq!(after.text_bytes(), b"keep\n\nlater\n");
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    let expanded = combined.update(cx, |buffer, cx| {
        buffer.toggle_diff_hunk_at(0, cx);
        buffer.snapshot(cx)
    });
    assert_eq!(expanded.text_bytes(), before.text_bytes());
    assert_projection_patch_replays_snapshot(&after, &expanded, &subscription.consume());
}

/// 外部源编辑后，显示 hunk 必须从当前 base/working 快照重算，而不是平移旧 Git hunk。
#[gpui::test]
fn diff_hunks_follow_external_source_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\none\ntwo\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("zero\nold\ntwo\nthree\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
    assert!(
        cx.update_entity(&combined, |buffer, cx| {
            diff_hunk_expanded(buffer, cx)
                .iter()
                .all(|&expanded| expanded)
        }),
        "展开后应记录展开状态"
    );

    // 编辑工作区源：文件头部插入一行（行号整体 +1），显示坐标应随编辑推进。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::insert(ByteOffset::new(0), "pre\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();
    let hunks_after_edit = cx.update_entity(&combined, diff_hunks);
    assert_eq!(
        hunks_after_edit.len(),
        2,
        "新增的文件头与原有修改都必须反映在当前快照"
    );
    assert_eq!(hunks_after_edit[0].kind, DiffHunkKind::Added);
    assert_eq!(hunks_after_edit[1].kind, DiffHunkKind::Modified);
    assert!(
        !hunks_after_edit[0].range.is_empty(),
        "映射后的 hunk 必须仍可显示"
    );

    // 重新注入：hunk 新侧坐标移到行 2（文件内容已变），展开状态按文本跟踪区间迁移到新 hunk。
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("pre\nzero\nold\ntwo\nthree\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let (hunks, expanded) = cx.update_entity(&combined, |buffer, cx| {
        (diff_hunks(buffer, cx), diff_hunk_expanded(buffer, cx))
    });
    assert_eq!(hunks.len(), 1, "重新注入后应显示新坐标 hunk");
    // 新 hunk 采用默认折叠状态，并由新 Git 快照提供坐标。
    assert_eq!(hunks[0].kind, DiffHunkKind::Modified);
    assert!(
        expanded.iter().all(|&expanded| expanded),
        "同一 Git hunk 刷新后应保留用户显式展开状态"
    );
}

#[gpui::test]
fn new_file_diff_excludes_the_empty_editor_row_after_terminal_newline(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("new.txt", "first\nsecond\n", cx);
    let diff = test_diff_entity(source, "new.txt", None, None, cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_files(
            vec![DiffFile {
                diff,
                display_path: PathBuf::from("new.txt"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();

    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(snapshot.line_count(), 3);
        assert_eq!(diff_hunks(buffer, cx)[0].range, 0..2);
        assert_eq!(snapshot.diff_hunks_in_lines(1..2).len(), 1);
        assert!(snapshot.diff_hunks_in_lines(2..3).is_empty());
    });
}

#[gpui::test]
fn visible_diff_hunks_stop_at_their_materialized_file_boundary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let created = singleton("created.txt", "a\nb\nc\n", cx);
    let unchanged = singleton("unchanged.txt", "tail\n", cx);
    let created_diff = test_diff_entity(created, "created.txt", None, None, cx);
    let unchanged_diff = test_diff_entity(unchanged, "unchanged.txt", Some("tail\n"), None, cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_files(
            vec![
                DiffFile {
                    diff: created_diff,
                    display_path: PathBuf::from("created.txt"),
                    excerpt_ranges: DiffExcerptRanges::Windows(vec![0..1, 2..3]),
                },
                DiffFile {
                    diff: unchanged_diff,
                    display_path: PathBuf::from("unchanged.txt"),
                    excerpt_ranges: DiffExcerptRanges::FullFile,
                },
            ],
            cx,
        );
    });
    cx.run_until_parked();

    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "a\n\nc\n\ntail\n"
        );
        assert_eq!(diff_hunks(buffer, cx)[0].range, 0..3);
        assert_eq!(snapshot.diff_hunks_in_lines(2..3).len(), 1);
        assert!(snapshot.diff_hunks_in_lines(4..5).is_empty());
    });
}

#[gpui::test]
fn visible_diff_hunks_keep_full_source_range_when_projection_moves(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "heading\nbefore\nnew\nafter\nlast\n", cx);
    let working = "before\nnew one\nnew two\nnew three\nafter\n";
    let second = singleton("src/b.rs", working, cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(first, "src/a.rs", "heading\nbefore\nold\nafter\nlast\n"),
                test_diff(
                    second.clone(),
                    "src/b.rs",
                    "before\nold one\nold two\nold three\nafter\n",
                ),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    let before = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let hunks = before.resolved_diff_hunks();
    let displayed = &hunks[1].1.hunk;
    let visible = before.diff_hunks_in_lines(displayed.range.start + 1..displayed.range.start + 2);
    assert_eq!(visible.len(), 1);
    let source = visible[0].1.source.clone();
    assert_eq!(
        source.buffer_id,
        cx.read_entity(&second, |buffer, _| buffer.buffer_id())
    );
    let range = source.range.as_ref().expect("修改块必须提供源范围");
    let text = cx.read_entity(&second, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        range.start.resolve_in(&text).unwrap().get(),
        "before\n".len()
    );
    assert_eq!(
        range.end.resolve_in(&text).unwrap().get(),
        working.len() - "after\n".len()
    );

    let after = cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_diff(Path::new("src/a.rs"), cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.snapshot(cx)
    });
    let current = after.resolved_diff_hunks();
    assert_eq!(current[0].0, 0, "前一文件移除后显示序号必须改变");
    assert_ne!(current[0].1.hunk.range, displayed.range);
    assert_eq!(
        current[0].1.source, source,
        "展开旧侧与路径移除不能改变操作来源"
    );
    assert_eq!(
        before.resolved_diff_hunks()[1].1.source,
        source,
        "旧快照的操作来源必须保持不可变"
    );

    cx.update_entity(&second, |buffer, cx| {
        buffer
            .edit(
                [Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let current_text = cx.read_entity(&second, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        range.start.resolve_in(&current_text).unwrap().get(),
        "prefix\nbefore\n".len()
    );
    assert_eq!(
        range.end.resolve_in(&current_text).unwrap().get(),
        "prefix\n".len() + working.len() - "after\n".len()
    );
}

#[gpui::test]
fn base_text_change_with_same_hunk_geometry_updates_materialized_old_side(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nnew\nz\n", cx);
    let diff = test_diff_entity(source.clone(), "src/a.rs", Some("a\nold\nz\n"), None, cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source, cx));
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(
            vec![DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from("src/a.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let (subscription, before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    assert_eq!(before.text_bytes(), b"a\nold\nnew\nz\n");

    diff.update(cx, |diff, cx| {
        diff.set_revisions(Some(Arc::from("a\nOLD\nz\n")), None, cx)
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert!(text.contains("OLD"), "旧侧内容必须跟随新基线：{text:?}");
        assert!(!text.contains("old"));
        assert_eq!(snapshot.resolved_diff_hunks().len(), 1);
        assert_projection_patch_replays_snapshot(&before, &snapshot, &subscription.consume());
    });
    assert_eq!(
        before.text_bytes(),
        b"a\nold\nnew\nz\n",
        "旧快照应保留旧基线"
    );
}

/// 回归：外部整体替换后，显示 hunk 必须从新工作区快照重算，旧 Git 操作 hunk 不得复用。
#[gpui::test]
fn external_full_replacement_invalidates_stale_diff_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "first\nchanged\nthird\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("first\noriginal\nthird\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });

    cx.update_entity(&source, |source, cx| {
        source
            .replace_text("replacement\n".to_owned(), cx)
            .expect("外部整体替换应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        assert_eq!(
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("投影应为 UTF-8"),
            "replacement\n"
        );
        assert_eq!(diff_hunks(buffer, cx).len(), 1, "新快照应生成新的显示 hunk");
        assert!(
            buffer.snapshot(cx).resolved_diff_hunks()[0]
                .1
                .source
                .range
                .is_some(),
            "新显示 hunk 必须暴露当前工作区锚点范围"
        );
    });
}

#[gpui::test]
fn created_and_pure_deleted_hunks_keep_distinct_source_targets(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for (expanded, append) in [(false, false), (false, true), (true, false), (true, true)] {
        let created = singleton("src/created.rs", "created\n", cx);
        let deleted = singleton("src/deleted.rs", "", cx);
        let created_diff = test_diff_entity(created.clone(), "src/created.rs", None, None, cx);
        let deleted_diff = test_diff_entity(
            deleted.clone(),
            "src/deleted.rs",
            Some("removed\n"),
            None,
            cx,
        );
        let files = vec![
            DiffFile {
                diff: created_diff,
                display_path: PathBuf::from("src/created.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            },
            DiffFile {
                diff: deleted_diff,
                display_path: PathBuf::from("src/deleted.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            },
        ];
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(expanded, cx);
            buffer.set_diff_files(
                if append {
                    vec![files[0].clone()]
                } else {
                    files.clone()
                },
                cx,
            );
        });
        cx.run_until_parked();
        if append {
            combined.update(cx, |buffer, cx| buffer.add_diff(files[1].clone(), cx));
        }
        let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(
            hunks.len(),
            2,
            "展开={expanded}，追加={append}，显示索引={:?}",
            snapshot.diff_display(),
        );
        assert_eq!(
            hunks[0].1.source.buffer_id,
            created.read_with(cx, |source, _| source.buffer_id())
        );
        assert!(hunks[0].1.source.range.is_none());
        assert_eq!(
            hunks[1].1.source.buffer_id,
            deleted.read_with(cx, |source, _| source.buffer_id())
        );
        let range = hunks[1].1.source.range.as_ref().unwrap();
        let working = deleted.read_with(cx, |source, _| source.text_snapshot());
        assert_eq!(range.start.resolve_in(&working).unwrap(), ByteOffset::ZERO);
        assert_eq!(range.end.resolve_in(&working).unwrap(), ByteOffset::ZERO);
        assert_output_coordinates(&snapshot);
    }
}

/// 回归：工作区整份被删除且没有内容节点时，纯删除 hunk 仍必须挂到输出变换树并可见。
#[gpui::test]
fn fully_deleted_file_keeps_boundary_hunk(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/gone.rs", "", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(source.clone(), "src/gone.rs", "removed\n")]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        assert_eq!(
            diff_hunks(buffer, cx).len(),
            1,
            "整份删除必须保留一个显示 hunk"
        );
        assert_eq!(diff_hunks(buffer, cx)[0].kind, DiffHunkKind::Deleted);
        assert_eq!(diff_hunks(buffer, cx)[0].range, 0..0);
        assert!(
            diff_hunk_old_ranges(buffer, cx)[0].is_none(),
            "整文件模式折叠态不物化旧侧"
        );
        assert!(
            buffer.snapshot(cx).resolved_diff_hunks()[0]
                .1
                .source
                .range
                .is_some(),
            "纯删除 hunk 必须能定位到源"
        );
    });
}

/// 组合文档只消费差异结果；未保存源文本也能直接消除已不存在的 hunk。
#[gpui::test]
fn projection_consumes_source_diff_changes_without_save_or_reinjection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
                base_text: Some(Arc::from("a\n")),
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
        1,
        "初始应有一个新增 hunk"
    );

    // 直接编辑 working buffer；差异实体自行推进，组合文档只消费结果。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(4)).unwrap(),
                    "",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        assert!(source.read(cx).is_dirty());
        assert!(
            diff_hunks(buffer, cx).is_empty(),
            "源文本已无差异时，不应等待保存或再次注入"
        );
        assert_eq!(
            String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap(),
            "a\n"
        );
    });
}

/// 完整文件 excerpt 由文档构造方拥有，最后一个 hunk 消失不能移除文件内容。
#[gpui::test]
fn full_file_excerpt_survives_removing_the_last_diff_hunk(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
                base_text: Some(Arc::from("a\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    let initial_excerpt_count = cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx).excerpts().count()
    });
    assert!(initial_excerpt_count > 0, "初始 hunk 应生成 excerpt");

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(4)).unwrap(),
                    "",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert!(
            source.read(cx).is_dirty(),
            "未保存状态由 working source 提供"
        );
        assert_eq!(
            snapshot.excerpts().count(),
            initial_excerpt_count,
            "hunk 为空不能移除完整文件 excerpt"
        );
        assert!(
            snapshot
                .excerpts()
                .all(|excerpt| excerpt.path() == Path::new("src/a.rs"))
        );
        assert_eq!(String::from_utf8(snapshot.text_bytes()).unwrap(), "a\n");
    });
}

/// 回归：编辑内容但 hunk 几何不变时，diff 高亮不能因显示坐标门控而整体消失。
#[gpui::test]
fn diff_hunks_survive_geometry_preserving_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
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

    // 同一行内改内容：行数和 hunk 几何不变，新的 Anchor 身份仍须驱动变换同步。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                    "z",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1,
        "hunk 几何不变的编辑后 diff 高亮必须保留"
    );
    assert_eq!(
        cx.update_entity(&combined, diff_hunk_expanded),
        vec![false],
        "展开状态同样受该门控影响，必须保持可用"
    );
}

#[gpui::test]
fn diff_projection_materializes_only_caller_supplied_excerpt_ranges(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = "src/context.rs";
    let working_text = (0..40)
        .map(|line| {
            if line == 20 {
                "working row 20".to_owned()
            } else {
                format!("row {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let base_text = (0..40)
        .map(|line| {
            if line == 20 {
                "base row 20".to_owned()
            } else {
                format!("row {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let source = singleton(path, &working_text, cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        let mut file = test_diff_file(source, path, &base_text, cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(iter::once(19..22).collect());
        buffer.add_diff(file, cx);
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let text =
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8");
        assert_eq!(text, "row 19\nworking row 20\nrow 21\n");
        assert_eq!(buffer.snapshot(cx).excerpts().count(), 1);
    });
}

#[gpui::test]
fn new_diff_hunk_does_not_expand_projection_edit_to_unchanged_later_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = "src/a.rs";
    let base = concat!(
        "first header\nbase one\nfirst tail\n",
        "padding one\npadding two\npadding three\npadding four\n",
        "second header\nbase two\nsecond tail\n"
    );
    let working_text = concat!(
        "first header\nworking one\nfirst tail\n",
        "padding one\npadding two\npadding three\npadding four\n",
        "second header\nworking two\nsecond tail\n"
    );
    let source = singleton(path, working_text, cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        let diff = test_diff(source.clone(), path, base);
        buffer.inject_diffs(Some(vec![diff]), cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();

    let (subscription, before) =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let before_text = String::from_utf8(before.text_bytes()).expect("组合文本必须是 UTF-8");
    let second_header = before_text
        .find("second header")
        .expect("第二个 diff hunk 应当可见");
    let insert_at = working_text
        .find("padding three\n")
        .map(|offset| offset + "padding three\n".len())
        .expect("工作区应包含两个 hunk 间的未修改行");

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(insert_at), "inserted hunk\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("在未修改行中新增差异应能提交");
    });
    cx.run_until_parked();
    let refreshed = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let refreshed_text = String::from_utf8(refreshed.text_bytes()).expect("组合文本必须是 UTF-8");
    let new_second_header = refreshed_text
        .find("second header")
        .expect("后续 diff hunk 应保留");

    let event = subscription.consume();
    let patch = event.patch();
    assert_eq!(patch.edits().len(), 1, "局部新增 hunk 应发布一个局部编辑");
    assert!(
        patch.edits()[0].old_range().end() < ByteOffset::new(second_header),
        "旧坐标中的局部编辑不能越过后续 hunk: {:?} >= {}",
        patch.edits()[0].old_range(),
        second_header
    );
    assert!(
        patch.edits()[0].new_range().end() < ByteOffset::new(new_second_header),
        "新增 hunk 不应令后续稳定区域重新换行: {:?} >= {}",
        patch.edits()[0].new_range(),
        new_second_header
    );
}

/// 回归：初始后台结果对应旧版本被拒后，diff 必须补算到当前版本，不能永久停在未计算状态。
#[gpui::test]
fn diff_recovers_when_initial_result_is_stale(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let diff = test_diff_entity(source.clone(), "src/a.rs", Some("a\nB\nc\n"), None, cx);
    // 不 park，立即编辑源：初始后台结果会对应旧版本并被版本门控拒绝。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                    "z",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    assert!(
        cx.update_entity(&diff, |diff, cx| diff.is_current_version_calculated(cx)),
        "过期结果被拒后必须补算到当前版本"
    );
}

/// 回归：连续多次编辑后，diff 高亮仍必须可用（不依赖异步 DiffChanged 恰好重建）。
#[gpui::test]
fn diff_hunks_survive_rapid_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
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
    // 快速连续编辑同一行（每次都改变 working 版本，但 hunk 几何不变）。
    for i in 0..6u8 {
        let replacement = char::from(b'a' + i).to_string();
        cx.update_entity(&source, |source, cx| {
            source
                .edit(
                    vec![Edit::replace(
                        TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                        replacement.clone(),
                    )],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
        });
    }
    cx.run_until_parked();
    assert!(
        !cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).is_empty()),
        "连续编辑后 diff 高亮不能消失"
    );
}

/// 回归（M-D）：diff 同步帧内到达的等长源替换必须发布精确输出增量，
/// 不能因为前后投影摘要相同而退化为空范围。
#[gpui::test]
fn diff_sync_frame_publishes_equal_length_source_replacement(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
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
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    // 第一次编辑触发后台 diff 计算并立即发布；消费掉，使第二次编辑落在同步帧内。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                    "x",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let first = subscription.consume();
    assert_eq!(
        first.patch().edits().len(),
        1,
        "帧外源编辑必须立即发布精确输出编辑"
    );

    // 第二次等长替换：在途 diff 结果先落地，帧内同步该编辑。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                    "y",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    let second = subscription.consume();
    assert_eq!(
        second.patch().edits().len(),
        1,
        "diff 同步帧必须发布精确的等长源替换增量，而不是空范围"
    );
    let edit = &second.patch().edits()[0];
    assert_eq!(edit.old_range().len(), 1, "等长替换的旧输出范围长度为 1");
    assert_eq!(edit.new_range().len(), 1, "等长替换的新输出范围长度为 1");
}
