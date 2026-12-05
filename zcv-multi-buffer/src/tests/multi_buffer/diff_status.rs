use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext as _, TestAppContext};

use zcv_buffer_diff::DiffHunkStaging;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

use super::{super::*, support::*};
use crate::DiffFile;

/// 未提交 diff 以 HEAD 为 base、工作区为 working，由 index → working 参照逐 hunk 标注暂存语义。
#[gpui::test]
fn unified_diff_marks_staged_and_unstaged_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let diff = test_diff_entity(
        source.clone(),
        "src/a.rs",
        Some("one\nhead\nthree\n"),
        Some("one\nindex\nthree\n"),
        cx,
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&diff, |diff, _| {
            diff.snapshot()
                .hunks()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::Unstaged]
    );

    let staged_source = singleton("src/staged.rs", "one\nstaged\nthree\n", cx);
    let staged_diff = test_diff_entity(
        staged_source,
        "src/staged.rs",
        Some("one\nhead\nthree\n"),
        Some("one\nstaged\nthree\n"),
        cx,
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&staged_diff, |diff, _| {
            diff.snapshot()
                .hunks()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::Staged]
    );
}

/// 同一文件同时存在已暂存与未暂存 hunk 时逐 hunk 判定，而不是整文件一刀切。
#[gpui::test]
fn unified_diff_marks_mixed_staged_and_unstaged_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nB\nc\nd\nE\n", cx);
    let diff = test_diff_entity(
        source.clone(),
        "src/a.rs",
        Some("a\nb\nc\nd\ne\n"),
        Some("a\nB\nc\nd\ne\n"),
        cx,
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&diff, |diff, _| {
            diff.snapshot()
                .hunks()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::Staged, DiffHunkStaging::Unstaged],
        "b→B 在 index 中已是该内容（已暂存），e→E 仅在 worktree（未暂存）"
    );
}

/// 已暂存视图：working 本身就是 index，分类自然得到全部 Staged。
#[gpui::test]
fn standalone_staged_view_classifies_all_hunks_as_staged(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let index_source = singleton("src/a.rs", "one\nstaged\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(index_source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: index_source.clone(),
                base_text: Some(Arc::from("one\nhead\nthree\n")),
                index_text: Some(Arc::from("one\nstaged\nthree\n")),
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            diff_hunks(buffer, cx)
                .iter()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::Staged],
        "已暂存视图的 hunk 应带 Staged 语义（空心）"
    );
}

/// 已暂存 hunk 又被部分编辑（同段内追加未暂存内容）时，HEAD→工作区主 hunk 与
/// index→工作区 hunk 部分重叠，应标记为 PartiallyStaged（实心渲染）。
#[gpui::test]
fn staged_hunk_with_partial_unstaged_edit_is_partially_staged(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "line1\nSTAGED\nNEW\nline3\n", cx);
    let diff = test_diff_entity(
        source.clone(),
        "src/a.rs",
        Some("line1\nline2\nline3\n"),
        Some("line1\nSTAGED\nline3\n"),
        cx,
    );
    cx.run_until_parked();
    let stagings = cx.read_entity(&diff, |diff, _| {
        diff.snapshot()
            .hunks()
            .map(|hunk| hunk.staging)
            .collect::<Vec<_>>()
    });
    assert_eq!(stagings, vec![DiffHunkStaging::PartiallyStaged]);
}

/// 主 hunk 与未暂存 hunk 仅部分重叠时标记为部分暂存。
#[gpui::test]
fn unified_diff_marks_partially_staged_hunk(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nX\nY\nthree\n", cx);
    let diff = test_diff_entity(
        source.clone(),
        "src/a.rs",
        Some("one\nhead\nthree\n"),
        Some("one\nX\nthree\n"),
        cx,
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&diff, |diff, _| {
            diff.snapshot()
                .hunks()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::PartiallyStaged]
    );
}

/// 回归：不改变 diff 几何的刷新既不推进语言元数据，也不创建新的显示输入。
#[gpui::test]
fn unchanged_diff_display_does_not_advance_metadata_or_display_version(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source,
                base_text: Some(Arc::from("one\nhead\nthree\n")),
                index_text: Some(Arc::from("one\nindex\nthree\n")),
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();

    let before = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.metadata_version(),
            snapshot
                .diff_display()
                .expect("已注入 diff 必须携带显示输入")
                .version(),
        )
    });
    cx.update_entity(&combined, |buffer, cx| buffer.refresh_diff_display(cx));
    let after = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.metadata_version(),
            snapshot
                .diff_display()
                .expect("已注入 diff 必须携带显示输入")
                .version(),
        )
    });
    assert_eq!(
        after, before,
        "几何不变的 diff 刷新不能推进元数据或显示版本（before={before:?}, after={after:?}）"
    );
}

/// 即使差异更新没有改变组合文本，消费者也必须收到差异状态事件。
#[gpui::test]
fn diff_state_change_notifies_snapshot_consumers(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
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
    cx.update_entity(&combined, |buffer, cx| {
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
        let subscription = cx.subscribe(&combined, move |_, _, event: &MultiBufferEvent, _| {
            received.lock().unwrap().push(*event);
        });
        EventProbe {
            _subscription: subscription,
        }
    });
    let before_version = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx).version());

    cx.update_entity(&diff, |diff, cx| {
        diff.set_revisions(
            Some(Arc::from("a\nold\nc\n")),
            Some(Arc::from("a\nc\n")),
            cx,
        )
    });
    cx.run_until_parked();
    let after_version = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx).version());
    assert_eq!(
        after_version, before_version,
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

/// 回归：展开状态改变只推进 diff 显示版本，不能污染语法／设置元数据版本。
#[gpui::test]
fn diff_display_change_uses_its_own_version(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(source, "src/a.rs", "one\nhead\nthree\n")]),
            cx,
        );
    });
    cx.run_until_parked();

    let before = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.metadata_version(),
            snapshot
                .diff_display()
                .expect("已注入 diff 必须携带显示输入")
                .version(),
        )
    });
    cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
    let after = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.metadata_version(),
            snapshot
                .diff_display()
                .expect("已注入 diff 必须携带显示输入")
                .version(),
        )
    });

    assert_eq!(after.0, before.0, "diff 显示变化不能推进语言元数据版本");
    assert!(after.1 > before.1, "展开状态变化必须推进 diff 显示版本");
}

/// 源编辑先发布精确文本增量；后续 diff 结果若只更新 hunk 锚点，不能再次重建 excerpt 拓扑。
#[gpui::test]
fn diff_metadata_refresh_does_not_republish_unchanged_excerpt_topology(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "before\nleft\nafter\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        let diff = test_diff(source.clone(), "src/a.rs", "before\nbase\nafter\n");
        buffer.inject_diffs(Some(vec![diff]), cx);
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();

    let before = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let initial_version = before.version();
    let initial_topology = before.topology_version();

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new("before\nle".len()), "prefix").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let after_text_edit = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(after_text_edit.version(), initial_version.next().unwrap());
    assert_eq!(after_text_edit.topology_version(), initial_topology);

    cx.run_until_parked();
    let after_diff_refresh = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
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
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1,
        "元数据刷新仍应保留最新 diff hunk"
    );
}
