use std::{fs, sync::Arc};

use gpui::{AppContext, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};

use super::super::*;
use super::support::FailingWatcher;
use crate::test_support::{TestWatcher, test_languages, test_project};

#[gpui::test]
fn empty_project_has_no_worktree_or_project_services(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let project = cx.update(|cx| {
        cx.new(|cx| Project::empty_with_watcher(test_languages(), Arc::new(TestWatcher::new()), cx))
    });
    cx.read_entity(&project, |project, _| {
        assert!(!project.has_worktrees());
        assert!(project.main_root().is_none());
        assert!(project.try_git_store().is_none());
    });
}

#[gpui::test]
fn project_construction_survives_root_removed_after_validation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("项目根目录应可规范化");
    fs::remove_dir(directory.path()).expect("应移除已校验的项目根目录");

    let project = cx.new(|cx| {
        Project::new_with_normalized_roots(
            vec![root.clone()],
            Arc::new(FailingWatcher::new()),
            test_languages(),
            cx,
        )
    });
    cx.read_entity(&project, |project, _| {
        assert_eq!(project.main_root(), Some(root.as_path()));
    });
}

#[gpui::test]
fn multi_root_project_preserves_order_and_answers_root_queries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = tempfile::tempdir().expect("应创建第一个临时目录");
    let second = tempfile::tempdir().expect("应创建第二个临时目录");
    let first_root = AbsolutePathBuf::canonicalize(first.path()).expect("应可规范化");
    let second_root = AbsolutePathBuf::canonicalize(second.path()).expect("应可规范化");
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![
                first_root.as_path().to_path_buf(),
                second_root.as_path().to_path_buf(),
            ],
            Arc::new(TestWatcher::new()),
            test_languages(),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    cx.read_entity(&project, |project, _| {
        assert!(project.has_worktrees());
        assert_eq!(project.main_root(), Some(first_root.as_path()));
        assert_eq!(
            project.roots().collect::<Vec<_>>(),
            vec![first_root.as_path(), second_root.as_path()]
        );
        // 归属取最内层根；多根项目的相对路径前置根标签，所有根之外返回 None。
        let first_label = first_root
            .as_path()
            .file_name()
            .expect("临时项目根应有目录名");
        let nested = first_root.join("nested").join("a.rs");
        assert_eq!(
            project.root_for_path(nested.as_path()),
            Some(first_root.as_path())
        );
        assert_eq!(
            project.project_relative_path(nested.as_path()),
            Some(PathBuf::from(first_label).join("nested/a.rs"))
        );
        assert_eq!(
            project.project_relative_path(first_root.as_path()),
            Some(PathBuf::from(first_label))
        );
        assert_eq!(
            project.project_relative_path(Path::new("/definitely/outside")),
            None
        );
        assert_eq!(
            project.root_for_path(Path::new("/definitely/outside")),
            None
        );
    });
}

#[gpui::test]
fn project_paths_are_root_scoped_and_display_labels_disambiguate(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let first = directory.path().join("apps/frontend");
    let second = directory.path().join("packages/frontend");
    fs::create_dir_all(first.join("src")).expect("应创建第一个根");
    fs::create_dir_all(second.join("src")).expect("应创建第二个根");
    let first_file = first.join("src/main.rs");
    let second_file = second.join("src/main.rs");
    fs::write(&first_file, "first\n").expect("应创建第一个文件");
    fs::write(&second_file, "second\n").expect("应创建第二个文件");
    let first_root = AbsolutePathBuf::canonicalize(&first).expect("根应可规范化");
    let second_root = AbsolutePathBuf::canonicalize(&second).expect("根应可规范化");
    let first_file = AbsolutePathBuf::canonicalize(&first_file)
        .expect("文件应可规范化")
        .into_path_buf();
    let second_file = AbsolutePathBuf::canonicalize(&second_file)
        .expect("文件应可规范化")
        .into_path_buf();

    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![
                first_root.as_path().to_path_buf(),
                second_root.as_path().to_path_buf(),
            ],
            Arc::new(TestWatcher::new()),
            test_languages(),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    cx.read_entity(&project, |project, _| {
        assert!(project.has_multiple_roots());
        let first_display = project
            .display_path_for_path(&first_file)
            .expect("文件应属于第一个根");
        let second_display = project
            .display_path_for_path(&second_file)
            .expect("文件应属于第二个根");
        assert_eq!(first_display.relative(), second_display.relative());
        assert_eq!(first_display.root().id, ProjectRootId::new(1));
        assert_eq!(second_display.root().id, ProjectRootId::new(2));
        assert_eq!(first_display.root().label(), "apps/frontend");
        assert_eq!(second_display.root().label(), "packages/frontend");
        assert_eq!(
            first_display.to_path_buf(),
            PathBuf::from("apps/frontend/src/main.rs")
        );
        assert_eq!(
            project.project_relative_path(&first_file),
            Some(PathBuf::from("apps/frontend/src/main.rs"))
        );
        assert_eq!(
            project.project_relative_path(&second_file),
            Some(PathBuf::from("packages/frontend/src/main.rs"))
        );
        assert_eq!(
            project.project_relative_path(first_root.as_path()),
            Some(PathBuf::from("apps/frontend"))
        );
        assert_eq!(
            project.project_relative_path(second_root.as_path()),
            Some(PathBuf::from("packages/frontend"))
        );
    });

    // 根标签是派生值：移除重名根后，剩余根应收回最短唯一后缀。
    project
        .update(cx, |project, cx| {
            project.remove_worktree(second_root.as_path(), cx)
        })
        .expect("移除第二个根应成功");
    cx.read_entity(&project, |project, _| {
        assert_eq!(
            project
                .display_path_for_path(&first_file)
                .expect("第一个文件仍应属于根")
                .root()
                .label(),
            "frontend"
        );
    });
}

#[gpui::test]
fn add_and_remove_worktree_update_roots_and_emit_events(cx: &mut TestAppContext) {
    use std::{cell::RefCell, rc::Rc};

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = tempfile::tempdir().expect("应创建第一个临时目录");
    let second = tempfile::tempdir().expect("应创建第二个临时目录");
    let project = test_project(first.path().to_path_buf(), cx);
    let events = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = events.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&project, move |_, event: &ProjectEvent, _| {
            let label = match event {
                ProjectEvent::WorktreeAdded { root, .. } => format!("added:{}", root.display()),
                ProjectEvent::WorktreeRemoved { root, .. } => format!("removed:{}", root.display()),
                _ => return,
            };
            sink.borrow_mut().push(label);
        })
    });

    project
        .update(cx, |project, cx| {
            project.add_worktree(second.path().to_path_buf(), cx)
        })
        .expect("添加工作区根应成功");
    project
        .update(cx, |project, cx| {
            project.add_worktree(second.path().to_path_buf(), cx)
        })
        .expect_err("重复添加同一根应被拒绝");
    cx.read_entity(&project, |project, _| {
        assert_eq!(project.roots().count(), 2);
    });

    project
        .update(cx, |project, cx| project.remove_worktree(second.path(), cx))
        .expect("移除工作区根应成功");
    cx.run_until_parked();
    cx.read_entity(&project, |project, _| {
        assert_eq!(project.roots().count(), 1);
    });
    let events = events.borrow();
    assert_eq!(events.len(), 2, "添加与移除各发出一次工作区事件");
    assert!(events[0].starts_with("added:"));
    assert!(events[1].starts_with("removed:"));
}

#[gpui::test]
fn root_ids_are_not_reused_after_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = tempfile::tempdir().expect("应创建第一个临时目录");
    let second = tempfile::tempdir().expect("应创建第二个临时目录");
    let second_root = AbsolutePathBuf::canonicalize(second.path())
        .expect("第二个根应可规范化")
        .into_path_buf();
    let project = test_project(first.path().to_path_buf(), cx);

    project
        .update(cx, |project, cx| {
            project.add_worktree(second_root.clone(), cx)
        })
        .expect("添加工作区根应成功");
    cx.read_entity(&project, |project, _| {
        assert_eq!(
            project
                .display_path_for_path(&second_root.join("file.rs"))
                .map(|path| path.root().id),
            Some(ProjectRootId::new(2))
        );
    });

    project
        .update(cx, |project, cx| {
            project.remove_worktree(second_root.as_path(), cx)
        })
        .expect("移除工作区根应成功");
    project
        .update(cx, |project, cx| {
            project.add_worktree(second_root.clone(), cx)
        })
        .expect("重新添加工作区根应成功");
    cx.read_entity(&project, |project, _| {
        assert_eq!(
            project
                .display_path_for_path(&second_root.join("file.rs"))
                .map(|path| path.root().id),
            Some(ProjectRootId::new(3)),
            "移除后的根 id 不得复用"
        );
    });
}

#[gpui::test]
fn duplicate_roots_are_deduplicated_on_construction(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = directory.path().to_path_buf();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.clone(), root.clone(), root],
            Arc::new(TestWatcher::new()),
            test_languages(),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });
    cx.read_entity(&project, |project, _| {
        assert_eq!(project.roots().count(), 1);
    });
}
