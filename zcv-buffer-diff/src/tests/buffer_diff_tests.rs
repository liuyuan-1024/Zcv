//! `BufferDiff` 后台任务所有权、版本门控、pending 暂存与词级 diff 的定向测试。

use std::{
    ops::Range,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui::{AppContext as _, Entity, Subscription, Task, TestAppContext};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Edit, TextRange, TransactionMetadata};

use crate::{
    BufferDiff, BufferDiffEvent, BufferDiffInput, DiffHunk, DiffHunkKind, DiffHunkStaging,
    PendingHunk, diff_line_boundary,
};

fn b(offset: usize) -> ByteOffset {
    ByteOffset::new(offset)
}

fn language_buffer_with_config(
    text: &str,
    config: BufferConfig,
    cx: &mut impl gpui::AppContext,
) -> Entity<LanguageBuffer> {
    let buffer = Buffer::from_text(text.to_string(), config).expect("测试文本必须能创建 Buffer");
    let registry = Arc::new(LanguageRegistry::new());
    cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from("src/a.rs"),
                FileDiskState::Historic,
            )),
            registry,
            cx,
        )
    })
}

fn buffer_diff_input(
    working: Entity<LanguageBuffer>,
    base_text: Option<&str>,
    index_text: Option<&str>,
) -> BufferDiffInput {
    BufferDiffInput {
        working,
        path: PathBuf::from("src/a.rs"),
        base_text: base_text.map(Arc::from),
        index_text: index_text.map(Arc::from),
        language_registry: Arc::new(LanguageRegistry::new()),
        key: 0,
        operations: None,
    }
}

fn setup_diff(
    working_text: &str,
    base_text: Option<&str>,
    index_text: Option<&str>,
    config: BufferConfig,
    park: bool,
    cx: &mut TestAppContext,
) -> (Entity<LanguageBuffer>, Entity<BufferDiff>) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working = language_buffer_with_config(working_text, config, cx);
    let diff = cx.new(|cx| {
        BufferDiff::new(
            buffer_diff_input(working.clone(), base_text, index_text),
            cx,
        )
    });
    if park {
        cx.run_until_parked();
    }
    (working, diff)
}

fn edit_working(
    working: &Entity<LanguageBuffer>,
    edits: impl IntoIterator<Item = Edit>,
    cx: &mut TestAppContext,
) {
    working.update(cx, |working, cx| {
        working
            .edit(edits, TransactionMetadata::default(), cx)
            .unwrap();
    });
}

fn set_revs(
    diff: &Entity<BufferDiff>,
    base: Option<&str>,
    index: Option<&str>,
    cx: &mut TestAppContext,
) {
    diff.update(cx, |diff, cx| {
        diff.set_revisions(base.map(Arc::from), index.map(Arc::from), cx);
    });
}

fn base_text(diff: &BufferDiff, cx: &gpui::App) -> String {
    let base = diff.base_source().expect("应有 base 文档");
    crate::snapshot::full_text(&base.read(cx).text_snapshot())
        .as_str()
        .to_owned()
}

type ObservedDiffRanges = Arc<Mutex<Vec<Option<Range<zcv_text::Anchor>>>>>;

fn observe_diff_changes(
    diff: &Entity<BufferDiff>,
    cx: &mut TestAppContext,
) -> (ObservedDiffRanges, Subscription) {
    let ranges = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&ranges);
    let sub = cx.update(|cx| {
        cx.subscribe(diff, move |_, event, _| {
            let BufferDiffEvent::DiffChanged { changed_range } = event;
            observed.lock().unwrap().push(changed_range.clone());
        })
    });
    (ranges, sub)
}

fn set_first_hunk_pending(
    diff: &Entity<BufferDiff>,
    build: impl FnOnce(&DiffHunk, zcv_text::BufferVersion) -> PendingHunk,
    cx: &mut TestAppContext,
) {
    diff.update(cx, |diff, cx| {
        let hunk = diff
            .snapshot()
            .hunks()
            .next()
            .expect("必须有变更块")
            .clone();
        let version = diff.working().read(cx).text_snapshot().version();
        diff.set_pending_hunks(vec![build(&hunk, version)], cx);
    });
}

fn modified_words(old: &str, new: &str) -> DiffHunk {
    let snapshot = Buffer::from_text(new.to_owned(), BufferConfig::default())
        .unwrap()
        .snapshot();
    let mut hunks = crate::snapshot::compute_hunks(Some(old), new, &snapshot);
    assert_eq!(hunks.len(), 1);
    hunks.pop().unwrap()
}

fn assert_line_only(old: &str, new: &str) {
    let hunk = modified_words(old, new);
    assert_eq!(hunk.kind, DiffHunkKind::Modified);
    assert!(hunk.base_word_diffs.is_empty());
    assert!(hunk.buffer_word_diffs.is_empty());
}

fn buffer_words<'a>(hunk: &DiffHunk, new: &'a str) -> Vec<&'a str> {
    hunk.buffer_word_diffs
        .iter()
        .map(|r| &new[r.start.offset().get()..r.end.offset().get()])
        .collect()
}

#[test]
fn diff_line_boundary_excludes_only_the_terminal_empty_line() {
    for (text, subtract) in [("a\nb\n", 1), ("a\nb", 0)] {
        let snap = Buffer::from_text(text.to_owned(), BufferConfig::default())
            .unwrap()
            .snapshot();
        assert_eq!(
            diff_line_boundary(&snap, snap.len_bytes()),
            snap.line_count() - subtract
        );
    }
}

/// 回归（M-E）：连续重算始终只替换实体拥有的同一个在途任务。
#[gpui::test]
fn rapid_recomputes_replace_the_single_owned_task(cx: &mut TestAppContext) {
    let (_, diff) = setup_diff(
        "a\nb\nc\n",
        Some("a\nB\nc\n"),
        None,
        BufferConfig::default(),
        false,
        cx,
    );
    for _ in 0..8 {
        assert!(cx.read_entity(&diff, |diff, _| diff.calculation_task.is_some()));
        cx.update_entity(&diff, |diff, cx| diff.recompute(cx));
    }
    cx.run_until_parked();
    assert!(cx.read_entity(&diff, |diff, _| {
        diff.calculation_task.as_ref().is_some_and(Task::is_ready)
    }));
    assert!(cx.update_entity(&diff, |diff, cx| diff.is_current_version_calculated(cx)));
}

/// 回归（M-F）：working 不变而 base 连续前进时，旧 base 对应的结果不得安装。
#[gpui::test]
fn base_version_change_discards_stale_hunks(cx: &mut TestAppContext) {
    let (_, diff) = setup_diff(
        "a\nb\nc\n",
        Some("a\nX\nc\n"),
        None,
        BufferConfig::default(),
        false,
        cx,
    );
    set_revs(&diff, Some("a\nLONGER\nc\n"), None, cx);
    cx.run_until_parked();

    let hunks: Vec<_> = cx.read_entity(&diff, |diff, _| diff.snapshot().hunks().cloned().collect());
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0].diff_base_byte_range, 2..9);
    assert!(cx.update_entity(&diff, |diff, cx| diff.is_current_version_calculated(cx)));
}

#[gpui::test]
fn identical_hunk_geometry_changes_still_emit_diff_range(cx: &mut TestAppContext) {
    // 1. 旧侧文本变化但几何不变。
    let (_, diff) = setup_diff(
        "a\nnew\nz\n",
        Some("a\nold\nz\n"),
        None,
        BufferConfig::default(),
        true,
        cx,
    );
    let (ranges, _sub) = observe_diff_changes(&diff, cx);
    set_revs(&diff, Some("a\nOLD\nz\n"), None, cx);
    cx.run_until_parked();
    assert_eq!(ranges.lock().unwrap().len(), 1);
    assert!(
        ranges.lock().unwrap()[0].is_some(),
        "旧侧文本变化必须同步其输出变换"
    );

    // 2. working 侧替换产生新的 hunk Anchor 但几何不变。
    let (working, diff) = setup_diff(
        "a\nb\nc\n",
        Some("a\nB\nc\n"),
        None,
        BufferConfig::default(),
        true,
        cx,
    );
    let (ranges, _sub) = observe_diff_changes(&diff, cx);
    edit_working(
        &working,
        [Edit::replace(TextRange::new(b(2), b(3)).unwrap(), "z")],
        cx,
    );
    cx.run_until_parked();
    assert_eq!(ranges.lock().unwrap().len(), 1);
    assert!(
        ranges.lock().unwrap()[0].is_some(),
        "新的 hunk Anchor 必须刷新组合变换"
    );
}

#[gpui::test]
fn revision_inputs_normalization_and_superseding_and_standalone_edits(cx: &mut TestAppContext) {
    // CRLF 规范化：working 与修订输入统一到 LF。
    let (_, diff) = setup_diff(
        "a\r\nnew\r\nc\r\n",
        Some("a\r\nold\r\nc\r\n"),
        Some("a\r\nnew\r\nc\r\n"),
        BufferConfig::default(),
        true,
        cx,
    );
    assert_eq!(cx.read_entity(&diff, |d, _| d.snapshot().hunk_count()), 1);
    set_revs(
        &diff,
        Some("a\r\nnew\r\nc\r\n"),
        Some("a\r\nnew\r\nc\r\n"),
        cx,
    );
    cx.run_until_parked();
    diff.read_with(cx, |diff, cx| {
        assert_eq!(diff.snapshot().hunk_count(), 0);
        assert_eq!(base_text(diff, cx), "a\nnew\nc\n");
    });

    // 最新修订文本与当前相同时也必须淘汰旧在途安装任务。
    let (_, diff) = setup_diff(
        "原始\n",
        Some("原始\n"),
        Some("原始\n"),
        BufferConfig::default(),
        true,
        cx,
    );
    for base in [true, false] {
        diff.update(cx, |diff, cx| {
            let stale = Some(Arc::from("过期\n"));
            let orig = Some(Arc::from("原始\n"));
            if base {
                diff.set_revisions(stale, orig.clone(), cx);
            } else {
                diff.set_revisions(orig.clone(), stale, cx);
            }
            diff.set_revisions(orig.clone(), orig, cx);
        });
        cx.run_until_parked();
        diff.read_with(cx, |diff, cx| {
            assert_eq!(base_text(diff, cx), "原始\n");
            assert!(diff.is_current_version_calculated(cx));
            assert_eq!(diff.snapshot().hunk_count(), 0);
        });
    }

    // 没有挂接组合文档时，源编辑也必须推进差异结果。
    let (working, diff) = setup_diff(
        "原始\n",
        Some("原始\n"),
        None,
        BufferConfig::default(),
        true,
        cx,
    );
    for (text, count) in [("变更\n", 1), ("原始\n", 0)] {
        working.update(cx, |w, cx| w.replace_text(text.into(), cx).unwrap());
        cx.run_until_parked();
        diff.read_with(cx, |diff, cx| {
            assert!(diff.is_current_version_calculated(cx));
            assert_eq!(diff.snapshot().hunk_count(), count);
        });
    }
}

#[gpui::test]
fn pending_hunk_lifecycle_across_edits_eviction_and_revisions(cx: &mut TestAppContext) {
    // 1. 无关源编辑不应提前清除暂存状态，直到修订变化。
    let (working, diff) = setup_diff(
        "a\nchanged\nz\n",
        Some("a\nold\nz\n"),
        None,
        BufferConfig::default(),
        true,
        cx,
    );
    set_first_hunk_pending(&diff, |h, v| PendingHunk::set_staging(h, v, true), cx);
    let end = working.read_with(cx, |w, _| w.text_snapshot().len_bytes());
    edit_working(&working, [Edit::insert(end, "tail\n").unwrap()], cx);
    cx.run_until_parked();
    diff.read_with(cx, |diff, cx| {
        let w = diff.working().read(cx).text_snapshot();
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
        assert_eq!(
            diff.snapshot().visible_hunks(&w)[0].staging,
            DiffHunkStaging::StagingPending
        );
    });
    set_revs(&diff, Some("a\nold\nz\n"), Some("a\nchanged\nz\n"), cx);
    cx.run_until_parked();
    assert!(cx.read_entity(&diff, |d, _| d.snapshot().pending_hunks().is_empty()));

    // 2. 编辑日志裁剪后，未触及的 hunk 仍应保持 pending 状态。
    let mut config = BufferConfig::default();
    config.large_file.max_edit_history_entries = 1;
    let (working, diff) = setup_diff(
        "a\nchanged\nz\n",
        Some("a\nold\nz\n"),
        None,
        config,
        true,
        cx,
    );
    set_first_hunk_pending(&diff, |h, v| PendingHunk::set_staging(h, v, true), cx);
    for _ in 0..3 {
        let end = working.read_with(cx, |w, _| w.text_snapshot().len_bytes());
        edit_working(&working, [Edit::insert(end, "tail\n").unwrap()], cx);
        cx.run_until_parked();
    }
    diff.read_with(cx, |diff, cx| {
        let w = diff.working().read(cx).text_snapshot();
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
        assert_eq!(
            diff.snapshot().visible_hunks(&w)[0].staging,
            DiffHunkStaging::StagingPending
        );
    });

    // 3. 块内编辑使 suppress pending 过期。
    let (working, diff) = setup_diff(
        "a\nchanged\nz\n",
        Some("a\nold\nz\n"),
        None,
        BufferConfig::default(),
        true,
        cx,
    );
    set_first_hunk_pending(&diff, PendingHunk::suppress, cx);
    edit_working(&working, [Edit::insert(b(3), "x").unwrap()], cx);
    cx.run_until_parked();
    diff.read_with(cx, |diff, cx| {
        let w = diff.working().read(cx).text_snapshot();
        assert!(diff.snapshot().pending_hunks().is_empty());
        assert_eq!(diff.snapshot().visible_hunks(&w).len(), 1);
    });

    // 4. 纯删除块上重复设置 pending 覆盖前一次状态。
    let (_, diff) = setup_diff(
        "a\nc\n",
        Some("a\nb\nc\n"),
        None,
        BufferConfig::default(),
        true,
        cx,
    );
    set_first_hunk_pending(&diff, |h, v| PendingHunk::set_staging(h, v, true), cx);
    set_first_hunk_pending(&diff, |h, v| PendingHunk::set_staging(h, v, false), cx);
    diff.read_with(cx, |diff, cx| {
        let w = diff.working().read(cx).text_snapshot();
        assert_eq!(diff.snapshot().pending_hunks().len(), 1);
        assert_eq!(
            diff.snapshot().visible_hunks(&w)[0].staging,
            DiffHunkStaging::UnstagingPending
        );
    });
}

#[gpui::test]
fn pending_hunks_sort_by_current_anchors_after_prefix_edit(cx: &mut TestAppContext) {
    let (working, diff) = setup_diff(
        "a\nchanged-one\nmiddle\nchanged-two\nz\n",
        Some("a\nold-one\nmiddle\nold-two\nz\n"),
        None,
        BufferConfig::default(),
        true,
        cx,
    );
    let (first, second) = diff.read_with(cx, |diff, _| {
        let hunks: Vec<_> = diff.snapshot().hunks().cloned().collect();
        assert_eq!(hunks.len(), 2);
        (hunks[0].clone(), hunks[1].clone())
    });
    diff.update(cx, |diff, cx| {
        let version = diff.working().read(cx).text_snapshot().version();
        diff.set_pending_hunks(vec![PendingHunk::set_staging(&second, version, true)], cx);
    });

    edit_working(
        &working,
        [Edit::insert(ByteOffset::ZERO, "long-prefix-before-both-hunks\n").unwrap()],
        cx,
    );
    let current = cx.read_entity(&working, |w, _| w.text_snapshot());
    let mut fresh_first = first;
    fresh_first.buffer_range = current
        .anchor_before(fresh_first.buffer_range.start.resolve_in(&current).unwrap())
        ..current.anchor_before(fresh_first.buffer_range.end.resolve_in(&current).unwrap());
    diff.update(cx, |diff, cx| {
        diff.set_pending_hunks(
            vec![PendingHunk::set_staging(
                &fresh_first,
                current.version(),
                true,
            )],
            cx,
        );
    });

    diff.read_with(cx, |diff, _| {
        let pending = diff.snapshot().pending_hunks();
        assert_eq!(pending.len(), 2);
        let starts: Vec<_> = pending
            .iter()
            .map(|h| h.buffer_range.start.resolve_in(&current).unwrap())
            .collect();
        assert!(starts[0] < starts[1], "pending 必须按当前锚点顺序排列");
    });
}

#[gpui::test]
fn hunk_boundaries_remain_ordered_during_source_edits(cx: &mut TestAppContext) {
    for (text, end) in [("a\nb\nc", 2), ("a\nedited\nb\nc", 9)] {
        let (working, diff) = setup_diff(
            text,
            Some("a\nold1\nold2\nb\nc"),
            None,
            BufferConfig::default(),
            true,
            cx,
        );
        let hunk = diff.read_with(cx, |diff, _| {
            assert_eq!(diff.snapshot().hunk_count(), 1);
            diff.snapshot().hunks().next().unwrap().clone()
        });

        edit_working(&working, [Edit::insert(b(2), "more\n").unwrap()], cx);
        let snapshot = cx.read_entity(&working, |w, _| w.text_snapshot());
        assert_eq!(hunk.buffer_range.start.resolve_in(&snapshot).unwrap(), b(2));
        assert_eq!(
            hunk.buffer_range.end.resolve_in(&snapshot).unwrap(),
            b(if end == 2 { 2 } else { end + 5 })
        );
        cx.run_until_parked();

        let hunk = diff.read_with(cx, |diff, _| {
            diff.snapshot().hunks().next().unwrap().clone()
        });
        let end = hunk
            .buffer_range
            .end
            .resolve_in(&cx.read_entity(&working, |w, _| w.text_snapshot()))
            .unwrap();
        edit_working(&working, [Edit::insert(end, "after\n").unwrap()], cx);
        assert_eq!(
            hunk.buffer_range
                .end
                .resolve_in(&cx.read_entity(&working, |w, _| w.text_snapshot()))
                .unwrap(),
            end,
            "半开区块范围不吸收终点插入"
        );
        cx.run_until_parked();
    }
}

#[gpui::test]
fn revision_inputs_and_hunks_are_published_together(cx: &mut TestAppContext) {
    let (_, diff) = setup_diff(
        "工作区\n",
        Some("旧基线\n"),
        None,
        BufferConfig::default(),
        true,
        cx,
    );
    let published = Arc::new(AtomicBool::new(false));
    let observed = published.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&diff, move |diff, _, cx| {
            observed.store(true, Ordering::SeqCst);
            diff.read_with(cx, |diff, cx| {
                assert_eq!(base_text(diff, cx), "新基线\n");
                assert!(diff.is_current_version_calculated(cx));
                assert!(
                    diff.snapshot()
                        .hunks()
                        .all(|h| h.staging == DiffHunkStaging::Staged)
                );
            });
        })
    });
    set_revs(&diff, Some("新基线\n"), Some("工作区\n"), cx);
    diff.read_with(cx, |diff, cx| {
        assert_eq!(
            base_text(diff, cx),
            "旧基线\n",
            "在途计算保留上一批完整输入"
        );
        assert!(!diff.is_current_version_calculated(cx));
    });
    cx.run_until_parked();
    assert!(published.load(Ordering::SeqCst));
}

#[test]
fn word_diff_limits_lines_bytes_locality_and_rewrites() {
    // 每侧最多 12 行。
    let old = "let name = 1;\n".repeat(12);
    let new = old.replace('1', "2");
    let hunk = modified_words(&old, &new);
    assert_eq!(
        (hunk.base_word_diffs.len(), hunk.buffer_word_diffs.len()),
        (12, 12)
    );
    let longer = format!("{new}log();");
    for (a, b) in [
        (&old, &longer),
        (&longer, &old),
        (&old.repeat(100), &new.repeat(100)),
    ] {
        assert_line_only(a, b);
    }

    // 任意一侧 UTF-8 字节上限 2048。
    let limit = format!("{} = 1;\n", "名".repeat(680) + "ab");
    assert_eq!(limit.len(), 2048);
    let short = "x = 2;\n";
    for (a, b) in [(limit.as_str(), short), (short, limit.as_str())] {
        let h = modified_words(a, b);
        assert!(!h.base_word_diffs.is_empty() && !h.buffer_word_diffs.is_empty());
    }
    let over = format!(" {limit}");
    assert_line_only(&over, short);
    assert_line_only(short, &over);

    // 限制按单个 hunk 局部生效。
    let multi_old = format!("a = 1;\nfirst\n{}second\nb = 1;", "c = 1;\n".repeat(13));
    let multi_new = multi_old.replace('1', "2");
    let snap = Buffer::from_text(multi_new.clone(), BufferConfig::default())
        .unwrap()
        .snapshot();
    let hunks = crate::snapshot::compute_hunks(Some(&multi_old), &multi_new, &snap);
    assert_eq!(
        hunks
            .iter()
            .map(|h| h.buffer_word_diffs.len())
            .collect::<Vec<_>>(),
        [1, 0, 1]
    );

    // 完全重写跳过词级 diff。
    assert_line_only("apple\npear\n", "xyz\nuvw\n");
}

#[test]
fn word_diff_token_matching_unicode_indentation_and_reflow() {
    // 长 Unicode 行与缩进。
    let old = format!("{} = 旧值;\ncall();", "名称".repeat(200));
    let new = old.replace("旧值", "新值").replace("call", "    call");
    let hunk = modified_words(&old, &new);
    assert_eq!(hunk.base_word_diffs.len(), 1);
    assert_eq!(&old[hunk.base_word_diffs[0].clone()], "旧值");
    assert_eq!(buffer_words(&hunk, &new), ["新值", "    "]);

    // 共享索引与缩短参数。
    let old = "&working_str[working_byte_range.clone()],\nworking_byte_range.start,\n";
    let new = "&working_str[start..buffer_range.end.offset().get()],\nstart,\n";
    let hunk = modified_words(old, new);
    let removed: Vec<_> = hunk
        .base_word_diffs
        .iter()
        .map(|r| &old[r.clone()])
        .collect();
    assert_eq!(removed.last(), Some(&"working_byte_range."));
    assert!(removed.contains(&"working_byte_range"));
    assert!(
        buffer_words(&hunk, new)
            .iter()
            .any(|w| w.contains("buffer_range"))
    );
    assert!(
        hunk.buffer_word_diffs
            .iter()
            .all(|r| r.end.offset().get() <= new.find('\n').unwrap())
    );

    // 插入后匹配中间 token。
    let new = "log();\nright - 同名变量 - next\n";
    let hunk = modified_words("left + 同名变量 + end\n", new);
    assert_eq!(
        buffer_words(&hunk, new).concat().replace(' ', ""),
        "right--next"
    );

    // 内部匹配要求整词边界。
    assert_line_only("start", "object.restart_now");
    let hunk = modified_words("start", "object.start.value");
    assert!(hunk.base_word_diffs.is_empty());
    assert_eq!(hunk.buffer_word_diffs.len(), 2);

    // 仅重排空白。
    let old = "assert!(hunk.buffer_word_diffs.iter().any(|r| new[r.start.offset().get()..r.end.offset().get()].contains(\"buffer_range\")));\nassert!(hunk.buffer_word_diffs.iter().all(|r| r.end.offset().get() <= new.find('\\n').unwrap()));\n";
    let new = old
        .replace("assert!(", "assert!(\n    ")
        .replace(".iter()", "\n        .iter()")
        .replace(".any(", "\n        .any(")
        .replace(".all(", "\n        .all(")
        .replace("));\n", ")\n);\n");
    for (a, b) in [(old, new.as_str()), (new.as_str(), old)] {
        let h = modified_words(a, b);
        assert!(!h.base_word_diffs.is_empty() || !h.buffer_word_diffs.is_empty());
        assert!(
            h.base_word_diffs
                .iter()
                .all(|r| a[r.clone()].trim().is_empty())
        );
        assert!(buffer_words(&h, b).iter().all(|w| w.trim().is_empty()));
    }

    // base 偏移跟随增删。
    let base = "首行\n保留\n删除\n中间\n末行 = 1";
    let new = "新增\n首行\n保留\n中间\n末行 = 2";
    let snap = Buffer::from_text(new.to_owned(), BufferConfig::default())
        .unwrap()
        .snapshot();
    let hunks = crate::snapshot::compute_hunks(Some(base), new, &snap);
    let old_parts: Vec<_> = hunks
        .iter()
        .map(|h| &base[h.diff_base_byte_range.clone()])
        .collect();
    assert_eq!(old_parts, ["", "删除\n", "末行 = 1"]);
}

#[test]
fn staging_reference_classification() {
    use DiffHunkStaging::{NoStaging, PartiallyStaged, Staged, Unstaged};
    let states = |base: &str, index: Option<&str>, working: &str| {
        let snap = Buffer::from_text(working.to_owned(), BufferConfig::default())
            .unwrap()
            .snapshot();
        let mut hunks = crate::snapshot::compute_hunks(Some(base), working, &snap);
        crate::snapshot::classify_staging(&mut hunks, Some(base), index, working, &snap);
        hunks.into_iter().map(|h| h.staging).collect::<Vec<_>>()
    };

    let (base, working) = ("a\nx\nb\nc\ny\nd\n", "A\nx\nB\nC\ny\nD\n");
    assert_eq!(states(base, None, working), [NoStaging; 3]);
    assert_eq!(states(base, Some(base), working), [Unstaged; 3]);
    assert_eq!(states(base, Some(working), working), [Staged; 3]);
    assert_eq!(
        states(base, Some("a\nx\nB\nc\ny\nD\n"), working),
        [Unstaged, PartiallyStaged, Staged]
    );

    let (base, working) = ("a\nremoved\nb\nc\n", "a\nb\nC\n");
    assert_eq!(
        states(base, Some("a\nremoved\nb\nC\n"), working),
        [Unstaged, Staged]
    );
    assert_eq!(
        states(base, Some("A\nB\nc\n"), working),
        [Staged, PartiallyStaged]
    );
}
