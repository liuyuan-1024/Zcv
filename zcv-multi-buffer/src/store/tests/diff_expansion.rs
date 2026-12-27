use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext as _, TestAppContext};

use zcv_buffer_diff::DiffHunkKind;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TextRange, TransactionMetadata};

use super::{super::*, support::*};

#[gpui::test]
fn diff_expansion_survives_hunk_kind_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for expanded_by_default in [false, true] {
        let source = singleton("src/a.rs", "a\nb\nc", cx);
        let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
        cx.update_entity(&combined, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(expanded_by_default, cx);
            buffer.inject_diffs(
                Some(vec![test_diff(
                    source.clone(),
                    "src/a.rs",
                    "a\nold1\nold2\nb\nc",
                )]),
                cx,
            );
        });
        cx.run_until_parked();
        cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
        let expanded = !expanded_by_default;

        for (edit, kind, working_text) in [
            (
                Edit::insert(ByteOffset::new(2), "edited\n").unwrap(),
                DiffHunkKind::Modified,
                "a\nedited\nb\nc",
            ),
            (
                Edit::insert(ByteOffset::new(2), "more\n").unwrap(),
                DiffHunkKind::Modified,
                "a\nmore\nedited\nb\nc",
            ),
            (
                Edit::delete(TextRange::new(ByteOffset::new(2), ByteOffset::new(14)).unwrap()),
                DiffHunkKind::Deleted,
                "a\nb\nc",
            ),
        ] {
            source.update(cx, |source, cx| {
                source
                    .edit([edit], TransactionMetadata::default(), cx)
                    .unwrap();
            });
            cx.run_until_parked();
            cx.update_entity(&combined, |buffer, cx| {
                let snapshot = buffer.snapshot(cx);
                assert_eq!(diff_hunks(buffer, cx).len(), 1);
                assert_eq!(diff_hunks(buffer, cx)[0].kind, kind);
                assert_eq!(
                    diff_hunk_expanded(buffer, cx),
                    vec![expanded],
                    "区块类型或起点文本变化后应保留用户选择的展开状态"
                );
                let expected_text = if expanded {
                    working_text.replacen("a\n", "a\nold1\nold2\n", 1)
                } else {
                    working_text.to_owned()
                };
                assert_eq!(
                    String::from_utf8(snapshot.text_bytes()).unwrap(),
                    expected_text
                );
            });
        }
    }
}

/// 同一起点的差异区块在刷新、合并后保留显式展开状态。
#[gpui::test]
fn diff_expansion_survives_hunk_refresh_and_merge(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("tracked.txt", "line0\n改过\nline2\nline3\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let base_text: Arc<str> = Arc::from("line0\nline1\nline2\nline3\n");

    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(base_text.clone()),
                index_text: None,
                path: PathBuf::from("tracked.txt"),
                display_path: PathBuf::from("tracked.txt"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(13), "改过2\n").unwrap()],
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
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    // 模拟 GitStore 刷新期间的加载态，再注入合并后的新结果。
    cx.update_entity(&combined, |buffer, cx| {
        assert!(!buffer.inject_diffs(None, cx));
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(base_text),
                index_text: None,
                path: PathBuf::from("tracked.txt"),
                display_path: PathBuf::from("tracked.txt"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let (hunks, expanded) = cx.update_entity(&combined, |buffer, cx| {
        (diff_hunks(buffer, cx), diff_hunk_expanded(buffer, cx))
    });
    assert_eq!(hunks.len(), 1, "刷新后相邻改动应合并为一个 hunk");
    assert_eq!(hunks[0].old_range, 1..2, "合并后的 hunk 旧侧应为实际替换行");
    assert!(
        expanded.iter().all(|&expanded| expanded),
        "Git 刷新的同一 hunk 应保留用户显式展开状态"
    );
}

/// 回归：working 版本推进、旧 DiffState 尚未重算时重新注入等价 hunk，展开状态必须保留。
///
/// 旧实现按 working Anchor 的版本与偏移比较 hunk 身份，旧 diff 锚点停留在编辑前版本时
/// 迁移会丢失显式展开。身份改为在当前工作区快照上重新解析后，同一 hunk 不因版本推进而失效。
#[gpui::test]
fn diff_expansion_survives_working_version_advance_with_stale_old_diff(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\nworking\ntwo\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "zero\nbase\ntwo\n",
            )]),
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

    // 编辑工作区源后立即重新注入，不等待旧 DiffState 重算：
    // 旧 diff 的 hunk Anchor 仍停留在编辑前版本，新 diff 已从推进后的 working 计算。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::insert(ByteOffset::ZERO, "pre\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "pre\nzero\nbase\ntwo\n",
            )]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();

    let (hunks, expanded) = cx.update_entity(&combined, |buffer, cx| {
        (diff_hunks(buffer, cx), diff_hunk_expanded(buffer, cx))
    });
    assert_eq!(hunks.len(), 1, "重新注入后应显示推进坐标后的等价 hunk");
    assert!(
        expanded.iter().all(|&expanded| expanded),
        "working 版本推进但 hunk 等价时必须保留显式展开状态"
    );
}

/// base 版本变化时，新的文本对重新定义 hunk 身份；旧 base 的展开状态不得迁移。
#[gpui::test]
fn diff_expansion_survives_base_change_when_working_text_is_unchanged(cx: &mut TestAppContext) {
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
        buffer.toggle_diff_hunk_at(0, cx);
    });
    // base 完全变化（模拟提交后新 HEAD）：旧侧文本改变后，当前文本对派生出另一个 hunk。
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("zero\none\nold\nthree\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    assert!(
        cx.update_entity(&combined, |buffer, cx| {
            diff_hunk_expanded(buffer, cx)
                .iter()
                .all(|&expanded| !expanded)
        }),
        "base 变化后的新 hunk 不得继承旧 base 的展开状态"
    );
}

#[gpui::test]
fn expanded_deleted_hunk_boundary_keeps_selection_in_working_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(source, "src/a.rs", "a\nold1\nold2\nb\nc", cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(snapshot.text_bytes(), b"a\nold1\nold2\nb\nc");
        let deleted = snapshot.anchor_at(MultiBufferOffset::new(2), Affinity::After);
        let start = snapshot.anchor_at(MultiBufferOffset::new(12), Affinity::Before);
        let end = snapshot.anchor_at(MultiBufferOffset::new(13), Affinity::After);
        assert_eq!(
            snapshot.anchor_offset(&deleted).unwrap(),
            MultiBufferOffset::new(2)
        );
        assert_eq!(
            snapshot.anchor_offset(&start).unwrap(),
            MultiBufferOffset::new(12)
        );
        assert_eq!(
            snapshot.anchor_offset(&end).unwrap(),
            MultiBufferOffset::new(13)
        );
    });
}

#[gpui::test]
fn expanded_deleted_output_keeps_the_working_source_end_editable(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/gone.rs", "", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(source.clone(), "src/gone.rs", "已删除🙂", cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let (subscription, before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    assert_eq!(before.text_bytes(), "已删除🙂\n".as_bytes());
    assert_output_coordinates(&before);
    combined.update(cx, |buffer, cx| {
        assert_eq!(
            buffer.file_buffers(cx).len(),
            1,
            "可保存源来自逻辑窗口，与旧侧是否可见无关"
        );
        buffer
            .edit(
                vec![Edit::insert(before.len_bytes().into(), "新内容").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        assert!(buffer.is_dirty(cx));
    });
    let after = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    assert_output_coordinates(&after);
    assert_eq!(
        source.read_with(cx, |source, _| source.text_snapshot().len_bytes().get()),
        "新内容".len()
    );
}

#[gpui::test]
fn diff_expansion_is_discarded_when_a_hunk_disappears(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/lifecycle.rs", "a\nnew\nz", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(source.clone(), "src/lifecycle.rs", "a\nold\nz", cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
    for replacement in ["old", "next"] {
        source.update(cx, |source, cx| {
            source
                .edit(
                    [Edit::replace(
                        TextRange::new(ByteOffset::new(2), ByteOffset::new(5)).unwrap(),
                        replacement,
                    )],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap()
        });
        cx.run_until_parked();
        combined.update(cx, |buffer, cx| {
            let snapshot = buffer.snapshot(cx);
            assert_output_coordinates(&snapshot);
            assert_eq!(
                diff_hunk_expanded(buffer, cx),
                if replacement == "old" {
                    Vec::new()
                } else {
                    vec![false]
                },
                "已消失 hunk 的展开状态不能被相同位置的新 hunk 继承"
            );
        });
    }
}

/// 末尾展开的删除块因无尾换行而补出分隔换行时，文尾空行由工作区内容节点承接，行游标将其映射到工作区末尾而非越界的基线偏移，缩进引导线扫描也不得 panic。
#[gpui::test]
fn trailing_line_after_expanded_deleted_hunk_maps_to_working_end_without_panic(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for (working_text, base_text) in [
        (
            "fn main() {\n    keep();\n",
            "fn main() {\n    keep();\n    removed()\n}",
        ),
        ("", "fn main() {\n    removed()\n}"),
    ] {
        let source = singleton("src/a.rs", working_text, cx);
        let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
        cx.update_entity(&combined, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(true, cx);
            buffer.inject_diffs(
                Some(vec![test_diff(source.clone(), "src/a.rs", base_text)]),
                cx,
            );
        });
        cx.run_until_parked();

        cx.update_entity(&combined, |buffer, cx| {
            let snapshot = buffer.snapshot(cx);
            assert_output_coordinates(&snapshot);

            let guides =
                snapshot.indent_guides_in_range(Line::ZERO..Line::new(snapshot.line_count()), true);
            assert!(
                !guides.is_empty(),
                "展开删除块内的缩进内容应正常产出缩进引导线"
            );

            let last_line = Line::new(snapshot.line_count() - 1);
            let cursor = snapshot
                .line_cursor(last_line)
                .expect("文尾空行应可定位行游标");
            assert_eq!(
                cursor.line_content_range(),
                Some((snapshot.len_bytes().get(), 0)),
                "文尾空行的内容范围必须落在总字节末尾"
            );
            let trailing_source = cursor
                .source()
                .expect("文尾空行应由工作区内容节点承接，具备合法工作区源映射");
            assert_eq!(
                trailing_source.source_offset(),
                ByteOffset::new(working_text.len()),
                "文尾空行的源偏移必须等于工作区末尾，不得越界到删除块基线"
            );
            assert!(
                cursor.diff_row_status().is_none(),
                "文尾工作区空行不应携带删除块差异状态"
            );
        });
    }
}

#[gpui::test]
fn reordering_moves_expanded_deletions_with_their_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let root = singleton("a.rs", "a\nb", cx);
    let nested = singleton("src/b.rs", "x\ny", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(false, cx);
        buffer.inject_diffs(
            Some(vec![
                test_diff(root, "a.rs", "a\ndeleted\nb"),
                test_diff(nested, "src/b.rs", "x\nremoved\ny"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        buffer.toggle_diff_hunk_at(0, cx);
        assert_eq!(diff_hunk_expanded(buffer, cx), [true, false]);
        buffer.set_path_order(PathOrder::Tree, cx);
        assert_eq!(diff_hunk_expanded(buffer, cx), [false, true]);
        buffer.set_path_order(PathOrder::Natural, cx);
        assert_eq!(diff_hunk_expanded(buffer, cx), [true, false]);
    });
}
