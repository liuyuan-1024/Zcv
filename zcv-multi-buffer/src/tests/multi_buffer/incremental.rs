use std::{
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, TestAppContext};

use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, CharOffset, Edit, TextRange, TransactionMetadata, Utf16Offset};

use super::{super::*, support::*};
use crate::{DiffFile, DisplayHunk};

#[gpui::test]
fn singleton_source_updates_the_display_stream_incrementally(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "fn main() {}\n", cx);
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&multi_buffer, |buffer, cx| {
        assert_eq!(buffer.file_path(cx), Some(PathBuf::from("src/main.rs")));
        assert!(buffer.singleton_source().is_some(), "应为整文件单 excerpt");
    });
    let subscription = cx.update_entity(&multi_buffer, |buffer, cx| {
        buffer.subscribe_and_snapshot(cx).0
    });
    let source_subscription = cx.read_entity(&source, |source, _| source.subscribe());

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(3), "async ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("测试编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&multi_buffer, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let source_changes = source_subscription.consume();
    let projection_changes = subscription.consume();
    assert_eq!(
        projection_changes.transaction_id(),
        source_changes.transaction_id(),
        "组合投影必须保留源事务身份"
    );
    assert_eq!(
        projection_changes.patch(),
        source_changes.patch(),
        "单文件投影必须直接转发源批次的编辑范围"
    );

    let updated = cx.update_entity(&multi_buffer, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        String::from_utf8(updated.text_bytes()).expect("编辑器快照必须是 UTF-8"),
        "fn async main() {}\n"
    );
    assert!(
        updated.metadata_version() > 0,
        "源编辑后的组合快照必须携带新的源元数据版本"
    );

    cx.update_entity(&multi_buffer, |buffer, cx| {
        buffer.undo(cx).expect("单文件源撤销应成功");
    });
    assert_eq!(
        cx.update_entity(&multi_buffer, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("编辑器快照必须是 UTF-8")
        }),
        "fn main() {}\n"
    );
    let _ = subscription.consume();
}

#[gpui::test]
fn source_edit_updates_only_its_composite_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    cx.update_entity(&second, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(0), "changed ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let changes = subscription.consume();
    assert!(!changes.patch().is_empty(), "源编辑必须发布组合输出编辑");
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8")
        }),
        "first\nchanged second"
    );
}

#[gpui::test]
fn multiple_source_edits_before_a_read_compose_into_one_incremental_batch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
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
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    // 一次读取前两个源各编辑一次：组合层必须组合为一段连续增量，而不是整体重载。
    cx.update_entity(&first, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "a ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.update_entity(&second, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "b ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let changes = subscription.consume();
    assert_eq!(changes.patch().edits().len(), 2);
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8")
        }),
        "a first\nb second"
    );
}

#[gpui::test]
fn source_edit_outside_excerpts_publishes_an_empty_incremental_batch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/partial.rs", "shown\nhidden\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(source.clone(), 0..1, cx)], cx);
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    // 编辑第二行：不在任何 excerpt 内，组合输出几何不变，仍必须发布空批次。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(12), "more ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let changes = subscription.consume();
    assert!(
        changes.patch().edits().is_empty(),
        "未展示区域的源编辑不产生输出编辑"
    );
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8")
        }),
        "shown"
    );
}

#[gpui::test]
fn one_source_edit_updates_all_visible_excerpts_incrementally(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/repeated.rs", "line\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "changed ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let changes = subscription.consume();
    assert_eq!(changes.patch().edits().len(), 2);
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8")
        }),
        "changed line\nchanged line"
    );
}

#[gpui::test]
fn output_coordinates_follow_content_across_logical_excerpts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "前缀甲🙂尾\n跳过\n乙e\u{301}z\r\n最后", cx);
    let empty = singleton("src/b.rs", "", cx);
    let tail = singleton("src/c.rs", "尾🙂\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first.clone(),
                    TextRange::new(
                        ByteOffset::new("前缀".len()),
                        ByteOffset::new("前缀甲🙂".len()),
                    )
                    .unwrap(),
                    Vec::new(),
                ),
                ExcerptRange::line_range(first, 2..4, cx),
                ExcerptRange::line_range(empty, 0..1, cx),
                ExcerptRange::line_range(tail, 0..2, cx),
            ],
            cx,
        );
    });
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        snapshot.text_bytes(),
        "甲🙂\n乙e\u{301}z\n最后\n\n尾🙂\n".as_bytes()
    );
    assert_eq!(snapshot.excerpts().count(), 4);
    assert_output_coordinates(&snapshot);
}

#[gpui::test]
fn diff_incremental_edits_keep_output_coordinates_and_patch_replay(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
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
    let (subscription, mut before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let frozen = before.clone();
    let frozen_text = before.text_bytes();
    let mut seed = 0x3bc8_4291u64;
    let replacements = ["界", "🙂", "x", "", "\n", "e\u{301}", "\r\n", "\t"];
    for step in 0..160 {
        let source_text = source.read_with(cx, |source, _| {
            source
                .text_snapshot()
                .slice_to_string(
                    TextRange::new(ByteOffset::ZERO, source.text_snapshot().len_bytes()).unwrap(),
                )
                .unwrap()
        });
        let boundaries = source_text
            .char_indices()
            .map(|(byte, _)| byte)
            .chain(iter::once(source_text.len()))
            .collect::<Vec<_>>();
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let start = seed as usize % boundaries.len();
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let end = (start + (seed as usize % 4)).min(boundaries.len() - 1);
        let replacement = replacements[(seed >> 32) as usize % replacements.len()];
        source.update(cx, |source, cx| {
            source
                .edit(
                    [Edit::replace(
                        TextRange::new(
                            ByteOffset::new(boundaries[start]),
                            ByteOffset::new(boundaries[end]),
                        )
                        .unwrap(),
                        replacement,
                    )],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap()
        });
        let immediate = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_projection_patch_replays_snapshot(&before, &immediate, &subscription.consume());
        assert_output_coordinates(&immediate);
        cx.run_until_parked();
        let calculated = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_projection_patch_replays_snapshot(&immediate, &calculated, &subscription.consume());
        assert_output_coordinates(&calculated);
        before = calculated;
        if step % 19 == 0 {
            for redo in [false, true] {
                source.update(cx, |source, cx| {
                    if redo {
                        source.redo(cx).unwrap()
                    } else {
                        source.undo(cx).unwrap()
                    }
                });
                cx.run_until_parked();
                let after = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
                assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
                assert_output_coordinates(&after);
                before = after;
            }
        }
        if step % 13 == 0 {
            let after = combined.update(cx, |buffer, cx| {
                buffer.set_diff_hunks_expanded_by_default(step % 26 == 0, cx);
                buffer.snapshot(cx)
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
    cx.set_global(SettingsStore::new(UserSettings::default()));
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

    let (subscription, mut before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let mut seed = 0x4ec2_914bu64;
    let mut random = |limit: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as usize % limit
    };
    for step in 0..100 {
        working.update(cx, |source, cx| {
            let text = source.text_snapshot();
            let text = text
                .slice_byte_range(ByteOffset::ZERO, text.len_bytes())
                .unwrap();
            let boundaries = text
                .as_str()
                .char_indices()
                .map(|(byte, _)| ByteOffset::new(byte))
                .chain(iter::once(ByteOffset::new(text.as_str().len())))
                .collect::<Vec<_>>();
            let edits = if boundaries.len() >= 4 {
                let mid = boundaries.len() / 2;
                let first_start = random(mid - 1);
                let first_end = first_start + 1 + random(mid - first_start - 1);
                let second_start = mid + random(boundaries.len() - mid);
                let second_end = second_start + random(boundaries.len() - second_start);
                vec![
                    Edit::replace(
                        TextRange::new(boundaries[first_start], boundaries[first_end]).unwrap(),
                        ["", "界", "左\n"][random(3)],
                    ),
                    Edit::replace(
                        TextRange::new(boundaries[second_start], boundaries[second_end]).unwrap(),
                        ["x", "🙂", "\n右"][random(3)],
                    ),
                ]
            } else {
                vec![Edit::insert(ByteOffset::ZERO, "前\n中\n尾").unwrap()]
            };
            source
                .edit(edits, TransactionMetadata::default(), cx)
                .unwrap();
        });

        let immediate = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_projection_patch_replays_snapshot(&before, &immediate, &subscription.consume());
        assert_output_coordinates(&immediate);
        if step % 9 == 0 {
            diff.update(cx, |diff, cx| {
                let base = [
                    "前\nOLD\nkeep\nhidden\n保持\nnext\n尾",
                    "前\nold\nhidden\ndeleted\n尾",
                ][random(2)];
                diff.set_revisions(Some(Arc::from(base)), None, cx);
            });
        }
        cx.run_until_parked();
        let refreshed = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_projection_patch_replays_snapshot(&immediate, &refreshed, &subscription.consume());
        assert_output_coordinates(&refreshed);
        before = refreshed;
    }
}

#[gpui::test]
fn excerpt_matches_use_updated_output_coordinates_after_path_insertion(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "甲", cx);
    let second = singleton("src/b.rs", "🙂乙", cx);
    let combined = cx.new(MultiBuffer::empty);
    let (subscription, before) = combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
        buffer.subscribe_and_snapshot(cx)
    });
    let (matches, after) = combined.update(cx, |buffer, cx| {
        let matches = buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(
                second,
                TextRange::new(ByteOffset::ZERO, ByteOffset::new(7)).unwrap(),
                vec![TextRange::new(ByteOffset::new(4), ByteOffset::new(7)).unwrap()],
            )],
            cx,
        );
        (matches, buffer.snapshot(cx))
    });
    assert_eq!(
        matches,
        vec![TextRange::new(ByteOffset::new(8), ByteOffset::new(11)).unwrap()]
    );
    assert_eq!(after.text_bytes(), "甲\n🙂乙".as_bytes());
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    assert_output_coordinates(&after);
}

/// 源末尾换行与合成分隔换行共用组合增量协议，普通编辑与历史回放都必须覆盖完整输出。
#[gpui::test]
fn source_edits_project_excerpt_separator_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let cases = [
        ("甲\n", vec![(3..4, "")], "甲"),
        ("甲", vec![(3..3, "\n")], "甲\n"),
        ("甲\n", vec![(0..4, "")], ""),
        ("", vec![(0..0, "甲\n")], "甲\n"),
        ("甲\n乙\n", vec![(0..3, "丙丁"), (7..8, "")], "丙丁\n乙"),
        ("甲", vec![(0..3, "乙")], "乙"),
    ];
    for (original, edits, expected) in cases {
        let source = singleton("src/first.rs", original, cx);
        let tail = singleton("src/tail.rs", "尾", cx);
        let combined = cx.new(MultiBuffer::empty);
        cx.update_entity(&combined, |buffer, cx| {
            buffer.set_excerpts(
                vec![
                    ExcerptRange::new(
                        source.clone(),
                        TextRange::new(ByteOffset::ZERO, ByteOffset::new(original.len())).unwrap(),
                        Vec::new(),
                    ),
                    ExcerptRange::line_range(tail, 0..1, cx),
                ],
                cx,
            );
        });
        let (subscription, before) =
            cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
        cx.update_entity(&source, |source, cx| {
            source
                .edit(
                    edits.into_iter().map(|(range, replacement)| {
                        Edit::replace(
                            TextRange::new(
                                ByteOffset::new(range.start),
                                ByteOffset::new(range.end),
                            )
                            .unwrap(),
                            replacement,
                        )
                    }),
                    TransactionMetadata::default(),
                    cx,
                )
                .expect("源编辑应成功");
        });
        cx.run_until_parked();
        let after = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
        let separator = "\n";
        assert_eq!(
            after.text_bytes(),
            format!("{expected}{separator}尾").as_bytes()
        );
        assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());

        cx.update_entity(&source, |source, cx| source.undo(cx).expect("源撤销应成功"));
        cx.run_until_parked();
        let undone = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(undone.text_bytes(), before.text_bytes());
        assert_projection_patch_replays_snapshot(&after, &undone, &subscription.consume());

        cx.update_entity(&source, |source, cx| source.redo(cx).expect("源重做应成功"));
        cx.run_until_parked();
        let redone = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(redone.text_bytes(), after.text_bytes());
        assert_projection_patch_replays_snapshot(&undone, &redone, &subscription.consume());
    }
}

#[gpui::test]
fn source_edits_project_separators_for_all_visible_excerpts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/first.rs", "甲\n乙\n丙\n", cx);
    let tail = singleton("src/tail.rs", "尾", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    source.clone(),
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(4)).unwrap(),
                    Vec::new(),
                ),
                ExcerptRange::new(
                    source.clone(),
                    TextRange::new(ByteOffset::new(8), ByteOffset::new(12)).unwrap(),
                    Vec::new(),
                ),
                ExcerptRange::line_range(tail, 0..1, cx),
            ],
            cx,
        );
    });
    let (subscription, before) =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [
                    Edit::delete(TextRange::new(ByteOffset::new(3), ByteOffset::new(4)).unwrap()),
                    Edit::delete(TextRange::new(ByteOffset::new(11), ByteOffset::new(12)).unwrap()),
                ],
                TransactionMetadata::default(),
                cx,
            )
            .expect("跨片段源编辑应成功");
    });
    cx.run_until_parked();
    let after = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(after.text_bytes(), "甲\n丙\n尾".as_bytes());
    let changes = subscription.consume();
    assert_eq!(
        changes.patch().edits().len(),
        2,
        "不可合并未展示的中间源区间"
    );
    assert_projection_patch_replays_snapshot(&before, &after, &changes);
}

#[gpui::test]
fn source_edits_keep_document_tail_free_of_synthetic_newlines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/tail.rs", "甲\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let (subscription, before) =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::delete(
                    TextRange::new(ByteOffset::new(3), ByteOffset::new(4)).unwrap(),
                )],
                TransactionMetadata::default(),
                cx,
            )
            .expect("文末源编辑应成功");
    });
    cx.run_until_parked();
    let after = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(after.text_bytes(), "甲".as_bytes());
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());

    cx.update_entity(&source, |source, cx| source.undo(cx).expect("源撤销应成功"));
    cx.run_until_parked();
    let undone = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(undone.text_bytes(), before.text_bytes());
    assert_projection_patch_replays_snapshot(&after, &undone, &subscription.consume());
}

#[gpui::test]
fn excerpt_topology_changes_publish_output_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(first.clone(), 0..1, cx)], cx);
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 0..1, cx)], cx);
    });

    let changes = subscription.consume();
    assert_eq!(changes.patch().edits().len(), 1);
    assert_eq!(
        changes.patch().edits()[0].old_range(),
        TextRange::new(ByteOffset::new(5), ByteOffset::new(5)).unwrap()
    );
    assert_eq!(
        changes.patch().edits()[0].new_range(),
        TextRange::new(ByteOffset::new(5), ByteOffset::new(12)).unwrap()
    );
}

#[gpui::test]
fn dropping_a_middle_excerpt_publishes_a_single_output_edit(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "a\n", cx);
    let second = singleton("src/second.rs", "b\n", cx);
    let third = singleton("src/third.rs", "c\n", cx);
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
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/second.rs"), cx);
    });

    // 组合拓扑变化必须沿增量 output edit 发布；范围由前后 excerpt 游标推导，不物化组合文本。
    let changes = subscription.consume();
    assert_eq!(changes.patch().edits().len(), 1);
    assert_eq!(
        changes.patch().edits()[0].old_range(),
        TextRange::new(ByteOffset::new(2), ByteOffset::new(4)).unwrap()
    );
    assert_eq!(
        changes.patch().edits()[0].new_range(),
        TextRange::new(ByteOffset::new(2), ByteOffset::new(2)).unwrap()
    );
}

#[gpui::test]
fn composite_char_and_utf16_coordinates_count_synthetic_newlines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "αβ", cx);
    let second = singleton("src/second.rs", "γ\n", cx);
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

    // 组合文本为「αβ\nγ」：excerpt 间的合成换行同时计入 char 与 UTF-16 坐标。
    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(snapshot.len_bytes(), MultiBufferOffset::new(7));
    for (byte, character) in [(0, 0), (4, 2), (5, 3), (7, 4)] {
        assert_eq!(
            snapshot.byte_to_char(ByteOffset::new(byte).into()).unwrap(),
            CharOffset::new(character)
        );
        assert_eq!(
            snapshot.char_to_byte(CharOffset::new(character)).unwrap(),
            MultiBufferOffset::new(byte)
        );
    }
    for (byte, units) in [(0, 0), (4, 2), (5, 3), (7, 4)] {
        assert_eq!(
            snapshot
                .byte_to_utf16_cu(ByteOffset::new(byte).into())
                .unwrap(),
            Utf16Offset::new(units)
        );
        assert_eq!(
            snapshot.utf16_cu_to_byte(Utf16Offset::new(units)).unwrap(),
            MultiBufferOffset::new(byte)
        );
    }
}

#[gpui::test]
fn excerpts_preserve_order_and_map_output_to_source(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let second = singleton("src/b.rs", "alpha\nbeta\n", cx);
    let combined = cx.new(MultiBuffer::empty);

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first,
                    TextRange::new(ByteOffset::new(5), ByteOffset::new(9)).unwrap(),
                    vec![TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap()],
                ),
                ExcerptRange::new(
                    second,
                    TextRange::new(ByteOffset::new(6), ByteOffset::new(11)).unwrap(),
                    vec![TextRange::new(ByteOffset::new(6), ByteOffset::new(10)).unwrap()],
                ),
            ],
            cx,
        );
    });

    let (text, excerpts, first_location, second_location, match_ranges) =
        cx.update_entity(&combined, |buffer, cx| {
            let snapshot = buffer.snapshot(cx);
            assert_output_coordinates(&snapshot);
            let text = String::from_utf8(snapshot.text_bytes()).unwrap();
            let first_offset = ByteOffset::new(text.find("one").unwrap());
            let second_offset = ByteOffset::new(text.find("beta").unwrap());
            (
                text,
                snapshot.excerpts().collect::<Vec<_>>(),
                buffer
                    .location_for_range(
                        TextRange::new(first_offset, ByteOffset::new(first_offset.get() + 3))
                            .unwrap()
                            .into(),
                    )
                    .unwrap(),
                buffer
                    .location_for_range(
                        MultiBufferRange::new(second_offset, second_offset).unwrap(),
                    )
                    .unwrap(),
                buffer.match_ranges().to_vec(),
            )
        });

    assert_eq!(text, "one\n\nbeta\n");
    assert_eq!(excerpts.len(), 2);
    assert_eq!(excerpts[0].display_path(), Path::new("src/a.rs"));
    assert_eq!(excerpts[1].display_path(), Path::new("src/b.rs"));
    assert_eq!(excerpts[0].source_start_line(), 2);
    assert_eq!(excerpts[1].source_start_line(), 2);
    assert_eq!(excerpts[0].output_start_line(), 0);
    assert_eq!(excerpts[1].output_start_line(), 2);
    assert_eq!(
        excerpts[1].output_range().start(),
        MultiBufferOffset::new(5)
    );
    assert_eq!(first_location.path, PathBuf::from("src/a.rs"));
    assert_eq!(
        first_location.source_range,
        TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap()
    );
    assert_eq!(second_location.path, PathBuf::from("src/b.rs"));
    assert_eq!(second_location.source_range.start(), ByteOffset::new(6));
    assert_eq!(match_ranges.len(), 2);
    assert_eq!(match_ranges[0].start().get(), text.find("one").unwrap());
    assert_eq!(match_ranges[1].start().get(), text.find("beta").unwrap());
}

/// 回归：前一个整文件投影以换行结尾时，其末尾空逻辑行不会物化为组合文档行；
/// 后续文件的 hunk 坐标必须来自实际 excerpt 映射，不能按源行数累计后发生偏移。
#[gpui::test]
fn diff_hunk_coordinates_follow_materialized_excerpts_across_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let created = singleton("created.txt", "created\n", cx);
    let modified = singleton("modified.txt", "before\nnew\nafter\n", cx);
    let combined = cx.new(MultiBuffer::empty);

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.inject_diffs(
            Some(vec![
                TestDiff {
                    operations: None,
                    working: created,
                    base_text: None,
                    index_text: None,
                    path: PathBuf::from("created.txt"),
                    display_path: PathBuf::from("created.txt"),
                },
                TestDiff {
                    operations: None,
                    working: modified,
                    base_text: Some(Arc::from("before\nold\nafter\n")),
                    index_text: None,
                    path: PathBuf::from("modified.txt"),
                    display_path: PathBuf::from("modified.txt"),
                },
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).expect("投影应为 UTF-8"),
            "created\n\nbefore\nold\nnew\nafter\n"
        );
        assert_eq!(
            diff_hunk_old_ranges(buffer, cx),
            &[None, Some(3..4)],
            "旧侧范围应落在实际物化的 old 行"
        );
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
            ],
            "新侧范围应落在实际物化的 new 行，不能受前一文件末尾空逻辑行影响"
        );
        assert_eq!(
            diff_hunk_expanded(buffer, cx),
            &[true, true],
            "展开状态必须与物化后的显示 hunk 同序，不能遗漏整文件新增块"
        );
        assert_eq!(
            snapshot.diff_hunks_in_lines(0..1).len(),
            1,
            "实际新增行必须能查询到 hunk"
        );
        assert!(
            snapshot.diff_hunks_in_lines(1..2).is_empty(),
            "文件之间的结构分隔空行不属于前一个文件的 hunk"
        );
        assert_eq!(
            snapshot.diff_hunks_in_lines(3..4)[0].1.hunk.kind,
            DiffHunkKind::Modified,
            "展开的旧侧行仍应找到所属修改 hunk"
        );
        assert!(
            snapshot.resolved_diff_hunks()[0].1.source.range.is_none(),
            "整文件新增块不应伪造源 hunk"
        );
        assert!(
            snapshot.resolved_diff_hunks()[1].1.source.range.is_some(),
            "修改 hunk 应有可重解析的源范围"
        );
    });
}
