use std::{fs, iter};

use gpui::{Modifiers, TestAppContext, point, px};
use zcv_editor::ExcerptGap;
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

use super::{
    super::{
        classify::{NoiseKind, Role::*, noise, role},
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
            files > 0 && view.document.calculated_paths(cx).len() == files
        });
        if ready {
            break;
        }
    }
}

/// 构造包含单个文件、两个互相分离的变更块的仓库（中间恰好隐藏 gap 行）。
fn two_hunk_repository(gap: usize) -> (tempfile::TempDir, PathBuf, PathBuf) {
    let base_lines: Vec<_> = (1..=gap + 9).map(|i| format!("line {i}")).collect();
    let base_text = format!("{}\n", base_lines.join("\n"));

    let mut working_lines = base_lines;
    working_lines[1] = "line 2 modified".to_owned();
    working_lines[gap + 6] = format!("line {} modified", gap + 7);
    let working_text = format!("{}\n", working_lines.join("\n"));

    let (dir, root) = repository_with_files(&[("demo.rs", base_text.as_bytes())]);
    let file_path = root.join("demo.rs");
    fs::write(&file_path, working_text).unwrap();
    (dir, root, file_path)
}

fn switch_grouping(view: &Entity<DiffView>, grouped: bool, cx: &mut TestAppContext) {
    let grouping = view.read_with(cx, |v, cx| {
        v.project.read(cx).git_store().read(cx).diff_grouping()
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

#[gpui::test]
fn hunk_navigation_unfolds_target_file(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_dir, root, file_path) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);

    let hunk_lines = view.update(cx, |view, cx| {
        let hunks = view_snapshot(view, cx).resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        hunks
            .iter()
            .map(|(_, item)| resolved_hunk_visual_lines(item).start)
            .collect::<Vec<_>>()
    });

    view.update(cx, |view, cx| {
        assert!(view.navigate_hunk(true, cx));
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[0]));
        assert!(view.navigate_hunk(true, cx));
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[1]));

        // 折叠文件后，向上导航到变更块应自动展开文件。
        view.editor
            .update(cx, |e, cx| e.set_file_folded(&file_path, true, cx));
        assert!(view.editor.read(cx).is_file_folded(&file_path, cx));
        assert!(view.navigate_hunk(false, cx));
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[0]));
    });
}

#[gpui::test]
fn gap_controls_join_ten_line_gap_and_step_eleven_line_gap(cx: &mut TestAppContext) {
    init_settings(cx);
    for (gap, click_left_step, expected_windows, expect_bar_gone) in [
        (10, false, iter::once(0..19).collect(), true),
        (11, true, vec![0..14, 15..20], false),
    ] {
        let (_dir, root, _) = two_hunk_repository(gap);
        let project = test_project(root, cx);
        let (view, visual) =
            cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
        visual.run_until_parked();
        visual.refresh().unwrap();
        let bar = visual
            .debug_bounds("excerpt-context-controls")
            .expect("中间间隙应显示展开按钮");
        let click_at = if click_left_step {
            point(bar.origin.x + px(20.), bar.center().y)
        } else {
            bar.center()
        };
        visual.simulate_click(click_at, Modifiers::default());
        visual.run_until_parked();
        visual.refresh().unwrap();
        view.update(&mut *visual, |view, cx| {
            let snapshot = view_snapshot(view, cx);
            let windows: Vec<_> = snapshot
                .excerpts()
                .map(|e| snapshot.excerpt_lines(&e).0)
                .collect();
            assert_eq!(windows, expected_windows);
            assert_eq!(snapshot.resolved_diff_hunks().len(), 2);
        });
        assert_eq!(
            visual.debug_bounds("excerpt-context-controls").is_none(),
            expect_bar_gone
        );
    }
}

#[gpui::test]
fn scope_without_definition_expands_ten_lines(cx: &mut TestAppContext) {
    init_settings(cx);
    let base: String = (0..100).map(|n| format!("line {n}\n")).collect();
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
        let snapshot = view_snapshot(view, cx);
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
        view.document.expand(&excerpt, 38..63, true, cx);
        let after = view_snapshot(view, cx);
        assert_eq!(
            after.excerpt_lines(&after.excerpts().next().unwrap()).0,
            38..63
        );
    });
    let working = view.read_with(cx, |v, cx| {
        v.document
            .diffs()
            .next()
            .unwrap()
            .diff
            .read(cx)
            .working()
            .clone()
    });
    working.update(cx, |buffer, cx| {
        let edit = Edit::insert(ByteOffset::ZERO, "新增首行\n").unwrap();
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
        let snapshot = view_snapshot(view, cx);
        let last = snapshot.last_excerpt().unwrap();
        assert_eq!(
            snapshot.excerpt_lines(&last).0,
            39..64,
            "新增首行后原窗口应随源锚点整体移动"
        );
    });
}

#[test]
fn review_classification_uses_explicit_components_and_precedence() {
    for (path, reason) in [
        ("Cargo.lock", NoiseKind::Lockfile),
        ("p/package-lock.json", NoiseKind::Lockfile),
        ("app.min.js", NoiseKind::Minified),
        ("a.css.map", NoiseKind::Minified),
        ("tests/a.snap", NoiseKind::Snapshot),
        ("x.snap.new", NoiseKind::Snapshot),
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
fn grouping_respects_manual_unfold(cx: &mut TestAppContext) {
    init_settings(cx);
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
        assert_eq!(
            view.document.auto_fold_reason(&lock),
            Some(NoiseKind::Lockfile)
        );
        assert!(view.editor.read(cx).is_file_folded(&lock, cx));
        assert!(!view.editor.read(cx).is_file_folded(&root.join("z.rs"), cx));
        view.editor
            .update(cx, |e, cx| e.set_file_folded(&lock, false, cx));
    });
    view.update(cx, |view, cx| {
        view.refresh_files(cx);
        assert_eq!(view.document.auto_fold_reason(&lock), None);
        assert!(!view.editor.read(cx).is_file_folded(&lock, cx));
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
            let snapshot = view_snapshot(view, cx);
            let excerpt_paths: Vec<_> = snapshot
                .excerpts()
                .map(|e| e.path().to_path_buf())
                .collect();
            let entry_paths: Vec<_> = view
                .document
                .display_entries(cx)
                .into_iter()
                .map(|e| e.path)
                .collect();
            assert_eq!(excerpt_paths, expected);
            assert_eq!(entry_paths, expected);
            assert!(!view.editor.read(cx).is_file_folded(&lock, cx));
            if grouped {
                view.editor.update(cx, |e, cx| {
                    <Editor as Item>::navigate_to_byte_range(e, 0..0, cx)
                });
                let hunks = snapshot.resolved_diff_hunks();
                assert_eq!(hunks.len(), 4);
                for (_, hunk) in &hunks[1..] {
                    assert!(view.navigate_hunk(true, cx));
                    assert_eq!(
                        view.current_cursor_line(cx),
                        Some(resolved_hunk_visual_lines(hunk).start)
                    );
                }
            }
        });
    }
}
