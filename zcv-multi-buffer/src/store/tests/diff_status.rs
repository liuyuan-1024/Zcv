use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext as _, Entity, TestAppContext};

use zcv_buffer_diff::DiffHunkStaging;

use super::{super::*, support::*};
use crate::{DiffDisplaySnapshot, DiffFile};

fn versions(
    buffer: &Entity<MultiBuffer>,
    cx: &mut TestAppContext,
) -> (u64, Arc<DiffDisplaySnapshot>) {
    let snapshot = snapshot_of(buffer, cx);
    (
        snapshot.metadata_version(),
        snapshot
            .diff_display()
            .expect("已注入 diff 必须携带显示输入")
            .clone(),
    )
}

/// 未提交 diff 以 HEAD 为 base、工作区为 working，由 index → working 参照逐 hunk 标注暂存语义。
#[gpui::test]
fn unified_diff_hunk_staging_classification(cx: &mut TestAppContext) {
    init_settings(cx);
    let cases = [
        (
            "src/a.rs",
            "one\nworking\nthree\n",
            "one\nhead\nthree\n",
            "one\nindex\nthree\n",
            vec![DiffHunkStaging::Unstaged],
        ),
        (
            "src/staged.rs",
            "one\nstaged\nthree\n",
            "one\nhead\nthree\n",
            "one\nstaged\nthree\n",
            vec![DiffHunkStaging::Staged],
        ),
        (
            "src/mixed.rs",
            "a\nB\nc\nd\nE\n",
            "a\nb\nc\nd\ne\n",
            "a\nB\nc\nd\ne\n",
            vec![DiffHunkStaging::Staged, DiffHunkStaging::Unstaged],
        ),
        (
            "src/partial1.rs",
            "line1\nSTAGED\nNEW\nline3\n",
            "line1\nline2\nline3\n",
            "line1\nSTAGED\nline3\n",
            vec![DiffHunkStaging::PartiallyStaged],
        ),
        (
            "src/partial2.rs",
            "one\nX\nY\nthree\n",
            "one\nhead\nthree\n",
            "one\nX\nthree\n",
            vec![DiffHunkStaging::PartiallyStaged],
        ),
    ];
    for (path, working, base, index, expected) in cases {
        let source = singleton(path, working, cx);
        let diff = test_diff_entity(source, path, Some(base), Some(index), cx);
        cx.run_until_parked();
        let actual: Vec<_> = diff.read_with(cx, |diff, _| {
            diff.snapshot().hunks().map(|h| h.staging).collect()
        });
        assert_eq!(actual, expected, "路径 {path} 的暂存分类不匹配");
    }

    // 已暂存独立视图：working 本身就是 index，通过 MultiBuffer 投影得到全部 Staged。
    let index_source = singleton("src/a.rs", "one\nstaged\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(index_source.clone(), cx));
    combined.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff_with(
                index_source,
                "src/a.rs",
                Some("one\nhead\nthree\n"),
                Some("one\nstaged\nthree\n"),
            )]),
            cx,
        );
    });
    cx.run_until_parked();
    let stagings: Vec<_> = combined.update(cx, |b, cx| {
        diff_hunks(b, cx).iter().map(|h| h.staging).collect()
    });
    assert_eq!(stagings, vec![DiffHunkStaging::Staged]);
}

/// 几何不变的刷新不推进任何版本；展开状态变化只推进 diff 显示版本，不污染元数据版本。
#[gpui::test]
fn diff_display_version_isolation(cx: &mut TestAppContext) {
    init_settings(cx);
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    combined.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff_with(
                source,
                "src/a.rs",
                Some("one\nhead\nthree\n"),
                Some("one\nindex\nthree\n"),
            )]),
            cx,
        );
    });
    cx.run_until_parked();

    let before = versions(&combined, cx);
    combined.update(cx, |buffer, cx| buffer.refresh_diff_display(cx));
    let after = versions(&combined, cx);
    assert_eq!(after.0, before.0, "几何不变的 diff 刷新不能推进元数据版本");
    assert!(
        Arc::ptr_eq(&after.1, &before.1),
        "几何不变的 diff 刷新不能替换显示快照"
    );

    combined.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
    let after = versions(&combined, cx);
    assert_eq!(after.0, before.0, "diff 显示变化不能推进语言元数据版本");
    assert!(
        !Arc::ptr_eq(&after.1, &before.1),
        "展开状态变化必须推进 diff 显示版本"
    );
}

/// 即使差异更新没有改变组合文本，消费者也必须收到差异状态事件。
#[gpui::test]
fn diff_state_change_notifies_snapshot_consumers(cx: &mut TestAppContext) {
    init_settings(cx);
    struct EventProbe {
        _subscription: gpui::Subscription,
    }

    let source = singleton("src/a.rs", "a\nc\n", cx);
    let diff = test_diff_entity(
        source,
        "src/a.rs",
        Some("a\nold\nc\n"),
        Some("a\nold\nc\n"),
        cx,
    );
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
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
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let _probe = cx.new(|cx| {
        let received = Arc::clone(&events);
        EventProbe {
            _subscription: cx.subscribe(&combined, move |_, _, event: &MultiBufferEvent, _| {
                received.lock().unwrap().push(*event);
            }),
        }
    });
    let before_version = snapshot_of(&combined, cx).version();

    diff.update(cx, |diff, cx| {
        diff.set_revisions(
            Some(Arc::from("a\nold\nc\n")),
            Some(Arc::from("a\nc\n")),
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        snapshot_of(&combined, cx).version(),
        before_version,
        "仅暂存状态变化不得伪造组合文本编辑"
    );
    assert!(
        events
            .lock()
            .unwrap()
            .contains(&MultiBufferEvent::DiffChanged),
        "差异状态变化必须明确通知显示快照消费者"
    );
}

/// 源编辑先发布精确文本增量；后续 diff 结果若只更新 hunk 锚点，不能再次重建 excerpt 拓扑。
#[gpui::test]
fn diff_metadata_refresh_does_not_republish_unchanged_excerpt_topology(cx: &mut TestAppContext) {
    init_settings(cx);
    let source = singleton("src/a.rs", "before\nleft\nafter\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "before\nbase\nafter\n",
            )]),
            cx,
        );
    });
    cx.run_until_parked();

    let before = snapshot_of(&combined, cx);
    insert_source(&source, "before\nle".len(), "prefix", cx);
    let after_text_edit = snapshot_of(&combined, cx);
    assert_eq!(after_text_edit.version(), before.version().next().unwrap());
    assert_eq!(
        after_text_edit.topology_version(),
        before.topology_version()
    );

    cx.run_until_parked();
    let after_diff_refresh = snapshot_of(&combined, cx);
    assert_eq!(
        after_diff_refresh.version(),
        after_text_edit.version(),
        "hunk 锚点刷新不能再次发布全文结构编辑"
    );
    assert_eq!(
        after_diff_refresh.topology_version(),
        after_text_edit.topology_version(),
        "hunk 可见 excerpt 拓扑未变时应保留原拓扑代际"
    );
    assert_eq!(combined.update(cx, |b, cx| diff_hunks(b, cx).len()), 1);
}
