use std::{fs, path::Path, process::Command, rc::Rc, slice};

use gpui::{AppContext, Entity, TestAppContext};

use zcv_actions::project_tree;
use zcv_git::FileStatus;
use zcv_project::{GitStoreEvent, Project};
use zcv_settings::{SettingsStore, UserSettings};

use super::{super::ProjectTreePanel, support::*};

fn row_git_status(
    tree: &Entity<ProjectTreePanel>,
    path: &Path,
    cx: &TestAppContext,
) -> Option<FileStatus> {
    cx.read_entity(tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == path)
            .and_then(|row| row.git_status)
    })
}

fn refresh_git_path(project: &Entity<Project>, path: &Path, cx: &mut TestAppContext) {
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&path.to_path_buf()), cx);
        });
    });
    cx.run_until_parked();
}

#[gpui::test]
fn git_status_updates_snapshot_stability_and_directory_aggregation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 修改文件触发状态更新；无变化刷新与无关 Git 事件不得重建行快照
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    let file = root.join("tracked.txt");
    fs::write(&file, "已修改\n").unwrap();
    refresh_git_path(&project, &file, cx);

    let status_before = row_git_status(&tree, &file, cx);
    assert!(status_before.is_some_and(|s| s.is_modified()));
    let snap_before = cx.read_entity(&tree, |t, _| t.state.borrow().row_snapshot());

    tree.update(cx, |t, cx| t.refresh_git_statuses(cx));
    cx.run_until_parked();
    assert!(Rc::ptr_eq(
        &snap_before,
        &cx.read_entity(&tree, |t, _| t.state.borrow().row_snapshot())
    ));

    project.update(cx, |p, cx| {
        p.git_store().update(cx, |_, cx| {
            cx.emit(GitStoreEvent::JobsUpdated);
            cx.emit(GitStoreEvent::Head);
            cx.emit(GitStoreEvent::ActiveRepositoryChanged);
            cx.emit(GitStoreEvent::Statuses);
        });
    });
    cx.run_until_parked();
    assert!(Rc::ptr_eq(
        &snap_before,
        &cx.read_entity(&tree, |t, _| t.state.borrow().row_snapshot())
    ));
    assert_eq!(row_git_status(&tree, &file, cx), status_before);

    // 2. 目录行聚合子项修改状态
    let (root, _temp) = test_git_repo();
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    let src_file = src.join("main.rs");
    fs::write(&src_file, "fn main() {}\n").unwrap();
    for args in [
        &["add", "src/main.rs"][..],
        &["commit", "-q", "-m", "add src"],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap()
                .success()
        );
    }
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    fs::write(&src_file, "fn main() { println!(); }\n").unwrap();
    refresh_git_path(&project, &src_file, cx);
    assert!(row_git_status(&tree, &src, cx).is_some_and(|s| s.is_modified()));
}

#[gpui::test]
fn expanding_activating_and_ignored_directories_populate_git_state(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 展开与键盘激活目录产生的新行均应补齐 git 状态
    for via_activate in [false, true] {
        let (root, _temp) = test_git_repo();
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        let sub_file = sub.join("untracked.txt");
        fs::write(&sub_file, "x\n").unwrap();
        let project = test_project(root, cx);
        let tree = cx.new(|cx| test_tree(project, cx));
        cx.run_until_parked();

        if via_activate {
            cx.add_window_view(|w, cx| {
                tree.update(cx, |t, cx| {
                    t.state.borrow_mut().select(abs(&sub));
                    t.handle_tree_activate(&project_tree::Activate, w, cx);
                });
                TestView
            });
        } else {
            tree.update(cx, |t, cx| {
                t.state.borrow_mut().expand(abs(&sub));
                t.rebuild_rows(cx);
            });
            cx.run_until_parked();
        }
        assert!(matches!(
            row_git_status(&tree, &sub_file, cx),
            Some(FileStatus::Untracked)
        ));
    }

    // 2. gitignored 目录可逐级展开且子项继承忽略态淡显
    let (root, _temp) = test_git_repo();
    fs::write(root.join(".gitignore"), "tmp/\n").unwrap();
    let tmp = root.join("tmp");
    let child = tmp.join("cordis-tutorial");
    let note = child.join("note.md");
    fs::create_dir_all(&child).unwrap();
    fs::write(&note, "x\n").unwrap();
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    cx.run_until_parked();
    tree.update(cx, |t, cx| {
        t.state.borrow_mut().expand(abs(&tmp));
        t.state.borrow_mut().expand(abs(&child));
        t.rebuild_rows(cx);
    });
    cx.run_until_parked();
    let rows = cx.read_entity(&tree, |t, _| {
        t.state
            .borrow()
            .rows()
            .iter()
            .map(|r| (r.path.clone(), r.is_ignored))
            .collect::<Vec<_>>()
    });
    for expected in [&tmp, &child, &note] {
        let found = rows
            .iter()
            .find(|(p, _)| p.as_path() == expected)
            .unwrap_or_else(|| panic!("{expected:?} 应在行模型中"));
        assert!(found.1, "{expected:?} 应标记为被忽略");
    }
}
