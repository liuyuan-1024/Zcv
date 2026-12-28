use std::{fs, time::Duration};

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px, size};

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn header_stats_and_first_list_row_share_uniform_row_height(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project = test_project(root, cx);
    let (_, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.simulate_resize(size(px(420.), px(740.)));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    let expected = cx.update(|window, cx| zcv_ui::row_height(window, cx));
    let header = cx
        .debug_bounds("version-control-repository-header")
        .expect("应显示仓库标题行");
    let stats = cx
        .debug_bounds("version-control-stats-row")
        .expect("应显示变更统计行");
    let first_row = cx
        .debug_bounds("version-control-list-row-0")
        .expect("应显示变更列表首行");

    assert_eq!(header.size.height, expected, "仓库标题行应使用 row_height");
    assert_eq!(stats.size.height, expected, "变更统计行应使用 row_height");
    assert_eq!(
        first_row.size.height, expected,
        "变更列表首行应使用 row_height"
    );
    assert_eq!(
        stats.center().y - header.center().y,
        first_row.center().y - stats.center().y,
        "顶部三行的中心距应严格一致"
    );
}

#[gpui::test]
fn stats_row_wraps_and_keeps_grouping_button_right_aligned(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project = test_project(root, cx);
    let (_, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));

    let bounds = |cx: &mut VisualTestContext, width| {
        cx.simulate_resize(size(width, px(740.)));
        cx.run_until_parked();
        let _ = cx.refresh();
        cx.update(|_, _| {});
        (
            cx.debug_bounds("version-control-diff-counts")
                .expect("应显示变更行数统计"),
            cx.debug_bounds("version-control-grouping-button")
                .expect("应显示分组切换按钮"),
        )
    };

    let (wide_counts, wide_grouping) = bounds(cx, px(420.));
    assert!(wide_grouping.left() >= wide_counts.right());
    let (counts, grouping) = bounds(cx, px(75.));
    assert!(grouping.top() >= counts.bottom(), "分组切换按钮应换行");
    assert_eq!(px(75.) - grouping.right(), px(420.) - wide_grouping.right());
}

#[gpui::test]
fn stats_row_hides_when_no_changes_and_keeps_graph_button(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    run_in(&root, &["git", "checkout", "--", "tracked.txt"]);
    let project = test_project(root, cx);
    let (_, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    assert!(
        cx.debug_bounds("version-control-diff-counts").is_none(),
        "无变更时应隐藏变更行数统计"
    );
    assert!(
        cx.debug_bounds("version-control-grouping-button").is_none(),
        "无变更时应隐藏整条变更统计栏"
    );
    assert!(
        cx.debug_bounds("version-control-git-graph-button")
            .is_some(),
        "无变更时仓库标题行仍应保留版本控制图按钮"
    );
}

#[gpui::test]
fn repository_header_wraps_long_names_and_keeps_remote_buttons_right_aligned(
    cx: &mut TestAppContext,
) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let parent = tempfile::tempdir().expect("应创建仓库父目录");
    let long_root = parent.path().join("repository".repeat(7));
    fs::rename(root, &long_root).expect("应设置长仓库名");
    let branch_name = "feature".repeat(10);
    run_in(&long_root, &["git", "branch", "-m", &branch_name]);
    run_in(&long_root, &["git", "remote", "add", "origin", "."]);
    let project = test_project(long_root, cx);
    let (_, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));

    let bounds = |cx: &mut VisualTestContext, width| {
        cx.simulate_resize(size(width, px(740.)));
        cx.run_until_parked();
        let _ = cx.refresh();
        cx.update(|_, _| {});
        (
            cx.debug_bounds("version-control-repository-button")
                .expect("应显示仓库名"),
            cx.debug_bounds("version-control-branch-button")
                .expect("应显示分支名"),
            cx.debug_bounds("version-control-remote-operations")
                .expect("应显示远程操作"),
        )
    };

    let (wide_repo, wide_branch, wide_operations) = bounds(cx, px(1600.));
    assert!(wide_branch.left() >= wide_repo.right());
    assert!(wide_operations.left() >= wide_branch.right());

    let (repo, branch, operations) = bounds(cx, px(240.));
    assert!(repo.right() <= px(240.) && branch.right() <= px(240.));
    assert!(repo.size.height > wide_repo.size.height, "仓库名应多行显示");
    assert!(
        branch.size.height > wide_branch.size.height,
        "分支名应多行显示"
    );
    assert!(branch.top() >= repo.bottom(), "分支应移至下一行");
    assert!(operations.top() >= branch.bottom(), "远程操作应移至下一行");
    assert_eq!(
        px(240.) - operations.right(),
        px(1600.) - wide_operations.right()
    );
}

#[gpui::test]
fn hovering_unchecked_checkbox_shows_tooltip(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (_panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 行布局：工作区标题 + tracked.txt。
    assert_hover_tooltip(cx, 1);
}

#[gpui::test]
fn hovering_checkbox_shows_tooltip_with_many_rows(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 复现真实场景：大量变更文件（行数超过可视区域，触发 uniform_list 虚拟化）。
    let (root, _temp) = test_repo();
    for index in 0..40 {
        fs::write(
            root.join(format!("file-{index:02}.txt")),
            format!("内容 {index}\n"),
        )
        .expect("应写入文件");
    }
    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (_panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 悬停可视区第 6 行（未暂存组的一个文件）行尾复选框。
    let hover_y = list_row_center_y(cx, 6);
    cx.simulate_mouse_move(point(px(1907.), hover_y), None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip-view").is_some(),
        "多行场景悬停复选框也应显示 tooltip 气泡"
    );
}

#[gpui::test]
fn hover_tooltip_survives_row_rebuild(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 复现真实场景：行重建（git 操作/滚动后 rebuild_rows）后再次 hover 复选框，
    // tooltip 应仍然显示。
    let (root, _temp) = test_repo();
    fs::write(root.join("second.txt"), "第二个文件\n").expect("应写入文件");
    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 先悬停工作区第一个文件复选框（第 1 行），确认 tooltip 正常。
    let row1_y = list_row_center_y(cx, 1);
    cx.simulate_mouse_move(point(px(1907.), row1_y), None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip-view").is_some(),
        "重建前悬停复选框应显示 tooltip"
    );

    // 触发行重建：选中并暂存一个文件，行集合变为：暂存区头/文件、工作区头/剩余文件。
    cx.update(|window, cx| {
        let focus = panel.read(cx).changes_tree_focus.clone();
        window.focus(&focus, cx);
    });
    cx.dispatch_action(SelectNext);
    cx.dispatch_action(ToggleStaged);
    cx.run_until_parked();
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&panel, |panel, _| section_entries(panel))
            .iter()
            .filter(|(section, _)| *section == ProjectDiffKind::Staged)
            .count(),
        1,
        "应已暂存一个文件并触发行重建"
    );

    // 移开鼠标再移回剩余未暂存文件的复选框（第 3 行）。
    let remaining_y = list_row_center_y(cx, 3);
    cx.simulate_mouse_move(point(px(100.), remaining_y), None, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_move(point(px(1907.), remaining_y), None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip-view").is_some(),
        "行重建后悬停复选框应仍显示 tooltip"
    );
}

#[gpui::test]
fn hover_tooltip_with_partially_staged_file(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 部分暂存（MM）：文件同时出现在已暂存与未暂存两组，两个复选框 id 相同
    // （按 path 生成）——验证两组的 tooltip 是否互相干扰。
    let (root, _temp) = test_repo();
    fs::write(root.join("tracked.txt"), "第一次修改\n").expect("应修改文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "第二次修改\n").expect("应再次修改文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (_panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 行布局：已暂存头、已暂存 tracked.txt、未暂存头、未暂存 tracked.txt（第 3 行）。
    let y = list_row_center_y(cx, 3);
    cx.simulate_mouse_move(point(px(1907.), y), None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip-view").is_some(),
        "部分暂存场景悬停未暂存组复选框应显示 tooltip"
    );
}

#[gpui::test]
fn hovering_checked_checkbox_shows_tooltip(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 先暂存文件，行移到已暂存组（带对勾）。
    cx.update(|window, cx| {
        let focus = panel.read(cx).changes_tree_focus.clone();
        window.focus(&focus, cx);
    });
    cx.dispatch_action(SelectNext);
    cx.dispatch_action(ToggleStaged);
    cx.run_until_parked();
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&panel, |panel, _| section_entries(panel)),
        vec![(ProjectDiffKind::Staged, "tracked.txt".into())],
        "文件应已进入暂存区"
    );

    // 已暂存组复选框（带对勾）：行布局为暂存区头 + tracked.txt（第 1 行）。
    assert_hover_tooltip(cx, 1);
}

#[gpui::test]
fn grouped_file_name_keeps_priority_over_parent_path(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").unwrap();
    let parent = root.join("packages/very-long-directory-name/components/editor/src");
    fs::create_dir_all(&parent).unwrap();
    fs::write(parent.join("view.rs"), "new\n").unwrap();
    let project = test_project(root, cx);
    let (_, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    cx.refresh().unwrap();
    let toggle = cx.debug_bounds("version-control-grouping-button").unwrap();
    cx.simulate_click(toggle.center(), Modifiers::default());
    let layout = |cx: &mut VisualTestContext, width| {
        cx.simulate_resize(size(px(width), px(740.)));
        cx.run_until_parked();
        cx.refresh().unwrap();
        (
            cx.debug_bounds("change-file-name").unwrap(),
            cx.debug_bounds("change-parent-path").unwrap(),
        )
    };
    let (wide_name, wide_path) = layout(cx, 640.);
    let (name, path) = layout(cx, 230.);
    assert!(name.right() < path.left());
    assert_eq!(name.size.width, wide_name.size.width);
    assert!(path.size.width > px(0.) && path.size.width < wide_path.size.width);
    cx.simulate_mouse_move(name.center(), None, Modifiers::default());
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert!(cx.debug_bounds("tooltip-view").is_some());
}
