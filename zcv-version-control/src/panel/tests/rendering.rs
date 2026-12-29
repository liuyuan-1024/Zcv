use std::{fs, time::Duration};

use gpui::{Modifiers, TestAppContext, VisualTestContext, point, px, size};

use super::{super::*, support::*};

#[gpui::test]
fn header_stats_and_first_list_row_share_uniform_row_height(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let (_, cx) = open_panel(root, cx);
    cx.simulate_resize(size(px(420.), px(740.)));
    flush_frame(cx);

    let expected = cx.update(|w, cx| zcv_ui::row_height(w, cx));
    let header = cx
        .debug_bounds("version-control-repository-header")
        .unwrap();
    let stats = cx.debug_bounds("version-control-stats-row").unwrap();
    let first_row = cx.debug_bounds("version-control-list-row-0").unwrap();
    assert_eq!(
        (header.size.height, stats.size.height, first_row.size.height),
        (expected, expected, expected)
    );
    assert_eq!(
        stats.center().y - header.center().y,
        first_row.center().y - stats.center().y
    );
}

#[gpui::test]
fn stats_row_wraps_and_hides_when_no_changes(cx: &mut TestAppContext) {
    init_test_context(cx);
    {
        let (root, _temp) = test_repo();
        let (_, cx) = open_panel(root, cx);
        let bounds = |cx: &mut VisualTestContext, width| {
            cx.simulate_resize(size(width, px(740.)));
            flush_frame(cx);
            (
                cx.debug_bounds("version-control-diff-counts").unwrap(),
                cx.debug_bounds("version-control-grouping-button").unwrap(),
            )
        };
        let (wide_counts, wide_grouping) = bounds(cx, px(420.));
        assert!(wide_grouping.left() >= wide_counts.right());
        let (counts, grouping) = bounds(cx, px(75.));
        assert!(grouping.top() >= counts.bottom());
        assert_eq!(px(75.) - grouping.right(), px(420.) - wide_grouping.right());
    }

    let (root, _temp) = test_repo();
    run_in(&root, &["git", "checkout", "--", "tracked.txt"]);
    let (_, cx) = open_panel(root, cx);
    flush_frame(cx);
    assert!(cx.debug_bounds("version-control-diff-counts").is_none());
    assert!(cx.debug_bounds("version-control-grouping-button").is_none());
    assert!(
        cx.debug_bounds("version-control-git-graph-button")
            .is_some()
    );
}

#[gpui::test]
fn repository_header_wraps_long_names_and_keeps_remote_buttons_right_aligned(
    cx: &mut TestAppContext,
) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let parent = tempfile::tempdir().unwrap();
    let long_root = parent.path().join("repository".repeat(7));
    fs::rename(root, &long_root).unwrap();
    run_in(&long_root, &["git", "branch", "-m", &"feature".repeat(10)]);
    run_in(&long_root, &["git", "remote", "add", "origin", "."]);
    let (_, cx) = open_panel(long_root, cx);

    let bounds = |cx: &mut VisualTestContext, width| {
        cx.simulate_resize(size(width, px(740.)));
        flush_frame(cx);
        (
            cx.debug_bounds("version-control-repository-button")
                .unwrap(),
            cx.debug_bounds("version-control-branch-button").unwrap(),
            cx.debug_bounds("version-control-remote-operations")
                .unwrap(),
        )
    };

    let (wide_repo, wide_branch, wide_ops) = bounds(cx, px(1600.));
    assert!(wide_branch.left() >= wide_repo.right() && wide_ops.left() >= wide_branch.right());

    let (repo, branch, ops) = bounds(cx, px(240.));
    assert!(repo.right() <= px(240.) && branch.right() <= px(240.));
    assert!(
        repo.size.height > wide_repo.size.height && branch.size.height > wide_branch.size.height
    );
    assert!(branch.top() >= repo.bottom() && ops.top() >= branch.bottom());
    assert_eq!(px(240.) - ops.right(), px(1600.) - wide_ops.right());
}

#[gpui::test]
fn hovering_checkboxes_shows_tooltip_across_variants_and_rebuild(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 1. 单文件未暂存、多行虚拟化、部分暂存（MM 同路径双行）均应显示 tooltip。
    for (extra_files, partial_stage, row_index) in [(0, false, 1), (40, false, 6), (0, true, 3)] {
        let (root, _temp) = test_repo();
        for i in 0..extra_files {
            fs::write(root.join(format!("file-{i:02}.txt")), format!("内容 {i}\n")).unwrap();
        }
        if partial_stage {
            fs::write(root.join("tracked.txt"), "第一次修改\n").unwrap();
            run_in(&root, &["git", "add", "tracked.txt"]);
            fs::write(root.join("tracked.txt"), "第二次修改\n").unwrap();
        }
        let (_panel, cx) = open_panel(root, cx);
        flush_frame(cx);
        assert_hover_tooltip(cx, row_index);
    }

    // 2. 暂存触发行重建后，已暂存（带对勾）与剩余未暂存复选框均应继续显示 tooltip。
    let (root, _temp) = test_repo();
    fs::write(root.join("second.txt"), "第二个文件\n").unwrap();
    let (panel, cx) = open_panel(root, cx);
    flush_frame(cx);
    assert_hover_tooltip(cx, 1);

    cx.update(|w, cx| w.focus(&panel.read(cx).changes_tree_focus.clone(), cx));
    cx.dispatch_action(SelectNext);
    cx.dispatch_action(ToggleStaged);
    cx.run_until_parked();
    cx.run_until_parked();
    flush_frame(cx);
    assert_eq!(
        panel
            .read_with(cx, |p, _| section_entries(p))
            .iter()
            .filter(|(s, _)| *s == ProjectDiffKind::Staged)
            .count(),
        1
    );

    // 移开再悬停已暂存行（第 1 行）与剩余未暂存行（第 3 行）。
    let y1 = list_row_center_y(cx, 1);
    cx.simulate_mouse_move(point(px(100.), y1), None, Modifiers::default());
    cx.run_until_parked();
    assert_hover_tooltip(cx, 1);
    let y3 = list_row_center_y(cx, 3);
    cx.simulate_mouse_move(point(px(100.), y3), None, Modifiers::default());
    cx.run_until_parked();
    assert_hover_tooltip(cx, 3);
}

#[gpui::test]
fn grouped_file_name_keeps_priority_over_parent_path(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").unwrap();
    let parent = root.join("packages/very-long-directory-name/components/editor/src");
    fs::create_dir_all(&parent).unwrap();
    fs::write(parent.join("view.rs"), "new\n").unwrap();
    let (_, cx) = open_panel(root, cx);
    cx.refresh().unwrap();
    click_bounds(cx, "version-control-grouping-button");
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
    flush_frame(cx);
    assert!(cx.debug_bounds("tooltip-view").is_some());
}
