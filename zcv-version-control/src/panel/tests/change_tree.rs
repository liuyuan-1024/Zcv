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
fn headers_always_appear_and_partially_staged_entries_duplicate_across_sections() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let partial = FileStatus::Tracked {
        index_status: StatusCode::Modified,
        worktree_status: StatusCode::Modified,
    };
    let snapshot = snapshot(&[("src/a.rs", partial)]);
    let rows = build_rows(&root, &snapshot);

    let headers: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            GitRow::Header { section, .. } => Some(crate::project_diff::diff_title(*section)),
            GitRow::Empty(_) | GitRow::Entry(_) => None,
        })
        .collect();
    assert_eq!(headers, vec!["冲突区", "暂存区", "工作区"]);

    // 条目位于 src/ 下，折叠时两组各出现一个 src 目录行。
    let entries = entry_keys(&rows);
    assert_eq!(
        entries,
        vec![
            (ProjectDiffKind::Staged, "src".into()),
            (ProjectDiffKind::Unstaged, "src".into())
        ]
    );
    // 两组各带对应视角的 diff 统计（目录聚合 = 子项求和）。
    let staged = rows.iter().find_map(|row| match row {
        GitRow::Entry(e) if e.section == ProjectDiffKind::Staged => Some(e),
        _ => None,
    });
    let unstaged = rows.iter().find_map(|row| match row {
        GitRow::Entry(e) if e.section == ProjectDiffKind::Unstaged => Some(e),
        _ => None,
    });
    assert_eq!(
        staged.unwrap().diff_stat,
        DiffStat {
            added: 1,
            deleted: 0
        }
    );
    assert_eq!(
        unstaged.unwrap().diff_stat,
        DiffStat {
            added: 0,
            deleted: 1
        }
    );
}

#[test]
fn expanded_empty_sections_show_unselectable_prompt_rows() {
    let trees = build_section_trees(None, std::iter::empty());
    let rows = flatten_rows(&trees, &HashSet::new(), &HashSet::new(), None);

    assert_eq!(
        section_empty_message(ProjectDiffKind::Staged),
        "暂存区没有更改"
    );
    assert_eq!(
        section_empty_message(ProjectDiffKind::Unstaged),
        "工作区没有更改"
    );
    assert_eq!(rows.len(), 6);
    assert!(matches!(
        rows[0],
        GitRow::Header {
            section: ProjectDiffKind::Conflict,
            file_count: 0,
            ..
        }
    ));
    assert!(matches!(rows[1], GitRow::Empty(ProjectDiffKind::Conflict)));
    assert!(matches!(
        rows[2],
        GitRow::Header {
            section: ProjectDiffKind::Staged,
            file_count: 0,
            ..
        }
    ));
    assert!(matches!(rows[3], GitRow::Empty(ProjectDiffKind::Staged)));
    assert!(matches!(
        rows[4],
        GitRow::Header {
            section: ProjectDiffKind::Unstaged,
            file_count: 0,
            ..
        }
    ));
    assert!(matches!(rows[5], GitRow::Empty(ProjectDiffKind::Unstaged)));
    assert!(rows.iter().all(|row| row_entry_key(row).is_none()));

    let collapsed = HashSet::from([(ProjectDiffKind::Staged, None)]);
    let rows = flatten_rows(&trees, &HashSet::new(), &collapsed, None);
    assert_eq!(rows.len(), 5);
    assert!(matches!(
        rows[0],
        GitRow::Header {
            section: ProjectDiffKind::Conflict,
            file_count: 0,
            ..
        }
    ));
    assert!(matches!(rows[1], GitRow::Empty(ProjectDiffKind::Conflict)));
    assert!(matches!(
        rows[2],
        GitRow::Header {
            section: ProjectDiffKind::Staged,
            file_count: 0,
            ..
        }
    ));
    assert!(matches!(
        rows[3],
        GitRow::Header {
            section: ProjectDiffKind::Unstaged,
            file_count: 0,
            ..
        }
    ));
    assert!(matches!(rows[4], GitRow::Empty(ProjectDiffKind::Unstaged)));
}

#[test]
fn section_header_counts_files_inside_collapsed_directories_and_sections() {
    let root = absolute(PathBuf::from("/project"));
    let snapshot = snapshot(&[
        (
            "src/a.rs",
            FileStatus::Tracked {
                index_status: StatusCode::Modified,
                worktree_status: StatusCode::Modified,
            },
        ),
        ("src/nested/b.rs", FileStatus::Untracked),
    ]);
    let trees = build_section_trees(
        Some(root.as_path()),
        [(root.as_path(), Some(&snapshot))].into_iter(),
    );
    let rows = flatten_rows(
        &trees,
        &HashSet::new(),
        &HashSet::from([(ProjectDiffKind::Unstaged, None)]),
        None,
    );

    assert!(rows.iter().any(|row| matches!(
        row,
        GitRow::Header {
            section: ProjectDiffKind::Staged,
            file_count: 1,
            ..
        }
    )));
    assert!(rows.iter().any(|row| matches!(
        row,
        GitRow::Header {
            section: ProjectDiffKind::Unstaged,
            file_count: 2,
            ..
        }
    )));
}

#[test]
fn statuses_are_filtered_into_their_sections() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let snapshot = snapshot(&[
        ("conflict.txt", FileStatus::Unmerged),
        ("new.txt", FileStatus::Untracked),
        ("ignored.log", FileStatus::Ignored),
    ]);
    let rows = build_rows(&root, &snapshot);

    // Ignored 过滤；冲突进入独立分组并排在普通变更之前，untracked 归未暂存组。
    let entries = entry_keys(&rows);
    assert_eq!(
        entries,
        vec![
            (ProjectDiffKind::Conflict, "conflict.txt".into()),
            (ProjectDiffKind::Unstaged, "new.txt".into())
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
    let snapshot = snapshot(&[
        ("src/a.rs", FileStatus::Untracked),
        ("src/sub/b.rs", modified),
    ]);
    let trees = build_section_trees(
        Some(root.as_path()),
        [(root.as_path(), Some(&snapshot))].into_iter(),
    );

    // 折叠：只显示顶层目录 src。
    let rows = flatten_rows(&trees, &HashSet::new(), &HashSet::new(), None);
    assert_eq!(
        entry_keys(&rows),
        vec![(ProjectDiffKind::Unstaged, "src".into())]
    );
    let src = rows.iter().find_map(|row| match row {
        GitRow::Entry(e) if e.name == "src" => Some(e),
        _ => None,
    });
    let src = src.expect("应有 src 目录行");
    assert!(src.is_dir);
    assert!(!src.expanded);
    // 聚合：modified 的 priority 高于 untracked；
    // diff 取该分组视角的 unstaged 统计求和（每条 0 增 1 删，共 2 条）。
    assert_eq!(src.status, modified);
    assert_eq!(
        src.diff_stat,
        DiffStat {
            added: 0,
            deleted: 2
        }
    );

    // 展开 src：sub（目录优先）与 a.rs 都出现，sub 未展开时其子项不可见。
    let mut expanded = HashSet::new();
    expanded.insert((ProjectDiffKind::Unstaged, absolute(root.join("src"))));
    let rows = flatten_rows(&trees, &expanded, &HashSet::new(), None);
    assert_eq!(
        entry_keys(&rows),
        vec![
            (ProjectDiffKind::Unstaged, "src".into()),
            (ProjectDiffKind::Unstaged, "sub".into()),
            (ProjectDiffKind::Unstaged, "a.rs".into())
        ]
    );

    // 再展开 sub：叶子出现，目录优先排序（sub 子树在 a.rs 之前）。
    expanded.insert((
        ProjectDiffKind::Unstaged,
        absolute(root.join("src").join("sub")),
    ));
    let rows = flatten_rows(&trees, &expanded, &HashSet::new(), None);
    assert_eq!(
        entry_keys(&rows),
        vec![
            (ProjectDiffKind::Unstaged, "src".into()),
            (ProjectDiffKind::Unstaged, "sub".into()),
            (ProjectDiffKind::Unstaged, "b.rs".into()),
            (ProjectDiffKind::Unstaged, "a.rs".into())
        ]
    );
}

#[test]
fn change_tree_uses_same_directory_and_name_order_as_file_tree() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let snapshot = snapshot(&[
        ("Zeta/child.rs", FileStatus::Untracked),
        ("dir2/z.rs", FileStatus::Untracked),
        ("dir02/a.rs", FileStatus::Untracked),
        ("file10.rs", FileStatus::Untracked),
        ("File2.rs", FileStatus::Untracked),
        ("file2.rs", FileStatus::Untracked),
        ("中.rs", FileStatus::Untracked),
        ("波10.rs", FileStatus::Untracked),
        ("啊.rs", FileStatus::Untracked),
        ("波2.rs", FileStatus::Untracked),
    ]);
    let trees = build_section_trees(
        Some(root.as_path()),
        [(root.as_path(), Some(&snapshot))].into_iter(),
    );
    let rows = flatten_rows(&trees, &HashSet::new(), &HashSet::new(), None);
    let actual = entry_keys(&rows);

    // 直接对照文件树共用的 `compare_tree_entries` 顺序，不硬编码各平台中英文脚本的相对位置。
    let mut expected_entries = vec![
        ("Zeta", true),
        ("dir2", true),
        ("dir02", true),
        ("file10.rs", false),
        ("File2.rs", false),
        ("file2.rs", false),
        ("中.rs", false),
        ("波10.rs", false),
        ("啊.rs", false),
        ("波2.rs", false),
    ];
    expected_entries.sort_by(|&(left, left_dir), &(right, right_dir)| {
        zcv_path::compare_tree_entries((Path::new(left), left_dir), (Path::new(right), right_dir))
    });
    let expected: Vec<_> = expected_entries
        .into_iter()
        .map(|(name, _)| (ProjectDiffKind::Unstaged, name.to_owned()))
        .collect();
    assert_eq!(actual, expected);

    // 额外校验目录优先、中文拼音自然序与英文数字自然序本身成立。
    assert!(actual[..3].iter().all(|(_, name)| !name.ends_with(".rs")));
    let chinese: Vec<_> = actual
        .iter()
        .filter(|(_, name)| matches!(name.as_str(), "啊.rs" | "波2.rs" | "波10.rs" | "中.rs"))
        .map(|(_, name)| name.as_str())
        .collect();
    assert_eq!(chinese, vec!["啊.rs", "波2.rs", "波10.rs", "中.rs"]);
    let english: Vec<_> = actual
        .iter()
        .filter(|(_, name)| matches!(name.as_str(), "File2.rs" | "file2.rs" | "file10.rs"))
        .map(|(_, name)| name.as_str())
        .collect();
    assert_eq!(english, vec!["File2.rs", "file2.rs", "file10.rs"]);
}

#[test]
fn consecutive_single_change_directories_are_display_compressed() {
    let root = absolute(PathBuf::from("/project")).into_path_buf();
    let snapshot = snapshot(&[("src/components/editor/mod.rs", FileStatus::Untracked)]);
    let trees = build_section_trees(
        Some(root.as_path()),
        [(root.as_path(), Some(&snapshot))].into_iter(),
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
        .filter_map(|row| match row {
            GitRow::Entry(entry) => Some((entry.name.as_str(), entry.path.as_path(), entry.depth)),
            GitRow::Header { .. } | GitRow::Empty(_) => None,
        })
        .collect();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].0, "src/components/editor");
    assert_eq!(entries[0].1, root.join("src/components/editor"));
    assert_eq!(entries[0].2, 1);
    assert_eq!(entries[1].0, "mod.rs");
    assert_eq!(entries[1].2, 2);
}

#[gpui::test]
fn staged_section_opens_the_staged_project_diff(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    run_in(&root, &["git", "add", "tracked.txt"]);
    let opened_kind = Rc::new(Cell::new(None));
    let callback_kind = Rc::clone(&opened_kind);
    let project_root = root.clone();
    let project = test_project(project_root, cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |kind, _, _, _, _| {
            callback_kind.set(Some(kind));
        });
        panel
    });
    cx.run_until_parked();

    cx.update(|_, cx| {
        panel.update(cx, |panel, cx| {
            panel.state.borrow_mut().select_down();
            panel.activate_selected(true, cx);
        });
    });

    assert_eq!(opened_kind.get(), Some(ProjectDiffKind::Staged));
}

#[gpui::test]
fn directories_expand_by_default(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 目录下有变更文件：首次构建后目录默认展开，子文件可见。
    let (root, _temp) = test_repo();
    fs::create_dir_all(root.join("src")).expect("应创建目录");
    fs::write(root.join("src/a.txt"), "改动\n").expect("应写入文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked(); // 扫描 + 重建 + 首次全展开

    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(
        entries,
        vec![
            (ProjectDiffKind::Unstaged, "src".into()),
            (ProjectDiffKind::Unstaged, "a.txt".into()),
            (ProjectDiffKind::Unstaged, "tracked.txt".into())
        ],
        "首次构建后目录应默认展开"
    );
}

#[gpui::test]
fn new_directories_expand_by_default_while_manually_collapsed_stay(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::create_dir_all(root.join("src")).expect("应创建目录");
    fs::write(root.join("src/a.txt"), "改动\n").expect("应写入文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked(); // 扫描 + 重建

    // 首次：src 默认展开，子文件可见。
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())));

    // 用户折叠 src（模拟点击目录行折叠）；树键用 canonicalize 后的根（macOS /var → /private/var）。
    let canonical_root = AbsolutePathBuf::canonicalize(&root)
        .expect("仓库根应可规范化")
        .into_path_buf();
    cx.update_entity(&panel, |panel, cx| {
        let key = (
            ProjectDiffKind::Unstaged,
            absolute(canonical_root.join("src")),
        );
        panel.state.borrow_mut().collapse(&key);
        panel.rebuild_rows(cx);
    });
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(
        !entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())),
        "用户折叠的目录应保持折叠"
    );

    // 新目录 src2 出现：增量刷新 GitStore（fs watch 是真实线程，测试里走公开刷新入口）→ Statuses 事件 → 面板重建。
    fs::create_dir_all(root.join("src2")).expect("应创建目录");
    fs::write(root.join("src2/b.txt"), "改动\n").expect("应写入文件");
    let git_store = cx.read_entity(&panel, |panel, cx| {
        panel.project.read(cx).git_store().clone()
    });
    cx.update_entity(&git_store, |store, cx| {
        store.refresh_statuses_for_paths(&[canonical_root.join("src2")], cx);
    });
    cx.run_until_parked(); // 增量扫描落地
    cx.run_until_parked(); // Statuses 事件触发的面板重建落地
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "src2".into())));
    assert!(
        entries.contains(&(ProjectDiffKind::Unstaged, "b.txt".into())),
        "新出现的目录应默认展开"
    );
    assert!(
        !entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())),
        "用户折叠的 src 在重建后仍保持折叠"
    );
}

#[gpui::test]
fn staging_a_collapsed_directory_opens_new_section_by_default(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::create_dir_all(root.join("src")).expect("应创建目录");
    fs::write(root.join("src/a.txt"), "改动\n").expect("应写入文件");
    let project = test_project(root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();

    let root = AbsolutePathBuf::canonicalize(&root)
        .expect("仓库根应可规范化")
        .into_path_buf();
    let directory = absolute(root.join("src"));
    cx.update_entity(&panel, |panel, cx| {
        let key = (ProjectDiffKind::Unstaged, directory.clone());
        panel.state.borrow_mut().collapse(&key);
        panel.rebuild_rows(cx);
        panel.toggle_staged_for(ProjectDiffKind::Unstaged, &directory, cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();

    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(entries.contains(&(ProjectDiffKind::Staged, "src".into())));
    assert!(
        entries.contains(&(ProjectDiffKind::Staged, "a.txt".into())),
        "目标分区中新出现的目录应默认展开"
    );

    cx.update_entity(&panel, |panel, cx| {
        panel.toggle_staged_for(ProjectDiffKind::Staged, &directory, cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "src".into())));
    assert!(
        entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())),
        "源分区目录消失后再次出现应默认展开"
    );
}

#[gpui::test]
fn same_directory_in_staged_and_unstaged_expands_independently(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::create_dir_all(root.join("src")).expect("应创建目录");
    fs::write(root.join("src/a.txt"), "已暂存内容\n").expect("应写入文件");
    run_in(&root, &["git", "add", "src/a.txt"]);
    fs::write(root.join("src/a.txt"), "已暂存内容\n未暂存内容\n").expect("应修改文件");

    let project = test_project(root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();

    let root = AbsolutePathBuf::canonicalize(&root)
        .expect("仓库根应可规范化")
        .into_path_buf();
    let staged = (ProjectDiffKind::Staged, absolute(root.join("src")));
    let unstaged = (ProjectDiffKind::Unstaged, staged.1.clone());
    cx.update(|_, cx| {
        panel.update(cx, |panel, cx| {
            panel.state.borrow_mut().select(unstaged.clone());
            panel.activate_selected(true, cx);
        });
    });
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(entries.contains(&(ProjectDiffKind::Staged, "a.txt".into())));
    assert!(!entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())));

    cx.update(|_, cx| {
        panel.update(cx, |panel, cx| {
            panel.state.borrow_mut().select(staged.clone());
            panel.activate_selected(true, cx);
        });
    });
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(!entries.contains(&(ProjectDiffKind::Staged, "a.txt".into())));
    assert!(!entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())));

    cx.update(|_, cx| {
        panel.update(cx, |panel, cx| {
            panel.state.borrow_mut().select(unstaged.clone());
            panel.activate_selected(true, cx);
        });
    });
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(!entries.contains(&(ProjectDiffKind::Staged, "a.txt".into())));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "a.txt".into())));
}

#[gpui::test]
fn section_header_collapse_hides_entries_and_expand_restores(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::write(root.join("tracked.txt"), "改动\n").expect("应写入文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked(); // 扫描 + 重建

    // 初始：未暂存组条目可见。
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "tracked.txt".into())));

    let header_index = cx.read_entity(&panel, |panel, _| {
        panel
            .state
            .borrow()
            .rows()
            .iter()
            .position(|row| {
                matches!(
                    row,
                    GitRow::Header {
                        section: ProjectDiffKind::Unstaged,
                        ..
                    }
                )
            })
            .expect("未暂存分区标题应存在")
    });
    let header_y = list_row_center_y(cx, header_index);
    let click_disclosure = |cx: &mut VisualTestContext| {
        cx.simulate_click(point(px(14.), header_y), Modifiers::default());
        cx.run_until_parked();
    };
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 点击行首折叠控件只能切换一次；若事件冒泡到整行，会立即切回展开。
    click_disclosure(cx);
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(entries.is_empty(), "折叠后该分区条目应隐藏（仅剩标题行）");

    click_disclosure(cx);
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert!(entries.contains(&(ProjectDiffKind::Unstaged, "tracked.txt".into())));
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
    let project = test_project(root, cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    panel.update(cx, |panel, cx| {
        panel.toggle_group_collapsed(ProjectDiffKind::Staged, None, cx)
    });
    let original = panel.read_with(cx, |panel, _| section_entries(panel));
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
        let rows = panel.state.borrow();
        let roles = rows
            .rows()
            .iter()
            .filter_map(|row| {
                if let GitRow::Header {
                    role: Some(role), ..
                } = row
                {
                    Some(*role)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            roles,
            [Role::Source, Role::Test, Role::ConfigAndLock, Role::Docs]
        );
    });
    toggle(cx);
    assert_eq!(
        panel.read_with(cx, |panel, _| section_entries(panel)),
        original
    );
}
