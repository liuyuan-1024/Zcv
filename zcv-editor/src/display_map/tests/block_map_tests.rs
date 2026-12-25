//! 块投影层的白盒测试：验证显式换行 patch 推进后，块变换始终只覆盖当前快照。

use std::{
    collections::HashSet,
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer};

use gpui::{AppContext as _, TestAppContext, font, px};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig};

use super::*;
use crate::display_map::DisplayMap;

fn language_buffer(
    path: &str,
    text: &str,
    cx: &mut TestAppContext,
) -> gpui::Entity<LanguageBuffer> {
    cx.new(|cx| {
        LanguageBuffer::new(
            Buffer::from_text(text.to_owned(), BufferConfig::default())
                .expect("测试 Buffer 应能创建"),
            Some(FileHandle::new(
                PathBuf::from(path),
                FileDiskState::Historic,
            )),
            Arc::new(zcv_language::LanguageRegistry::new()),
            cx,
        )
    })
}

/// 按显示顺序收集每个块变换携带的身份。
///
/// 身份是当前块快照中虚拟块的稳定描述，可用于验证块类型和数量。
fn block_placements(snapshot: &BlockSnapshot) -> Vec<Arc<PlacedBlock>> {
    let mut cursor = snapshot.transforms.cursor::<InputToOutput>(());
    cursor.seek(&InputRows(0), Bias::Left);
    let mut placements = Vec::new();
    while let Some(transform) = cursor.item() {
        if let TransformKind::Block(placement) = &transform.kind {
            placements.push(placement.clone());
        }
        cursor.next();
    }
    placements
}

fn assert_current_projection(snapshot: &BlockSnapshot) {
    let fresh = BlockSnapshot::new(
        snapshot.wrap_snapshot.clone(),
        &snapshot.folded_files,
        &snapshot.file_blocks,
        &snapshot.custom_blocks,
    );
    let rows = |snapshot: &BlockSnapshot| {
        let mut cursor = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
        iter::from_fn(|| cursor.next()).collect::<Vec<_>>()
    };
    let actual_blocks = block_placements(snapshot)
        .iter()
        .map(|block| (block.kind, block.file.as_ref().map(|file| file.id)))
        .collect::<Vec<_>>();
    let expected_blocks = block_placements(&fresh)
        .iter()
        .map(|block| (block.kind, block.file.as_ref().map(|file| file.id)))
        .collect::<Vec<_>>();
    assert_eq!(
        actual_blocks, expected_blocks,
        "增量文件块成员与顺序必须等于当前快照"
    );
    let actual = rows(snapshot);
    let expected = rows(&fresh);
    assert_eq!(
        actual.len(),
        expected.len(),
        "增量显示行数量必须与当前快照一致"
    );
    for (index, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
        assert_eq!(actual, expected, "第 {index} 个显示行必须与当前快照一致");
    }
    let buffer = snapshot.wrap_snapshot.buffer_snapshot();
    for row in 0..buffer.line_count() {
        let offset = buffer.line_start_byte(Line::new(row)).unwrap();
        let point = snapshot
            .offset_to_display_point(offset, DisplayBias::Right)
            .unwrap();
        assert_eq!(
            point,
            fresh
                .offset_to_display_point(offset, DisplayBias::Right)
                .unwrap(),
            "源行到显示点的映射必须与当前快照一致"
        );
        assert_eq!(
            snapshot
                .resolve_display_point(point, DisplayBias::Left)
                .unwrap(),
            fresh
                .resolve_display_point(point, DisplayBias::Left)
                .unwrap(),
            "显示点到源位置的映射必须与当前快照一致"
        );
    }
}

#[gpui::test]
fn disjoint_line_deletions_in_one_text_transform_keep_paired_endpoints(cx: &mut TestAppContext) {
    use zcv_text::{ByteOffset, Edit, TextRange, TransactionMetadata};

    let text = (0..4680).map(|row| format!("{row}\n")).collect::<String>();
    let text = text.trim_end_matches('\n');
    let mut buffer = Buffer::from_text(text.to_owned(), BufferConfig::default()).unwrap();
    let changes = buffer.subscribe();
    let display = cx.new(|cx| DisplayMap::new(buffer.snapshot(), cx));
    let newline_offsets = text
        .match_indices('\n')
        .map(|(offset, _)| offset)
        .collect::<Vec<_>>();
    let edits = [newline_offsets[1], newline_offsets[3000]].map(|offset| {
        Edit::delete(TextRange::new(ByteOffset::new(offset), ByteOffset::new(offset + 1)).unwrap())
    });
    buffer.edit(edits, TransactionMetadata::default()).unwrap();
    display.update(cx, |map, cx| {
        map.sync(buffer.snapshot(), changes.consume(), cx)
    });
    let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
    assert_eq!(snapshot.line_count(), 4678, "两处删除换行必须同时生效");
    assert_current_projection(&snapshot.block_snapshot);
}

#[gpui::test]
fn disjoint_line_deletions_before_a_header_keep_exact_input_coverage(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use zcv_text::{ByteOffset, Edit, TextRange, TransactionMetadata};

    let text = (0..4000).map(|row| format!("{row}\n")).collect::<String>();
    let text = text.trim_end_matches('\n');
    let first = language_buffer("src/first.txt", text, cx);
    let last_text = (0..680)
        .map(|row| format!("tail {row}\n"))
        .collect::<String>();
    let last = language_buffer("src/last.txt", last_text.trim_end_matches('\n'), cx);
    let multi = cx.new(MultiBuffer::empty);
    multi.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::line_range(first.clone(), 0..4000, cx)],
            cx,
        );
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(last, 0..680, cx)], cx);
    });
    let (subscription, snapshot) = multi.update(cx, MultiBuffer::subscribe_and_snapshot);
    let display = cx.new(|cx| {
        let mut map = DisplayMap::new(snapshot, cx);
        map.set_multi_buffer(multi.clone(), subscription, cx);
        map
    });
    let before = display.update(cx, |map, cx| map.snapshot(cx));
    assert_eq!(before.wrap_snapshot().line_count(), 4680);
    let last_header = block_placements(&before.block_snapshot)
        .last()
        .unwrap()
        .clone();
    let newline_offsets = text
        .match_indices('\n')
        .map(|(offset, _)| offset)
        .collect::<Vec<_>>();
    first.update(cx, |source, cx| {
        source
            .edit(
                [newline_offsets[1], newline_offsets[3000]].map(|offset| {
                    Edit::delete(
                        TextRange::new(ByteOffset::new(offset), ByteOffset::new(offset + 1))
                            .unwrap(),
                    )
                }),
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let after = display.update(cx, |map, cx| map.snapshot(cx));
    assert_eq!(after.wrap_snapshot().line_count(), 4678);
    assert_current_projection(&after.block_snapshot);
    assert!(
        Arc::ptr_eq(
            &last_header,
            block_placements(&after.block_snapshot).last().unwrap()
        ),
        "未受影响的后缀文件标题必须共享原有身份"
    );
}

#[gpui::test]
fn coalesced_edits_keep_text_folded_blocks_and_async_wraps_consistent(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use zcv_text::{ByteOffset, Edit, TextRange, TransactionMetadata};

    cx.background_executor.set_block_on_ticks(0..=0);
    for soft_wrap in [false, true] {
        for folded in [false, true] {
            for replacements in [
                ["", "", ""],
                ["\n新增\n", "\n新增\n", "\n新增\n"],
                ["", "\n新增\n", ""],
                ["\n新增\n", "", "\n新增\n"],
            ] {
                let text = (0..24)
                    .map(|row| format!("第 {row} 行\t{}\n", "中文 abc ".repeat(8)))
                    .collect::<String>();
                let first = language_buffer("src/a.txt", "before\nunchanged", cx);
                let middle = language_buffer("src/b.txt", &text, cx);
                let last = language_buffer("src/c.txt", "after\nunchanged", cx);
                let middle_path = cx.read_entity(&middle, |source, _| source.file_path().unwrap());
                let multi = cx.new(MultiBuffer::empty);
                multi.update(cx, |buffer, cx| {
                    for (source, lines) in [(first, 0..2), (middle.clone(), 0..24), (last, 0..2)] {
                        buffer.set_excerpts_for_path(
                            vec![ExcerptRange::line_range(source, lines, cx)],
                            cx,
                        );
                    }
                });
                let (subscription, snapshot) =
                    multi.update(cx, MultiBuffer::subscribe_and_snapshot);
                let display = cx.new(|cx| {
                    let mut map = DisplayMap::new(snapshot, cx);
                    map.set_multi_buffer(multi.clone(), subscription, cx);
                    map
                });
                if soft_wrap {
                    display.update(cx, |map, cx| {
                        map.set_wrap_width(
                            Some(px(120.)),
                            font("Helvetica"),
                            px(16.),
                            &cx.text_system().clone(),
                            cx,
                        );
                    });
                    cx.run_until_parked();
                }
                display.update(cx, |map, cx| {
                    map.set_files_folded([middle_path.clone()], folded, cx)
                });
                let before = display.update(cx, |map, cx| map.snapshot(cx));
                let last_header = block_placements(&before.block_snapshot)
                    .last()
                    .unwrap()
                    .clone();
                let newline_offsets = text
                    .match_indices('\n')
                    .map(|(offset, _)| offset)
                    .collect::<Vec<_>>();
                middle.update(cx, |source, cx| {
                    let edits =
                        [1, 9, 17]
                            .into_iter()
                            .zip(replacements)
                            .map(|(row, replacement)| {
                                let offset = newline_offsets[row];
                                Edit::replace(
                                    TextRange::new(
                                        ByteOffset::new(offset),
                                        ByteOffset::new(offset + 1),
                                    )
                                    .unwrap(),
                                    replacement,
                                )
                            });
                    source
                        .edit(edits, TransactionMetadata::default(), cx)
                        .unwrap();
                });
                let intermediate = display.update(cx, |map, cx| map.snapshot(cx));
                assert_current_projection(&intermediate.block_snapshot);
                cx.run_until_parked();
                let settled = display.update(cx, |map, cx| map.snapshot(cx));
                assert_current_projection(&settled.block_snapshot);
                assert!(
                    Arc::ptr_eq(
                        &last_header,
                        block_placements(&settled.block_snapshot).last().unwrap()
                    ),
                    "多段编辑、折叠块与后台换行不得重建未受影响的后缀文件标题；soft_wrap={soft_wrap} folded={folded} replacements={replacements:?}"
                );
                if folded {
                    assert_eq!(
                        before.line_count(),
                        settled.line_count(),
                        "折叠文件内编辑不改变可见行数"
                    );
                    display.update(cx, |map, cx| {
                        map.set_files_folded([middle_path.clone()], false, cx)
                    });
                    let expanded = display.update(cx, |map, cx| map.snapshot(cx));
                    assert_current_projection(&expanded.block_snapshot);
                }
            }
        }
    }
}

#[gpui::test]
fn folding_a_middle_buffer_rebuilds_an_exact_current_block_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = language_buffer("src/a.rs", "a0\na1\n", cx);
    let middle = language_buffer("src/b.rs", "b0\nb1\n", cx);
    let last = language_buffer("src/c.rs", "c0\nc1\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(middle.clone(), 0..1, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(last, 0..1, cx)], cx);
    });
    let (_, snapshot) = cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let display = cx.new(|cx| DisplayMap::new(snapshot, cx));
    let display_snapshot = cx.update_entity(&display, |map, cx| map.snapshot(cx));
    let wrap_snapshot = display_snapshot.wrap_snapshot().clone();
    let unfolded = BlockSnapshot::new(
        wrap_snapshot.clone(),
        &Arc::new(HashSet::new()),
        &Arc::from([]),
        &Arc::from([]),
    );
    let mut folded_files = HashSet::new();
    folded_files.insert(std::path::PathBuf::from("src/b.rs"));
    let folded = unfolded.sync(
        wrap_snapshot.clone(),
        &Arc::new(folded_files),
        &[],
        &Arc::from([]),
        &Arc::from([]),
    );

    assert_eq!(
        folded.transforms.summary().input_rows,
        wrap_snapshot.line_count(),
        "块投影变换的输入行必须精确覆盖换行投影"
    );

    let before = block_placements(&unfolded);
    let after = block_placements(&folded);
    assert_eq!(before.len(), 6, "三个文件各有标题和底部间隙");
    assert_eq!(after.len(), 5, "折叠中间文件后隐藏其底部间隙");
    assert!(
        folded.line_count() < unfolded.line_count(),
        "整文件折叠必须隐藏被折叠文件的文本行"
    );
}

/// 回归：被折叠文件含多个 excerpt 时新旧块数量不同，后缀必须按旧规格下标定位，
/// 否则会与重建区间重叠，使变换输入行多算。
#[gpui::test]
fn folding_a_buffer_with_multiple_excerpts_keeps_input_coverage(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = language_buffer("src/a.rs", "a0\na1\n", cx);
    let middle = language_buffer("src/b.rs", "b0\nb1\nb2\nb3\nb4\n", cx);
    let last = language_buffer("src/c.rs", "c0\nc1\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(middle.clone(), 1..2, cx),
                ExcerptRange::line_range(middle.clone(), 3..4, cx),
            ],
            cx,
        );
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(last, 0..1, cx)], cx);
    });
    let (_, snapshot) = cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let display = cx.new(|cx| DisplayMap::new(snapshot, cx));
    let display_snapshot = cx.update_entity(&display, |map, cx| map.snapshot(cx));
    let wrap_snapshot = display_snapshot.wrap_snapshot().clone();
    let unfolded = BlockSnapshot::new(
        wrap_snapshot.clone(),
        &Arc::new(HashSet::new()),
        &Arc::from([]),
        &Arc::from([]),
    );
    let middle_gaps = |blocks: &BlockSnapshot| {
        let mut rows = blocks.rows(DisplayRow::ZERO, blocks.line_count());
        iter::from_fn(|| rows.next())
            .filter_map(|row| {
                let block = row.block()?;
                if block.source.path() != Path::new("src/b.rs") {
                    return None;
                }
                let gap = block.excerpt_gap(wrap_snapshot.buffer_snapshot())?;
                assert_eq!(row.height(), 1);
                Some(gap.start..gap.end)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(middle_gaps(&unfolded), vec![0..1, 2..3, 4..5]);
    let before = block_placements(&unfolded);
    assert_eq!(
        before.len(),
        8,
        "三个标题、三个底部间隙以及 B 的顶部和中间间隙"
    );

    let mut folded_files = HashSet::new();
    folded_files.insert(std::path::PathBuf::from("src/b.rs"));
    let folded = unfolded.sync(
        wrap_snapshot.clone(),
        &Arc::new(folded_files),
        &[],
        &Arc::from([]),
        &Arc::from([]),
    );

    assert_eq!(
        folded.transforms.summary().input_rows,
        wrap_snapshot.line_count(),
        "折叠含多个 excerpt 的文件后输入行仍必须精确覆盖换行投影"
    );
    let after = block_placements(&folded);
    assert!(middle_gaps(&folded).is_empty());
    assert_eq!(after.len(), 5, "折叠后 B 合并为一个整文件折叠块");
}

#[gpui::test]
fn out_of_range_wrap_row_fails_explicitly(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = language_buffer("src/a.rs", "a0\na1\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(buffer, cx));
    let (_, snapshot) = cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let display = cx.new(|cx| DisplayMap::new(snapshot, cx));
    let display_snapshot = cx.update_entity(&display, |map, cx| map.snapshot(cx));
    let wrap_snapshot = display_snapshot.wrap_snapshot().clone();
    let block = BlockSnapshot::new(
        wrap_snapshot.clone(),
        &Arc::new(HashSet::new()),
        &Arc::from([]),
        &Arc::from([]),
    );

    let out_of_range = wrap_snapshot.line_count();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        block.projected_wrap_row_to_display_row(out_of_range)
    }));
    assert!(
        result.is_err(),
        "越界换行行必须显式失败，而不是静默夹取到末行"
    );
}

/// 回归：组合文档中折叠某个文件后再编辑源文本，块锚点在前缀与后缀之间重定位，
/// 块投影的输入行必须始终精确覆盖换行投影。
#[gpui::test]
fn editing_a_folded_composite_document_keeps_block_input_coverage(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = language_buffer("src/a.rs", "a0\na1\na2\na3\n", cx);
    let middle = language_buffer("src/b.rs", "b0\nb1\nb2\nb3\nb4\n", cx);
    let last = language_buffer("src/c.rs", "c0\nc1\nc2\nc3\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..4, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(middle.clone(), 0..5, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(last.clone(), 0..4, cx)], cx);
    });
    let (subscription, snapshot) =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let display = cx.new(|cx| DisplayMap::new(snapshot, cx));
    display.update(cx, |map, cx| {
        map.set_multi_buffer(combined.clone(), subscription, cx)
    });
    let _ = display.update(cx, |map, cx| map.snapshot(cx));
    let middle_path = cx.read_entity(&middle, |buffer, _| buffer.file_path().unwrap());

    display.update(cx, |map, cx| {
        map.set_files_folded([middle_path.clone()], true, cx)
    });
    let _ = display.update(cx, |map, cx| map.snapshot(cx));

    for text in ["b0\nb1\nb2\nb3\nb4\nbX\n", "b0\nb2\n", "b0\nb1\nb2\nb3\n"] {
        cx.update_entity(&middle, |buffer, cx| {
            buffer
                .replace_text(text.to_owned(), cx)
                .expect("外部更新应成功");
        });
        cx.run_until_parked();
        let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
        assert_eq!(
            snapshot.block_snapshot.transforms.summary().input_rows,
            snapshot.wrap_snapshot().line_count(),
            "折叠后编辑必须保持块投影输入覆盖"
        );
    }

    display.update(cx, |map, cx| {
        map.set_files_folded([middle_path.clone()], false, cx)
    });
    let _ = display.update(cx, |map, cx| map.snapshot(cx));

    cx.update_entity(&last, |buffer, cx| {
        buffer
            .replace_text("c0\nc1\nc2\nc3\nc4\n".to_owned(), cx)
            .expect("外部更新应成功");
    });
    cx.run_until_parked();
    let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
    assert_eq!(
        snapshot.block_snapshot.transforms.summary().input_rows,
        snapshot.wrap_snapshot().line_count(),
        "展开后编辑后续文件必须保持块投影输入覆盖"
    );
}

#[gpui::test]
fn block_patch_preserves_unaffected_headers_after_edit_and_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use zcv_text::{ByteOffset, Edit, TransactionMetadata};
    let first = language_buffer("src/a.rs", "a0\na1\n", cx);
    let middle = language_buffer("src/b.rs", "b0\nb1\n", cx);
    let last = language_buffer("src/c.rs", "c0\nc1\n", cx);
    let multi = cx.new(MultiBuffer::empty);
    multi.update(cx, |buffer, cx| {
        for source in [first, middle.clone(), last] {
            buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..2, cx)], cx);
        }
    });
    let (subscription, snapshot) = multi.update(cx, MultiBuffer::subscribe_and_snapshot);
    let display = cx.new(|cx| {
        let mut map = DisplayMap::new(snapshot, cx);
        map.set_multi_buffer(multi.clone(), subscription, cx);
        map
    });
    let before = display.update(cx, |map, cx| map.snapshot(cx));
    let last_header = block_placements(&before.block_snapshot)
        .last()
        .unwrap()
        .clone();
    middle.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(1), "\ninserted\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap()
    });
    cx.run_until_parked();
    let edited = display.update(cx, |map, cx| map.snapshot(cx));
    let edited_header = block_placements(&edited.block_snapshot)
        .last()
        .unwrap()
        .clone();
    assert!(
        Arc::ptr_eq(&last_header, &edited_header),
        "局部源编辑必须保留未变化的后缀块"
    );
    multi.update(cx, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/a.rs"), cx)
    });
    let removed = display.update(cx, |map, cx| map.snapshot(cx));
    let removed_header = block_placements(&removed.block_snapshot)
        .last()
        .unwrap()
        .clone();
    assert!(
        Arc::ptr_eq(&last_header, &removed_header),
        "删除前面的文件不得重建后缀块身份"
    );
    assert_eq!(
        removed
            .block_snapshot
            .excerpt_for_placement(&removed_header)
            .unwrap()
            .path(),
        std::path::Path::new("src/c.rs"),
        "稳定块 Anchor 必须解析到原来的文件"
    );
    let fresh = BlockSnapshot::new(
        removed.wrap_snapshot().clone(),
        &Arc::new(HashSet::new()),
        &Arc::from([]),
        &Arc::from([]),
    );
    let rows = |snapshot: &BlockSnapshot| {
        let mut cursor = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
        iter::from_fn(|| cursor.next()).collect::<Vec<_>>()
    };
    assert_eq!(
        rows(&removed.block_snapshot),
        rows(&fresh),
        "增量投影必须与当前快照的完整构造相同"
    );
}

#[gpui::test]
fn block_patches_cover_disjoint_edits_wraps_and_window_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use zcv_text::{ByteOffset, Edit, TransactionMetadata};
    let sources: Vec<_> = (0..4)
        .map(|file| {
            language_buffer(
                &format!("src/{file}.rs"),
                &(0..40)
                    .map(|row| format!("{file}:{row}\t{}\n", "中文 abc ".repeat(8)))
                    .collect::<String>(),
                cx,
            )
        })
        .collect();
    let multi = cx.new(MultiBuffer::empty);
    multi.update(cx, |buffer, cx| {
        for source in &sources {
            buffer.set_excerpts_for_path(
                vec![
                    ExcerptRange::line_range(source.clone(), 0..10, cx),
                    ExcerptRange::line_range(source.clone(), 28..35, cx),
                ],
                cx,
            );
        }
    });
    let (subscription, snapshot) = multi.update(cx, MultiBuffer::subscribe_and_snapshot);
    let display = cx.new(|cx| {
        let mut map = DisplayMap::new(snapshot, cx);
        map.set_multi_buffer(multi.clone(), subscription, cx);
        map
    });
    cx.background_executor.set_block_on_ticks(0..=0);
    display.update(cx, |map, cx| {
        map.set_wrap_width(
            Some(px(120.)),
            font("Helvetica"),
            px(16.),
            &cx.text_system().clone(),
            cx,
        );
    });
    let check = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
        let current = &snapshot.block_snapshot;
        let fresh = BlockSnapshot::new(
            snapshot.wrap_snapshot().clone(),
            &current.folded_files,
            &current.file_blocks,
            &current.custom_blocks,
        );
        let rows = |snapshot: &BlockSnapshot| {
            let mut cursor = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
            iter::from_fn(|| cursor.next()).collect::<Vec<_>>()
        };
        assert_eq!(
            rows(current),
            rows(&fresh),
            "显示行和块来源必须与当前窗口一致"
        );
        assert_eq!(
            current.transforms.summary().input_rows,
            snapshot.wrap_snapshot().line_count()
        );
    };
    check(cx);
    for source in [&sources[0], &sources[2]] {
        source.update(cx, |source, cx| {
            source
                .edit(
                    [Edit::insert(ByteOffset::new(3), "\n插入的长行 abc def ghi\n").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
        });
    }
    check(cx);
    let folded = [
        cx.read_entity(&sources[0], |source, _| source.file_path().unwrap()),
        cx.read_entity(&sources[2], |source, _| source.file_path().unwrap()),
    ];
    display.update(cx, |map, cx| map.set_files_folded(folded.clone(), true, cx));
    check(cx);
    for source in [&sources[2], &sources[3]] {
        source.update(cx, |source, cx| {
            source
                .edit(
                    [Edit::insert(ByteOffset::new(1), "\n再次插入\n").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
        });
    }
    check(cx);
    multi.update(cx, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/0.rs"), cx);
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::line_range(sources[1].clone(), 3..12, cx)],
            cx,
        );
    });
    check(cx);
    multi.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::line_range(sources[0].clone(), 0..8, cx)],
            cx,
        );
    });
    check(cx);
    display.update(cx, |map, cx| map.set_files_folded(folded, false, cx));
    check(cx);
}

#[gpui::test]
fn file_block_edits_share_incremental_projection_with_text_edits(cx: &mut TestAppContext) {
    use crate::file_blocks::FileBlockProperties;
    use zcv_text::{ByteOffset, Edit, TransactionMetadata};
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = language_buffer("a.txt", "one\ntwo\nthree\n", cx);
    let last = language_buffer("z.txt", "last\n", cx);
    let multi = cx.new(MultiBuffer::empty_tree_ordered);
    multi.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first.clone(), 0..3, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(last, 0..1, cx)], cx);
    });
    let (subscription, snapshot) = multi.update(cx, MultiBuffer::subscribe_and_snapshot);
    let next = snapshot
        .excerpts()
        .find(|excerpt| excerpt.path() == Path::new("z.txt"))
        .unwrap()
        .output_range()
        .start();
    let anchor = snapshot.anchor_at(next, zcv_text::Affinity::Before);
    let display = cx.new(|cx| {
        let mut map = DisplayMap::new(snapshot, cx);
        map.set_multi_buffer(multi.clone(), subscription, cx);
        map
    });
    let file = |id, anchor, body_rows| FileBlock {
        id: FileBlockId(id),
        properties: FileBlockProperties {
            path: format!("block-{id}.bin").into(),
            display_path: format!("block-{id}.bin").into(),
            anchor,
            body_rows,
            header: true,
            page: zcv_workspace::DefaultPage::message("默认文件内容"),
        },
    };
    for blocks in [
        vec![
            file(1, MultiBufferAnchor::Min, 3),
            file(2, anchor, 4),
            file(3, anchor, 5),
            file(4, MultiBufferAnchor::Max, 4),
        ],
        vec![
            file(1, MultiBufferAnchor::Min, 3),
            file(3, anchor, 5),
            file(2, anchor, 4),
            file(4, MultiBufferAnchor::Max, 4),
        ],
        vec![file(3, anchor, 8), file(4, MultiBufferAnchor::Max, 4)],
        Vec::new(),
    ] {
        display.update(cx, |map, cx| {
            map.set_file_blocks(blocks.into(), cx);
        });
        let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
        assert_current_projection(&snapshot.block_snapshot);
        first.update(cx, |source, cx| {
            source
                .edit(
                    [Edit::insert(ByteOffset::ZERO, "new\n").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
        });
        let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
        assert_current_projection(&snapshot.block_snapshot);
    }
}

#[gpui::test]
fn custom_blocks_support_above_below_priority_resize_and_file_folding(cx: &mut TestAppContext) {
    use crate::custom_blocks::{BlockPlacement, BlockStyle, CustomBlockProperties};
    use gpui::{Empty, IntoElement};
    use std::collections::{HashMap, HashSet};

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = language_buffer("a.txt", "line0\nline1\nline2\n", cx);
    let multi = cx.new(MultiBuffer::empty_tree_ordered);
    multi.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..3, cx)], cx);
    });
    let (subscription, snapshot) = multi.update(cx, MultiBuffer::subscribe_and_snapshot);
    let line1_start = snapshot.line_start_byte(Line::new(1)).unwrap();
    let line1_anchor = snapshot.anchor_at(line1_start, zcv_text::Affinity::Before);
    let display = cx.new(|cx| {
        let mut map = DisplayMap::new(snapshot, cx);
        map.set_multi_buffer(multi.clone(), subscription, cx);
        map
    });

    let make_block = |placement, priority, height| CustomBlockProperties {
        anchor: line1_anchor,
        placement,
        priority,
        height,
        style: BlockStyle::AlignedToText,
        file_path: Some(PathBuf::from("a.txt")),
        render: Arc::new(|_, _, _| Empty.into_any_element()),
    };
    let ids = display.update(cx, |map, cx| {
        map.replace_blocks(
            &HashSet::new(),
            vec![
                make_block(BlockPlacement::Above, 2, Some(1)),
                make_block(BlockPlacement::Above, 1, Some(1)),
                make_block(BlockPlacement::Below, 1, None),
            ],
            cx,
        )
    });
    let (above_late, above_first, below_auto) = (ids[0], ids[1], ids[2]);

    let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
    assert_current_projection(&snapshot.block_snapshot);
    assert_eq!(
        snapshot.custom_block_info(above_first),
        Some((DisplayRow::new(3), 1, true))
    );
    assert_eq!(
        snapshot.custom_block_info(above_late),
        Some((DisplayRow::new(4), 1, true))
    );
    assert_eq!(
        snapshot.custom_block_info(below_auto),
        Some((DisplayRow::new(6), 1, false))
    );
    // MultiBuffer 含 2 行 BufferHeader + 3 行正文 + 末尾空行 = 6 行，叠加 3 个 1 行自定义块共 9 行。
    assert_eq!(snapshot.line_count(), 9);

    let changed = display.update(cx, |map, cx| {
        map.resize_blocks(HashMap::from([(below_auto, 3)]), cx)
    });
    assert!(changed);
    let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
    assert_current_projection(&snapshot.block_snapshot);
    assert_eq!(
        snapshot.custom_block_info(below_auto),
        Some((DisplayRow::new(6), 3, true))
    );
    assert_eq!(snapshot.line_count(), 11);

    // 关联文件折叠时自定义块随之隐藏，展开后恢复原高度与位置。
    display.update(cx, |map, cx| {
        map.set_files_folded([PathBuf::from("a.txt")], true, cx);
    });
    let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
    assert_current_projection(&snapshot.block_snapshot);
    assert_eq!(snapshot.custom_block_info(below_auto), None);

    display.update(cx, |map, cx| {
        map.set_files_folded([PathBuf::from("a.txt")], false, cx);
    });
    let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
    assert_current_projection(&snapshot.block_snapshot);
    assert_eq!(
        snapshot.custom_block_info(below_auto),
        Some((DisplayRow::new(6), 3, true))
    );

    display.update(cx, |map, cx| {
        map.replace_blocks(
            &HashSet::from([above_first, above_late, below_auto]),
            Vec::new(),
            cx,
        );
    });
    let snapshot = display.update(cx, |map, cx| map.snapshot(cx));
    assert_current_projection(&snapshot.block_snapshot);
    assert_eq!(snapshot.line_count(), 6);
}
