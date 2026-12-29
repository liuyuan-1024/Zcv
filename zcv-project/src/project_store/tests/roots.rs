use std::{cell::RefCell, fs, rc::Rc, sync::Arc};

use gpui::{AppContext, TestAppContext};

use super::{super::*, support::*};
use crate::test_support::{TestWatcher, test_languages, test_project};

fn multi_root_project(roots: Vec<PathBuf>, cx: &mut TestAppContext) -> Entity<Project> {
    cx.new(|cx| {
        Project::new_with_watcher(roots, Arc::new(TestWatcher::new()), test_languages(), cx)
            .unwrap()
    })
}

#[gpui::test]
fn project_root_construction_edge_cases(cx: &mut TestAppContext) {
    init_settings(cx);

    // 1. 空工作区不含根与 git 服务。
    let empty = empty_project(cx);
    cx.read_entity(&empty, |p, _| {
        assert!(!p.has_worktrees());
        assert!(p.main_root().is_none());
        assert!(p.try_git_store().is_none());
    });

    // 2. 校验后被移除的目录仍可构造工作区。
    let vanished = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(vanished.path()).unwrap();
    fs::remove_dir(vanished.path()).unwrap();
    let project = cx.new(|cx| {
        Project::new_with_normalized_roots(
            vec![root.clone()],
            Arc::new(FailingWatcher::new()),
            test_languages(),
            cx,
        )
    });
    assert_eq!(
        project.read_with(cx, |p, _| p.main_root().map(Path::to_path_buf)),
        Some(root.into_path_buf())
    );

    // 3. 构造时自动去重重复根目录。
    let dir = tempfile::tempdir().unwrap();
    let dup = dir.path().to_path_buf();
    let dedup = multi_root_project(vec![dup.clone(), dup.clone(), dup], cx);
    assert_eq!(dedup.read_with(cx, |p, _| p.roots().count()), 1);
}

#[gpui::test]
fn multi_root_project_preserves_order_and_answers_root_queries(cx: &mut TestAppContext) {
    init_settings(cx);
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let first_root = AbsolutePathBuf::canonicalize(first.path()).unwrap();
    let second_root = AbsolutePathBuf::canonicalize(second.path()).unwrap();
    let project = multi_root_project(
        vec![
            first_root.as_path().to_path_buf(),
            second_root.as_path().to_path_buf(),
        ],
        cx,
    );

    cx.read_entity(&project, |p, _| {
        assert!(p.has_worktrees());
        assert_eq!(p.main_root(), Some(first_root.as_path()));
        assert_eq!(
            p.roots().collect::<Vec<_>>(),
            vec![first_root.as_path(), second_root.as_path()]
        );
        let first_label = first_root.as_path().file_name().unwrap().to_string_lossy();
        let nested = first_root.join("nested").join("a.rs");
        assert_eq!(
            p.root_for_path(nested.as_path()),
            Some(first_root.as_path())
        );
        assert_eq!(
            p.project_relative_path(nested.as_path()),
            Some(format!("{first_label}/nested/a.rs"))
        );
        assert_eq!(
            p.project_relative_path(first_root.as_path()),
            Some(first_label.into_owned())
        );
        assert_eq!(
            p.project_relative_path(Path::new("/definitely/outside")),
            None
        );
        assert_eq!(p.root_for_path(Path::new("/definitely/outside")), None);
    });
}

#[gpui::test]
fn project_paths_are_root_scoped_and_display_labels_disambiguate(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("apps/frontend");
    let second = dir.path().join("packages/frontend");
    for (root, body) in [(&first, "first\n"), (&second, "second\n")] {
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), body).unwrap();
    }
    let first_root = AbsolutePathBuf::canonicalize(&first).unwrap();
    let second_root = AbsolutePathBuf::canonicalize(&second).unwrap();
    let first_file = AbsolutePathBuf::canonicalize(&first.join("src/main.rs"))
        .unwrap()
        .into_path_buf();
    let second_file = AbsolutePathBuf::canonicalize(&second.join("src/main.rs"))
        .unwrap()
        .into_path_buf();

    let project = multi_root_project(
        vec![
            first_root.as_path().to_path_buf(),
            second_root.as_path().to_path_buf(),
        ],
        cx,
    );
    cx.read_entity(&project, |p, _| {
        assert!(p.has_multiple_roots());
        let d1 = p.display_path_for_path(&first_file).unwrap();
        let d2 = p.display_path_for_path(&second_file).unwrap();
        assert_eq!(d1.relative(), d2.relative());
        assert_eq!(d1.root().id, ProjectRootId::new(1));
        assert_eq!(d2.root().id, ProjectRootId::new(2));
        assert_eq!(d1.root().label(), "apps/frontend");
        assert_eq!(d2.root().label(), "packages/frontend");
        assert_eq!(d1.to_display_string(), "apps/frontend/src/main.rs");
        assert_eq!(
            p.project_relative_path(&first_file).as_deref(),
            Some("apps/frontend/src/main.rs")
        );
        assert_eq!(
            p.project_relative_path(&second_file).as_deref(),
            Some("packages/frontend/src/main.rs")
        );
        assert_eq!(
            p.project_relative_path(first_root.as_path()).as_deref(),
            Some("apps/frontend")
        );
        assert_eq!(
            p.project_relative_path(second_root.as_path()).as_deref(),
            Some("packages/frontend")
        );
    });

    // 移除重名根后，剩余根收回最短唯一后缀。
    project
        .update(cx, |p, cx| p.remove_worktree(second_root.as_path(), cx))
        .unwrap();
    assert_eq!(
        project.read_with(cx, |p, _| p
            .display_path_for_path(&first_file)
            .unwrap()
            .root()
            .label()
            .to_owned()),
        "frontend"
    );
}

#[gpui::test]
fn add_and_remove_worktree_update_roots_events_and_monotonic_ids(cx: &mut TestAppContext) {
    init_settings(cx);
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let second_root = AbsolutePathBuf::canonicalize(second.path())
        .unwrap()
        .into_path_buf();
    let project = test_project(first.path().to_path_buf(), cx);

    let events = Rc::new(RefCell::new(Vec::<String>::new()));
    let sink = events.clone();
    let _sub = cx.update(|cx| {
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
        .update(cx, |p, cx| p.add_worktree(second_root.clone(), cx))
        .unwrap();
    project
        .update(cx, |p, cx| p.add_worktree(second_root.clone(), cx))
        .unwrap_err();
    cx.read_entity(&project, |p, _| {
        assert_eq!(p.roots().count(), 2);
        assert_eq!(
            p.display_path_for_path(&second_root.join("file.rs"))
                .map(|d| d.root().id),
            Some(ProjectRootId::new(2))
        );
    });

    project
        .update(cx, |p, cx| p.remove_worktree(second_root.as_path(), cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(project.read_with(cx, |p, _| p.roots().count()), 1);
    assert_eq!(events.borrow().len(), 2);
    assert!(events.borrow()[0].starts_with("added:"));
    assert!(events.borrow()[1].starts_with("removed:"));

    // 重新添加同一目录时，根 id 单调递增不得复用。
    project
        .update(cx, |p, cx| p.add_worktree(second_root.clone(), cx))
        .unwrap();
    assert_eq!(
        project.read_with(cx, |p, _| {
            p.display_path_for_path(&second_root.join("file.rs"))
                .map(|d| d.root().id)
        }),
        Some(ProjectRootId::new(3))
    );
}
