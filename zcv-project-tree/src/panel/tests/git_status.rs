use std::{fs, process::Command, rc::Rc, slice};

use gpui::{AppContext, TestAppContext};

use zcv_actions::project_tree;
use zcv_git::FileStatus;
use zcv_project::GitStoreEvent;
use zcv_settings::{SettingsStore, UserSettings};

use super::support::*;

#[gpui::test]
fn git_status_events_update_row_colors(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 修改文件 → git 增量刷新 → StatusesChanged 事件 → 行颜色更新。
    let file = root.join("tracked.txt");
    fs::write(&file, "已修改\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&file), cx);
        });
    });
    cx.run_until_parked();

    let status = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == file)
            .and_then(|row| row.git_status)
    });
    assert!(
        status.is_some_and(|status| status.is_modified()),
        "行应携带 modified 状态"
    );
}

#[gpui::test]
fn unchanged_git_status_refresh_keeps_row_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    let file = root.join("tracked.txt");
    fs::write(&file, "已修改\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&file), cx);
        });
    });
    cx.run_until_parked();

    let before = cx.read_entity(&tree, |tree, _| tree.state.borrow().row_snapshot());
    // 状态未变化时再次刷新：不得重建行快照，否则会触发无意义整树重绘（视觉抖动）。
    tree.update(cx, |tree, cx| tree.refresh_git_statuses(cx));
    cx.run_until_parked();
    let after = cx.read_entity(&tree, |tree, _| tree.state.borrow().row_snapshot());
    assert!(
        Rc::ptr_eq(&before, &after),
        "Git 状态无变化时不应重建行快照"
    );
}

#[gpui::test]
fn irrelevant_git_events_do_not_rebuild_tree_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    let file = root.join("tracked.txt");
    fs::write(&file, "已修改\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&file), cx);
        });
    });
    cx.run_until_parked();

    let before = cx.read_entity(&tree, |tree, _| tree.state.borrow().row_snapshot());
    let status_before = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == file)
            .and_then(|row| row.git_status)
    });
    assert!(status_before.is_some_and(|status| status.is_modified()));

    // 与颜色无关的 Git 事件不得触发树重绘。
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |_, cx| {
            cx.emit(GitStoreEvent::JobsUpdated);
            cx.emit(GitStoreEvent::Head);
            cx.emit(GitStoreEvent::ActiveRepositoryChanged);
            cx.emit(GitStoreEvent::Statuses);
        });
    });
    cx.run_until_parked();

    let after = cx.read_entity(&tree, |tree, _| tree.state.borrow().row_snapshot());
    assert!(
        Rc::ptr_eq(&before, &after),
        "无关或状态未变化的 Git 事件不应重建行快照"
    );
    let status_after = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == file)
            .and_then(|row| row.git_status)
    });
    assert_eq!(status_before, status_after, "颜色状态不能在无关事件中丢失");
}

#[gpui::test]
fn git_status_events_color_directories_with_changed_children(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    // 建子目录并提交一个文件。
    let src = root.join("src");
    fs::create_dir_all(&src).expect("应创建目录");
    let src_file = src.join("main.rs");
    fs::write(&src_file, "fn main() {}\n").expect("应创建文件");
    let run = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .expect("应执行成功");
        assert!(output.status.success(), "git {:?} 失败", args);
    };
    run(&["add", "src/main.rs"]);
    run(&["commit", "-q", "-m", "add src"]);

    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 修改目录内文件 → 增量刷新 → 目录行聚合为 modified。
    fs::write(&src_file, "fn main() { println!(); }\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&src_file), cx);
        });
    });
    cx.run_until_parked();

    let status = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == src)
            .and_then(|row| row.git_status)
    });
    assert!(
        status.is_some_and(|status| status.is_modified()),
        "目录行应聚合子项状态"
    );
}

#[gpui::test]
fn expanding_directory_fills_git_status_for_new_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 回归：展开目录产生的新行此前未查询过，git 状态缓存需在展开时补齐。
    let (root, _temp) = test_git_repo();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("应创建目录");
    let sub_file = sub.join("untracked.txt");
    fs::write(&sub_file, "x\n").expect("应创建文件");

    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 展开 sub 目录（模拟 handle_tree_expand 的行重建路径）。
    // 行重建本身应携带 Git 状态，无需再补一次状态刷新。
    tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().expand(abs(sub.clone()));
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();

    let status = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == sub_file)
            .and_then(|row| row.git_status)
    });
    assert!(
        status.is_some_and(|status| matches!(status, FileStatus::Untracked)),
        "展开后新出现的文件行应补齐 git 状态"
    );
}

#[gpui::test]
fn activating_directory_fills_git_status_for_new_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 展开后的新行 git 状态需在激活时补齐。
    let (root, _temp) = test_git_repo();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("应创建目录");
    let sub_file = sub.join("untracked.txt");
    fs::write(&sub_file, "x\n").expect("应创建文件");

    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 键盘激活当前选中行。
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, _| {
            tree.state.borrow_mut().select(abs(sub.clone()));
        });
        tree.update(cx, |tree, cx| {
            tree.handle_tree_activate(&project_tree::Activate, window, cx);
        });
        TestView
    });

    let status = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == sub_file)
            .and_then(|row| row.git_status)
    });
    assert!(
        status.is_some_and(|status| matches!(status, FileStatus::Untracked)),
        "激活展开后新出现的文件行应补齐 git 状态"
    );
}

/// gitignored 目录（如 .gitignore 命中 tmp/）可展开，子项进入行模型并继承忽略状态淡显。
///
/// 回归：此前被忽略目录的展开被拦截（防 node_modules 撑爆行模型的旧方案）， 表现为"点了没反应"；现展开正常，重型目录由扫描排除名单治理。
#[gpui::test]
fn ignored_directory_expands_with_ignored_children(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join(".gitignore"), "tmp/\n").expect("应写入 .gitignore");
    let tmp = root.join("tmp");
    let child = tmp.join("cordis-tutorial");
    fs::create_dir_all(&child).expect("应创建 tmp/子目录");
    fs::write(child.join("note.md"), "x\n").expect("应创建文件");

    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 模拟鼠标/键盘逐级展开 tmp 与子目录。
    // 行重建本身应携带状态，被忽略项在首帧即可淡显，无需补状态刷新。
    tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().expand(abs(tmp.clone()));
        tree.state.borrow_mut().expand(abs(child.clone()));
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();

    let rows = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .map(|row| (row.path.clone(), row.is_ignored))
            .collect::<Vec<_>>()
    });
    // tmp、其子目录与文件都应进入行模型，且全部携带 Ignored 状态（淡显）。
    for expected in [&tmp, &child, &child.join("note.md")] {
        let found = rows
            .iter()
            .find(|(path, _)| path.as_path() == expected)
            .unwrap_or_else(|| panic!("{expected:?} 应在行模型中，实际：{rows:?}"));
        assert!(
            found.1,
            "{expected:?} 应标记为被忽略（淡显），实际：{:?}",
            found.1
        );
    }
}
