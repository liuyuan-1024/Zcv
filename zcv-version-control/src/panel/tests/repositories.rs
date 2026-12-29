use std::{cell::Cell, fs, path::Path};

use gpui::{TestAppContext, VisualTestContext, px, size};
use zcv_git::FileStatus;

use super::{super::*, support::*};
use crate::{
    branch_picker::GitBranchAction,
    test_support::{test_project, test_project_roots},
};

fn active_workdir(
    cx: &VisualTestContext,
    store: &Entity<zcv_project::GitStore>,
) -> Option<PathBuf> {
    store.read_with(cx, |s, _| {
        s.active_repository_workdir().map(Path::to_path_buf)
    })
}

#[test]
fn active_tree_filters_by_active_and_nested_repository() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let vendor = root.join("vendor");
    let other = absolute(PathBuf::from("/other")).into_path_buf();

    let outer = snapshot(&[("vendor/lib.rs", FileStatus::Untracked)]);
    let inner = snapshot(&[("lib.rs", FileStatus::Untracked)]);
    let nested = [
        (root.as_path(), Some(&outer)),
        (vendor.as_path(), Some(&inner)),
    ];
    let keys = |active| {
        entry_keys(&flatten_rows(
            &build_section_trees(Some(active), nested.into_iter()),
            &HashSet::new(),
            &HashSet::new(),
            None,
        ))
    };
    assert!(keys(root.as_path()).is_empty());
    assert_eq!(
        keys(vendor.as_path()),
        vec![(ProjectDiffKind::Unstaged, "lib.rs".into())]
    );

    let first = snapshot(&[("README.md", FileStatus::Untracked)]);
    let second = snapshot(&[("lib.rs", FileStatus::Untracked)]);
    let siblings = [
        (root.as_path(), Some(&first)),
        (other.as_path(), Some(&second)),
    ];
    let sibling_keys = |active| {
        entry_keys(&flatten_rows(
            &build_section_trees(Some(active), siblings.into_iter()),
            &HashSet::new(),
            &HashSet::new(),
            None,
        ))
    };
    assert_eq!(
        sibling_keys(root.as_path()),
        vec![(ProjectDiffKind::Unstaged, "README.md".into())]
    );
    assert_eq!(
        sibling_keys(other.as_path()),
        vec![(ProjectDiffKind::Unstaged, "lib.rs".into())]
    );
}

#[gpui::test]
fn repository_picker_switches_tree_stats_commit_and_graph_to_selected_repository(
    cx: &mut TestAppContext,
) {
    init_test_context(cx);
    let (root_a, _temp_a) = test_repo();
    let (root_b, _temp_b) = test_repo();
    fs::write(root_a.join("only_a.txt"), "A\n").unwrap();
    fs::write(root_b.join("only_b.txt"), "B\n").unwrap();
    run_in(&root_b, &["git", "add", "tracked.txt"]);

    let opened_graph = Rc::new(Cell::new(0));
    let cb_graph = opened_graph.clone();
    let project = test_project_roots(vec![root_a.clone(), root_b.clone()], cx);
    let git_store = project.read_with(cx, |p, _| p.git_store());
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        cx.subscribe_in(
            &cx.entity(),
            window,
            move |_, _, event: &VersionControlEvent, _, _| {
                if matches!(event, VersionControlEvent::OpenGraph) {
                    cb_graph.set(cb_graph.get() + 1);
                }
            },
        )
        .detach();
        panel
    });
    cx.simulate_resize(size(px(420.), px(740.)));
    cx.run_until_parked();
    cx.run_until_parked();

    let workdir_a = AbsolutePathBuf::canonicalize(&root_a).unwrap();
    let workdir_b = AbsolutePathBuf::canonicalize(&root_b).unwrap();
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(workdir_a.as_path())
    );
    let entries = panel.read_with(cx, |p, _| section_entries(p));
    assert!(
        entries.iter().any(|(_, n)| n == "only_a.txt")
            && !entries.iter().any(|(_, n)| n == "only_b.txt")
    );

    flush_frame(cx);
    click_bounds(cx, "version-control-repository-button");
    cx.run_until_parked();
    click_bounds(cx, "picker-match-1");
    cx.run_until_parked();
    cx.run_until_parked();

    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(workdir_b.as_path())
    );
    let entries = panel.read_with(cx, |p, _| section_entries(p));
    assert!(
        entries.iter().any(|(_, n)| n == "only_b.txt")
            && !entries.iter().any(|(_, n)| n == "only_a.txt")
    );

    panel.update(cx, |p, cx| {
        p.commit_states[&workdir_b]
            .editor
            .update(cx, |e, cx| e.set_text("提交 B 的修改", cx));
    });
    flush_frame(cx);
    click_bounds(cx, "version-control-commit-button");
    cx.run_until_parked();
    cx.run_until_parked();
    let repo_msg = |cx: &VisualTestContext, workdir: &AbsolutePathBuf| {
        git_store.read_with(cx, |s, _| {
            s.repositories()
                .find(|(p, _)| *p == workdir.as_path())
                .unwrap()
                .1
                .ready()
                .unwrap()
                .last_commit_message
                .clone()
        })
    };
    assert_eq!(repo_msg(cx, &workdir_a).as_deref(), Some("initial"));
    assert_eq!(repo_msg(cx, &workdir_b).as_deref(), Some("提交 B 的修改"));
    assert_eq!(
        panel.read_with(cx, |p, cx| p.commit_states[&workdir_b]
            .editor
            .read(cx)
            .text(cx)),
        ""
    );

    click_bounds(cx, "version-control-uncommit-button");
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(repo_msg(cx, &workdir_b).as_deref(), Some("initial"));
    assert_eq!(
        panel.read_with(cx, |p, cx| p.commit_states[&workdir_b]
            .editor
            .read(cx)
            .text(cx)),
        "提交 B 的修改"
    );

    click_bounds(cx, "version-control-git-graph-button");
    assert_eq!(opened_graph.get(), 1);
}

#[gpui::test]
fn repository_switch_preserves_drafts_and_removal_falls_back_to_remaining_repository(
    cx: &mut TestAppContext,
) {
    init_test_context(cx);
    let (root_a, _temp_a) = test_repo();
    let (root_b, _temp_b) = test_repo();
    let project = test_project_roots(vec![root_a.clone(), root_b.clone()], cx);
    let git_store = project.read_with(cx, |p, _| p.git_store());
    let owner = project.clone();
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(owner, window, cx));
    cx.run_until_parked();
    cx.run_until_parked();
    let workdir_a = AbsolutePathBuf::canonicalize(&root_a).unwrap();
    let workdir_b = AbsolutePathBuf::canonicalize(&root_b).unwrap();

    panel.update(cx, |p, cx| {
        p.commit_states[&workdir_a]
            .editor
            .update(cx, |e, cx| e.set_text("A 的草稿", cx));
        p.commit_states[&workdir_b]
            .editor
            .update(cx, |e, cx| e.set_text("B 的草稿", cx));
        p.select_repository(workdir_b.clone(), cx);
    });
    cx.run_until_parked();
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(workdir_b.as_path())
    );
    assert_eq!(
        panel.read_with(cx, |p, cx| p.commit_states[&workdir_b]
            .editor
            .read(cx)
            .text(cx)),
        "B 的草稿"
    );

    panel.update(cx, |p, cx| p.select_repository(workdir_a.clone(), cx));
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |p, cx| p.commit_states[&workdir_a]
            .editor
            .read(cx)
            .text(cx)),
        "A 的草稿"
    );

    panel.update(cx, |p, cx| p.select_repository(workdir_b.clone(), cx));
    cx.run_until_parked();
    project.update(cx, |p, cx| p.remove_worktree(&root_b, cx).unwrap());
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(workdir_a.as_path())
    );
    panel.read_with(cx, |p, cx| {
        assert!(!p.commit_states.contains_key(&workdir_b));
        assert_eq!(
            p.commit_states[&workdir_a].editor.read(cx).text(cx),
            "A 的草稿"
        );
    });
}

#[gpui::test]
fn panel_branch_picker_switches_active_repository_branch(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    run_in(&root, &["git", "branch", "feature"]);
    let project = test_project(root, cx);
    let git_store = project.read_with(cx, |p, _| p.git_store());
    let selected = Rc::new(RefCell::new(None));
    let (cb_selected, cb_store) = (selected.clone(), git_store.clone());
    let (_panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        cx.subscribe_in(
            &cx.entity(),
            window,
            move |_, _, event: &VersionControlEvent, _, cx| {
                if let VersionControlEvent::Branch(GitBranchAction::Checkout(name)) = event {
                    *cb_selected.borrow_mut() = Some(name.clone());
                    cb_store.update(cx, |s, cx| {
                        let _task = s.checkout_branch(name.clone(), cx);
                    });
                }
            },
        )
        .detach();
        panel
    });
    cx.run_until_parked();
    cx.run_until_parked();
    flush_frame(cx);
    click_bounds(cx, "version-control-branch-button");
    cx.run_until_parked();
    let idx = git_store.read_with(cx, |s, _| {
        s.active_branch_list()
            .unwrap()
            .iter()
            .position(|b| b.name == "feature")
            .unwrap()
    });
    let selector = Box::leak(format!("picker-match-{idx}").into_boxed_str());
    click_bounds(cx, selector);
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(selected.borrow().as_deref(), Some("feature"));
    assert_eq!(
        git_store
            .read_with(cx, |s, _| s.current_branch().map(str::to_string))
            .as_deref(),
        Some("feature")
    );
}

#[gpui::test]
fn empty_state_initializes_repository_and_builds_section_tree(cx: &mut TestAppContext) {
    init_test_context(cx);
    let directory = tempfile::tempdir().unwrap();
    let project = test_project(directory.path().to_path_buf(), cx);
    let window = cx.open_window(size(px(800.), px(600.)), move |window, cx| {
        VersionControlPanel::new(project, window, cx)
    });
    let panel = window.root(cx).unwrap();
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("version-control-init").is_none(),
        "仓库发现完成前不应提供初始化入口"
    );
    cx.run_until_parked();
    assert!(!cx.update(|w, cx| panel.read(cx).focus.contains_focused(w, cx)));

    flush_frame(cx);
    click_bounds(cx, "version-control-init");
    cx.run_until_parked();
    cx.run_until_parked();
    flush_frame(cx);
    assert!(cx.debug_bounds("version-control-no-changes").is_some());
    panel.read_with(cx, |panel, cx| {
        assert!(
            panel
                .project
                .read(cx)
                .git_store()
                .read(cx)
                .has_repositories()
        );
        assert!(panel.state.borrow().row_snapshot().is_empty());
    });
}
