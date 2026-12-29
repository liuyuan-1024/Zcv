//! 块投影层的白盒测试：验证显式换行 patch 推进后，块变换始终只覆盖当前快照。

use std::{
    collections::{HashMap, HashSet},
    iter,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, Empty, Entity, IntoElement, TestAppContext, font, px};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Edit, TextRange, TransactionMetadata};

use super::*;
use crate::display_map::{DisplayMap, DisplaySnapshot};

fn line_range(range: Range<usize>) -> Vec<Range<usize>> {
    iter::once(range).collect()
}

fn language_buffer(path: &str, text: &str, cx: &mut TestAppContext) -> Entity<LanguageBuffer> {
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

fn setup_multi(
    cx: &mut TestAppContext,
    files: &[(&str, &str, &[Range<usize>])],
    tree_ordered: bool,
) -> (
    Entity<MultiBuffer>,
    Entity<DisplayMap>,
    Vec<Entity<LanguageBuffer>>,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let sources: Vec<_> = files
        .iter()
        .map(|(path, text, _)| language_buffer(path, text, cx))
        .collect();
    let multi = if tree_ordered {
        cx.new(MultiBuffer::empty_tree_ordered)
    } else {
        cx.new(MultiBuffer::empty)
    };
    multi.update(cx, |buffer, cx| {
        for (source, (_, _, ranges)) in sources.iter().zip(files) {
            let excerpts = ranges
                .iter()
                .map(|range| ExcerptRange::line_range(source.clone(), range.clone(), cx))
                .collect();
            buffer.set_excerpts_for_path(excerpts, cx);
        }
    });
    let (subscription, snapshot) = multi.update(cx, MultiBuffer::subscribe_and_snapshot);
    let display = cx.new(|cx| {
        let mut map = DisplayMap::new(snapshot, cx);
        map.set_multi_buffer(multi.clone(), subscription, cx);
        map
    });
    (multi, display, sources)
}

fn snap(display: &Entity<DisplayMap>, cx: &mut TestAppContext) -> DisplaySnapshot {
    display.update(cx, |map, cx| map.snapshot(cx))
}

fn set_wrap(display: &Entity<DisplayMap>, width: f32, cx: &mut TestAppContext) {
    display.update(cx, |map, cx| {
        map.set_wrap_width(
            Some(px(width)),
            font("Helvetica"),
            px(16.),
            &cx.text_system().clone(),
            cx,
        );
    });
}

fn set_folded(
    display: &Entity<DisplayMap>,
    paths: impl IntoIterator<Item = PathBuf>,
    folded: bool,
    cx: &mut TestAppContext,
) {
    display.update(cx, |map, cx| map.set_files_folded(paths, folded, cx));
}

fn edit_source(
    source: &Entity<LanguageBuffer>,
    edits: impl IntoIterator<Item = Edit>,
    cx: &mut TestAppContext,
) {
    source.update(cx, |source, cx| {
        source
            .edit(edits, TransactionMetadata::default(), cx)
            .unwrap();
    });
}

fn newline_offsets(text: &str) -> Vec<usize> {
    text.match_indices('\n').map(|(offset, _)| offset).collect()
}

fn delete_byte(offset: usize) -> Edit {
    Edit::delete(TextRange::new(ByteOffset::new(offset), ByteOffset::new(offset + 1)).unwrap())
}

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

fn last_block(snapshot: &DisplaySnapshot) -> Arc<PlacedBlock> {
    block_placements(&snapshot.block_snapshot)
        .last()
        .unwrap()
        .clone()
}

fn collect_rows(snapshot: &BlockSnapshot) -> Vec<BlockRow> {
    let mut cursor = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
    iter::from_fn(|| cursor.next()).collect()
}

fn assert_current_projection(snapshot: &BlockSnapshot) {
    let fresh = BlockSnapshot::new(
        snapshot.wrap_snapshot.clone(),
        &snapshot.folded_files,
        &snapshot.file_blocks,
        &snapshot.custom_blocks,
    );
    let ids = |s: &BlockSnapshot| {
        block_placements(s)
            .iter()
            .map(|b| (b.kind, b.file.as_ref().map(|f| f.id)))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(snapshot),
        ids(&fresh),
        "增量文件块成员与顺序必须等于当前快照"
    );
    let actual = collect_rows(snapshot);
    let expected = collect_rows(&fresh);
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
fn disjoint_line_deletions_keep_paired_endpoints_and_input_coverage(cx: &mut TestAppContext) {
    // 单 buffer 文本变换内的多处不相邻换行删除。
    let text = (0..4680).map(|row| format!("{row}\n")).collect::<String>();
    let text = text.trim_end_matches('\n');
    let mut buffer = Buffer::from_text(text.to_owned(), BufferConfig::default()).unwrap();
    let changes = buffer.subscribe();
    let display = cx.new(|cx| DisplayMap::new(buffer.snapshot(), cx));
    let nl = newline_offsets(text);
    buffer
        .edit(
            [delete_byte(nl[1]), delete_byte(nl[3000])],
            TransactionMetadata::default(),
        )
        .unwrap();
    display.update(cx, |map, cx| {
        map.sync(buffer.snapshot(), changes.consume(), cx)
    });
    let snapshot = snap(&display, cx);
    assert_eq!(snapshot.line_count(), 4678, "两处删除换行必须同时生效");
    assert_current_projection(&snapshot.block_snapshot);

    // 组合文档文件标题前的多处换行删除：保持输入覆盖且不重建后缀标题。
    let first_text = (0..4000).map(|row| format!("{row}\n")).collect::<String>();
    let first_text = first_text.trim_end_matches('\n');
    let last_text = (0..680)
        .map(|row| format!("tail {row}\n"))
        .collect::<String>();
    let (_, display, sources) = setup_multi(
        cx,
        &[
            ("src/first.txt", first_text, &line_range(0..4000)),
            (
                "src/last.txt",
                last_text.trim_end_matches('\n'),
                &line_range(0..680),
            ),
        ],
        false,
    );
    let before = snap(&display, cx);
    assert_eq!(before.wrap_snapshot().line_count(), 4680);
    let last_header = last_block(&before);
    let nl = newline_offsets(first_text);
    edit_source(&sources[0], [delete_byte(nl[1]), delete_byte(nl[3000])], cx);
    let after = snap(&display, cx);
    assert_eq!(after.wrap_snapshot().line_count(), 4678);
    assert_current_projection(&after.block_snapshot);
    assert!(
        Arc::ptr_eq(&last_header, &last_block(&after)),
        "未受影响的后缀文件标题必须共享原有身份"
    );
}

#[gpui::test]
fn coalesced_edits_keep_text_folded_blocks_and_async_wraps_consistent(cx: &mut TestAppContext) {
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
                let (_, display, sources) = setup_multi(
                    cx,
                    &[
                        ("src/a.txt", "before\nunchanged", &line_range(0..2)),
                        ("src/b.txt", &text, &line_range(0..24)),
                        ("src/c.txt", "after\nunchanged", &line_range(0..2)),
                    ],
                    false,
                );
                let middle_path =
                    cx.read_entity(&sources[1], |source, _| source.file_path().unwrap());
                if soft_wrap {
                    set_wrap(&display, 120., cx);
                    cx.run_until_parked();
                }
                set_folded(&display, [middle_path.clone()], folded, cx);
                let before = snap(&display, cx);
                let last_header = last_block(&before);
                let nl = newline_offsets(&text);
                let edits = [1, 9, 17].into_iter().zip(replacements).map(|(row, rep)| {
                    let offset = nl[row];
                    Edit::replace(
                        TextRange::new(ByteOffset::new(offset), ByteOffset::new(offset + 1))
                            .unwrap(),
                        rep,
                    )
                });
                edit_source(&sources[1], edits, cx);
                assert_current_projection(&snap(&display, cx).block_snapshot);
                cx.run_until_parked();
                let settled = snap(&display, cx);
                assert_current_projection(&settled.block_snapshot);
                assert!(
                    Arc::ptr_eq(&last_header, &last_block(&settled)),
                    "多段编辑、折叠块与后台换行不得重建未受影响的后缀文件标题；soft_wrap={soft_wrap} folded={folded} replacements={replacements:?}"
                );
                if folded {
                    assert_eq!(
                        before.line_count(),
                        settled.line_count(),
                        "折叠文件内编辑不改变可见行数"
                    );
                    set_folded(&display, [middle_path], false, cx);
                    assert_current_projection(&snap(&display, cx).block_snapshot);
                }
            }
        }
    }
}

#[gpui::test]
fn folding_buffers_rebuilds_exact_block_projection(cx: &mut TestAppContext) {
    // 1. 单 excerpt 中间文件折叠。
    let (_, display, _) = setup_multi(
        cx,
        &[
            ("src/a.rs", "a0\na1\n", &line_range(0..1)),
            ("src/b.rs", "b0\nb1\n", &line_range(0..1)),
            ("src/c.rs", "c0\nc1\n", &line_range(0..1)),
        ],
        false,
    );
    let wrap = snap(&display, cx).wrap_snapshot().clone();
    let unfolded = BlockSnapshot::new(
        wrap.clone(),
        &Arc::new(HashSet::new()),
        &Arc::from([]),
        &Arc::from([]),
    );
    let folded_set = Arc::new(HashSet::from([PathBuf::from("src/b.rs")]));
    let folded = unfolded.sync(
        wrap.clone(),
        &folded_set,
        &[],
        &Arc::from([]),
        &Arc::from([]),
    );
    assert_eq!(
        folded.transforms.summary().input_rows,
        wrap.line_count(),
        "块投影变换的输入行必须精确覆盖换行投影"
    );
    assert_eq!(block_placements(&unfolded).len(), 6);
    assert_eq!(block_placements(&folded).len(), 5);
    assert!(
        folded.line_count() < unfolded.line_count(),
        "整文件折叠必须隐藏被折叠文件的文本行"
    );

    // 2. 回归：被折叠文件含多个 excerpt 时后缀必须按旧规格下标定位，避免输入行多算。
    let (_, display, _) = setup_multi(
        cx,
        &[
            ("src/a.rs", "a0\na1\n", &line_range(0..1)),
            ("src/b.rs", "b0\nb1\nb2\nb3\nb4\n", &[1..2, 3..4]),
            ("src/c.rs", "c0\nc1\n", &line_range(0..1)),
        ],
        false,
    );
    let wrap = snap(&display, cx).wrap_snapshot().clone();
    let unfolded = BlockSnapshot::new(
        wrap.clone(),
        &Arc::new(HashSet::new()),
        &Arc::from([]),
        &Arc::from([]),
    );
    let middle_gaps = |blocks: &BlockSnapshot| {
        collect_rows(blocks)
            .into_iter()
            .filter_map(|row| {
                let block = row.block()?;
                if block.source.path() != Path::new("src/b.rs") {
                    return None;
                }
                let gap = block.excerpt_gap(wrap.buffer_snapshot())?;
                assert_eq!(row.height(), 1);
                Some(gap.start..gap.end)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(middle_gaps(&unfolded), vec![0..1, 2..3, 4..5]);
    assert_eq!(
        block_placements(&unfolded).len(),
        8,
        "三个标题、三个底部间隙以及 B 的顶部和中间间隙"
    );
    let folded = unfolded.sync(
        wrap.clone(),
        &folded_set,
        &[],
        &Arc::from([]),
        &Arc::from([]),
    );
    assert_eq!(
        folded.transforms.summary().input_rows,
        wrap.line_count(),
        "折叠含多个 excerpt 的文件后输入行仍必须精确覆盖换行投影"
    );
    assert!(middle_gaps(&folded).is_empty());
    assert_eq!(
        block_placements(&folded).len(),
        5,
        "折叠后 B 合并为一个整文件折叠块"
    );
}

#[gpui::test]
fn out_of_range_wrap_row_fails_explicitly(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = language_buffer("src/a.rs", "a0\na1\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(buffer, cx));
    let (_, snapshot) = combined.update(cx, MultiBuffer::subscribe_and_snapshot);
    let display = cx.new(|cx| DisplayMap::new(snapshot, cx));
    let wrap = snap(&display, cx).wrap_snapshot().clone();
    let block = BlockSnapshot::new(
        wrap.clone(),
        &Arc::new(HashSet::new()),
        &Arc::from([]),
        &Arc::from([]),
    );
    let out_of_range = wrap.line_count();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        block.projected_wrap_row_to_display_row(out_of_range)
    }));
    assert!(
        result.is_err(),
        "越界换行行必须显式失败，而不是静默夹取到末行"
    );
}

/// 回归：组合文档中折叠某个文件后再编辑源文本，块投影的输入行必须始终精确覆盖换行投影。
#[gpui::test]
fn editing_a_folded_composite_document_keeps_block_input_coverage(cx: &mut TestAppContext) {
    let (_, display, sources) = setup_multi(
        cx,
        &[
            ("src/a.rs", "a0\na1\na2\na3\n", &line_range(0..4)),
            ("src/b.rs", "b0\nb1\nb2\nb3\nb4\n", &line_range(0..5)),
            ("src/c.rs", "c0\nc1\nc2\nc3\n", &line_range(0..4)),
        ],
        false,
    );
    let _ = snap(&display, cx);
    let middle_path = cx.read_entity(&sources[1], |b, _| b.file_path().unwrap());

    set_folded(&display, [middle_path.clone()], true, cx);
    let _ = snap(&display, cx);

    for text in ["b0\nb1\nb2\nb3\nb4\nbX\n", "b0\nb2\n", "b0\nb1\nb2\nb3\n"] {
        sources[1].update(cx, |buffer, cx| {
            buffer
                .replace_text(text.to_owned(), cx)
                .expect("外部更新应成功");
        });
        cx.run_until_parked();
        let snapshot = snap(&display, cx);
        assert_eq!(
            snapshot.block_snapshot.transforms.summary().input_rows,
            snapshot.wrap_snapshot().line_count(),
            "折叠后编辑必须保持块投影输入覆盖"
        );
    }

    set_folded(&display, [middle_path], false, cx);
    let _ = snap(&display, cx);

    sources[2].update(cx, |buffer, cx| {
        buffer
            .replace_text("c0\nc1\nc2\nc3\nc4\n".to_owned(), cx)
            .expect("外部更新应成功");
    });
    cx.run_until_parked();
    let snapshot = snap(&display, cx);
    assert_eq!(
        snapshot.block_snapshot.transforms.summary().input_rows,
        snapshot.wrap_snapshot().line_count(),
        "展开后编辑后续文件必须保持块投影输入覆盖"
    );
}

#[gpui::test]
fn block_patch_preserves_unaffected_headers_after_edit_and_removal(cx: &mut TestAppContext) {
    let (multi, display, sources) = setup_multi(
        cx,
        &[
            ("src/a.rs", "a0\na1\n", &line_range(0..2)),
            ("src/b.rs", "b0\nb1\n", &line_range(0..2)),
            ("src/c.rs", "c0\nc1\n", &line_range(0..2)),
        ],
        false,
    );
    let last_header = last_block(&snap(&display, cx));
    edit_source(
        &sources[1],
        [Edit::insert(ByteOffset::new(1), "\ninserted\n").unwrap()],
        cx,
    );
    cx.run_until_parked();
    let edited_header = last_block(&snap(&display, cx));
    assert!(
        Arc::ptr_eq(&last_header, &edited_header),
        "局部源编辑必须保留未变化的后缀块"
    );
    multi.update(cx, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/a.rs"), cx)
    });
    let removed = snap(&display, cx);
    let removed_header = last_block(&removed);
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
        Path::new("src/c.rs"),
        "稳定块 Anchor 必须解析到原来的文件"
    );
    assert_current_projection(&removed.block_snapshot);
}

#[gpui::test]
fn block_patches_cover_disjoint_edits_wraps_and_window_changes(cx: &mut TestAppContext) {
    let texts: Vec<String> = (0..4)
        .map(|file| {
            (0..40)
                .map(|row| format!("{file}:{row}\t{}\n", "中文 abc ".repeat(8)))
                .collect()
        })
        .collect();
    let names: Vec<String> = (0..4).map(|f| format!("src/{f}.rs")).collect();
    let ranges = [0..10, 28..35];
    let files: Vec<_> = names
        .iter()
        .zip(&texts)
        .map(|(n, t)| (n.as_str(), t.as_str(), ranges.as_slice()))
        .collect();
    let (multi, display, sources) = setup_multi(cx, &files, false);
    cx.background_executor.set_block_on_ticks(0..=0);
    set_wrap(&display, 120., cx);
    let check = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        let snapshot = snap(&display, cx);
        assert_current_projection(&snapshot.block_snapshot);
        assert_eq!(
            snapshot.block_snapshot.transforms.summary().input_rows,
            snapshot.wrap_snapshot().line_count()
        );
    };
    check(cx);
    for source in [&sources[0], &sources[2]] {
        edit_source(
            source,
            [Edit::insert(ByteOffset::new(3), "\n插入的长行 abc def ghi\n").unwrap()],
            cx,
        );
    }
    check(cx);
    let folded = [
        cx.read_entity(&sources[0], |s, _| s.file_path().unwrap()),
        cx.read_entity(&sources[2], |s, _| s.file_path().unwrap()),
    ];
    set_folded(&display, folded.clone(), true, cx);
    check(cx);
    for source in [&sources[2], &sources[3]] {
        edit_source(
            source,
            [Edit::insert(ByteOffset::new(1), "\n再次插入\n").unwrap()],
            cx,
        );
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
    set_folded(&display, folded, false, cx);
    check(cx);
}

#[gpui::test]
fn file_block_edits_share_incremental_projection_with_text_edits(cx: &mut TestAppContext) {
    use crate::file_blocks::FileBlockProperties;

    let (_, display, sources) = setup_multi(
        cx,
        &[
            ("a.txt", "one\ntwo\nthree\n", &line_range(0..3)),
            ("z.txt", "last\n", &line_range(0..1)),
        ],
        true,
    );
    let snapshot = snap(&display, cx);
    let next = snapshot
        .buffer_snapshot()
        .excerpts()
        .find(|excerpt| excerpt.path() == Path::new("z.txt"))
        .unwrap()
        .output_range()
        .start();
    let anchor = snapshot
        .buffer_snapshot()
        .anchor_at(next, zcv_text::Affinity::Before);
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
        display.update(cx, |map, cx| map.set_file_blocks(blocks.into(), cx));
        assert_current_projection(&snap(&display, cx).block_snapshot);
        edit_source(
            &sources[0],
            [Edit::insert(ByteOffset::ZERO, "new\n").unwrap()],
            cx,
        );
        assert_current_projection(&snap(&display, cx).block_snapshot);
    }
}

#[gpui::test]
fn custom_blocks_support_above_below_priority_resize_and_file_folding(cx: &mut TestAppContext) {
    use crate::custom_blocks::{BlockPlacement, BlockStyle, CustomBlockProperties};

    let (_, display, _) = setup_multi(
        cx,
        &[("a.txt", "line0\nline1\nline2\n", &line_range(0..3))],
        true,
    );
    let init = snap(&display, cx);
    let line1_start = init
        .buffer_snapshot()
        .line_start_byte(Line::new(1))
        .unwrap();
    let line1_anchor = init
        .buffer_snapshot()
        .anchor_at(line1_start, zcv_text::Affinity::Before);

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

    let snapshot = snap(&display, cx);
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
    // MultiBuffer 含 2 行 BufferHeader + 3 行正文 = 5 行，叠加 3 个 1 行自定义块共 8 行。
    assert_eq!(snapshot.line_count(), 8);

    assert!(display.update(cx, |map, cx| {
        map.resize_blocks(HashMap::from([(below_auto, 3)]), cx)
    }));
    let snapshot = snap(&display, cx);
    assert_current_projection(&snapshot.block_snapshot);
    assert_eq!(
        snapshot.custom_block_info(below_auto),
        Some((DisplayRow::new(6), 3, true))
    );
    assert_eq!(snapshot.line_count(), 10);

    // 关联文件折叠时自定义块随之隐藏，展开后恢复原高度与位置。
    set_folded(&display, [PathBuf::from("a.txt")], true, cx);
    let snapshot = snap(&display, cx);
    assert_current_projection(&snapshot.block_snapshot);
    assert_eq!(snapshot.custom_block_info(below_auto), None);

    set_folded(&display, [PathBuf::from("a.txt")], false, cx);
    let snapshot = snap(&display, cx);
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
    let snapshot = snap(&display, cx);
    assert_current_projection(&snapshot.block_snapshot);
    assert_eq!(snapshot.line_count(), 5);
}
