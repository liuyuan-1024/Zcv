use std::{fs, process::Command};

use gpui::{TestAppContext, px};

use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_multi_buffer::MultiBufferOffset;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::ByteOffset;
use zcv_workspace::SearchableItem;

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn hunk_actions_keep_the_source_after_display_indices_change(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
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
        let project = test_project(root.clone(), cx);
        let store = project.read_with(cx, |project, _| project.git_store());
        let view = cx.new(|cx| DiffView::new(kind, project.clone(), cx));
        cx.run_until_parked();
        let target = cx.update_entity(&view, |view, cx| {
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let hunks = snapshot.resolved_diff_hunks();
            assert_eq!(hunks.len(), 2);
            hunks[1].1.source.clone()
        });
        view.read_with(cx, |view, cx| {
            let diff = view
                .document
                .diff_for_buffer(target.buffer_id, cx)
                .expect("目标 hunk 必须对应已装配的源 diff");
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
        store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(&[root.join(".git/index")], cx)
        });
        cx.run_until_parked();
        view.update(cx, |view, cx| {
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let hunks = snapshot.resolved_diff_hunks();
            assert_eq!(hunks.len(), 1, "前一个文件退出集合后必须更新显示索引");
            assert_eq!(hunks[0].1.source, target);
            view.apply_hunk_action(target.clone(), operation, cx);
        });
        cx.run_until_parked();
        let output = Command::new("git")
            .args(["show", ":b.rs"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(output.status.success());
        let expected_index = if operation == GitHunkOperation::Stage {
            changed.as_slice()
        } else {
            base.as_slice()
        };
        assert_eq!(
            output.stdout, expected_index,
            "操作应作用于原来的 b.rs 源 hunk"
        );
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
fn restoring_all_files_updates_every_assembled_source(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let base = b"before\nold\nafter\n";
    let (_directory, root) = repository_with_files(&[("a.rs", base), ("b.rs", base)]);
    for name in ["a.rs", "b.rs"] {
        fs::write(root.join(name), "before\nnew\nafter\n").unwrap();
    }
    let (project, events) = project_with_file_events(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    let sources = view.read_with(cx, |view, cx| view.document.file_buffers(cx));
    assert_eq!(sources.len(), 2);
    view.update(cx, |view, cx| {
        assert_eq!(view.document.diffs().count(), 2);
        view.restore_all(cx);
    });
    cx.run_until_parked();
    for name in ["a.rs", "b.rs"] {
        assert_eq!(
            fs::read(root.join(name)).unwrap(),
            base,
            "重做全部应覆盖每个已装配文件"
        );
    }
    events
        .unbounded_send(
            ["a.rs", "b.rs"]
                .map(|name| {
                    zcv_fs_watch::PathEvent::new(
                        root.join(name),
                        Some(zcv_fs_watch::PathEventKind::Changed),
                    )
                    .unwrap()
                })
                .to_vec(),
        )
        .unwrap();
    cx.run_until_parked();
    for (source, _) in sources {
        source.read_with(cx, |source, _| {
            let snapshot = source.text_snapshot();
            let range = zcv_text::TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).unwrap();
            assert_eq!(
                snapshot.slice_text(range).unwrap().as_str().as_bytes(),
                base,
                "重做全部必须同步仍存活的源文档"
            );
        });
    }
}

#[gpui::test]
fn created_file_and_pure_deletion_targets_stage_and_unstage_without_display_lookup(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let deleted_path = root.join("deleted.txt");
    fs::write(&deleted_path, "removed\n").unwrap();
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(&deleted_path, "").unwrap();
    fs::write(root.join("created.txt"), "created\n").unwrap();

    let project = test_project(root.clone(), cx);
    for (kind, operation) in [
        (ProjectDiffKind::Unstaged, GitHunkOperation::Stage),
        (ProjectDiffKind::Staged, GitHunkOperation::Unstage),
    ] {
        let view = cx.new(|cx| DiffView::new(kind, project.clone(), cx));
        for _ in 0..3 {
            cx.run_until_parked();
        }
        let targets = cx.update_entity(&view, |view, cx| {
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let hunks = snapshot.resolved_diff_hunks();
            assert_eq!(
                hunks.len(),
                2,
                "分组={kind:?}，显示索引={:?}",
                snapshot.diff_display(),
            );
            let targets = hunks
                .into_iter()
                .map(|(_, hunk)| hunk.source)
                .collect::<Vec<_>>();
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
            for _ in 0..3 {
                cx.run_until_parked();
            }
        }
        let output = Command::new("git")
            .args(["diff", "--cached", "--name-status"])
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(output.status.success());
        let status = String::from_utf8(output.stdout).unwrap();
        if kind == ProjectDiffKind::Unstaged {
            assert!(
                status.contains("A\tcreated.txt"),
                "新增块应完成整文件暂存：{status}"
            );
            assert!(
                status.contains("M\tdeleted.txt"),
                "纯删除块应完成行级暂存：{status}"
            );
        } else {
            assert!(status.is_empty(), "两个源目标都应取消暂存：{status}");
        }
    }
}

#[gpui::test]
fn partially_staged_file_has_distinct_staged_and_unstaged_views(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("partial.txt");
    let original = (0..12)
        .map(|line| format!("line{line}"))
        .collect::<Vec<_>>();
    fs::write(&path, format!("{}\n", original.join("\n"))).expect("应创建文件");
    run_in(&root, &["git", "add", "partial.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);

    let mut staged = original.clone();
    staged[2] = "已暂存内容".into();
    fs::write(&path, format!("{}\n", staged.join("\n"))).expect("应写入暂存版本");
    run_in(&root, &["git", "add", "partial.txt"]);

    let mut worktree = staged;
    worktree[9] = "未暂存内容".into();
    fs::write(&path, format!("{}\n", worktree.join("\n"))).expect("应写入工作区版本");

    let project = test_project(root.clone(), cx);
    let staged_view = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project.clone(), cx));
    let unstaged_view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    cx.run_until_parked();
    cx.run_until_parked();

    let staged_text = cx.update_entity(&staged_view, |view, cx| {
        String::from_utf8(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes()),
        )
        .expect("已暂存投影应为 UTF-8")
    });
    let unstaged_text = cx.update_entity(&unstaged_view, |view, cx| {
        String::from_utf8(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes()),
        )
        .expect("未暂存投影应为 UTF-8")
    });

    assert!(staged_text.contains("已暂存内容"));
    assert!(!staged_text.contains("未暂存内容"));
    assert!(unstaged_text.contains("未暂存内容"));
    assert!(!unstaged_text.contains("line2"));
    cx.read_entity(&staged_view, |view, cx| {
        assert!(view.multi_buffer.read(cx).is_read_only());
        assert!(
            !view.editor.read(cx).supports_replace(cx),
            "只读的已暂存差异不应支持替换"
        );
        assert_eq!(view.tab_content_text(cx), "已暂存更改");
        assert_eq!(
            view.tab_icon(cx).map(|icon| icon.to_string()),
            Some("icons/lock.svg".into())
        );
    });
    cx.read_entity(&unstaged_view, |view, cx| {
        assert!(!view.multi_buffer.read(cx).is_read_only());
        assert!(
            view.editor.read(cx).supports_replace(cx),
            "可编辑的未暂存差异应支持替换"
        );
        assert_eq!(view.tab_content_text(cx), "未暂存更改");
        assert_eq!(
            view.tab_icon(cx).map(|icon| icon.to_string()),
            Some("icons/diff.svg".into())
        );
    });
}

#[gpui::test]
fn staging_one_hunk_refreshes_the_projection_with_new_index(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("two-hunks.txt");
    let original = (0..30)
        .map(|line| format!("line{line} {}", "主".repeat(12)))
        .collect::<Vec<_>>();
    fs::write(&path, format!("{}\n", original.join("\n"))).expect("应创建文件");
    run_in(&root, &["git", "add", "two-hunks.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);

    let mut changed = original;
    changed[3] = "第一个变更块".into();
    changed[25] = "第二个变更块".into();
    fs::write(&path, format!("{}\n", changed.join("\n"))).expect("应修改文件");

    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    cx.run_until_parked();
    cx.run_until_parked();

    let (hunk_source, initial_version) = cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        let hunk_source = hunks[0].1.source.clone();
        let version = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx).version().get());
        (hunk_source, version)
    });
    view.update(cx, |view, cx| {
        view.apply_hunk_action(hunk_source, GitHunkOperation::Stage, cx);
    });
    cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let text = String::from_utf8(snapshot.text_bytes()).expect("投影应为 UTF-8");
        assert_eq!(
            snapshot.resolved_diff_hunks().len(),
            1,
            "暂存操作视图应在后台 index 更新前立即隐藏目标 hunk"
        );
        assert!(
            !text.contains("第一个变更块"),
            "被暂存的 hunk 不应短暂以暂存样式留在操作视图中"
        );
        assert!(text.contains("第二个变更块"), "其他 hunk 应继续显示");
        for offset in 0..text.len() {
            if text.is_char_boundary(offset) {
                snapshot
                    .chunk_at_byte(ByteOffset::new(offset).into())
                    .expect("暂存 hunk 后应能读取组合文本块");
            }
        }
    });
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update_entity(&view, |view, cx| {
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let text = String::from_utf8(snapshot.text_bytes()).expect("投影应为 UTF-8");
            for offset in 0..text.len() {
                if text.is_char_boundary(offset) {
                    snapshot
                        .chunk_at_byte(ByteOffset::new(offset).into())
                        .expect("暂存 hunk 处理中应能读取组合文本块");
                }
            }
        });
    }

    let staged = Command::new("git")
        .args(["diff", "--cached", "--", "two-hunks.txt"])
        .current_dir(&root)
        .output()
        .expect("应执行 git diff --cached");
    let staged = String::from_utf8_lossy(&staged.stdout);
    assert!(
        staged.contains("第一个变更块"),
        "点击暂存后 index 必须包含该 hunk，实际 diff：{staged}"
    );
    cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 1, "暂存后未暂存视图只应剩第二个 hunk");
        let source = &hunks[0].1.source;
        let diff = &view
            .document
            .diff_for_buffer(source.buffer_id, cx)
            .expect("源 diff 应保留订阅")
            .diff;
        assert!(
            diff.read(cx).snapshot().pending_hunks().is_empty(),
            "暂存完成后必须按新 index 重建 diff，而不是靠旧 diff 的 pending 抑制"
        );
    });

    cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let text = String::from_utf8(snapshot.text_bytes()).expect("投影应为 UTF-8");
        assert!(
            snapshot.version().get() > initial_version,
            "暂存后投影必须按新 index 推进"
        );
        assert_eq!(view.multi_buffer.update(cx, display_hunks).len(), 1);
        assert!(!text.contains("第一个变更块"));
        assert!(text.contains("第二个变更块"));
        for offset in 0..text.len() {
            if text.is_char_boundary(offset) {
                snapshot
                    .chunk_at_byte(ByteOffset::new(offset).into())
                    .expect("暂存 hunk 后每个 UTF-8 边界都应能读取组合文本块");
            }
        }
    });
}

#[gpui::test]
fn staging_first_hunk_keeps_last_deletion_visible_after_reopening(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("last-deletion.txt");
    let original = (0..30)
        .map(|line| format!("line{line}"))
        .collect::<Vec<_>>();
    fs::write(&path, format!("{}\n", original.join("\n"))).expect("应创建文件");
    run_in(&root, &["git", "add", "last-deletion.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);

    let mut changed = original;
    changed[3] = "已修改的第一个块".into();
    changed.remove(29);
    fs::write(&path, format!("{}\n", changed.join("\n"))).expect("应修改文件");

    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    for _ in 0..3 {
        cx.run_until_parked();
    }
    let first = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[1].1.hunk.kind, DiffHunkKind::Deleted);
        hunks[0].1.source.clone()
    });
    view.update(cx, |view, cx| {
        view.apply_hunk_action(first, GitHunkOperation::Stage, cx);
    });
    for _ in 0..3 {
        cx.run_until_parked();
    }

    let assert_last_deletion = |view: &Entity<DiffView>, cx: &mut TestAppContext| {
        view.update(cx, |view, cx| {
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let hunks = snapshot.resolved_diff_hunks();
            assert_eq!(hunks.len(), 1, "暂存首块后必须保留最后的删除块");
            assert_eq!(hunks[0].1.hunk.kind, DiffHunkKind::Deleted);
            assert_eq!(hunks[0].1.hunk.staging, DiffHunkStaging::Unstaged);
            assert!(hunks[0].1.old_range.is_some(), "删除块的旧侧必须可见");
            let text = String::from_utf8(snapshot.text_bytes()).expect("投影应为 UTF-8");
            assert!(text.contains("line29"), "末行删除内容必须显示：{text:?}");
            let line = snapshot
                .byte_to_line(MultiBufferOffset::new(
                    text.find("line29").expect("旧侧行必须可定位"),
                ))
                .expect("旧侧偏移必须可转换为行");
            let status = snapshot
                .line_cursor(line)
                .and_then(|cursor| cursor.diff_row_status())
                .expect("旧侧行必须携带差异状态");
            assert_eq!(status.kind, DiffHunkKind::Deleted);
            assert!(status.expanded);
        });
    };
    assert_last_deletion(&view, cx);
    let reopened = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    for _ in 0..3 {
        cx.run_until_parked();
    }
    assert_last_deletion(&reopened, cx);
}

#[gpui::test]
fn initially_staged_deleted_file_displays_old_side(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("deleted.txt");
    let original = (0..98)
        .map(|line| format!("删除前的内容 {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&path, format!("{original}\n")).expect("应创建文件");
    run_in(&root, &["git", "add", "deleted.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    run_in(&root, &["git", "rm", "-q", "deleted.txt"]);

    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    for _ in 0..3 {
        cx.run_until_parked();
    }
    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 1, "已暂存删除文件必须保留删除块");
        assert_eq!(hunks[0].1.hunk.kind, DiffHunkKind::Deleted);
        let text = String::from_utf8(snapshot.text_bytes()).expect("投影应为 UTF-8");
        assert!(
            text.contains("删除前的内容 0"),
            "旧侧首行必须显示：{text:?}"
        );
        assert!(
            text.contains("删除前的内容 97"),
            "旧侧末行必须显示：{text:?}"
        );
    });
}

#[gpui::test]
fn staged_projection_refreshes_without_status_change_or_restart(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("staged.txt");
    fs::write(&path, "原始内容\n").unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(&path, "暂存甲\n").unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);
    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    cx.run_until_parked();
    let initial_status = store.read_with(cx, |store, _| store.status_for_path(&path).cloned());
    let source_id = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert!(!snapshot.resolved_diff_hunks().is_empty());
        snapshot.excerpts().next().unwrap().buffer_id()
    });

    // 不打开工作区文件，只接收 index 的文件监听事件；删除／恢复也沿同一条源链推进。
    for expected in [Some("暂存乙\n"), None, Some("暂存丙\n")] {
        match expected {
            Some(text) => {
                fs::write(&path, text).unwrap();
                run_in(&root, &["git", "add", "staged.txt"]);
            }
            None => run_in(&root, &["git", "rm", "-q", "--cached", "staged.txt"]),
        }
        store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(&[root.join(".git/index")], cx)
        });
        cx.run_until_parked();
        if expected.is_some() {
            assert_eq!(
                store.read_with(cx, |store, _| store.status_for_path(&path).cloned()),
                initial_status
            );
        }
        view.update(cx, |view, cx| {
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let text = String::from_utf8(snapshot.text_bytes()).unwrap();
            assert!(
                text.contains(expected.unwrap_or("原始内容\n")),
                "index 内容必须直接推进已打开的组合文档：{text}"
            );
            assert!(!text.contains("暂存甲"));
            assert_eq!(snapshot.excerpts().next().unwrap().buffer_id(), source_id);
            let hunks = snapshot.resolved_diff_hunks();
            assert!(!hunks.is_empty(), "刷新后必须保留 Git 差异高亮来源");
            assert!(
                hunks
                    .iter()
                    .all(|(_, hunk)| hunk.hunk.staging == DiffHunkStaging::Staged)
            );
            assert!(
                view.document.diffs().all(|subscription| subscription
                    .diff
                    .read(cx)
                    .is_current_version_calculated(cx))
            );
        });
    }
}

#[gpui::test]
fn head_change_updates_staged_projection_without_rebuilding_file_list(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("staged.txt");
    fs::write(&path, "首次提交\n").unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "first"]);
    fs::write(&path, "第二次提交\n").unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "second"]);
    fs::write(&path, "当前暂存\n").unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);

    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    cx.run_until_parked();
    let (source_id, before) = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        (
            snapshot.excerpts().next().unwrap().buffer_id(),
            String::from_utf8(snapshot.text_bytes()).unwrap(),
        )
    });
    assert!(before.contains("第二次提交"));
    assert!(before.contains("当前暂存"));

    run_in(&root, &["git", "reset", "--soft", "HEAD~1"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join(".git/HEAD")], cx)
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert!(text.contains("首次提交"));
        assert!(text.contains("当前暂存"));
        assert!(!text.contains("第二次提交"));
        assert_eq!(snapshot.excerpts().next().unwrap().buffer_id(), source_id);
    });
}

#[gpui::test]
fn staging_the_visible_middle_file_preserves_the_scroll_boundary(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, point};
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    let text = |prefix: &str, lines| {
        (0..lines)
            .map(|line| format!("{prefix} {line}\n"))
            .collect::<String>()
    };
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(root.join(name), text("base", 250)).unwrap();
    }
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-qm", "建立多文件基准"]);
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(root.join(name), text("changed", 250)).unwrap();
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
            .update(cx, |editor, cx| {
                <Editor as Item>::visible_source_anchor(editor, cx)
            })
            .unwrap();
        let target = view.multi_buffer.update(cx, |buffer, cx| {
            let snapshot = buffer.snapshot(cx);
            let source = snapshot
                .excerpts()
                .find(|excerpt| excerpt.path() == path)
                .unwrap()
                .buffer_id();
            snapshot
                .resolved_diff_hunks()
                .into_iter()
                .find(|(_, hunk)| hunk.source.buffer_id == source)
                .unwrap()
                .1
                .source
        });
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
                .any(|file| file.path == path)
        );
        assert!(view.pending_navigation.is_none());
        let after = view
            .editor
            .update(cx, |editor, cx| {
                <Editor as Item>::visible_source_anchor(editor, cx)
            })
            .unwrap();
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(
            snapshot.anchor_offset(&before).unwrap(),
            snapshot.anchor_offset(&after).unwrap(),
            "源文件退出投影后应停在相邻结构边界，不能导航到集合第一项"
        );
    });
}
