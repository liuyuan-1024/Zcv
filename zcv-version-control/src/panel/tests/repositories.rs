use std::{cell::Cell, fs};

use gpui::{App, Modifiers, TestAppContext, VisualTestContext, px, size};
use zcv_git::FileStatus;

use super::{super::*, support::*};
use crate::{
    branch_picker::GitBranchAction,
    test_support::{test_project, test_project_roots},
};

fn panel_entries(
    cx: &VisualTestContext,
    panel: &Entity<VersionControlPanel>,
) -> Vec<(ProjectDiffKind, String)> {
    cx.read_entity(panel, |panel, _| section_entries(panel))
}

fn active_branch(
    cx: &VisualTestContext,
    git_store: &Entity<zcv_project::GitStore>,
) -> Option<String> {
    cx.read_entity(git_store, |store, _| {
        store.current_branch().map(str::to_string)
    })
}

fn active_workdir(
    cx: &VisualTestContext,
    git_store: &Entity<zcv_project::GitStore>,
) -> Option<PathBuf> {
    cx.read_entity(git_store, |store, _| {
        store
            .active_repository_workdir()
            .map(|workdir| workdir.to_path_buf())
    })
}

fn observe_branch_requests(
    cx: &mut Context<VersionControlPanel>,
    window: &mut Window,
    callback: impl Fn(GitBranchAction, &mut Window, &mut App) + 'static,
) {
    cx.subscribe_in(
        &cx.entity(),
        window,
        move |_, _, event: &VersionControlEvent, window, cx| {
            if let VersionControlEvent::Branch(action) = event {
                callback(action.clone(), window, cx);
            }
        },
    )
    .detach();
}

fn observe_graph_requests(
    cx: &mut Context<VersionControlPanel>,
    window: &mut Window,
    callback: impl Fn(&mut Window, &mut App) + 'static,
) {
    cx.subscribe_in(
        &cx.entity(),
        window,
        move |_, _, event: &VersionControlEvent, window, cx| {
            if matches!(event, VersionControlEvent::OpenGraph) {
                callback(window, cx);
            }
        },
    )
    .detach();
}

#[test]
fn active_tree_only_contains_paths_owned_by_the_active_repository() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let vendor = root.join("vendor");
    let outer = snapshot(&[("vendor/lib.rs", FileStatus::Untracked)]);
    let inner = snapshot(&[("lib.rs", FileStatus::Untracked)]);

    let outer_tree = build_section_trees(
        Some(root.as_path()),
        [
            (root.as_path(), Some(&outer)),
            (vendor.as_path(), Some(&inner)),
        ]
        .into_iter(),
    );
    assert!(
        entry_keys(&flatten_rows(
            &outer_tree,
            &HashSet::new(),
            &HashSet::new(),
            None
        ))
        .is_empty()
    );

    let inner_tree = build_section_trees(
        Some(vendor.as_path()),
        [
            (root.as_path(), Some(&outer)),
            (vendor.as_path(), Some(&inner)),
        ]
        .into_iter(),
    );
    assert_eq!(
        entry_keys(&flatten_rows(
            &inner_tree,
            &HashSet::new(),
            &HashSet::new(),
            None
        )),
        vec![(ProjectDiffKind::Unstaged, "lib.rs".into())]
    );
}

#[test]
fn switching_active_repository_switches_tree_contents() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let other = absolute(PathBuf::from("/other")).into_path_buf();
    let first = snapshot(&[("README.md", FileStatus::Untracked)]);
    let second = snapshot(&[("lib.rs", FileStatus::Untracked)]);
    let repositories = [
        (root.as_path(), Some(&first)),
        (other.as_path(), Some(&second)),
    ];

    let first_rows = flatten_rows(
        &build_section_trees(Some(root.as_path()), repositories.into_iter()),
        &HashSet::new(),
        &HashSet::new(),
        None,
    );
    assert_eq!(
        entry_keys(&first_rows),
        vec![(ProjectDiffKind::Unstaged, "README.md".into())]
    );

    let second_rows = flatten_rows(
        &build_section_trees(Some(other.as_path()), repositories.into_iter()),
        &HashSet::new(),
        &HashSet::new(),
        None,
    );
    assert_eq!(
        entry_keys(&second_rows),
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
    fs::write(root_a.join("only_a.txt"), "A\n").expect("应写入仓库 A 的独有文件");
    fs::write(root_b.join("only_b.txt"), "B\n").expect("应写入仓库 B 的独有文件");
    run_in(&root_b, &["git", "add", "tracked.txt"]);

    let opened_graph = Rc::new(Cell::new(0));
    let opened_graph_for_panel = opened_graph.clone();
    let project = test_project_roots(vec![root_a.clone(), root_b.clone()], cx);
    let git_store = cx.read_entity(&project, |project, _| project.git_store());
    let project_for_panel = project.clone();
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project_for_panel, window, cx);
        observe_graph_requests(cx, window, move |_, _| {
            opened_graph_for_panel.set(opened_graph_for_panel.get() + 1);
        });
        panel
    });
    cx.simulate_resize(size(px(420.), px(740.)));
    cx.run_until_parked();
    cx.run_until_parked();

    let workdir_a = AbsolutePathBuf::canonicalize(&root_a).expect("仓库 A 路径应可规范化");
    let workdir_b = AbsolutePathBuf::canonicalize(&root_b).expect("仓库 B 路径应可规范化");
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(workdir_a.as_path()),
        "首次扫描应选中发现顺序中的第一个仓库"
    );
    let entries = panel_entries(cx, &panel);
    assert!(entries.iter().any(|(_, name)| name == "only_a.txt"));
    assert!(!entries.iter().any(|(_, name)| name == "only_b.txt"));

    // 项目名按钮打开仓库选择器；选择第二项切换到仓库 B。
    let _ = cx.refresh();
    cx.update(|_, _| {});
    let button = cx
        .debug_bounds("version-control-repository-button")
        .expect("项目名按钮应可定位");
    cx.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();
    let match_b = cx
        .debug_bounds("picker-match-1")
        .expect("仓库选择器应列出第二个仓库");
    cx.simulate_click(match_b.center(), Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();

    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(workdir_b.as_path()),
        "仓库选择器应成为活动仓库的唯一用户入口"
    );
    let entries = panel_entries(cx, &panel);
    assert!(entries.iter().any(|(_, name)| name == "only_b.txt"));
    assert!(!entries.iter().any(|(_, name)| name == "only_a.txt"));

    // 提交按钮作用于界面所示仓库 B，A 的提交信息保持不变。
    cx.update_entity(&panel, |panel, cx| {
        panel.commit_states[&workdir_b]
            .editor
            .update(cx, |editor, cx| editor.set_text("提交 B 的修改", cx));
    });
    let _ = cx.refresh();
    cx.update(|_, _| {});
    let commit_button = cx
        .debug_bounds("version-control-commit-button")
        .expect("当前仓库提交按钮应可定位");
    cx.simulate_click(commit_button.center(), Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();
    cx.update(|_, cx| {
        let store = git_store.read(cx);
        let a = store
            .repositories()
            .find(|(path, _)| *path == workdir_a.as_path())
            .expect("仓库 A 应存在");
        let b = store
            .repositories()
            .find(|(path, _)| *path == workdir_b.as_path())
            .expect("仓库 B 应存在");
        assert_eq!(
            a.1.ready().unwrap().last_commit_message.as_deref(),
            Some("initial")
        );
        assert_eq!(
            b.1.ready().unwrap().last_commit_message.as_deref(),
            Some("提交 B 的修改")
        );
        assert_eq!(
            panel.read(cx).commit_states[&workdir_b]
                .editor
                .read(cx)
                .text(cx),
            ""
        );
    });

    // 撤销提交也作用于当前活动仓库。
    let undo_button = cx
        .debug_bounds("version-control-uncommit-button")
        .expect("当前仓库撤销提交按钮应可定位");
    cx.simulate_click(undo_button.center(), Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();
    cx.update(|_, cx| {
        let store = git_store.read(cx);
        let b = store
            .repositories()
            .find(|(path, _)| *path == workdir_b.as_path())
            .expect("仓库 B 应存在");
        assert_eq!(
            b.1.ready().unwrap().last_commit_message.as_deref(),
            Some("initial")
        );
        assert_eq!(
            panel.read(cx).commit_states[&workdir_b]
                .editor
                .read(cx)
                .text(cx),
            "提交 B 的修改"
        );
    });

    let graph_button = cx
        .debug_bounds("version-control-git-graph-button")
        .expect("提交图入口应可定位");
    cx.simulate_click(graph_button.center(), Modifiers::default());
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
    let git_store = cx.read_entity(&project, |project, _| project.git_store());
    let project_for_panel = project.clone();
    let (panel, cx) = cx
        .add_window_view(move |window, cx| VersionControlPanel::new(project_for_panel, window, cx));
    cx.run_until_parked();
    cx.run_until_parked();
    let workdir_a = AbsolutePathBuf::canonicalize(&root_a).expect("仓库 A 路径应可规范化");
    let workdir_b = AbsolutePathBuf::canonicalize(&root_b).expect("仓库 B 路径应可规范化");

    cx.update_entity(&panel, |panel, cx| {
        panel.commit_states[&workdir_a]
            .editor
            .update(cx, |editor, cx| editor.set_text("A 的草稿", cx));
        panel.commit_states[&workdir_b]
            .editor
            .update(cx, |editor, cx| editor.set_text("B 的草稿", cx));
        panel.select_repository(workdir_b.clone(), cx);
    });
    cx.run_until_parked();
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(workdir_b.as_path())
    );
    cx.read_entity(&panel, |panel, cx| {
        assert_eq!(
            panel.commit_states[&workdir_b].editor.read(cx).text(cx),
            "B 的草稿"
        );
    });

    cx.update_entity(&panel, |panel, cx| {
        panel.select_repository(workdir_a.clone(), cx);
    });
    cx.run_until_parked();
    cx.read_entity(&panel, |panel, cx| {
        assert_eq!(
            panel.commit_states[&workdir_a].editor.read(cx).text(cx),
            "A 的草稿",
            "切回仓库 A 后其草稿应保留"
        );
    });

    cx.update_entity(&panel, |panel, cx| {
        panel.select_repository(workdir_b.clone(), cx);
    });
    cx.run_until_parked();
    project.update(cx, |project, cx| {
        project
            .remove_worktree(&root_b, cx)
            .expect("应移除仓库 B 的项目根")
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        active_workdir(cx, &git_store).as_deref(),
        Some(workdir_a.as_path()),
        "活动仓库消失后应回退到仍存在的首个仓库"
    );
    cx.read_entity(&panel, |panel, cx| {
        assert!(!panel.commit_states.contains_key(&workdir_b));
        assert_eq!(
            panel.commit_states[&workdir_a].editor.read(cx).text(cx),
            "A 的草稿"
        );
    });
}

#[gpui::test]
fn panel_branch_picker_switches_active_repository_branch(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    run_in(&root, &["git", "branch", "feature"]);
    let project = test_project(root.clone(), cx);
    let git_store = cx.read_entity(&project, |project, _| project.git_store());
    let selected = Rc::new(RefCell::new(None));
    let selected_for_panel = selected.clone();
    let store_for_panel = git_store.clone();
    let project_for_panel = project.clone();
    let (_panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project_for_panel, window, cx);
        observe_branch_requests(cx, window, move |action, _, cx| {
            if let GitBranchAction::Checkout(name) = action {
                *selected_for_panel.borrow_mut() = Some(name.clone());
                store_for_panel.update(cx, |store, cx| {
                    let _task = store.checkout_branch(name, cx);
                });
            }
        });
        panel
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    let button = cx
        .debug_bounds("version-control-branch-button")
        .expect("分支名按钮应可定位");
    cx.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();
    let branch_index = cx.read_entity(&git_store, |store, _| {
        store
            .active_branch_list()
            .expect("应能读取分支列表")
            .iter()
            .position(|branch| branch.name == "feature")
            .expect("应存在 feature 分支")
    });
    let selector = Box::leak(format!("picker-match-{branch_index}").into_boxed_str());
    let branch = cx
        .debug_bounds(selector)
        .expect("分支选择器应列出 feature 分支");
    cx.simulate_click(branch.center(), Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(selected.borrow().as_deref(), Some("feature"));
    assert_eq!(
        active_branch(cx, &git_store).as_deref(),
        Some("feature"),
        "面板分支选择器应切换当前活动仓库的分支"
    );
}

#[gpui::test]
fn empty_state_initializes_repository_and_builds_section_tree(cx: &mut TestAppContext) {
    init_test_context(cx);
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project_root = directory.path().to_path_buf();
    let project = test_project(project_root.clone(), cx);
    let window = cx.open_window(size(px(800.), px(600.)), move |window, cx| {
        VersionControlPanel::new(project, window, cx)
    });
    let panel = window.root(cx).expect("应打开版本控制面板");
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        cx.debug_bounds("version-control-init").is_none(),
        "仓库发现完成前不应提供初始化入口"
    );
    cx.run_until_parked(); // 首次扫描完成：无仓库，行模型为空。

    let panel_focused = cx.update(|window, cx| panel.read(cx).focus.contains_focused(window, cx));
    assert!(!panel_focused, "前置条件：面板不应持有焦点");

    let _ = cx.refresh();
    cx.update(|_, _| {});
    let bounds = cx
        .debug_bounds("version-control-init")
        .expect("初始化仓库按钮应可定位");
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked(); // init job 完成
    cx.run_until_parked(); // 其触发的重扫落地 → Repositories 事件 → 重建行模型

    cx.read_entity(&panel, |panel, cx| {
        assert!(
            panel
                .project
                .read(cx)
                .git_store()
                .read(cx)
                .has_repositories(),
            "焦点不在面板时点击初始化仓库按钮仍应创建仓库"
        );
        let rows = panel.state.borrow().row_snapshot();
        let headers: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                GitRow::Header { section, .. } => Some(crate::project_diff::diff_title(*section)),
                GitRow::Empty(_) | GitRow::Entry(_) => None,
            })
            .collect();
        assert_eq!(headers, vec!["冲突区", "暂存区", "工作区"]);
    });
}
