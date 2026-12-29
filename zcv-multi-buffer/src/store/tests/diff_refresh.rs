use std::{
    iter,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, Entity, TestAppContext};

use zcv_buffer_diff::DiffHunkKind;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::{super::*, support::*};
use crate::DiffFile;

fn singleton_with_diff(
    path: &str,
    working: &str,
    base: &str,
    cx: &mut TestAppContext,
) -> (Entity<zcv_language::LanguageBuffer>, Entity<MultiBuffer>) {
    let source = singleton(path, working, cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(Some(vec![test_diff(source.clone(), path, base)]), cx);
    });
    cx.run_until_parked();
    (source, combined)
}

fn edit_source(
    source: &Entity<zcv_language::LanguageBuffer>,
    edits: Vec<Edit>,
    cx: &mut TestAppContext,
) {
    cx.update_entity(source, |source, cx| {
        source
            .edit(edits, TransactionMetadata::default(), cx)
            .unwrap();
    });
}

fn replace_range(start: usize, end: usize, text: impl Into<Arc<str>>) -> Edit {
    Edit::replace(
        TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap(),
        text,
    )
}

fn snapshot_text(mb: &Entity<MultiBuffer>, cx: &mut TestAppContext) -> String {
    cx.update_entity(mb, |buffer, cx| {
        String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap()
    })
}

#[gpui::test]
fn clearing_diffs_text_chunks_and_excerpt_boundary_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 清空 buffer diffs 移除旧 hunks
    let (_, combined) = singleton_with_diff(
        "src/a.rs",
        "one\nworking\nthree\n",
        "one\nhead\nthree\n",
        cx,
    );
    assert_eq!(
        cx.update_entity(&combined, |b, cx| diff_hunks(b, cx).len()),
        1
    );
    cx.update_entity(&combined, |b, cx| b.clear_diffs(cx));
    assert!(cx.update_entity(&combined, |b, cx| diff_hunks(b, cx).is_empty()));

    // text chunks 流式输出 excerpt 源与插入边界换行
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
    let snap = cx.update_entity(&combined, |b, cx| b.snapshot(cx));
    let chunks: Vec<_> = snap
        .bytes_in_range(ByteOffset::ZERO.into()..snap.len_bytes())
        .collect();
    assert_eq!(
        chunks.iter().map(|c| c.text).collect::<String>(),
        "first\nsecond"
    );
    assert_eq!(
        chunks[0].output_range,
        MultiBufferOffset::new(0)..MultiBufferOffset::new(5)
    );
    assert_eq!(
        (chunks[1].text, chunks[1].output_range.clone()),
        ("\n", MultiBufferOffset::new(5)..MultiBufferOffset::new(6))
    );
    assert_eq!(chunks.last().unwrap().output_range.end, snap.len_bytes());
    assert_eq!(
        (snap.text_bytes().as_slice(), snap.line_count()),
        (b"first\nsecond".as_slice(), 2)
    );
    assert_eq!(
        snap.byte_to_line(ByteOffset::new(6).into()).unwrap(),
        Line::new(1)
    );
    assert_eq!(
        snap.line_start_byte(Line::new(1)).unwrap(),
        MultiBufferOffset::new(6)
    );
    assert_eq!(
        snap.byte_to_position(ByteOffset::new(9).into()).unwrap(),
        zcv_text::Position::new(Line::new(1), zcv_text::LogicalColumn::new(3))
    );
    assert!(snap.line_start_byte(Line::new(2)).is_err());

    // 移除前一个 excerpt 保留下一个 excerpt 开头的已删除 hunk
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
        let mb = cx.new(MultiBuffer::empty);
        mb.update(cx, |buffer, cx| {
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
        let (sub, before) = mb.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
        assert_eq!(
            before.text_bytes(),
            format!("first\ndeleted\n{remaining}").as_bytes()
        );
        let after = mb.update(cx, |b, cx| {
            assert!(b.remove_excerpts_for_path(Path::new("src/a.rs"), cx));
            b.snapshot(cx)
        });
        assert_eq!(
            after.text_bytes(),
            format!("deleted\n{remaining}").as_bytes()
        );
        assert_projection_patch_replays_snapshot(&before, &after, &sub.consume());
    }

    // 共享源边界上的 diff hunk 归属后续 excerpt，折叠/展开增量可重放
    let working = singleton("src/a.rs", "keep\nlater\n", cx);
    let diff = test_diff_entity(
        working,
        "src/a.rs",
        Some("keep\ndeleted\nlater\n"),
        None,
        cx,
    );
    cx.run_until_parked();
    let mb = cx.new(MultiBuffer::empty);
    mb.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.add_diff(
            DiffFile {
                diff,
                display_path: PathBuf::from("src/a.rs"),
                excerpt_ranges: DiffExcerptRanges::Windows(vec![0..1, 1..2]),
            },
            cx,
        );
    });
    let (sub, before) = mb.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
    assert_eq!(
        (before.excerpts().count(), before.text_bytes().as_slice()),
        (2, b"keep\ndeleted\nlater".as_slice())
    );
    let after = mb.update(cx, |b, cx| {
        b.toggle_diff_hunk_at(0, cx);
        b.snapshot(cx)
    });
    assert_eq!(after.text_bytes(), b"keep\nlater");
    assert_projection_patch_replays_snapshot(&before, &after, &sub.consume());
    let expanded = mb.update(cx, |b, cx| {
        b.toggle_diff_hunk_at(0, cx);
        b.snapshot(cx)
    });
    assert_eq!(expanded.text_bytes(), before.text_bytes());
    assert_projection_patch_replays_snapshot(&after, &expanded, &sub.consume());
}

#[gpui::test]
fn diff_hunks_follow_source_edits_replacements_and_preserve_full_file_excerpts(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 外部源编辑推进 hunk，重新注入后沿文本追踪保留展开状态
    let (source, combined) = singleton_with_diff(
        "src/a.rs",
        "zero\none\ntwo\nthree\n",
        "zero\nold\ntwo\nthree\n",
        cx,
    );
    cx.update_entity(&combined, |b, cx| b.toggle_diff_hunk_at(0, cx));
    assert!(cx.update_entity(&combined, |b, cx| {
        diff_hunk_expanded(b, cx).iter().all(|&e| e)
    }));

    edit_source(
        &source,
        vec![Edit::insert(ByteOffset::new(0), "pre\n").unwrap()],
        cx,
    );
    cx.run_until_parked();
    cx.update_entity(&combined, |b, cx| {
        b.snapshot(cx);
    });
    cx.run_until_parked();
    let hunks = cx.update_entity(&combined, diff_hunks);
    assert_eq!(hunks.len(), 2);
    assert_eq!(
        (hunks[0].kind, hunks[1].kind),
        (DiffHunkKind::Added, DiffHunkKind::Modified)
    );
    assert!(!hunks[0].range.is_empty());

    cx.update_entity(&combined, |b, cx| {
        b.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "pre\nzero\nold\ntwo\nthree\n",
            )]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |b, cx| {
        b.snapshot(cx);
        b.snapshot(cx);
    });
    let (hunks, expanded) = cx.update_entity(&combined, |b, cx| {
        (diff_hunks(b, cx), diff_hunk_expanded(b, cx))
    });
    assert_eq!((hunks.len(), hunks[0].kind), (1, DiffHunkKind::Modified));
    assert!(expanded.iter().all(|&e| e));

    // 外部整体替换使旧 hunk 失效并生成新工作区锚点
    let (source, combined) = singleton_with_diff(
        "src/a.rs",
        "first\nchanged\nthird\n",
        "first\noriginal\nthird\n",
        cx,
    );
    cx.update_entity(&source, |s, cx| {
        s.replace_text("replacement\n".to_owned(), cx).unwrap()
    });
    cx.run_until_parked();
    assert_eq!(snapshot_text(&combined, cx), "replacement\n");
    cx.update_entity(&combined, |b, cx| {
        assert_eq!(diff_hunks(b, cx).len(), 1);
        assert!(
            b.snapshot(cx).resolved_diff_hunks()[0]
                .1
                .source
                .range
                .is_some()
        );
    });

    // 未保存源文本消除最后一个 hunk 时不需保存或重注入，且保留完整文件 excerpt
    let (source, combined) = singleton_with_diff("src/a.rs", "a\nb\n", "a\n", cx);
    let initial_excerpts = cx.update_entity(&combined, |b, cx| b.snapshot(cx).excerpts().count());
    assert!(initial_excerpts > 0);
    assert_eq!(
        cx.update_entity(&combined, |b, cx| diff_hunks(b, cx).len()),
        1
    );
    edit_source(&source, vec![replace_range(2, 4, "")], cx);
    cx.run_until_parked();
    cx.update_entity(&combined, |b, cx| {
        let snap = b.snapshot(cx);
        assert!(source.read(cx).is_dirty());
        assert!(diff_hunks(b, cx).is_empty());
        assert_eq!(snap.excerpts().count(), initial_excerpts);
        assert!(snap.excerpts().all(|e| e.path() == Path::new("src/a.rs")));
        assert_eq!(String::from_utf8(snap.text_bytes()).unwrap(), "a\n");
    });
}

#[gpui::test]
fn visible_diff_hunks_boundaries_source_ranges_and_base_updates(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 新文件 diff 排除末尾换行后的空编辑行
    let source = singleton("new.txt", "first\nsecond\n", cx);
    let diff = test_diff_entity(source, "new.txt", None, None, cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        b.set_diff_files(
            vec![DiffFile {
                diff,
                display_path: PathBuf::from("new.txt"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    combined.update(cx, |b, cx| {
        let snap = b.snapshot(cx);
        assert_eq!(
            (snap.line_count(), diff_hunks(b, cx)[0].range.clone()),
            (3, 0..2)
        );
        assert_eq!(snap.diff_hunks_in_lines(1..2).len(), 1);
        assert!(snap.diff_hunks_in_lines(2..3).is_empty());
    });

    // 可见 diff hunk 止步于物化文件边界
    let created = singleton("created.txt", "a\nb\nc\n", cx);
    let unchanged = singleton("unchanged.txt", "tail\n", cx);
    let created_diff = test_diff_entity(created, "created.txt", None, None, cx);
    let unchanged_diff = test_diff_entity(unchanged, "unchanged.txt", Some("tail\n"), None, cx);
    let mb = cx.new(MultiBuffer::empty);
    mb.update(cx, |b, cx| {
        b.set_diff_files(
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
    mb.update(cx, |b, cx| {
        let snap = b.snapshot(cx);
        assert_eq!(
            String::from_utf8(snap.text_bytes()).unwrap(),
            "a\nc\ntail\n"
        );
        assert_eq!(diff_hunks(b, cx)[0].range, 0..2);
        assert_eq!(snap.diff_hunks_in_lines(1..2).len(), 1);
        assert!(snap.diff_hunks_in_lines(2..3).is_empty());
    });

    // 投影移动与展开后保持完整源范围，且源锚点跟随编辑
    let first = singleton("src/a.rs", "heading\nbefore\nnew\nafter\nlast\n", cx);
    let working = "before\nnew one\nnew two\nnew three\nafter\n";
    let second = singleton("src/b.rs", working, cx);
    let mb = cx.new(MultiBuffer::empty);
    cx.update_entity(&mb, |b, cx| {
        b.inject_diffs(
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
    let before = cx.update_entity(&mb, |b, cx| b.snapshot(cx));
    let displayed = &before.resolved_diff_hunks()[1].1.hunk;
    let visible = before.diff_hunks_in_lines(displayed.range.start + 1..displayed.range.start + 2);
    assert_eq!(visible.len(), 1);
    let src_ref = visible[0].1.source.clone();
    assert_eq!(
        src_ref.buffer_id,
        cx.read_entity(&second, |b, _| b.buffer_id())
    );
    let range = src_ref.range.as_ref().unwrap();
    let text = cx.read_entity(&second, |b, _| b.text_snapshot());
    assert_eq!(
        range.start.resolve_in(&text).unwrap().get(),
        "before\n".len()
    );
    assert_eq!(
        range.end.resolve_in(&text).unwrap().get(),
        working.len() - "after\n".len()
    );

    let after = cx.update_entity(&mb, |b, cx| {
        b.remove_diff(Path::new("src/a.rs"), cx);
        b.set_diff_hunks_expanded_by_default(true, cx);
        b.snapshot(cx)
    });
    let current = after.resolved_diff_hunks();
    assert_eq!(current[0].0, 0);
    assert_ne!(current[0].1.hunk.range, displayed.range);
    assert_eq!(current[0].1.source, src_ref);
    assert_eq!(before.resolved_diff_hunks()[1].1.source, src_ref);

    edit_source(
        &second,
        vec![Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap()],
        cx,
    );
    let cur_text = cx.read_entity(&second, |b, _| b.text_snapshot());
    assert_eq!(
        range.start.resolve_in(&cur_text).unwrap().get(),
        "prefix\nbefore\n".len()
    );
    assert_eq!(
        range.end.resolve_in(&cur_text).unwrap().get(),
        "prefix\n".len() + working.len() - "after\n".len()
    );

    // 同几何 base 文本变更更新物化旧侧，旧快照保持不变
    let src = singleton("src/a.rs", "a\nnew\nz\n", cx);
    let diff = test_diff_entity(src.clone(), "src/a.rs", Some("a\nold\nz\n"), None, cx);
    let mb = cx.new(|cx| MultiBuffer::singleton(src, cx));
    mb.update(cx, |b, cx| {
        b.set_diff_hunks_expanded_by_default(true, cx);
        b.set_diff_files(
            vec![DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from("src/a.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let (sub, before) = mb.update(cx, |b, cx| b.subscribe_and_snapshot(cx));
    assert_eq!(before.text_bytes(), b"a\nold\nnew\nz\n");
    diff.update(cx, |d, cx| {
        d.set_revisions(Some(Arc::from("a\nOLD\nz\n")), None, cx)
    });
    cx.run_until_parked();
    mb.update(cx, |b, cx| {
        let snap = b.snapshot(cx);
        let txt = String::from_utf8(snap.text_bytes()).unwrap();
        assert!(txt.contains("OLD") && !txt.contains("old"));
        assert_eq!(snap.resolved_diff_hunks().len(), 1);
        assert_projection_patch_replays_snapshot(&before, &snap, &sub.consume());
    });
    assert_eq!(before.text_bytes(), b"a\nold\nnew\nz\n");

    // 仅物化调用方指定的 excerpt 范围
    let lines = |mid: &str| {
        (0..40)
            .map(|l| {
                if l == 20 {
                    mid.to_owned()
                } else {
                    format!("row {l}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    };
    let ctx_src = singleton("src/context.rs", &lines("working row 20"), cx);
    let ctx_mb = cx.new(MultiBuffer::empty);
    cx.update_entity(&ctx_mb, |b, cx| {
        let mut file = test_diff_file(ctx_src, "src/context.rs", &lines("base row 20"), cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(iter::once(19..22).collect());
        b.add_diff(file, cx);
    });
    cx.run_until_parked();
    assert_eq!(snapshot_text(&ctx_mb, cx), "row 19\nworking row 20\nrow 21");
    assert_eq!(
        cx.update_entity(&ctx_mb, |b, cx| b.snapshot(cx).excerpts().count()),
        1
    );
}

#[gpui::test]
fn created_and_deleted_hunks_keep_distinct_source_targets(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    for (expanded, append) in [(false, false), (false, true), (true, false), (true, true)] {
        let created = singleton("src/created.rs", "created\n", cx);
        let deleted = singleton("src/deleted.rs", "", cx);
        let files = vec![
            DiffFile {
                diff: test_diff_entity(created.clone(), "src/created.rs", None, None, cx),
                display_path: PathBuf::from("src/created.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            },
            DiffFile {
                diff: test_diff_entity(
                    deleted.clone(),
                    "src/deleted.rs",
                    Some("removed\n"),
                    None,
                    cx,
                ),
                display_path: PathBuf::from("src/deleted.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            },
        ];
        let mb = cx.new(MultiBuffer::empty);
        mb.update(cx, |b, cx| {
            b.set_diff_hunks_expanded_by_default(expanded, cx);
            b.set_diff_files(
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
            mb.update(cx, |b, cx| b.add_diff(files[1].clone(), cx));
        }
        let snap = mb.update(cx, |b, cx| b.snapshot(cx));
        let hunks = snap.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2, "展开={expanded}，追加={append}");
        assert_eq!(
            hunks[0].1.source.buffer_id,
            created.read_with(cx, |s, _| s.buffer_id())
        );
        assert!(hunks[0].1.source.range.is_none());
        assert_eq!(
            hunks[1].1.source.buffer_id,
            deleted.read_with(cx, |s, _| s.buffer_id())
        );
        let range = hunks[1].1.source.range.as_ref().unwrap();
        let working = deleted.read_with(cx, |s, _| s.text_snapshot());
        assert_eq!(
            (
                range.start.resolve_in(&working).unwrap(),
                range.end.resolve_in(&working).unwrap()
            ),
            (ByteOffset::ZERO, ByteOffset::ZERO)
        );
        assert_output_coordinates(&snap);
    }

    // 整份删除保留边界 hunk
    let (_, gone_mb) = singleton_with_diff("src/gone.rs", "", "removed\n", cx);
    cx.update_entity(&gone_mb, |b, cx| {
        assert_eq!(diff_hunks(b, cx).len(), 1);
        assert_eq!(
            (
                diff_hunks(b, cx)[0].kind,
                diff_hunks(b, cx)[0].range.clone()
            ),
            (DiffHunkKind::Deleted, 0..0)
        );
        assert!(diff_hunk_old_ranges(b, cx)[0].is_none());
        assert!(
            b.snapshot(cx).resolved_diff_hunks()[0]
                .1
                .source
                .range
                .is_some()
        );
    });
}

#[gpui::test]
fn diff_refresh_local_edits_stale_recovery_rapid_and_equal_length_sync(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 同几何编辑与连续快速编辑均保留 diff 高亮
    let (source, combined) = singleton_with_diff("src/a.rs", "a\nb\nc\n", "a\nB\nc\n", cx);
    assert_eq!(
        cx.update_entity(&combined, |b, cx| diff_hunks(b, cx).len()),
        1
    );
    edit_source(&source, vec![replace_range(2, 3, "z")], cx);
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |b, cx| diff_hunks(b, cx).len()),
        1
    );
    assert_eq!(cx.update_entity(&combined, diff_hunk_expanded), vec![false]);

    for i in 0..6u8 {
        edit_source(
            &source,
            vec![replace_range(2, 3, char::from(b'a' + i).to_string())],
            cx,
        );
    }
    cx.run_until_parked();
    assert!(!cx.update_entity(&combined, |b, cx| diff_hunks(b, cx).is_empty()));

    // 初始后台结果过期被拒后自动补算到当前版本
    let stale_src = singleton("src/a.rs", "a\nb\nc\n", cx);
    let diff = test_diff_entity(stale_src.clone(), "src/a.rs", Some("a\nB\nc\n"), None, cx);
    edit_source(&stale_src, vec![replace_range(2, 3, "z")], cx);
    cx.run_until_parked();
    assert!(cx.update_entity(&diff, |d, cx| d.is_current_version_calculated(cx)));

    // 局部新增 hunk 不把投影编辑扩大到后续未变 hunk
    let base = concat!(
        "first header\nbase one\nfirst tail\n",
        "padding one\npadding two\npadding three\npadding four\n",
        "second header\nbase two\nsecond tail\n"
    );
    let working = concat!(
        "first header\nworking one\nfirst tail\n",
        "padding one\npadding two\npadding three\npadding four\n",
        "second header\nworking two\nsecond tail\n"
    );
    let src = singleton("src/a.rs", working, cx);
    let mb = cx.new(MultiBuffer::empty);
    cx.update_entity(&mb, |b, cx| {
        b.inject_diffs(Some(vec![test_diff(src.clone(), "src/a.rs", base)]), cx);
        b.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();
    let (sub, before) = cx.update_entity(&mb, |b, cx| b.subscribe_and_snapshot(cx));
    let second_before = String::from_utf8(before.text_bytes())
        .unwrap()
        .find("second header")
        .unwrap();
    let insert_at = working.find("padding three\n").unwrap() + "padding three\n".len();
    edit_source(
        &src,
        vec![Edit::insert(ByteOffset::new(insert_at), "inserted hunk\n").unwrap()],
        cx,
    );
    cx.run_until_parked();
    let second_after = snapshot_text(&mb, cx).find("second header").unwrap();
    let event = sub.consume();
    let edits = event.patch().edits();
    assert_eq!(edits.len(), 1);
    assert!(edits[0].old_range().end() < ByteOffset::new(second_before));
    assert!(edits[0].new_range().end() < ByteOffset::new(second_after));

    // diff 同步帧内等长源替换发布精确输出增量
    let (eq_src, eq_mb) = singleton_with_diff("src/a.rs", "a\nb\nc\n", "a\nB\nc\n", cx);
    let sub = cx.update_entity(&eq_mb, |b, cx| b.subscribe_and_snapshot(cx).0);
    edit_source(&eq_src, vec![replace_range(2, 3, "x")], cx);
    cx.update_entity(&eq_mb, |b, cx| {
        b.snapshot(cx);
    });
    assert_eq!(sub.consume().patch().edits().len(), 1);
    edit_source(&eq_src, vec![replace_range(2, 3, "y")], cx);
    cx.run_until_parked();
    let second = sub.consume();
    assert_eq!(second.patch().edits().len(), 1);
    assert_eq!(
        (
            second.patch().edits()[0].old_range().len(),
            second.patch().edits()[0].new_range().len()
        ),
        (1, 1)
    );
}
