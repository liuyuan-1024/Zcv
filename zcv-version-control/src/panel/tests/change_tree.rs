use std::{cell::Cell, fs, path::Path};

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px};

use zcv_git::{DiffStat, FileStatus, StatusCode};
use zcv_project::RepositorySnapshot;

use super::{super::*, support::*};
use crate::test_support::test_project;

fn build_rows(root: &Path, snapshot: &RepositorySnapshot) -> Vec<GitRow> {
    let trees = build_section_trees(Some(root), std::iter::once((root, Some(snapshot))));
    flatten_rows(&trees, &HashSet::new(), &HashSet::new(), None)
}

#[test]
fn sections_filter_count_and_duplicate_partially_staged_entries() {
    let empty_trees = build_section_trees(None, std::iter::empty());
    assert!(flatten_rows(&empty_trees, &HashSet::new(), &HashSet::new(), None).is_empty());
    assert!(
        flatten_rows(
            &empty_trees,
            &HashSet::new(),
            &HashSet::from([(ProjectDiffKind::Staged, None)]),
            None,
        )
        .is_empty()
    );

    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let partial = FileStatus::Tracked {
        index_status: StatusCode::Modified,
        worktree_status: StatusCode::Modified,
    };
    let rows = build_rows(&root, &snapshot(&[("src/a.rs", partial)]));
    let headers: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            GitRow::Header { section, .. } => Some(crate::project_diff::diff_title(*section)),
            GitRow::Entry(_) => None,
        })
        .collect();
    assert_eq!(headers, vec!["暂存区", "工作区"]);
    assert_eq!(
        entry_keys(&rows),
        vec![
            (ProjectDiffKind::Staged, "src".into()),
            (ProjectDiffKind::Unstaged, "src".into()),
        ]
    );
    let find_stat = |section| {
        rows.iter()
            .find_map(|r| match r {
                GitRow::Entry(e) if e.section == section => Some(e.diff_stat),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(
        find_stat(ProjectDiffKind::Staged),
        DiffStat {
            added: 1,
            deleted: 0
        }
    );
    assert_eq!(
        find_stat(ProjectDiffKind::Unstaged),
        DiffStat {
            added: 0,
            deleted: 1
        }
    );

    // 折叠目录与折叠分区仍应统计全部文件数。
    let snap = snapshot(&[
        ("src/a.rs", partial),
        ("src/nested/b.rs", FileStatus::Untracked),
    ]);
    let trees = build_section_trees(
        Some(root.as_path()),
        std::iter::once((root.as_path(), Some(&snap))),
    );
    let collapsed_rows = flatten_rows(
        &trees,
        &HashSet::new(),
        &HashSet::from([(ProjectDiffKind::Unstaged, None)]),
        None,
    );
    assert!(collapsed_rows.iter().any(|r| matches!(
        r,
        GitRow::Header {
            section: ProjectDiffKind::Staged,
            file_count: 1,
            ..
        }
    )));
    assert!(collapsed_rows.iter().any(|r| matches!(
        r,
        GitRow::Header {
            section: ProjectDiffKind::Unstaged,
            file_count: 2,
            ..
        }
    )));

    // Ignored 过滤；冲突排在普通变更之前，untracked 归未暂存组。
    let filtered = build_rows(
        &root,
        &snapshot(&[
            ("conflict.txt", FileStatus::Unmerged),
            ("new.txt", FileStatus::Untracked),
            ("ignored.log", FileStatus::Ignored),
        ]),
    );
    assert_eq!(
        entry_keys(&filtered),
        vec![
            (ProjectDiffKind::Conflict, "conflict.txt".into()),
            (ProjectDiffKind::Unstaged, "new.txt".into()),
        ]
    );
}

#[test]
fn directories_aggregate_status_and_diff_and_respect_expansion() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let modified = FileStatus::Tracked {
        index_status: StatusCode::Unmodified,
        worktree_status: StatusCode::Modified,
    };
    let snap = snapshot(&[
        ("src/a.rs", FileStatus::Untracked),
        ("src/sub/b.rs", modified),
    ]);
    let trees = build_section_trees(
        Some(root.as_path()),
        std::iter::once((root.as_path(), Some(&snap))),
    );

    let rows = flatten_rows(&trees, &HashSet::new(), &HashSet::new(), None);
    assert_eq!(
        entry_keys(&rows),
        vec![(ProjectDiffKind::Unstaged, "src".into())]
    );
    let src = rows
        .iter()
        .find_map(|r| match r {
            GitRow::Entry(e) if e.name == "src" => Some(e),
            _ => None,
        })
        .unwrap();
    assert!(src.is_dir && !src.expanded);
    assert_eq!(src.status, modified);
    assert_eq!(
        src.diff_stat,
        DiffStat {
            added: 0,
            deleted: 2
        }
    );

    let mut expanded = HashSet::from([(ProjectDiffKind::Unstaged, absolute(root.join("src")))]);
    assert_eq!(
        entry_keys(&flatten_rows(&trees, &expanded, &HashSet::new(), None)),
        vec![
            (ProjectDiffKind::Unstaged, "src".into()),
            (ProjectDiffKind::Unstaged, "sub".into()),
            (ProjectDiffKind::Unstaged, "a.rs".into()),
        ]
    );

    expanded.insert((ProjectDiffKind::Unstaged, absolute(root.join("src/sub"))));
    assert_eq!(
        entry_keys(&flatten_rows(&trees, &expanded, &HashSet::new(), None)),
        vec![
            (ProjectDiffKind::Unstaged, "src".into()),
            (ProjectDiffKind::Unstaged, "sub".into()),
            (ProjectDiffKind::Unstaged, "b.rs".into()),
            (ProjectDiffKind::Unstaged, "a.rs".into()),
        ]
    );
}

#[test]
fn change_tree_uses_same_directory_and_name_order_as_file_tree() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let names = [
        ("Zeta/child.rs", "Zeta", true),
        ("dir2/z.rs", "dir2", true),
        ("dir02/a.rs", "dir02", true),
        ("file10.rs", "file10.rs", false),
        ("File2.rs", "File2.rs", false),
        ("file2.rs", "file2.rs", false),
        ("中.rs", "中.rs", false),
        ("波10.rs", "波10.rs", false),
        ("啊.rs", "啊.rs", false),
        ("波2.rs", "波2.rs", false),
    ];
    let snap = snapshot(&names.map(|(p, _, _)| (p, FileStatus::Untracked)));
    let actual = entry_keys(&build_rows(&root, &snap));

    let mut expected_entries: Vec<_> = names.iter().map(|&(_, n, d)| (n, d)).collect();
    expected_entries.sort_by(|&(l, ld), &(r, rd)| {
        zcv_path::compare_tree_entries((Path::new(l), ld), (Path::new(r), rd))
    });
    let expected: Vec<_> = expected_entries
        .into_iter()
        .map(|(n, _)| (ProjectDiffKind::Unstaged, n.to_owned()))
        .collect();
    assert_eq!(actual, expected);
    assert!(actual[..3].iter().all(|(_, name)| !name.ends_with(".rs")));
    let pick = |subset: &[&str]| -> Vec<&str> {
        actual
            .iter()
            .filter(|(_, n)| subset.contains(&n.as_str()))
            .map(|(_, n)| n.as_str())
            .collect()
    };
    assert_eq!(
        pick(&["啊.rs", "波2.rs", "波10.rs", "中.rs"]),
        vec!["啊.rs", "波2.rs", "波10.rs", "中.rs"]
    );
    assert_eq!(
        pick(&["File2.rs", "file2.rs", "file10.rs"]),
        vec!["File2.rs", "file2.rs", "file10.rs"]
    );
}

#[test]
fn consecutive_single_change_directories_are_display_compressed() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let snap = snapshot(&[("src/components/editor/mod.rs", FileStatus::Untracked)]);
    let trees = build_section_trees(
        Some(root.as_path()),
        std::iter::once((root.as_path(), Some(&snap))),
    );
    let expanded = HashSet::from([
        (ProjectDiffKind::Unstaged, absolute(root.join("src"))),
        (
            ProjectDiffKind::Unstaged,
            absolute(root.join("src/components")),
        ),
        (
            ProjectDiffKind::Unstaged,
            absolute(root.join("src/components/editor")),
        ),
    ]);

    let rows = flatten_rows(&trees, &expanded, &HashSet::new(), None);
    let entries: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            GitRow::Entry(e) => Some((e.name.as_str(), e.path.as_path(), e.depth)),
            GitRow::Header { .. } => None,
        })
        .collect();
    assert_eq!(
        entries,
        vec![
            (
                "src/components/editor",
                root.join("src/components/editor").as_path(),
                1
            ),
            (
                "mod.rs",
                root.join("src/components/editor/mod.rs").as_path(),
                2
            ),
        ]
    );
}

#[gpui::test]
fn staged_section_opens_the_staged_project_diff(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    run_in(&root, &["git", "add", "tracked.txt"]);
    let opened_kind = Rc::new(Cell::new(None));
    let callback_kind = Rc::clone(&opened_kind);
    let project = test_project(root, cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |kind, _, _, _, _| {
            callback_kind.set(Some(kind))
        });
        panel
    });
    cx.run_until_parked();
    panel.update(cx, |panel, cx| {
        panel.state.borrow_mut().select_down();
        panel.activate_selected(true, cx);
    });
    assert_eq!(opened_kind.get(), Some(ProjectDiffKind::Staged));
}

#[gpui::test]
fn new_directories_expand_by_default_while_manually_collapsed_stay(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/a.txt"), "改动\n").unwrap();

    let (panel, cx) = open_panel(root.clone(), cx);
    assert_eq!(
        panel.read_with(cx, |p, _| section_entries(p)),
        vec![
            (ProjectDiffKind::Unstaged, "src".into()),
            (ProjectDiffKind::Unstaged, "a.txt".into()),
            (ProjectDiffKind::Unstaged, "tracked.txt".into()),
        ],
        "首次构建后目录应默认展开"
    );

    let canonical_root = AbsolutePathBuf::canonicalize(&root)
        .unwrap()
        .into_path_buf();
    panel.update(cx, |panel, cx| {
        panel.state.borrow_mut().collapse(&(
            ProjectDiffKind::Unstaged,
            absolute(canonical_root.join("src")),
        ));
        panel.rebuild_rows(cx);
    });
    assert!(
        !panel
            .read_with(cx, |p, _| section_entries(p))
            .contains(&(ProjectDiffKind::Unstaged, "a.txt".into()))
    );

    fs::create_dir_all(root.join("src2")).unwrap();
    fs::write(root.join("src2/b.txt"), "改动\n").unwrap();
    let git_store = panel.read_with(cx, |p, cx| p.project.read(cx).git_store());
    git_store.update(cx, |s, cx| {
        s.refresh_statuses_for_paths(&[canonical_root.join("src2")], cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let entries = panel.read_with(cx, |p, _| section_entries(p));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "src2".into())));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "b.txt".into())));
    assert!(!entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())));
}

#[gpui::test]
fn staging_a_collapsed_directory_opens_new_section_by_default(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/a.txt"), "改动\n").unwrap();
    let (panel, cx) = open_panel(root.clone(), cx);

    let directory = absolute(AbsolutePathBuf::canonicalize(&root).unwrap().join("src"));
    panel.update(cx, |panel, cx| {
        panel
            .state
            .borrow_mut()
            .collapse(&(ProjectDiffKind::Unstaged, directory.clone()));
        panel.rebuild_rows(cx);
        panel.toggle_staged_for(ProjectDiffKind::Unstaged, &directory, cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let entries = panel.read_with(cx, |p, _| section_entries(p));
    assert!(entries.contains(&(ProjectDiffKind::Staged, "src".into())));
    assert!(entries.contains(&(ProjectDiffKind::Staged, "a.txt".into())));

    panel.update(cx, |p, cx| {
        p.toggle_staged_for(ProjectDiffKind::Staged, &directory, cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let entries = panel.read_with(cx, |p, _| section_entries(p));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "src".into())));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())));
}

#[gpui::test]
fn same_directory_in_staged_and_unstaged_expands_independently(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/a.txt"), "已暂存内容\n").unwrap();
    run_in(&root, &["git", "add", "src/a.txt"]);
    fs::write(root.join("src/a.txt"), "已暂存内容\n未暂存内容\n").unwrap();
    let (panel, cx) = open_panel(root.clone(), cx);

    let dir = absolute(AbsolutePathBuf::canonicalize(&root).unwrap().join("src"));
    let staged = (ProjectDiffKind::Staged, dir.clone());
    let unstaged = (ProjectDiffKind::Unstaged, dir);

    for (target, staged_visible, unstaged_visible) in [
        (unstaged.clone(), true, false),
        (staged, false, false),
        (unstaged, false, true),
    ] {
        panel.update(cx, |panel, cx| {
            panel.state.borrow_mut().select(target);
            panel.activate_selected(true, cx);
        });
        let entries = panel.read_with(cx, |p, _| section_entries(p));
        assert_eq!(
            entries.contains(&(ProjectDiffKind::Staged, "a.txt".into())),
            staged_visible
        );
        assert_eq!(
            entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())),
            unstaged_visible
        );
    }
}

#[gpui::test]
fn section_header_collapse_hides_entries_and_expand_restores(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::write(root.join("tracked.txt"), "改动\n").unwrap();
    let (panel, cx) = open_panel(root, cx);
    assert!(
        panel
            .read_with(cx, |p, _| section_entries(p))
            .contains(&(ProjectDiffKind::Unstaged, "tracked.txt".into()))
    );

    let header_index = panel.read_with(cx, |p, _| {
        p.state
            .borrow()
            .rows()
            .iter()
            .position(|r| {
                matches!(
                    r,
                    GitRow::Header {
                        section: ProjectDiffKind::Unstaged,
                        ..
                    }
                )
            })
            .unwrap()
    });
    let header_y = list_row_center_y(cx, header_index);
    flush_frame(cx);

    // 点击行首折叠控件只能切换一次；若事件冒泡到整行会立即切回展开。
    cx.simulate_click(point(px(14.), header_y), Modifiers::default());
    cx.run_until_parked();
    assert!(panel.read_with(cx, |p, _| section_entries(p)).is_empty());

    cx.simulate_click(point(px(14.), header_y), Modifiers::default());
    cx.run_until_parked();
    assert!(
        panel
            .read_with(cx, |p, _| section_entries(p))
            .contains(&(ProjectDiffKind::Unstaged, "tracked.txt".into()))
    );
}

#[gpui::test]
fn grouping_button_lists_relative_paths_by_role_and_keeps_section_state(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::create_dir(root.join("src")).unwrap();
    for file in [
        "src/lib10.rs",
        "src/lib2.rs",
        "src/lib_test.rs",
        "Cargo.lock",
    ] {
        fs::write(root.join(file), "new\n").unwrap();
    }
    let (panel, cx) = open_panel(root, cx);
    panel.update(cx, |p, cx| {
        p.toggle_group_collapsed(ProjectDiffKind::Staged, None, cx)
    });
    let original = panel.read_with(cx, |p, _| section_entries(p));
    let toggle = |cx: &mut VisualTestContext| {
        cx.refresh().unwrap();
        let button = cx.debug_bounds("version-control-grouping-button").unwrap();
        cx.simulate_click(button.center(), Modifiers::default());
        cx.run_until_parked();
    };
    toggle(cx);
    panel.read_with(cx, |panel, cx| {
        assert_eq!(
            *panel
                .project
                .read(cx)
                .git_store()
                .read(cx)
                .diff_grouping()
                .read(cx),
            DiffGrouping::Role
        );
        assert!(
            panel
                .collapsed_groups
                .contains(&(ProjectDiffKind::Staged, None))
        );
        assert_eq!(
            section_entries(panel),
            [
                "src/lib2.rs",
                "src/lib10.rs",
                "src/lib_test.rs",
                "Cargo.lock",
                "tracked.txt"
            ]
            .map(|name| (
                ProjectDiffKind::Unstaged,
                PathBuf::from(name)
                    .components()
                    .collect::<PathBuf>()
                    .display()
                    .to_string()
            ))
        );
        let roles: Vec<_> = panel
            .state
            .borrow()
            .rows()
            .iter()
            .filter_map(|r| match r {
                GitRow::Header {
                    role: Some(role), ..
                } => Some(*role),
                _ => None,
            })
            .collect();
        assert_eq!(
            roles,
            [Role::Source, Role::Test, Role::ConfigAndLock, Role::Docs]
        );
    });
    toggle(cx);
    assert_eq!(panel.read_with(cx, |p, _| section_entries(p)), original);
}
