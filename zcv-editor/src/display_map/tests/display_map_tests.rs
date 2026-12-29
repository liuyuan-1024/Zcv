use std::{
    iter,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext, Pixels, TestAppContext, TextRun, font, px};
use zcv_buffer_diff::{BufferDiff, BufferDiffInput};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{DiffExcerptRanges, DiffFile, ExcerptRange, MultiBuffer, MultiBufferOffset};
use zcv_settings::{SettingsStore, TabConfig, UserSettings};
use zcv_text::{Affinity, Buffer, BufferConfig, Edit, Line, TextRange, TransactionMetadata};

use super::{
    test_support::{TextBlockSource, WrapRowKind, projected_line_text},
    *,
};
use crate::test_support::test_registry;

fn display_snapshot(cx: &mut TestAppContext, map: &Entity<DisplayMap>) -> DisplaySnapshot {
    cx.update_entity(map, |map, cx| map.snapshot(cx))
}

fn sync(
    cx: &mut TestAppContext,
    map: &Entity<DisplayMap>,
    snapshot: impl Into<MultiBufferSnapshot>,
    batch: TextChangeBatch,
) {
    cx.update_entity(map, |map, cx| map.sync(snapshot, batch, cx));
}

fn fold_range(
    cx: &mut TestAppContext,
    map: &Entity<DisplayMap>,
    start: usize,
    end: usize,
) -> DisplayMapResult<()> {
    cx.update_entity(map, |map, cx| {
        let range = {
            let display = map.snapshot(cx);
            let snapshot = display.buffer_snapshot();
            snapshot.anchor_at(MultiBufferOffset::new(start), Affinity::Before)
                ..snapshot.anchor_at(MultiBufferOffset::new(end), Affinity::After)
        };
        map.fold_range(range, FoldPlaceholder::default(), cx)
    })
}

fn text_map(text: &str, cx: &mut TestAppContext) -> Entity<DisplayMap> {
    let buffer = Buffer::from_text(text.to_owned(), BufferConfig::default()).unwrap();
    cx.new(|cx| DisplayMap::new(buffer.snapshot(), cx))
}

fn wrap_buffer(text: &str, width: f32, cx: &mut TestAppContext) -> (Buffer, Entity<DisplayMap>) {
    let buffer = Buffer::from_text(text.to_owned(), BufferConfig::default()).unwrap();
    let map = cx.new(|cx| DisplayMap::new(buffer.snapshot(), cx));
    set_wrap_width(cx, &map, Some(px(width)), font("Helvetica"), px(16.));
    (buffer, map)
}

fn wrap_map(text: &str, width: f32, cx: &mut TestAppContext) -> Entity<DisplayMap> {
    wrap_buffer(text, width, cx).1
}

fn lang_buffer(
    path: Option<&str>,
    text: &str,
    registry: Arc<LanguageRegistry>,
    cx: &mut TestAppContext,
) -> Entity<LanguageBuffer> {
    let file = path.map(|p| FileHandle::new(PathBuf::from(p), FileDiskState::Historic));
    let raw = Buffer::from_text(text.to_owned(), BufferConfig::default()).unwrap();
    cx.new(move |cx| LanguageBuffer::new(raw, file, registry, cx))
}

fn live_display_map(cx: &mut TestAppContext, buffer: Buffer) -> Entity<DisplayMap> {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source =
        cx.new(|cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
    let multi = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let (subscription, snapshot) = multi.update(cx, |m, cx| m.subscribe_and_snapshot(cx));
    cx.new(|cx| {
        let mut map = DisplayMap::new(snapshot, cx);
        map.set_multi_buffer(multi, subscription, cx);
        map
    })
}

fn set_tab_width(cx: &mut TestAppContext, map: &Entity<DisplayMap>, tab_size: NonZeroUsize) {
    let source = map.read_with(cx, |map, cx| {
        map.multi_buffer
            .as_ref()
            .unwrap()
            .read(cx)
            .singleton_source()
            .unwrap()
    });
    source.update(cx, |source, cx| {
        let tab = source.snapshot().settings.tab;
        source.set_tab_override(Some(TabConfig { tab_size, ..tab }), cx);
    });
    cx.run_until_parked();
}

fn set_wrap_width(
    cx: &mut TestAppContext,
    map: &Entity<DisplayMap>,
    wrap_width: Option<Pixels>,
    font: gpui::Font,
    font_size: Pixels,
) {
    let text_system = cx.text_system().clone();
    cx.update_entity(map, |map, cx| {
        map.set_wrap_width(wrap_width, font, font_size, &text_system, cx)
    });
}

fn assert_offset_roundtrip(map: &DisplayMap) {
    let snapshot = map.cached_snapshot();
    let len = snapshot.buffer_snapshot().len_bytes().get();
    let mut offset = 0;
    while offset < len {
        let point = snapshot
            .offset_to_display_point_with_bias(MultiBufferOffset::new(offset), DisplayBias::Right)
            .unwrap();
        assert_eq!(
            snapshot.display_point_to_offset(point).unwrap(),
            MultiBufferOffset::new(offset)
        );
        offset += snapshot
            .buffer_snapshot()
            .text_for_range(
                MultiBufferRange::new(MultiBufferOffset::new(offset), MultiBufferOffset::new(len))
                    .unwrap(),
            )
            .unwrap()
            .chars()
            .next()
            .map_or(1, char::len_utf8);
    }
}

#[gpui::test]
fn display_snapshot_resolves_syntax_styles_from_current_theme(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_theme::apply_theme("light", cx));
    let source = lang_buffer(Some("main.rs"), "fn main() {}", test_registry(), cx);
    cx.run_until_parked();
    let multi = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let (_, snapshot) = cx.update_entity(&multi, |m, cx| m.subscribe_and_snapshot(cx));
    let map = cx.new(|cx| DisplayMap::new(snapshot, cx));

    let snapshot = display_snapshot(cx, &map);
    let styles = cx.update(|app| snapshot.highlight_styles(app));
    assert!(!styles.is_empty());
    let light = styles[0].color;
    cx.update(|cx| zcv_theme::apply_theme("dark", cx));
    let dark = cx.update(|app| snapshot.highlight_styles(app))[0].color;
    assert_ne!(light, dark);
}

#[gpui::test]
fn syntax_fold_candidates_project_across_diff_fragments(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let base = "fn first() {\n    let a = 1;\n    let b = 3;\n}\nfn second() {\n    let c = 1;\n    let d = 3;\n}\n";
    let registry = test_registry();
    let source = lang_buffer(
        Some("folds.rs"),
        &base.replace("= 1", "= 2"),
        registry.clone(),
        cx,
    );
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                working: source,
                path: PathBuf::from("folds.rs"),
                base_text: Some(Arc::from(base)),
                index_text: None,
                language_registry: registry,
                key: 0,
                operations: None,
            },
            cx,
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        b.set_diff_files(
            vec![DiffFile {
                diff,
                display_path: PathBuf::from("folds.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();

    for expanded in [false, true] {
        let snapshot = combined.update(cx, |b, cx| {
            b.set_diff_hunks_expanded_by_default(expanded, cx);
            b.snapshot(cx)
        });
        let map = cx.new(|cx| DisplayMap::new(snapshot, cx));
        let display = display_snapshot(cx, &map);
        let buffer = display.buffer_snapshot();
        let lines = display.foldable_lines_in_range(Line::ZERO..Line::new(buffer.line_count()));
        assert_eq!(lines.len(), 2);
        for line in lines {
            let crease = display.crease_at_line(line).unwrap();
            let start = buffer
                .projected_anchor_offset(&crease.range().start)
                .unwrap()
                .unwrap();
            let end = buffer
                .projected_anchor_offset(&crease.range().end)
                .unwrap()
                .unwrap();
            assert_eq!(buffer.byte_to_line(start).unwrap(), line);
            assert!(buffer.byte_to_line(end).unwrap() > line);
            assert!(
                display
                    .foldable_lines_in_range(line..Line::new(line.get() + 1))
                    .contains(&line)
            );
        }
    }
}

#[gpui::test]
fn version_stability_and_advancement_across_sync_decorations_and_tab(cx: &mut TestAppContext) {
    // 无变化同步不推进版本
    let buffer = Buffer::from_text("paragraph".to_owned(), BufferConfig::default()).unwrap();
    let map = cx.new(|cx| DisplayMap::new(buffer.snapshot(), cx));
    let before = display_snapshot(cx, &map);
    sync(
        cx,
        &map,
        MultiBufferSnapshot::from(buffer.snapshot()),
        TextChangeBatch::default(),
    );
    let after = display_snapshot(cx, &map);
    assert_eq!(after.version(), before.version());
    assert_eq!(after.line_count(), before.line_count());
    assert_eq!(
        after.buffer_snapshot().version(),
        before.buffer_snapshot().version()
    );

    // 装饰变化与 tab 拓扑变化沿同一版本链推进
    let map = live_display_map(cx, buffer);
    let initial = display_snapshot(cx, &map).version();
    let range = MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(4)).unwrap();
    cx.update_entity(&map, |m, cx| {
        m.set_search_decorations(Some(SearchDecorationInput::new(vec![range].into(), 0)), cx);
    });
    let decorated = display_snapshot(cx, &map).version();
    assert!(decorated > initial);

    cx.update_entity(&map, |m, cx| m.set_search_decorations(None, cx));
    let cleared = display_snapshot(cx, &map).version();
    assert!(cleared > decorated);

    set_tab_width(cx, &map, NonZeroUsize::new(8).unwrap());
    assert!(display_snapshot(cx, &map).version() > cleared);
}

#[gpui::test]
fn display_pipeline_receives_the_source_transaction_batch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = lang_buffer(
        Some("main.rs"),
        "fn main() {}\n",
        Arc::new(LanguageRegistry::new()),
        cx,
    );
    cx.run_until_parked();
    let multi = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let (sub, snapshot) = cx.update_entity(&multi, |m, cx| m.subscribe_and_snapshot(cx));
    let display = cx.new(|cx| DisplayMap::new(snapshot, cx));
    display.update(cx, |d, cx| d.set_multi_buffer(multi, sub, cx));

    let text = |cx: &mut TestAppContext| {
        String::from_utf8(
            display_snapshot(cx, &display)
                .buffer_snapshot()
                .text_bytes(),
        )
        .unwrap()
    };
    cx.update_entity(&source, |s, cx| {
        s.edit(
            [Edit::insert(MultiBufferOffset::new(3).into(), "async ").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    assert_eq!(text(cx), "fn async main() {}\n");

    cx.update_entity(&source, |s, cx| {
        s.replace_text("fn replacement() {}\n".to_owned(), cx)
            .unwrap()
    });
    cx.run_until_parked();
    assert_eq!(text(cx), "fn replacement() {}\n");
}

#[gpui::test]
fn block_boundaries_and_anonymous_buffer_identities(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let reg = Arc::new(LanguageRegistry::new());
    let first = lang_buffer(Some("src/a.rs"), "a0\na1\na2\n", reg.clone(), cx);
    let second = lang_buffer(Some("src/b.rs"), "b0\n", reg.clone(), cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(first.clone(), 0..1, cx)], cx);
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(second.clone(), 0..1, cx)], cx);
    });
    let (sub, snapshot) = cx.update_entity(&combined, |b, cx| b.subscribe_and_snapshot(cx));
    let display = cx.new(|cx| DisplayMap::new(snapshot, cx));
    cx.update_entity(&display, |m, cx| {
        m.set_multi_buffer(combined.clone(), sub, cx)
    });

    let block_kinds = |cx: &mut TestAppContext| {
        let s = display_snapshot(cx, &display);
        let mut rows = s.rows(DisplayRow::ZERO, s.line_count());
        iter::from_fn(|| rows.next())
            .filter_map(|r| {
                r.block().map(|b| {
                    (
                        b.kind,
                        b.source.text_excerpt().path().to_path_buf(),
                        b.source.text_excerpt().source_start_line(),
                    )
                })
            })
            .collect::<Vec<_>>()
    };
    let expected_ab = vec![
        (DisplayBlockKind::BufferHeader, PathBuf::from("src/a.rs"), 1),
        (DisplayBlockKind::ExcerptEnd, PathBuf::from("src/a.rs"), 1),
        (DisplayBlockKind::BufferHeader, PathBuf::from("src/b.rs"), 1),
    ];
    assert_eq!(block_kinds(cx), expected_ab);

    cx.update_entity(&combined, |b, cx| {
        assert!(b.remove_excerpts_for_path(Path::new("src/b.rs"), cx));
        b.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(first.clone(), 2..3, cx),
            ],
            cx,
        );
    });
    assert_eq!(
        block_kinds(cx),
        vec![
            (DisplayBlockKind::BufferHeader, PathBuf::from("src/a.rs"), 1),
            (
                DisplayBlockKind::ExcerptBoundary,
                PathBuf::from("src/a.rs"),
                3
            ),
        ]
    );

    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 0..1, cx)], cx);
    });
    assert_eq!(block_kinds(cx), expected_ab);

    // 两个匿名 Buffer 保持独立 header 身份
    let a1 = lang_buffer(None, "first\n", reg.clone(), cx);
    let a2 = lang_buffer(None, "second\n", reg, cx);
    let anon = cx.new(MultiBuffer::empty);
    cx.update_entity(&anon, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(a1, 0..1, cx)], cx);
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(a2, 0..1, cx)], cx);
    });
    let snap = cx.update_entity(&anon, |b, cx| b.snapshot(cx));
    let map = cx.new(|cx| DisplayMap::new(snap, cx));
    let d = display_snapshot(cx, &map);
    let mut rows = d.rows(DisplayRow::ZERO, d.line_count());
    let headers: Vec<_> = iter::from_fn(|| rows.next())
        .filter_map(|r| r.block().cloned())
        .filter(|b| b.kind == DisplayBlockKind::BufferHeader)
        .map(|b| b.source.text_excerpt().buffer_id())
        .collect();
    assert_eq!(headers.len(), 2);
    assert_ne!(headers[0], headers[1]);
}

#[gpui::test]
fn projection_coordinates_tabs_cjk_bounds_and_snapshot_isolation(cx: &mut TestAppContext) {
    // Unicode roundtrip + rows 游标消费
    let map = text_map("a你😀\nβ", cx);
    let s = display_snapshot(cx, &map);
    for offset in [0, 1, 4, 8, 9, 11] {
        let off = MultiBufferOffset::new(offset);
        let dp = s
            .offset_to_display_point_with_bias(off, DisplayBias::Right)
            .unwrap();
        assert_eq!(s.display_point_to_offset(dp).unwrap(), off);
        assert_eq!(
            s.buffer_snapshot().byte_to_position(off).unwrap(),
            s.buffer_snapshot()
                .byte_to_position(s.display_point_to_offset(dp).unwrap())
                .unwrap()
        );
    }
    let mut cursor = s.rows(DisplayRow::ZERO, s.line_count());
    assert_eq!(iter::from_fn(|| cursor.next()).count(), s.line_count());

    // Tab 展开与动态 tab 宽度变化
    let buffer = Buffer::from_text("\tx".to_owned(), BufferConfig::default()).unwrap();
    let map = live_display_map(cx, buffer);
    let before = display_snapshot(cx, &map);
    let after_tab = before
        .offset_to_display_point_with_bias(MultiBufferOffset::new(1), DisplayBias::Right)
        .unwrap();
    assert_eq!(after_tab.column(), DisplayColumn::new(4));
    assert_eq!(
        before.display_point_to_offset(after_tab).unwrap(),
        MultiBufferOffset::new(1)
    );
    set_tab_width(cx, &map, NonZeroUsize::new(2).unwrap());
    let after = display_snapshot(cx, &map);
    assert_ne!(before.version(), after.version());
    assert_eq!(
        after
            .offset_to_display_point_with_bias(MultiBufferOffset::new(1), DisplayBias::Right)
            .unwrap()
            .column()
            .get(),
        2
    );

    // 越界与非法 UTF-8 边界拒绝
    let map = text_map("你", cx);
    let s = display_snapshot(cx, &map);
    assert!(
        s.buffer_snapshot()
            .position_to_byte(Position::new(Line::ZERO, LogicalColumn::new(2)))
            .is_err()
    );
    assert!(
        s.display_point_to_offset(DisplayPoint::new(DisplayRow::new(1), DisplayColumn::ZERO))
            .is_err()
    );
    assert!(
        s.offset_to_display_point_with_bias(MultiBufferOffset::new(1), DisplayBias::Right)
            .is_err()
    );

    // Buffer 变更后快照版本与长度保持隔离
    let mut buffer = Buffer::from_text("a".to_owned(), BufferConfig::default()).unwrap();
    let map = cx.new(|cx| DisplayMap::new(buffer.snapshot(), cx));
    let mapped_version = display_snapshot(cx, &map).buffer_snapshot().version();
    buffer
        .edit(
            [Edit::insert(MultiBufferOffset::new(1).into(), "b").unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
    assert_ne!(mapped_version, buffer.version());
    assert_eq!(
        display_snapshot(cx, &map).buffer_snapshot().version(),
        mapped_version
    );
    assert_eq!(
        display_snapshot(cx, &map).buffer_snapshot().len_bytes(),
        MultiBufferOffset::new(1)
    );
    assert!(
        display_snapshot(cx, &map)
            .offset_to_display_point_with_bias(MultiBufferOffset::new(2), DisplayBias::Right)
            .is_err()
    );

    // CJK 全角投影范围使用显示列而非字符计数
    let map = text_map("你a\n", cx);
    let projected = display_snapshot(cx, &map)
        .project_text_range(
            MultiBufferRange::new(MultiBufferOffset::new(3), MultiBufferOffset::new(4)).unwrap(),
        )
        .unwrap();
    assert_eq!(projected.len(), 1);
    assert_eq!(
        projected[0].start(),
        DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(2))
    );
    assert_eq!(
        projected[0].end(),
        DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(3))
    );
}

#[gpui::test]
fn folding_projection_placeholders_brackets_and_longest_row(cx: &mut TestAppContext) {
    // 折叠改变显示行并携带行内占位符渲染描述
    let map = text_map("anchor\nhidden one\nhidden two\nafter", cx);
    let before = display_snapshot(cx, &map);
    fold_range(cx, &map, 6, 28).unwrap();
    let snapshot = display_snapshot(cx, &map);
    assert_eq!(snapshot.line_count(), 2);
    assert_ne!(before.version(), snapshot.version());
    assert_eq!(
        before.buffer_snapshot().version(),
        snapshot.buffer_snapshot().version()
    );
    assert_eq!(
        snapshot
            .offset_to_display_point_with_bias(
                MultiBufferOffset::new("anchor\nhidden ".len()),
                DisplayBias::Right
            )
            .unwrap()
            .row(),
        DisplayRow::ZERO
    );
    let (mut placeholder_seen, mut plain_seen) = (false, false);
    snapshot
        .chunks(
            DisplayRow::ZERO..DisplayRow::new(snapshot.line_count()),
            HighlightStyles::default(),
            None,
        )
        .for_each_row(|event| {
            if let DisplayRowEvent::Text { chunks, .. } = event {
                for chunk in chunks {
                    if chunk.is_placeholder {
                        placeholder_seen = true;
                        assert!(chunk.renderer.is_some());
                    } else if chunk.renderer.is_none() {
                        plain_seen = true;
                    }
                }
            }
        });
    assert!(placeholder_seen && plain_seen);

    // 折叠后最长行与透传模式最长行
    let text = "before\nfn folded() {\n  let value = 1;\n}\nafter\n";
    let map = text_map(text, cx);
    fold_range(
        cx,
        &map,
        text.find('\n').unwrap(),
        text.find("}\n").unwrap(),
    )
    .unwrap();
    assert!(
        cx.read_entity(&map, |m, _| m.longest_unwrapped_row()).get()
            < display_snapshot(cx, &map).line_count()
    );

    let map = text_map("short\nthis is a much longer line\nmid\n", cx);
    assert_eq!(
        cx.read_entity(&map, |m, _| m.longest_unwrapped_row()),
        DisplayRow::new(1)
    );

    // 折叠闭合括号投影到合并行占位符之后，且左右偏置与可见字节 roundtrip 正确
    let map = text_map(
        "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}",
        cx,
    );
    fold_range(cx, &map, 11, 27).unwrap();
    let s = display_snapshot(cx, &map);
    let projected = s
        .project_text_range(
            MultiBufferRange::new(MultiBufferOffset::new(27), MultiBufferOffset::new(28)).unwrap(),
        )
        .unwrap();
    assert_eq!(projected.len(), 1);
    assert_eq!(
        projected[0].start(),
        DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(12))
    );
    assert_eq!(
        projected[0].end(),
        DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(13))
    );
    assert_eq!(
        s.display_point_to_offset(DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(11)))
            .unwrap(),
        MultiBufferOffset::new(11)
    );
    assert_eq!(
        s.display_point_to_offset(DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(12)))
            .unwrap(),
        MultiBufferOffset::new(27)
    );
    assert_eq!(
        s.display_point_to_offset_with_bias(
            DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(11)),
            DisplayBias::Left
        )
        .unwrap(),
        MultiBufferOffset::new(11)
    );
    assert_eq!(
        s.display_point_to_offset_with_bias(
            DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(11)),
            DisplayBias::Right
        )
        .unwrap(),
        MultiBufferOffset::new(27)
    );
    let fold_pt = s
        .offset_to_display_point_with_bias(MultiBufferOffset::new(11), DisplayBias::Right)
        .unwrap();
    assert_eq!(
        s.end_of_row(fold_pt).unwrap(),
        (MultiBufferOffset::new(28), DisplayBias::Right)
    );
    for offset in [0, 11, 27, 28, 29, 57] {
        let pt = s
            .offset_to_display_point_with_bias(MultiBufferOffset::new(offset), DisplayBias::Right)
            .unwrap();
        assert_eq!(
            s.display_point_to_offset(pt).unwrap(),
            MultiBufferOffset::new(offset)
        );
    }
}

#[gpui::test]
fn point_converter_preserves_tabs_unicode_and_wrapped_spans(cx: &mut TestAppContext) {
    let cases = [
        (
            "\t中文 e\u{301} 👩‍💻 alpha\tbeta\tgamma\n\t第二行 delta\tepsilon\n",
            70.,
            false,
        ),
        (
            "\t很长的一行 alpha beta gamma delta epsilon\nold\nnew\ncontext\n\t另一长行 alpha beta gamma delta\nafter\n",
            90.,
            true,
        ),
    ];
    for (text, width, exact_check) in cases {
        let map = wrap_map(text, width, cx);
        cx.run_until_parked();
        let snapshot = display_snapshot(cx, &map);
        let boundaries: Vec<_> = text
            .char_indices()
            .map(|(o, _)| o)
            .chain(iter::once(text.len()))
            .collect();
        let mut ranges: Vec<_> = boundaries.windows(2).map(|p| p[0]..p[1]).collect();
        ranges.extend([0..text.len(), 0..1, 1..text.len(), 0..text.len()]);
        let mut converter = snapshot.display_point_converter();
        let mut full_result = None;
        for range in ranges {
            let start = MultiBufferOffset::new(range.start);
            let end = MultiBufferOffset::new(range.end);
            let projected = converter
                .map(MultiBufferRange::new(start, end).unwrap())
                .unwrap();
            if let Some(p) = projected {
                assert!(
                    (p.start().row().get(), p.start().column().get())
                        <= (p.end().row().get(), p.end().column().get())
                );
            }
            if exact_check {
                let exp_s = snapshot
                    .offset_to_display_point_with_bias(start, DisplayBias::Right)
                    .unwrap();
                let exp_e = snapshot
                    .offset_to_display_point_with_bias(end, DisplayBias::Left)
                    .unwrap();
                let expected = (exp_s != exp_e).then(|| DisplayRange::new(exp_s, exp_e));
                assert_eq!(projected, expected);
                if let Some(p) = projected {
                    assert_eq!(snapshot.display_point_to_offset(p.start()).unwrap(), start);
                    assert_eq!(snapshot.display_point_to_offset(p.end()).unwrap(), end);
                }
            } else if range.start == 0 && range.end == text.len() {
                if let Some(prev) = full_result {
                    assert_eq!(projected, prev);
                } else {
                    full_result = Some(projected);
                }
            }
        }
    }
}

#[gpui::test]
fn async_rewrap_and_isomorphic_run_edit_regressions(cx: &mut TestAppContext) {
    // 大文本后台重排落地
    let big: String = (0..1_500)
        .map(|row| format!("line {row} 这是一段足够长的中文文本，用来触发软换行与后台重排\n"))
        .collect();
    let (mut buffer, display) = wrap_buffer(&big, 120., cx);
    let sub = buffer.subscribe();
    buffer
        .edit(
            [Edit::insert(MultiBufferOffset::ZERO.into(), "新插入的一行\n").unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
    sync(cx, &display, buffer.snapshot(), sub.consume());
    cx.run_until_parked();
    assert!(display_snapshot(cx, &display).line_count() > 1_500);
    cx.read_entity(&display, |d, _| assert_offset_roundtrip(d));

    // 同一同构段内的多处插入与混合插删
    let lines20: String = (0..20).map(|row| format!("line{row:02}\n")).collect();
    for edits in [
        vec![
            Edit::insert(MultiBufferOffset::new(5 * 7).into(), "new05\n").unwrap(),
            Edit::insert(MultiBufferOffset::new(15 * 7).into(), "new15\n").unwrap(),
        ],
        vec![
            Edit::insert(MultiBufferOffset::new(5 * 7).into(), "new05\n").unwrap(),
            Edit::delete(
                TextRange::new(
                    MultiBufferOffset::new(10 * 7).into(),
                    MultiBufferOffset::new(11 * 7).into(),
                )
                .unwrap(),
            ),
            Edit::insert(MultiBufferOffset::new(15 * 7).into(), "new15\n").unwrap(),
        ],
    ] {
        let (mut buffer, display) = wrap_buffer(&lines20, 200., cx);
        let sub = buffer.subscribe();
        buffer.edit(edits, TransactionMetadata::default()).unwrap();
        sync(cx, &display, buffer.snapshot(), sub.consume());
        cx.run_until_parked();
        cx.read_entity(&display, |d, _| assert_offset_roundtrip(d));
    }

    // 仅元数据/版本推进且无文本编辑时保留 Wrap 变换树
    let old_text: String = (0..200).map(|row| format!("aaa{row:03}\n")).collect();
    let (_, display) = wrap_buffer(&old_text, 200., cx);
    let new_text: String = (0..200).map(|row| format!("bbb{row:03}\n")).collect();
    let mut new_buf = Buffer::from_text(new_text, BufferConfig::default()).unwrap();
    new_buf
        .edit(
            [Edit::replace(
                TextRange::new(
                    MultiBufferOffset::ZERO.into(),
                    MultiBufferOffset::new(3).into(),
                )
                .unwrap(),
                "zzz",
            )],
            TransactionMetadata::default(),
        )
        .unwrap();
    sync(cx, &display, new_buf.snapshot(), TextChangeBatch::default());
    cx.run_until_parked();
    cx.read_entity(&display, |d, _| assert_offset_roundtrip(d));
}

#[gpui::test]
fn random_multi_edit_wrap_sync_keeps_input_coverage(cx: &mut TestAppContext) {
    fn next(state: &mut u64) -> u64 {
        *state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *state >> 33
    }

    let mut text = String::new();
    for row in 0..2400 {
        if row % 3 == 0 {
            text.push_str(&format!("long {row} {}\n", "x".repeat(150)));
        } else {
            text.push_str(&format!("s{row}\n"));
        }
    }
    let (mut buffer, display) = wrap_buffer(&text, 200., cx);
    let sub = buffer.subscribe();
    let mut mirror = text;
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for round in 0..400 {
        let len = mirror.len();
        if len < 60 {
            break;
        }
        let count = 1 + (next(&mut state) as usize % 4);
        let (mut edits, mut replacements, mut pos) =
            (Vec::new(), Vec::new(), 2 + (next(&mut state) as usize % 8));
        for index in 0..count {
            if pos + 6 >= len {
                break;
            }
            let span = 1 + (next(&mut state) as usize % (len - pos - 2).min(12));
            let end = pos + span;
            let rep = if next(&mut state).is_multiple_of(3) {
                format!("R{index}\n")
            } else {
                format!("r{index}")
            };
            edits.push(Edit::replace(
                TextRange::new(
                    MultiBufferOffset::new(pos).into(),
                    MultiBufferOffset::new(end).into(),
                )
                .unwrap(),
                rep.clone(),
            ));
            replacements.push((pos..end, rep));
            pos = end + 2 + (next(&mut state) as usize % 7);
        }
        if edits.is_empty() {
            continue;
        }
        for (range, rep) in replacements.iter().rev() {
            mirror.replace_range(range.clone(), rep);
        }
        buffer.edit(edits, TransactionMetadata::default()).unwrap();
        sync(cx, &display, buffer.snapshot(), sub.consume());
        if round % 4 == 3 {
            cx.run_until_parked();
        }
    }
    cx.run_until_parked();
    cx.read_entity(&display, |d, _| assert_offset_roundtrip(d));
}

#[gpui::test]
fn soft_wrap_indent_passthrough_shaped_width_and_roundtrip(cx: &mut TestAppContext) {
    // 带前导空白的续行缩进
    let map = wrap_map("    aa bbb cccc ddddd eeee\nshort", 72., cx);
    let s = display_snapshot(cx, &map);
    assert!(s.is_wrapped() && s.line_count() > 2);
    let mut cursor = s.rows(DisplayRow::ZERO, s.line_count());
    let rows: Vec<_> = iter::from_fn(|| cursor.next()).collect();
    let WrapRowKind::Text {
        fragment_index,
        byte_range,
        indent,
        ..
    } = rows[1].text_kind().unwrap();
    assert_eq!(*fragment_index, 1);
    assert!(*indent > 0 && byte_range.start > 0);

    // 无前导空白的续行缩进为 0
    let map = wrap_map("aa bbb cccc ddddd eeee\nshort", 72., cx);
    let s = display_snapshot(cx, &map);
    let mut cursor = s.rows(DisplayRow::ZERO, s.line_count());
    let rows: Vec<_> = iter::from_fn(|| cursor.next()).collect();
    let WrapRowKind::Text { indent, .. } = rows[1].text_kind().unwrap();
    assert_eq!(*indent, 0);

    // 关闭软换行透传 + CJK/Tab 坐标往返
    let map = text_map("aa bbb cccc ddddd eeee\nshort", cx);
    set_wrap_width(cx, &map, None, font("Helvetica"), px(16.));
    assert!(!display_snapshot(cx, &map).is_wrapped());
    assert_eq!(display_snapshot(cx, &map).line_count(), 2);
    cx.read_entity(&map, |m, _| assert_offset_roundtrip(m));

    let map = wrap_map("aa bbb\tccc 你好世界 ddddd eeee\nshort", 72., cx);
    cx.read_entity(&map, |m, _| assert_offset_roundtrip(m));

    // 中英文混排软换行后每行实测宽度不超过布局宽度
    let message = "修复 SVG 与 Markdown 公式预览的缩放、居中、清晰度、颜色及边界裁剪问题";
    let width = px(420.);
    let map = wrap_map(message, 420., cx);
    let s = display_snapshot(cx, &map);
    let mut cursor = s.rows(DisplayRow::ZERO, s.line_count());
    let text_system = gpui::WindowTextSystem::new(cx.text_system().clone());
    let f = font("Helvetica");
    for row in iter::from_fn(|| cursor.next()) {
        let WrapRowKind::Text {
            byte_range,
            indent,
            projected_line,
            ..
        } = row.text_kind().unwrap();
        let text = projected_line_text(&s, *projected_line).unwrap();
        let mut rendered = " ".repeat(*indent);
        rendered.push_str(&text.as_ref()[byte_range.clone()]);
        let run = TextRun {
            len: rendered.len(),
            font: f.clone(),
            ..Default::default()
        };
        assert!(
            text_system
                .shape_line(rendered.into(), px(16.), &[run], None)
                .width()
                <= width
        );
    }
}

#[gpui::test]
fn soft_wrap_incremental_and_structural_edits(cx: &mut TestAppContext) {
    // 行内编辑重排
    let (mut buf, map) = wrap_buffer("aa bbb cccc ddddd eeee\nshort", 72., cx);
    let before = display_snapshot(cx, &map);
    let sub = buf.subscribe();
    buf.edit(
        [Edit::insert(MultiBufferOffset::new("aa bbb ".len()).into(), "xxxx").unwrap()],
        TransactionMetadata::default(),
    )
    .unwrap();
    sync(cx, &map, buf.snapshot(), sub.consume());
    let after = display_snapshot(cx, &map);
    assert!(after.version() != before.version() && after.line_count() >= before.line_count());
    cx.read_entity(&map, |m, _| assert_offset_roundtrip(m));

    // 同构合并段内行内插入保持行数不变
    let text: String = (0..106)
        .map(|r| format!("let value_{r} = {r};\n"))
        .collect();
    let (mut buf, map) = wrap_buffer(&text, 800., cx);
    let expected = buf.line_count();
    let sub = buf.subscribe();
    let off = buf.line_start_byte(Line::new(28)).unwrap();
    buf.edit(
        [Edit::insert(off, "#").unwrap()],
        TransactionMetadata::default(),
    )
    .unwrap();
    sync(cx, &map, buf.snapshot(), sub.consume());
    assert_eq!(display_snapshot(cx, &map).line_count(), expected);
    cx.read_entity(&map, |m, _| assert_offset_roundtrip(m));

    // 结构性换行编辑
    let (mut buf, map) = wrap_buffer("aa bbb cccc ddddd eeee\nshort", 72., cx);
    let sub = buf.subscribe();
    buf.edit(
        [Edit::insert(MultiBufferOffset::new(3).into(), "\n").unwrap()],
        TransactionMetadata::default(),
    )
    .unwrap();
    sync(cx, &map, buf.snapshot(), sub.consume());
    cx.read_entity(&map, |m, _| assert_offset_roundtrip(m));

    // 等行数多行替换保持增量重排
    let text: String = (0..40)
        .map(|r| format!("line number {r} content here\n"))
        .collect();
    let (mut buf, map) = wrap_buffer(&text, 150., cx);
    let expected_rows = display_snapshot(cx, &map).line_count();
    let sub = buf.subscribe();
    buf.edit(
        [Edit::replace(
            MultiBufferRange::new(buf.line_start_byte(Line::new(5)).unwrap(), buf.line_start_byte(Line::new(8)).unwrap()).unwrap().into(),
            "replaced line aaaaaaaaaaaaaaaaaaaaa\nreplaced line bbbbbbbbbbbbbbbbbbbbbbb\nreplaced line ccccccccccccccccccccc\n",
        )],
        TransactionMetadata::default(),
    )
    .unwrap();
    sync(cx, &map, buf.snapshot(), sub.consume());
    cx.read_entity(&map, |m, _| assert_offset_roundtrip(m));
    assert!(display_snapshot(cx, &map).line_count() > expected_rows);
}

#[gpui::test]
fn soft_wrap_stays_active_after_editing_an_expanded_diff_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = PathBuf::from("src/a.rs");
    let prefix = "let before = ".repeat(12);
    let suffix = "; let after = value;\n".repeat(8);
    let registry = Arc::new(LanguageRegistry::new());
    let source = lang_buffer(
        Some("src/a.rs"),
        &format!("{prefix}fresh_marker{suffix}"),
        registry.clone(),
        cx,
    );
    cx.run_until_parked();

    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                working: source,
                path: path.clone(),
                base_text: Some(Arc::from(format!("{prefix}base_marker{suffix}"))),
                index_text: None,
                language_registry: registry,
                key: 0,
                operations: None,
            },
            cx,
        )
    });
    cx.run_until_parked();
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |b, cx| {
        b.add_diff(
            DiffFile {
                diff,
                display_path: path,
                excerpt_ranges: DiffExcerptRanges::FullFile,
            },
            cx,
        );
        b.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();

    let (sub, snapshot) = cx.update_entity(&combined, |b, cx| b.subscribe_and_snapshot(cx));
    let display = cx.new(|cx| DisplayMap::new(snapshot, cx));
    display.update(cx, |m, cx| m.set_multi_buffer(combined.clone(), sub, cx));
    set_wrap_width(cx, &display, Some(px(120.)), font("Helvetica"), px(16.));
    let before = display_snapshot(cx, &display);
    assert!(before.is_wrapped() && before.line_count() > before.buffer_snapshot().line_count());

    let composite = String::from_utf8(before.buffer_snapshot().text_bytes()).unwrap();
    let marker = composite.rfind("fresh_marker").unwrap();
    cx.update_entity(&combined, |b, cx| {
        b.edit(
            vec![Edit::insert(MultiBufferOffset::new(marker + 2).into(), "x").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    let after = display_snapshot(cx, &display);
    assert!(after.is_wrapped() && after.line_count() > after.buffer_snapshot().line_count());
}

#[gpui::test]
fn soft_wrap_with_fold_and_fragment_boundaries_bias_roundtrip(cx: &mut TestAppContext) {
    // 折叠与软换行叠加
    let text = "anchor\nhidden one\nhidden two\nafter";
    let map = text_map(text, cx);
    fold_range(cx, &map, 6, 28).unwrap();
    set_wrap_width(cx, &map, Some(px(72.)), font("Helvetica"), px(16.));
    let s = display_snapshot(cx, &map);
    let mut cursor = s.rows(DisplayRow::ZERO, 10);
    assert_eq!(iter::from_fn(|| cursor.next()).count(), 2);
    for offset in [0, "anchor".len(), text.len() - 1] {
        let pt = s
            .offset_to_display_point_with_bias(MultiBufferOffset::new(offset), DisplayBias::Right)
            .unwrap();
        assert_eq!(
            s.display_point_to_offset(pt).unwrap(),
            MultiBufferOffset::new(offset)
        );
    }

    // 续行起止边界与偏置往返
    let map = wrap_map("aa bbb cccc ddddd eeee", 72., cx);
    let s = display_snapshot(cx, &map);
    assert!(s.line_count() > 1);
    let row1_start = DisplayPoint::new(DisplayRow::new(1), DisplayColumn::ZERO);
    let (cont_off, start_bias) = s
        .resolve_display_point(row1_start, DisplayBias::Left)
        .unwrap();
    assert_eq!(start_bias, DisplayBias::Right);
    assert_eq!(
        s.beginning_of_row(row1_start).unwrap(),
        (cont_off, DisplayBias::Right)
    );
    let (end, end_bias) = s.end_of_row(row1_start).unwrap();
    assert!(end.get() > cont_off.get() && end_bias == DisplayBias::Left);
    assert_eq!(
        s.resolve_display_point(
            DisplayPoint::new(DisplayRow::new(1), DisplayColumn::new(200)),
            DisplayBias::Left
        )
        .unwrap(),
        (end, DisplayBias::Left)
    );
    let end_pt = s.offset_to_display_point_with_bias(end, end_bias).unwrap();
    assert_eq!(end_pt.row(), DisplayRow::new(1));
    assert_eq!(
        s.beginning_of_row(end_pt).unwrap(),
        (cont_off, DisplayBias::Right)
    );
    assert_eq!(
        s.offset_to_display_point_with_bias(end, DisplayBias::Right)
            .unwrap()
            .row(),
        DisplayRow::new(2)
    );
    let mid = MultiBufferOffset::new((cont_off.get() + end.get()) / 2);
    let mid_pt = s
        .offset_to_display_point_with_bias(mid, DisplayBias::Right)
        .unwrap();
    assert_eq!(
        s.beginning_of_row(mid_pt).unwrap(),
        (cont_off, DisplayBias::Right)
    );

    // 中文无空格软换行边界偏置与选区不溢出到下一行
    let map = wrap_map(
        "中文软换行第一行末尾光标测试文本不会出现空格断行继续延伸到下一行",
        96.,
        cx,
    );
    let s = display_snapshot(cx, &map);
    assert!(s.line_count() > 1);
    let (boundary, end_bias) = s.end_of_row(DisplayPoint::ZERO).unwrap();
    assert_eq!(end_bias, DisplayBias::Left);
    let row0_end = s
        .offset_to_display_point_with_bias(boundary, DisplayBias::Left)
        .unwrap();
    let row1_start = s
        .offset_to_display_point_with_bias(boundary, DisplayBias::Right)
        .unwrap();
    assert_eq!(row0_end.row(), DisplayRow::ZERO);
    assert!(row0_end.column().get() > 0);
    assert_eq!(row1_start.row(), DisplayRow::new(1));
    assert_eq!(
        s.resolve_display_point(row0_end, DisplayBias::Left)
            .unwrap(),
        (boundary, DisplayBias::Left)
    );
    assert_eq!(
        s.resolve_display_point(row1_start, DisplayBias::Left)
            .unwrap(),
        (boundary, DisplayBias::Right)
    );
    let projected = s
        .project_text_range(MultiBufferRange::new(MultiBufferOffset::ZERO, boundary).unwrap())
        .unwrap();
    assert_eq!(projected.len(), 1);
    assert_eq!(
        (projected[0].start(), projected[0].end()),
        (DisplayPoint::ZERO, row0_end)
    );

    set_wrap_width(cx, &map, None, font("Helvetica"), px(16.));
    let unwrapped = display_snapshot(cx, &map);
    assert_eq!(
        unwrapped
            .offset_to_display_point_with_bias(boundary, DisplayBias::Left)
            .unwrap(),
        unwrapped
            .offset_to_display_point_with_bias(boundary, DisplayBias::Right)
            .unwrap(),
    );
}
