use std::fs;

use gpui::TestAppContext;
use zcv_editor::ExcerptGap;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TextRange, TextRead, TransactionMetadata};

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
fn hunk_navigation_unfolds_target_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);

    let hunk_lines = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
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
    });

    // 折叠文件后，向上导航到变更块应自动展开文件。
    view.update(cx, |view, cx| {
        view.editor.update(cx, |editor, cx| {
            editor.set_file_folded(&file_path, true, cx)
        });
        assert!(view.editor.read(cx).is_file_folded(&file_path, cx));
        assert!(view.navigate_hunk(false, cx));
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[0]));
    });
}

#[gpui::test]
fn annotate_hunk_opens_draft_and_updates_summary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let (view, visual) =
        cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    for _ in 0..20 {
        visual.run_until_parked();
        let ready = view.read_with(visual, |view, cx| {
            let files = view.document.file_list().files.len();
            files > 0 && view.document.calculated_paths(cx).len() == files
        });
        if ready {
            break;
        }
    }
    let source = view.update(visual, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        snapshot.resolved_diff_hunks()[0].1.source.clone()
    });
    visual.update(|window, cx| {
        view.update(cx, |view, cx| view.annotate_hunk(source, window, cx));
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(
        visual.debug_bounds("annotation-draft").is_some(),
        "调用 annotate_hunk 应打开行内标注草稿"
    );
    visual.simulate_input("fix-this");
    visual.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    });
    visual.run_until_parked();
    view.read_with(visual, |view, cx| {
        let summary = view.overall_annotation_summary(cx);
        assert_eq!(
            summary,
            DiffAnnotationSummary {
                total: 1,
                pending: 1,
                needs_review: 0,
            }
        );
        let annotation = view
            .project
            .read(cx)
            .annotations_for_path(&file_path)
            .next()
            .expect("提交后应写入项目标注");
        assert_eq!(annotation.status, AnnotationStatus::Pending);
        assert_eq!(annotation.anchor.start_line, annotation.anchor.end_line);
        assert_eq!(annotation.body, "fix-this");
    });
}

#[gpui::test]
fn annotation_summary_and_navigation_unfold_target_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository(10);
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    wait_for_diff_ready(&view, cx);

    let (buffer, hunk_lines) = view.update(cx, |view, cx| {
        let buffer = view
            .document
            .diffs()
            .next()
            .expect("应存在工作区差异")
            .diff
            .read(cx)
            .working()
            .clone();
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let lines = snapshot
            .resolved_diff_hunks()
            .iter()
            .map(|(_, item)| resolved_hunk_visual_lines(item).start)
            .collect::<Vec<_>>();
        (buffer, lines)
    });
    let (r1, r2) = buffer.read_with(cx, |buffer, _| {
        let snapshot = buffer.text_snapshot();
        let l1 = snapshot.line_start(Line::new(1)).unwrap();
        let l2 = l1.checked_add(4).unwrap();
        let r1 = TextRange::new(l1, l2).unwrap();
        let l3 = snapshot.line_start(Line::new(16)).unwrap();
        let l4 = l3.checked_add(4).unwrap();
        let r2 = TextRange::new(l3, l4).unwrap();
        (r1, r2)
    });
    project.update(cx, |project, cx| {
        project.create_annotation(&file_path, r1, "first".into(), cx);
        project.create_annotation(&file_path, r2, "second".into(), cx);
    });
    cx.run_until_parked();

    // 编辑第一条标注覆盖的代码内部，使其进入 NeedsReview；pending 与 needs_review 必须互斥统计。
    buffer.update(cx, |buffer, cx| {
        let edit = Edit::insert(ByteOffset::new(r1.start().get() + 1), "x").unwrap();
        buffer
            .edit([edit], TransactionMetadata::default(), cx)
            .unwrap();
    });
    cx.run_until_parked();

    view.update(cx, |view, cx| {
        let summary = view.overall_annotation_summary(cx);
        assert_eq!(
            summary,
            DiffAnnotationSummary {
                total: 2,
                pending: 1,
                needs_review: 1,
            }
        );
        assert_eq!(view.file_annotation_summary(&file_path, cx), summary);

        view.editor.update(cx, |editor, cx| {
            editor.set_file_folded(&file_path, true, cx);
        });
        assert!(view.editor.read(cx).is_file_folded(&file_path, cx));
        // 首次从文首导航应自动展开文件并跳至第一条标注（修改块中工作区新增行位于删除行之后）。
        assert!(view.navigate_annotation(true, cx));
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[0] + 1));
        assert!(view.navigate_annotation(true, cx));
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[1] + 1));
    });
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
fn grouping_respects_manual_unfold(cx: &mut TestAppContext) {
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
            assert!(!view.editor.read(cx).is_file_folded(&lock, cx));
            if grouped {
                view.editor.update(cx, |editor, cx| {
                    <Editor as Item>::navigate_to_byte_range(editor, 0..0, cx)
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
