use std::{fs, path::Path, process::Command};

use gpui::TestAppContext;

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, Line};

use super::{super::*, support::*};
use crate::test_support::{test_project, test_project_roots};

/// 把列（Unicode scalar 计数）钳制到文本中指定行的有效长度（行 0-based）。
///
/// Deleted 片段换算出的列来自 Git 修订行，工作区对应行可能因修改而变短，越界列会导致行列导航失败，必须钳制到行尾。
fn clamp_column_to_line(text: &Snapshot, line: usize, column: usize) -> usize {
    let line = line.min(text.line_count().saturating_sub(1));
    let line_chars = text
        .line_content(Line::new(line), None)
        .map_or(0, |content| content.len_chars());
    column.min(line_chars)
}

#[test]
fn project_diff_persistence_state_keeps_group_and_active_path() {
    let (kind, active_path) = project_diff_state(&serde_json::json!({
        "kind": "unstaged",
        "active_path": "src/main.rs",
    }))
    .expect("有效的项目差异状态应能恢复");
    assert_eq!(kind, ProjectDiffKind::Unstaged);
    assert_eq!(active_path, Some(PathBuf::from("src/main.rs")));

    assert!(project_diff_state(&serde_json::json!({ "kind": "unknown" })).is_err());
}

#[test]
fn clamp_column_to_line_caps_at_line_length() {
    let snapshot = Buffer::from_text(
        "abc\n一个很长的中文行\n".to_owned(),
        BufferConfig::default(),
    )
    .expect("测试 Buffer 应能创建")
    .snapshot();
    assert_eq!(clamp_column_to_line(&snapshot, 0, 0), 0);
    assert_eq!(clamp_column_to_line(&snapshot, 0, 99), 3, "列应钳制到行尾");
    assert_eq!(clamp_column_to_line(&snapshot, 1, 1), 1);
    assert_eq!(
        clamp_column_to_line(&snapshot, 1, 99),
        8,
        "中文行按字符计数钳制"
    );
    assert_eq!(
        clamp_column_to_line(&snapshot, 99, 5),
        0,
        "越界行钳制到最后一行"
    );
}

#[gpui::test]
fn open_diff_views_follow_active_repository(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first_dir = tempfile::tempdir().expect("应创建第一个临时仓库");
    let second_dir = tempfile::tempdir().expect("应创建第二个临时仓库");
    let first = canonical_root(first_dir.path());
    let second = canonical_root(second_dir.path());

    let prepare_repository = |root: &Path, label: &str| {
        run_in(root, &["git", "init", "-q", "-b", "master"]);
        run_in(root, &["git", "config", "user.email", "test@example.com"]);
        run_in(root, &["git", "config", "user.name", "Test User"]);
        fs::write(root.join("conflict.txt"), "base\n").expect("应写入冲突基准");
        fs::write(root.join("staged.txt"), "base\n").expect("应写入暂存基准");
        fs::write(root.join("unstaged.txt"), "base\n").expect("应写入未暂存基准");
        run_in(
            root,
            &["git", "add", "conflict.txt", "staged.txt", "unstaged.txt"],
        );
        run_in(root, &["git", "commit", "-q", "-m", "base"]);

        run_in(root, &["git", "checkout", "-q", "-b", "feature"]);
        fs::write(root.join("conflict.txt"), format!("{label} feature\n"))
            .expect("应写入 feature 内容");
        run_in(root, &["git", "add", "conflict.txt"]);
        run_in(root, &["git", "commit", "-q", "-m", "feature"]);

        run_in(root, &["git", "checkout", "-q", "master"]);
        fs::write(root.join("conflict.txt"), format!("{label} master\n"))
            .expect("应写入 master 内容");
        run_in(root, &["git", "add", "conflict.txt"]);
        run_in(root, &["git", "commit", "-q", "-m", "master"]);

        let merge = Command::new("git")
            .args(["merge", "feature"])
            .current_dir(root)
            .output()
            .expect("应执行合并");
        assert!(!merge.status.success(), "测试仓库应产生合并冲突");

        fs::write(root.join("staged.txt"), format!("{label} staged\n")).expect("应写入已暂存改动");
        run_in(root, &["git", "add", "staged.txt"]);
        fs::write(root.join("unstaged.txt"), format!("{label} unstaged\n"))
            .expect("应写入未暂存改动");
    };
    prepare_repository(&first, "first");
    prepare_repository(&second, "second");

    let project = test_project_roots(vec![first.clone(), second.clone()], cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    for _ in 0..20 {
        cx.run_until_parked();
        if cx.read_entity(&store, |store, _| store.repositories().count()) == 2 {
            break;
        }
    }
    assert_eq!(
        cx.read_entity(&store, |store, _| store.repositories().count()),
        2
    );
    store.update(cx, |store, cx| {
        store.set_active_repository(
            AbsolutePathBuf::new(first.clone()).expect("第一个仓库路径应为绝对路径"),
            cx,
        );
    });
    cx.run_until_parked();

    let staged = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project.clone(), cx));
    let unstaged = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    let conflict = cx.new(|cx| DiffView::new(ProjectDiffKind::Conflict, project, cx));
    for _ in 0..3 {
        cx.run_until_parked();
    }

    let projected_paths = |view: &Entity<DiffView>, cx: &mut TestAppContext| {
        view.update(cx, |view, cx| {
            view.multi_buffer.update(cx, |buffer, cx| {
                buffer
                    .snapshot(cx)
                    .excerpts()
                    .map(|excerpt| excerpt.path().to_path_buf())
                    .collect::<Vec<_>>()
            })
        })
    };
    assert_eq!(
        projected_paths(&staged, cx),
        vec![first.join("staged.txt")],
        "已暂存视图只应投影活动仓库的已暂存文件"
    );
    assert_eq!(
        projected_paths(&unstaged, cx),
        vec![first.join("unstaged.txt")],
        "未暂存视图只应投影活动仓库的未暂存文件"
    );
    assert_eq!(
        projected_paths(&conflict, cx),
        vec![first.join("conflict.txt")],
        "冲突视图只应投影活动仓库的冲突文件"
    );

    let grouping = store.read_with(cx, |store, _| store.diff_grouping());
    grouping.update(cx, |grouping, cx| {
        *grouping = DiffGrouping::Role;
        cx.notify();
    });
    staged.update(cx, |view, _| {
        view.pending_navigation = Some(PendingNavigation {
            path: first.join("staged.txt"),
            repository: Some(first.clone()),
        });
    });
    store.update(cx, |store, cx| {
        store.set_active_repository(
            AbsolutePathBuf::new(second.clone()).expect("第二个仓库路径应为绝对路径"),
            cx,
        );
    });
    for _ in 0..3 {
        cx.run_until_parked();
    }
    assert_eq!(
        cx.read_entity(&store, |store, _| store
            .active_repository_workdir()
            .map(Path::to_path_buf)),
        Some(second.clone()),
        "活动仓库应已切换到第二个仓库"
    );

    for view in [&staged, &unstaged, &conflict] {
        view.read_with(cx, |view, cx| {
            assert!(matches!(
                view.multi_buffer.read(cx).path_order(),
                PathOrder::Grouped(_)
            ))
        });
    }

    let second_name = second
        .file_name()
        .expect("第二个仓库应有名称")
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        projected_paths(&staged, cx),
        vec![second.join("staged.txt")],
        "切换活动仓库后已暂存视图应立即换到新仓库"
    );
    assert_eq!(
        projected_paths(&unstaged, cx),
        vec![second.join("unstaged.txt")],
        "切换活动仓库后未暂存视图应立即换到新仓库"
    );
    assert_eq!(
        projected_paths(&conflict, cx),
        vec![second.join("conflict.txt")],
        "切换活动仓库后冲突视图应立即换到新仓库"
    );
    staged.update(cx, |view, cx| {
        assert!(
            view.pending_navigation.is_none(),
            "旧仓库的待定位路径应被清理"
        );
        assert!(
            view.document.diffs().all(|subscription| !subscription
                .diff
                .read(cx)
                .path()
                .starts_with(&first)),
            "旧仓库的 diff 订阅应被释放"
        );
        assert_eq!(
            view.tab_content_text(cx),
            format!("已暂存更改 · {second_name}")
        );
    });
}

#[gpui::test]
fn pending_navigation_ends_when_discovery_confirms_no_repository(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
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
