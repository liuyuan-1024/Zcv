use std::{fs, time::Duration};

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px, size};

use zcv_ui::tree_row_height;

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn stats_row_wraps_and_keeps_graph_button_right_aligned(cx: &mut TestAppContext) {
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
            cx.debug_bounds("version-control-git-graph-button")
                .expect("应显示版本控制图按钮"),
        )
    };

    let (wide_counts, wide_graph) = bounds(cx, px(420.));
    assert!(wide_graph.left() >= wide_counts.right());
    let (counts, graph) = bounds(cx, px(75.));
    assert!(graph.top() >= counts.bottom(), "版本控制图按钮应换行");
    assert_eq!(px(75.) - graph.right(), px(420.) - wide_graph.right());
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

    // 未暂存组 tracked.txt 行尾复选框；空的已暂存组占一行提示。
    assert_hover_tooltip(cx, 5);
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

    // 悬停可视区第 5 行（未暂存组的一个文件）行尾复选框；顶部统计行占一行，坐标加偏移。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let hover_y = f32::from(row_height) * 8.5;
    cx.simulate_mouse_move(point(px(1907.), px(hover_y)), None, Modifiers::default());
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

    // 先悬停未暂存组的一个文件复选框，确认 tooltip 正常；顶部统计行占一行，坐标加偏移。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    cx.simulate_mouse_move(
        point(px(1907.), px(f32::from(row_height) * 7.5)),
        None,
        Modifiers::default(),
    );
    cx.executor().advance_clock(Duration::from_millis(600));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip-view").is_some(),
        "重建前悬停复选框应显示 tooltip"
    );

    // 触发行重建：暂存第二个文件（空格选中并暂存），行集合变化。
    cx.update(|window, cx| {
        let focus = panel.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 移开鼠标再移回剩余未暂存文件的复选框；顶部统计行占一行。
    cx.simulate_mouse_move(
        point(px(100.), px(f32::from(row_height) * 7.5)),
        None,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.simulate_mouse_move(
        point(px(1907.), px(f32::from(row_height) * 7.5)),
        None,
        Modifiers::default(),
    );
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

    // 行布局：两个分组标题 + 已暂存组 tracked.txt + 未暂存组 tracked.txt；
    // 顶部统计行占一行，坐标加偏移。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    // 先悬停未暂存组的复选框（第 5 行）。
    cx.simulate_mouse_move(
        point(px(1907.), px(f32::from(row_height) * 7.5)),
        None,
        Modifiers::default(),
    );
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

    // 先暂存文件（空格），行移到已暂存组（带对勾）。
    cx.update(|window, cx| {
        let focus = panel.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 已暂存组复选框（带对勾）。
    assert_hover_tooltip(cx, 4);
}
