use std::fs;

use gpui::{ScrollDelta, ScrollEvent, TestAppContext, point, px};

use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_multi_buffer::MultiBufferOffset;
use zcv_text::ByteOffset;
use zcv_workspace::SearchableItem;

use super::{super::*, support::*};
use crate::test_support::test_project;

fn assert_all_utf8_chunks_readable(snapshot: &zcv_multi_buffer::MultiBufferSnapshot, text: &str) {
    for offset in 0..text.len() {
        if text.is_char_boundary(offset) {
            snapshot
                .chunk_at_byte(ByteOffset::new(offset).into())
                .expect("每个 UTF-8 边界都应能读取组合文本块");
        }
    }
}

#[gpui::test]
fn hunk_actions_keep_the_source_after_display_indices_change(cx: &mut TestAppContext) {
    init_settings(cx);
    let base = b"before\nold\nafter\n";
    let changed = b"before\nnew\nafter\n";
    for (kind, operation) in [
        (ProjectDiffKind::Unstaged, GitHunkOperation::Stage),
        (ProjectDiffKind::Staged, GitHunkOperation::Unstage),
        (ProjectDiffKind::Unstaged, GitHunkOperation::Restore),
    ] {
        let (_directory, root) = repository_with_files(&[("a.rs", base), ("b.rs", base)]);
        for name in ["a.rs", "b.rs"] {
            fs::write(root.join(name), changed).unwrap();
        }
        if kind == ProjectDiffKind::Staged {
            run_in(&root, &["git", "add", "."]);
        }
        let (project, view) = open_diff(kind, root.clone(), cx);
        let target = view.update(cx, |view, cx| {
            let hunks = view_snapshot(view, cx).resolved_diff_hunks();
            assert_eq!(hunks.len(), 2);
            hunks[1].1.source.clone()
        });
        view.read_with(cx, |view, cx| {
            let diff = view.document.diff_for_buffer(target.buffer_id, cx).unwrap();
            assert_eq!(diff.diff.read(cx).path(), &root.join("b.rs"));
        });

        run_in(
            &root,
            &[
                "git",
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "a.rs",
            ],
        );
        refresh_paths(&project, &[root.join(".git/index")], cx);
        view.update(cx, |view, cx| {
            let hunks = view_snapshot(view, cx).resolved_diff_hunks();
            assert_eq!(hunks.len(), 1, "前一个文件退出集合后必须更新显示索引");
            assert_eq!(hunks[0].1.source, target);
            view.apply_hunk_action(target.clone(), operation, cx);
        });
        cx.run_until_parked();
        let expected_index = if operation == GitHunkOperation::Stage {
            changed.as_slice()
        } else {
            base.as_slice()
        };
        assert_eq!(git_output(&root, &["show", ":b.rs"]), expected_index);
        let expected_working = if operation == GitHunkOperation::Restore {
            base.as_slice()
        } else {
            changed.as_slice()
        };
        assert_eq!(fs::read(root.join("b.rs")).unwrap(), expected_working);
        assert_eq!(fs::read(root.join("a.rs")).unwrap(), base);
    }
}

#[gpui::test]
fn created_file_and_pure_deletion_targets_stage_and_unstage_without_display_lookup(
    cx: &mut TestAppContext,
) {
    init_settings(cx);
    let (_directory, root) = repository_with_files(&[("deleted.txt", b"removed\n")]);
    fs::write(root.join("deleted.txt"), "").unwrap();
    fs::write(root.join("created.txt"), "created\n").unwrap();

    let project = test_project(root.clone(), cx);
    for (kind, operation) in [
        (ProjectDiffKind::Unstaged, GitHunkOperation::Stage),
        (ProjectDiffKind::Staged, GitHunkOperation::Unstage),
    ] {
        let view = cx.new(|cx| DiffView::new(kind, project.clone(), cx));
        park(cx);
        let targets = view.update(cx, |view, cx| {
            let hunks = view_snapshot(view, cx).resolved_diff_hunks();
            assert_eq!(hunks.len(), 2, "分组={kind:?}");
            let targets: Vec<_> = hunks.into_iter().map(|(_, h)| h.source).collect();
            assert!(targets[0].range.is_none(), "新增文件必须走整文件路径操作");
            let deletion = targets[1]
                .range
                .as_ref()
                .expect("纯删除必须保留行级源 hunk");
            let diff = &view
                .document
                .diff_for_buffer(targets[1].buffer_id, cx)
                .unwrap()
                .diff;
            let text = diff.read(cx).working().read(cx).text_snapshot();
            assert_eq!(
                deletion.start.resolve_in(&text).unwrap(),
                deletion.end.resolve_in(&text).unwrap()
            );
            targets
        });
        for target in targets {
            view.update(cx, |view, cx| view.apply_hunk_action(target, operation, cx));
            park(cx);
        }
        let status =
            String::from_utf8(git_output(&root, &["diff", "--cached", "--name-status"])).unwrap();
        if kind == ProjectDiffKind::Unstaged {
            assert!(
                status.contains("A\tcreated.txt") && status.contains("M\tdeleted.txt"),
                "{status}"
            );
        } else {
            assert!(status.is_empty(), "两个源目标都应取消暂存：{status}");
        }
    }
}

#[gpui::test]
fn partially_staged_file_has_distinct_staged_and_unstaged_views(cx: &mut TestAppContext) {
    init_settings(cx);
    let original: Vec<_> = (0..12).map(|line| format!("line{line}")).collect();
    let (_directory, root) = repository_with_files(&[(
        "partial.txt",
        format!("{}\n", original.join("\n")).as_bytes(),
    )]);
    let path = root.join("partial.txt");

    let mut staged = original;
    staged[2] = "已暂存内容".into();
    fs::write(&path, format!("{}\n", staged.join("\n"))).unwrap();
    run_in(&root, &["git", "add", "partial.txt"]);

    let mut worktree = staged;
    worktree[9] = "未暂存内容".into();
    fs::write(&path, format!("{}\n", worktree.join("\n"))).unwrap();

    let project = test_project(root, cx);
    let staged_view = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project.clone(), cx));
    let unstaged_view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    park(cx);

    let staged_text = view_text(&staged_view, cx);
    let unstaged_text = view_text(&unstaged_view, cx);
    assert!(staged_text.contains("已暂存内容") && !staged_text.contains("未暂存内容"));
    assert!(unstaged_text.contains("未暂存内容") && !unstaged_text.contains("line2"));

    for (view, read_only, title, icon) in [
        (&staged_view, true, "暂存区", "icons/lock.svg"),
        (&unstaged_view, false, "工作区", "icons/diff.svg"),
    ] {
        view.read_with(cx, |view, cx| {
            assert_eq!(view.multi_buffer.read(cx).is_read_only(), read_only);
            assert_eq!(view.editor.read(cx).supports_replace(cx), !read_only);
            assert_eq!(view.tab_content_text(cx), title);
            assert_eq!(view.tab_icon(cx).map(|i| i.to_string()), Some(icon.into()));
        });
    }
}

#[gpui::test]
fn staging_one_hunk_refreshes_the_projection_with_new_index(cx: &mut TestAppContext) {
    init_settings(cx);
    let original: Vec<_> = (0..30)
        .map(|line| format!("line{line} {}", "主".repeat(12)))
        .collect();
    let (_directory, root) = repository_with_files(&[(
        "two-hunks.txt",
        format!("{}\n", original.join("\n")).as_bytes(),
    )]);
    let mut changed = original;
    changed[3] = "第一个变更块".into();
    changed[25] = "第二个变更块".into();
    fs::write(
        root.join("two-hunks.txt"),
        format!("{}\n", changed.join("\n")),
    )
    .unwrap();

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root.clone(), cx);
    let (hunk_source, initial_version) = view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        (hunks[0].1.source.clone(), snapshot.version().get())
    });
    view.update(cx, |view, cx| {
        view.apply_hunk_action(hunk_source, GitHunkOperation::Stage, cx)
    });
    view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert_eq!(
            snapshot.resolved_diff_hunks().len(),
            1,
            "暂存操作视图应立即隐藏目标 hunk"
        );
        assert!(!text.contains("第一个变更块") && text.contains("第二个变更块"));
        assert_all_utf8_chunks_readable(&snapshot, &text);
    });
    for _ in 0..3 {
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            let snapshot = view_snapshot(view, cx);
            let text = String::from_utf8(snapshot.text_bytes()).unwrap();
            assert_all_utf8_chunks_readable(&snapshot, &text);
        });
    }

    let staged = String::from_utf8(git_output(
        &root,
        &["diff", "--cached", "--", "two-hunks.txt"],
    ))
    .unwrap();
    assert!(
        staged.contains("第一个变更块"),
        "index 必须包含该 hunk：{staged}"
    );
    view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 1);
        let diff = &view
            .document
            .diff_for_buffer(hunks[0].1.source.buffer_id, cx)
            .unwrap()
            .diff;
        assert!(
            diff.read(cx).snapshot().pending_hunks().is_empty(),
            "暂存完成后必须按新 index 重建 diff"
        );
        assert!(snapshot.version().get() > initial_version);
        assert_eq!(view.multi_buffer.update(cx, display_hunks).len(), 1);
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert!(!text.contains("第一个变更块") && text.contains("第二个变更块"));
        assert_all_utf8_chunks_readable(&snapshot, &text);
    });
}

#[gpui::test]
fn staging_first_hunk_keeps_last_deletion_visible_after_reopening(cx: &mut TestAppContext) {
    init_settings(cx);
    let original: Vec<_> = (0..30).map(|line| format!("line{line}")).collect();
    let (_directory, root) = repository_with_files(&[(
        "last-deletion.txt",
        format!("{}\n", original.join("\n")).as_bytes(),
    )]);
    let mut changed = original;
    changed[3] = "已修改的第一个块".into();
    changed.remove(29);
    fs::write(
        root.join("last-deletion.txt"),
        format!("{}\n", changed.join("\n")),
    )
    .unwrap();

    let (project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    let first = view.update(cx, |view, cx| {
        let hunks = view_snapshot(view, cx).resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[1].1.hunk.kind, DiffHunkKind::Deleted);
        hunks[0].1.source.clone()
    });
    view.update(cx, |view, cx| {
        view.apply_hunk_action(first, GitHunkOperation::Stage, cx)
    });
    park(cx);

    let assert_last_deletion = |view: &Entity<DiffView>, cx: &mut TestAppContext| {
        view.update(cx, |view, cx| {
            let snapshot = view_snapshot(view, cx);
            let hunks = snapshot.resolved_diff_hunks();
            assert_eq!(hunks.len(), 1, "暂存首块后必须保留最后的删除块");
            assert_eq!(hunks[0].1.hunk.kind, DiffHunkKind::Deleted);
            assert_eq!(hunks[0].1.hunk.staging, DiffHunkStaging::Unstaged);
            assert!(hunks[0].1.old_range.is_some());
            let text = String::from_utf8(snapshot.text_bytes()).unwrap();
            let offset = text.find("line29").expect("末行删除内容必须显示");
            let line = snapshot
                .byte_to_line(MultiBufferOffset::new(offset))
                .unwrap();
            let status = snapshot
                .line_cursor(line)
                .and_then(|c| c.diff_row_status())
                .unwrap();
            assert_eq!(status.kind, DiffHunkKind::Deleted);
            assert!(status.expanded);
        });
    };
    assert_last_deletion(&view, cx);
    let reopened = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    park(cx);
    assert_last_deletion(&reopened, cx);
}

#[gpui::test]
fn initially_staged_deleted_file_displays_old_side(cx: &mut TestAppContext) {
    init_settings(cx);
    let original: String = (0..98)
        .map(|line| format!("删除前的内容 {line}\n"))
        .collect();
    let (_directory, root) = repository_with_files(&[("deleted.txt", original.as_bytes())]);
    run_in(&root, &["git", "rm", "-q", "deleted.txt"]);

    let (_project, view) = open_diff(ProjectDiffKind::Staged, root, cx);
    view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].1.hunk.kind, DiffHunkKind::Deleted);
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert!(text.contains("删除前的内容 0") && text.contains("删除前的内容 97"));
    });
}

#[gpui::test]
fn staged_projection_refreshes_without_status_change_or_restart(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) = repository_with_files(&[("staged.txt", "原始内容\n".as_bytes())]);
    let path = root.join("staged.txt");
    fs::write(&path, "暂存甲\n").unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);
    let (project, view) = open_diff(ProjectDiffKind::Staged, root.clone(), cx);
    let store = project.read_with(cx, |p, _| p.git_store());
    let initial_status = store.read_with(cx, |s, _| s.status_for_path(&path).cloned());
    let source_id = view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        assert!(!snapshot.resolved_diff_hunks().is_empty());
        snapshot.excerpts().next().unwrap().buffer_id()
    });

    // 不打开工作区文件，只接收 index 监听事件；删除／恢复沿同一条源链推进。
    for expected in [Some("暂存乙\n"), None, Some("暂存丙\n")] {
        match expected {
            Some(text) => {
                fs::write(&path, text).unwrap();
                run_in(&root, &["git", "add", "staged.txt"]);
            }
            None => run_in(&root, &["git", "rm", "-q", "--cached", "staged.txt"]),
        }
        refresh_paths(&project, &[root.join(".git/index")], cx);
        if expected.is_some() {
            assert_eq!(
                store.read_with(cx, |s, _| s.status_for_path(&path).cloned()),
                initial_status
            );
        }
        view.update(cx, |view, cx| {
            let snapshot = view_snapshot(view, cx);
            let text = String::from_utf8(snapshot.text_bytes()).unwrap();
            assert!(text.contains(expected.unwrap_or("原始内容\n")), "{text}");
            assert!(!text.contains("暂存甲"));
            assert_eq!(snapshot.excerpts().next().unwrap().buffer_id(), source_id);
            let hunks = snapshot.resolved_diff_hunks();
            assert!(!hunks.is_empty());
            assert!(
                hunks
                    .iter()
                    .all(|(_, h)| h.hunk.staging == DiffHunkStaging::Staged)
            );
            assert!(
                view.document
                    .diffs()
                    .all(|s| s.diff.read(cx).is_current_version_calculated(cx))
            );
        });
    }
}

#[gpui::test]
fn head_change_updates_staged_projection_without_rebuilding_file_list(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) = repository_with_files(&[("staged.txt", "首次提交\n".as_bytes())]);
    let path = root.join("staged.txt");
    fs::write(&path, "第二次提交\n").unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);
    run_in(&root, &["git", "commit", "-qm", "second"]);
    fs::write(&path, "当前暂存\n").unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);

    let (project, view) = open_diff(ProjectDiffKind::Staged, root.clone(), cx);
    let (source_id, before) = view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        (
            snapshot.excerpts().next().unwrap().buffer_id(),
            String::from_utf8(snapshot.text_bytes()).unwrap(),
        )
    });
    assert!(before.contains("第二次提交") && before.contains("当前暂存"));

    run_in(&root, &["git", "reset", "--soft", "HEAD~1"]);
    refresh_paths(&project, &[root.join(".git/HEAD")], cx);
    view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert!(
            text.contains("首次提交") && text.contains("当前暂存") && !text.contains("第二次提交")
        );
        assert_eq!(snapshot.excerpts().next().unwrap().buffer_id(), source_id);
    });
}

#[gpui::test]
fn staging_the_visible_middle_file_preserves_the_scroll_boundary(cx: &mut TestAppContext) {
    init_settings(cx);
    let lines = |prefix: &str| {
        (0..250)
            .map(|i| format!("{prefix} {i}\n"))
            .collect::<String>()
    };
    let base = lines("base");
    let (_directory, root) = repository_with_files(&[
        ("a.txt", base.as_bytes()),
        ("b.txt", base.as_bytes()),
        ("c.txt", base.as_bytes()),
    ]);
    let changed = lines("changed");
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(root.join(name), &changed).unwrap();
    }
    let project = test_project(root.clone(), cx);
    let path = root.join("b.txt");
    let (view, visual) =
        cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    visual.run_until_parked();
    view.update(&mut *visual, |view, cx| view.move_to_path(path.clone(), cx));
    visual.refresh().unwrap();
    visual.simulate_event(ScrollEvent {
        position: point(px(300.), px(300.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
        ..Default::default()
    });
    visual.refresh().unwrap();
    let before = view.update(&mut *visual, |view, cx| {
        let before = view
            .editor
            .update(cx, <Editor as Item>::visible_source_anchor)
            .unwrap();
        let snapshot = view_snapshot(view, cx);
        let source = snapshot
            .excerpts()
            .find(|e| e.path() == path)
            .unwrap()
            .buffer_id();
        let target = snapshot
            .resolved_diff_hunks()
            .into_iter()
            .find(|(_, h)| h.source.buffer_id == source)
            .unwrap()
            .1
            .source;
        view.apply_hunk_action(target, GitHunkOperation::Stage, cx);
        before
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    view.update(&mut *visual, |view, cx| {
        assert!(
            !view
                .document
                .file_list()
                .files
                .iter()
                .any(|f| f.path == path)
        );
        assert!(view.pending_navigation.is_none());
        let after = view
            .editor
            .update(cx, <Editor as Item>::visible_source_anchor)
            .unwrap();
        let snapshot = view_snapshot(view, cx);
        assert_eq!(
            snapshot.anchor_offset(&before).unwrap(),
            snapshot.anchor_offset(&after).unwrap(),
            "源文件退出投影后应停在相邻结构边界，不能导航到集合第一项"
        );
    });
}
