use std::{fs, path::Path, process::Command};

use gpui::TestAppContext;

use zcv_text::{Buffer, BufferConfig, Line};

use super::{super::*, support::*};
use crate::test_support::{test_project, test_project_roots};

/// 把列（Unicode scalar 计数）钳制到文本中指定行的有效长度（行 0-based）。
fn clamp_column_to_line(text: &Snapshot, line: usize, column: usize) -> usize {
    let line = line.min(text.line_count().saturating_sub(1));
    let line_chars = text
        .line_content(Line::new(line), None)
        .map_or(0, |content| content.len_chars());
    column.min(line_chars)
}

#[test]
fn project_diff_persistence_state_and_column_clamping() {
    let (kind, active_path) = project_diff_state(&serde_json::json!({
        "kind": "unstaged",
        "active_path": "src/main.rs",
    }))
    .expect("有效的项目差异状态应能恢复");
    assert_eq!(kind, ProjectDiffKind::Unstaged);
    assert_eq!(active_path, Some(PathBuf::from("src/main.rs")));
    assert!(project_diff_state(&serde_json::json!({ "kind": "unknown" })).is_err());

    let snapshot = Buffer::from_text(
        "abc\n一个很长的中文行\n".to_owned(),
        BufferConfig::default(),
    )
    .unwrap()
    .snapshot();
    for (line, col, expected) in [(0, 0, 0), (0, 99, 3), (1, 1, 1), (1, 99, 8), (99, 5, 0)] {
        assert_eq!(clamp_column_to_line(&snapshot, line, col), expected);
    }
}

fn prepare_multi_state_repo(label: &str) -> (tempfile::TempDir, PathBuf) {
    let (dir, root) = repository_with_files(&[
        ("conflict.txt", b"base\n"),
        ("staged.txt", b"base\n"),
        ("unstaged.txt", b"base\n"),
    ]);
    run_in(&root, &["git", "checkout", "-q", "-b", "feature"]);
    fs::write(root.join("conflict.txt"), format!("{label} feature\n")).unwrap();
    run_in(&root, &["git", "add", "conflict.txt"]);
    run_in(&root, &["git", "commit", "-qm", "feature"]);

    run_in(&root, &["git", "checkout", "-q", "master"]);
    fs::write(root.join("conflict.txt"), format!("{label} master\n")).unwrap();
    run_in(&root, &["git", "add", "conflict.txt"]);
    run_in(&root, &["git", "commit", "-qm", "master"]);

    let merge = Command::new("git")
        .args(["merge", "feature"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(!merge.status.success(), "测试仓库应产生合并冲突");

    fs::write(root.join("staged.txt"), format!("{label} staged\n")).unwrap();
    run_in(&root, &["git", "add", "staged.txt"]);
    fs::write(root.join("unstaged.txt"), format!("{label} unstaged\n")).unwrap();
    (dir, root)
}

#[gpui::test]
fn open_diff_views_follow_active_repository(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_first_dir, first) = prepare_multi_state_repo("first");
    let (_second_dir, second) = prepare_multi_state_repo("second");

    let project = test_project_roots(vec![first.clone(), second.clone()], cx);
    let store = project.read_with(cx, |p, _| p.git_store());
    for _ in 0..20 {
        cx.run_until_parked();
        if store.read_with(cx, |s, _| s.repositories().count()) == 2 {
            break;
        }
    }
    assert_eq!(store.read_with(cx, |s, _| s.repositories().count()), 2);
    store.update(cx, |s, cx| {
        s.set_active_repository(AbsolutePathBuf::new(first.clone()).unwrap(), cx)
    });
    cx.run_until_parked();

    let staged = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project.clone(), cx));
    let unstaged = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    let conflict = cx.new(|cx| DiffView::new(ProjectDiffKind::Conflict, project, cx));
    park(cx);

    assert_eq!(view_paths(&staged, cx), vec![first.join("staged.txt")]);
    assert_eq!(view_paths(&unstaged, cx), vec![first.join("unstaged.txt")]);
    assert_eq!(view_paths(&conflict, cx), vec![first.join("conflict.txt")]);

    let grouping = store.read_with(cx, |s, _| s.diff_grouping());
    grouping.update(cx, |g, cx| {
        *g = DiffGrouping::Role;
        cx.notify();
    });
    staged.update(cx, |view, _| {
        view.pending_navigation = Some(PendingNavigation {
            path: first.join("staged.txt"),
            repository: Some(first.clone()),
        });
    });
    store.update(cx, |s, cx| {
        s.set_active_repository(AbsolutePathBuf::new(second.clone()).unwrap(), cx)
    });
    park(cx);
    assert_eq!(
        store.read_with(cx, |s, _| s
            .active_repository_workdir()
            .map(Path::to_path_buf)),
        Some(second.clone())
    );
    for view in [&staged, &unstaged, &conflict] {
        view.read_with(cx, |v, cx| {
            assert!(matches!(
                v.multi_buffer.read(cx).path_order(),
                PathOrder::Grouped(_)
            ))
        });
    }

    let second_name = second.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(view_paths(&staged, cx), vec![second.join("staged.txt")]);
    assert_eq!(view_paths(&unstaged, cx), vec![second.join("unstaged.txt")]);
    assert_eq!(view_paths(&conflict, cx), vec![second.join("conflict.txt")]);
    staged.update(cx, |view, cx| {
        assert!(
            view.pending_navigation.is_none(),
            "旧仓库的待定位路径应被清理"
        );
        assert!(
            view.document
                .diffs()
                .all(|s| !s.diff.read(cx).path().starts_with(&first))
        );
        assert_eq!(view.tab_content_text(cx), format!("暂存区 · {second_name}"));
    });
}

#[gpui::test]
fn pending_navigation_ends_when_discovery_confirms_no_repository(cx: &mut TestAppContext) {
    init_settings(cx);
    let directory = tempfile::tempdir().unwrap();
    let root = canonical_root(directory.path());
    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    view.update(cx, |view, cx| {
        view.move_to_path(root.join("missing.txt"), cx)
    });
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert!(
            view.pending_navigation.is_none(),
            "发现已完成且没有仓库时，待定位请求必须结束"
        );
        assert!(view.active_path(cx).is_none());
        assert!(view.file_buffers(cx).is_empty());
    });
}
