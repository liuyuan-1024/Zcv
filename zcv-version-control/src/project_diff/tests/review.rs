use std::{cell::Cell, fs, rc::Rc};

use gpui::TestAppContext;
use zcv_editor::ExcerptGap;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Edit, TextRange, TransactionMetadata};

use super::{
    super::{
        classify::{Role::*, noise, role},
        *,
    },
    support::*,
};
use crate::test_support::test_project;

fn wait_for_diff_ready(view: &Entity<DiffView>, cx: &mut TestAppContext) {
    for _ in 0..20 {
        cx.run_until_parked();
        let ready = view.read_with(cx, |view, cx| {
            let files = view.document.file_list().files.len();
            let calculated = view.document.calculated_paths(cx).len();
            files > 0 && calculated == files
        });
        if ready {
            break;
        }
    }
}

/// 构造包含单个文件、两个互相分离的变更块的仓库。
fn two_hunk_repository(gap: usize) -> (tempfile::TempDir, PathBuf, PathBuf) {
    // 首段覆盖 4 行，末段覆盖 5 行，中间恰好隐藏 gap 行。
    let mut base_lines = Vec::new();
    for i in 1..=gap + 9 {
        base_lines.push(format!("line {i}"));
    }
    let base_text = format!("{}\n", base_lines.join("\n"));

    let mut working_lines = base_lines;
    working_lines[1] = "line 2 modified".to_owned();
    working_lines[gap + 6] = format!("line {} modified", gap + 7);
    let working_text = format!("{}\n", working_lines.join("\n"));

    let (dir, root) = repository_with_files(&[("demo.rs", base_text.as_bytes())]);
    let file_path = root.join("demo.rs");
    fs::write(&file_path, working_text).expect("应写入包含两个变更块的工作区内容");
    (dir, root, file_path)
}

#[gpui::test]
fn hunk_and_file_review_states_aggregate_without_auto_folding(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);

    let sources: Vec<DiffHunkSource> = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2, "测试仓库应有两个独立变更块");
        hunks.into_iter().map(|(_, item)| item.source).collect()
    });

    // 标记第一个 hunk 为已审：总进度 1/2，文件级仍为 Unreviewed 且未折叠。
    view.update(cx, |view, cx| {
        view.toggle_hunk_reviewed(sources[0].clone(), cx);
        let summary = view.review.overall_summary(&view.document, cx);
        assert_eq!(summary.total_hunks, 2);
        assert_eq!(summary.reviewed_hunks, 1);
        assert_eq!(summary.stale_hunks, 0);
        assert_eq!(summary.file_state(), ReviewState::Unreviewed);
        assert_eq!(
            view.review.hunk_state(&sources[0], &view.document, cx),
            ReviewState::Reviewed
        );
        assert_eq!(
            view.review.hunk_state(&sources[1], &view.document, cx),
            ReviewState::Unreviewed
        );
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 标记第二个 hunk 后，文件级派生状态自动变为 Reviewed，仍不自动折叠。
    view.update(cx, |view, cx| {
        view.toggle_hunk_reviewed(sources[1].clone(), cx);
        let file_summary = view.review.file_summary(&file_path, &view.document, cx);
        assert_eq!(file_summary.reviewed_hunks, 2);
        assert_eq!(file_summary.file_state(), ReviewState::Reviewed);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 再次按文件级切换：取消全部已审，文件保持展开。
    view.update(cx, |view, cx| {
        view.toggle_file_reviewed(&file_path, cx);
        let file_summary = view.review.file_summary(&file_path, &view.document, cx);
        assert_eq!(file_summary.reviewed_hunks, 0);
        assert_eq!(file_summary.file_state(), ReviewState::Unreviewed);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 一键标记整个文件已审：全部 hunk 变为 Reviewed 且不自动折叠文件。
    view.update(cx, |view, cx| {
        view.toggle_file_reviewed(&file_path, cx);
        let file_summary = view.review.file_summary(&file_path, &view.document, cx);
        assert_eq!(file_summary.reviewed_hunks, 2);
        assert_eq!(file_summary.file_state(), ReviewState::Reviewed);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });
}

#[gpui::test]
fn editing_reviewed_hunk_marks_only_that_hunk_stale_and_recovers_on_revert(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);

    let working = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        let first_buffer_id = hunks[0].1.source.buffer_id;
        view.document
            .diff_for_buffer(first_buffer_id, cx)
            .unwrap()
            .diff
            .read(cx)
            .working()
            .clone()
    });

    // 一键标为已审，文件保持展开。
    view.update(cx, |view, cx| {
        view.toggle_file_reviewed(&file_path, cx);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    view.update(cx, |view, cx| {
        view.expand_current(false, true, cx);
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(snapshot.excerpts().count(), 1, "相交的两个窗口应合并");
        assert_eq!(
            view.review
                .overall_summary(&view.document, cx)
                .reviewed_hunks,
            2
        );
    });

    // 修改第一个 hunk 的内容；第二个 hunk 不受影响。
    working.update(cx, |buffer, cx| {
        let snapshot = buffer.text_snapshot();
        let line_slice = snapshot.slice_line(Line::new(1)).unwrap();
        let line_range = line_slice.range();
        let original = line_slice.as_str().to_owned();
        assert!(original.contains("line 2 modified"));
        let edit = Edit::replace(
            TextRange::new(line_range.start(), line_range.end()).unwrap(),
            "line 2 edited again\n",
        );
        buffer
            .edit([edit], TransactionMetadata::default(), cx)
            .expect("应成功修改第一个变更块");
    });
    wait_for_diff_ready(&view, cx);

    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        assert_eq!(
            snapshot.excerpts().count(),
            1,
            "DiffChanged 不得收回展开范围"
        );
        let first_state = view
            .review
            .hunk_state(&hunks[0].1.source, &view.document, cx);
        let second_state = view
            .review
            .hunk_state(&hunks[1].1.source, &view.document, cx);
        assert_eq!(
            first_state,
            ReviewState::Stale,
            "被修改的已审块必须转为待复审"
        );
        assert_eq!(
            second_state,
            ReviewState::Reviewed,
            "未修改的另一个已审块不得受影响"
        );
        let summary = view.review.overall_summary(&view.document, cx);
        assert_eq!(summary.total_hunks, 2);
        assert_eq!(summary.reviewed_hunks, 1);
        assert_eq!(summary.stale_hunks, 1);
        assert_eq!(summary.file_state(), ReviewState::Stale);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 将第一个 hunk 改回原已审内容：状态自动恢复为 Reviewed，文件保持展开。
    working.update(cx, |buffer, cx| {
        let snapshot = buffer.text_snapshot();
        let line_slice = snapshot.slice_line(Line::new(1)).unwrap();
        let line_range = line_slice.range();
        let edit = Edit::replace(
            TextRange::new(line_range.start(), line_range.end()).unwrap(),
            "line 2 modified\n",
        );
        buffer
            .edit([edit], TransactionMetadata::default(), cx)
            .expect("应成功将第一个变更块改回原已审内容");
    });
    wait_for_diff_ready(&view, cx);

    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        assert_eq!(
            view.review
                .hunk_state(&hunks[0].1.source, &view.document, cx),
            ReviewState::Reviewed,
            "内容改回原已审指纹后应自动恢复为已审"
        );
        let summary = view.review.overall_summary(&view.document, cx);
        assert_eq!(summary.total_hunks, 2);
        assert_eq!(summary.reviewed_hunks, 2);
        assert_eq!(summary.stale_hunks, 0);
        assert_eq!(summary.file_state(), ReviewState::Reviewed);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });
}

#[gpui::test]
fn unreviewed_navigation_skips_reviewed_and_unfolds_target_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);

    let (hunk_lines, sources) = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        let lines: Vec<usize> = hunks
            .iter()
            .map(|(_, item)| resolved_hunk_visual_lines(item).start)
            .collect();
        let sources: Vec<DiffHunkSource> = hunks.into_iter().map(|(_, item)| item.source).collect();
        (lines, sources)
    });

    // 标记第一个 hunk 为已审后，下一个未审应跳到第二个 hunk。
    view.update(cx, |view, cx| {
        view.toggle_hunk_reviewed(sources[0].clone(), cx);
        let jumped = view.navigate_hunk(true, true, cx);
        assert!(jumped, "仍有未审变更块时应能跳转");
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[1]));
    });

    // 折叠文件后，向上导航到未审 hunk 应自动展开文件。
    view.update(cx, |view, cx| {
        view.editor.update(cx, |editor, cx| {
            editor.set_file_folded(&file_path, true, cx)
        });
        assert!(view.editor.read(cx).is_file_folded(&file_path, cx));
        assert!(view.navigate_hunk(false, true, cx));
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[1]));
    });

    // 全部标为已审后，下一个未审应返回 false；普通 NextHunk 仍可跳转。
    view.update(cx, |view, cx| {
        view.toggle_hunk_reviewed(sources[1].clone(), cx);
        assert!(!view.navigate_hunk(true, true, cx));
        assert!(view.navigate_hunk(true, false, cx));
    });
}

#[gpui::test]
fn diff_calculation_notifies_observers_for_review_controls(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    let (_dir, root, _file_path) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    let notified = Rc::new(Cell::new(0usize));
    let notified_clone = notified.clone();
    let _subscription = cx.update(|cx| {
        cx.observe(&view, move |_, _| {
            notified_clone.set(notified_clone.get() + 1);
        })
    });

    wait_for_diff_ready(&view, cx);
    let summary = view.read_with(cx, |view, cx| {
        view.review.overall_summary(&view.document, cx)
    });
    assert_eq!(summary.total_hunks, 2);
    assert!(
        notified.get() > 0,
        "后台 diff 计算完成后必须通知观察者，以便工具栏刷新审查进度与按钮"
    );
}

#[gpui::test]
fn clicking_ten_line_gap_joins_both_windows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, _) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let (view, visual) =
        cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let bar = visual
        .debug_bounds("excerpt-context-controls")
        .expect("中间间隙应显示单个展开按钮");
    visual.simulate_click(bar.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    visual.refresh().unwrap();
    view.update(&mut *visual, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(snapshot.excerpts().count(), 1);
        assert_eq!(snapshot.resolved_diff_hunks().len(), 2);
    });
    assert!(visual.debug_bounds("excerpt-context-controls").is_none());
}

#[gpui::test]
fn scope_without_definition_expands_ten_lines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let base = (0..100).map(|n| format!("line {n}\n")).collect::<String>();
    let (_dir, root) = repository_with_files(&[("demo.txt", base.as_bytes())]);
    fs::write(
        root.join("demo.txt"),
        base.replace("line 50\n", "changed\n"),
    )
    .unwrap();
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);
    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let excerpt = snapshot.excerpts().next().unwrap();
        let (lines, total) = snapshot.excerpt_lines(&excerpt);
        assert_eq!(
            scope_expansion(
                &snapshot,
                &excerpt,
                ExcerptGap {
                    start: 0,
                    end: lines.start,
                    total
                }
            ),
            (38..48, false)
        );
        assert_eq!(
            scope_expansion(
                &snapshot,
                &excerpt,
                ExcerptGap {
                    start: lines.end,
                    end: total,
                    total
                }
            ),
            (53..63, false)
        );
        view.expand_current(true, true, cx);
        let after = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(
            after.excerpt_lines(&after.excerpts().next().unwrap()).0,
            38..63
        );
    });
    let working = view.read_with(cx, |view, cx| {
        view.document
            .diffs()
            .next()
            .unwrap()
            .diff
            .read(cx)
            .working()
            .clone()
    });
    working.update(cx, |buffer, cx| {
        let edit = Edit::insert(zcv_text::ByteOffset::new(0), "新增首行\n").unwrap();
        buffer
            .edit([edit], TransactionMetadata::default(), cx)
            .unwrap();
    });
    wait_for_diff_ready(&view, cx);
    for grouped in [true, false] {
        switch_grouping(&view, grouped, cx);
    }
    view.update(cx, |view, cx| {
        assert!(working.read(cx).is_dirty());
        assert_eq!(
            view.document
                .diffs()
                .next()
                .unwrap()
                .diff
                .read(cx)
                .working(),
            &working
        );
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let last = snapshot.last_excerpt().unwrap();
        assert_eq!(
            snapshot.excerpt_lines(&last).0,
            39..64,
            "新增首行后，原窗口应随源锚点整体移动"
        );
    });
}

#[gpui::test]
fn eleven_line_gap_offers_a_ten_line_step(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, _) = two_hunk_repository(11);
    let project = test_project(root, cx);
    let (view, visual) =
        cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let bar = visual.debug_bounds("excerpt-context-controls").unwrap();
    let down = gpui::point(bar.origin.x + gpui::px(20.), bar.center().y);
    visual.simulate_click(down, gpui::Modifiers::default());
    visual.run_until_parked();
    view.update(&mut *visual, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let windows = snapshot
            .excerpts()
            .map(|excerpt| snapshot.excerpt_lines(&excerpt).0)
            .collect::<Vec<_>>();
        assert_eq!(windows, vec![0..14, 15..20], "向下展开后应剩余一行间隙");
    });
}

#[test]
fn review_classification_uses_explicit_components_and_precedence() {
    for (path, reason) in [
        ("Cargo.lock", "锁文件"),
        ("p/package-lock.json", "锁文件"),
        ("app.min.js", "压缩产物"),
        ("a.css.map", "压缩产物"),
        ("tests/a.snap", "测试快照"),
        ("x.snap.new", "测试快照"),
    ] {
        assert_eq!(noise(Path::new(path)), Some(reason));
        assert_eq!(role(Path::new(path)), ConfigAndLock);
    }
    assert_eq!(noise(Path::new("custom.lock")), None);
    for (path, expected) in [
        ("src/lib.rs", Source),
        ("contests/a.rs", Source),
        ("tests/fixtures/foo.json", Test),
        ("a_test.rs", Test),
        ("test_a.py", Test),
        ("a.spec.ts", Test),
        ("Cargo.toml", ConfigAndLock),
        (".env.local", ConfigAndLock),
        ("docs/a.md", Docs),
        ("doc/a.json", Docs),
        ("tests/a.md", Docs),
    ] {
        assert_eq!(role(Path::new(path)), expected, "{path}");
    }
}

#[gpui::test]
fn grouping_preserves_review_and_respects_manual_unfold(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let tree = ["Cargo.lock", "README.md", "unit_test.rs", "z.rs"];
    let (_dir, root) = repository_with_files(&tree.map(|name| (name, b"before\n".as_slice())));
    for name in tree {
        fs::write(root.join(name), "after\n").unwrap();
    }
    let lock = root.join("Cargo.lock");
    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);
    view.update(cx, |view, cx| {
        assert_eq!(view.document.auto_fold_reason(&lock), Some("锁文件"));
        assert!(view.editor.read(cx).is_file_folded(&lock, cx));
        assert!(!view.editor.read(cx).is_file_folded(&root.join("z.rs"), cx));
        view.editor
            .update(cx, |editor, cx| editor.set_file_folded(&lock, false, cx));
    });
    view.update(cx, |view, cx| {
        view.refresh_files(cx);
        assert_eq!(view.document.auto_fold_reason(&lock), None);
        assert!(!view.editor.read(cx).is_file_folded(&lock, cx));
        view.toggle_file_reviewed(&root.join("z.rs"), cx);
    });
    for grouped in [true, false, true] {
        switch_grouping(&view, grouped, cx);
        view.update(cx, |view, cx| {
            let expected = if grouped {
                ["z.rs", "unit_test.rs", "Cargo.lock", "README.md"]
            } else {
                tree
            }
            .map(|name| root.join(name));
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            assert_eq!(
                snapshot
                    .excerpts()
                    .map(|e| e.path().to_path_buf())
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(
                view.document
                    .display_entries(cx)
                    .into_iter()
                    .map(|e| e.path)
                    .collect::<Vec<_>>(),
                expected
            );
            assert_eq!(
                view.review
                    .overall_summary(&view.document, cx)
                    .reviewed_hunks,
                1
            );
            assert!(!view.editor.read(cx).is_file_folded(&lock, cx));
            if grouped {
                view.editor.update(cx, |editor, cx| {
                    <Editor as Item>::navigate_to_byte_range(editor, 0..0, cx)
                });
                let hunks = snapshot.resolved_diff_hunks();
                assert_eq!(hunks.len(), 4);
                for (_, hunk) in &hunks[1..] {
                    assert!(view.navigate_hunk(true, true, cx));
                    assert_eq!(
                        view.current_cursor_line(cx),
                        Some(resolved_hunk_visual_lines(hunk).start)
                    );
                }
            }
        });
    }
}

fn switch_grouping(view: &Entity<DiffView>, grouped: bool, cx: &mut TestAppContext) {
    let grouping = view.read_with(cx, |view, cx| {
        view.project.read(cx).git_store().read(cx).diff_grouping()
    });
    grouping.update(cx, |mode, cx| {
        *mode = if grouped {
            DiffGrouping::Role
        } else {
            DiffGrouping::Tree
        };
        cx.notify();
    });
}
