use std::{fs, path::PathBuf, process::Command};

use zcv_actions::DeployDocumentFind;
use zcv_find::FindToolbar;
use zcv_workspace::{PaneToolbarItemLocation, PaneToolbarItemView};

use super::*;
use crate::test_support::{test_project, test_project_roots};
use gpui::{Modifiers, TestAppContext};
use tempfile::TempDir;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};

struct GitGraphFindHost {
    view: Entity<GitGraphView>,
    controls: Entity<FindToolbar<GitGraphView>>,
}

fn git_repo(subject: &str) -> (PathBuf, TempDir) {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let root = temp_dir.path().to_path_buf();
    run_git(&root, &["init", "-q", "-b", "master"]);
    run_git(&root, &["config", "user.email", "test@example.com"]);
    run_git(&root, &["config", "user.name", "Test User"]);
    fs::write(root.join("file.txt"), "内容\n").expect("应写入文件");
    run_git(&root, &["add", "file.txt"]);
    run_git(&root, &["commit", "-q", "-m", subject]);
    (root, temp_dir)
}

fn run_git(dir: &std::path::Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("应执行 git 命令");
    assert!(
        output.status.success(),
        "命令 {:?} 失败：{}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

impl Render for GitGraphFindHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.controls.clone()).child(self.view.clone())
    }
}

#[gpui::test]
fn git_graph_follows_active_repository_after_switch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root_a, _temp_a) = git_repo("仓库 A 的提交");
    let (root_b, _temp_b) = git_repo("仓库 B 的提交");
    let project = test_project_roots(vec![root_a, root_b.clone()], cx);
    let git_store = cx.read_entity(&project, |project, _| project.git_store());
    let view = cx.new(|cx| GitGraphView::new(project, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    let subjects = |cx: &mut TestAppContext| {
        cx.read_entity(&view, |view, _| {
            view.rows
                .iter()
                .map(|row| row.commit.subject.clone())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(subjects(cx), vec!["仓库 A 的提交"]);

    git_store.update(cx, |store, cx| {
        store.set_active_repository(AbsolutePathBuf::canonicalize(&root_b).unwrap(), cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        subjects(cx),
        vec!["仓库 B 的提交"],
        "已打开的提交图应跟随活动仓库切换"
    );
}

#[gpui::test]
fn git_graph_find_from_content_focuses_its_find_bar(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project = test_project(directory.path().to_path_buf(), cx);
    let (host, cx) = cx.add_window_view(move |_, cx| GitGraphFindHost {
        view: cx.new(|cx| GitGraphView::new(project, cx)),
        controls: cx.new(FindToolbar::<GitGraphView>::new),
    });
    let (view, controls) = host.read_with(cx, |host, _| (host.view.clone(), host.controls.clone()));
    cx.update(|window, cx| {
        let location = controls.update(cx, |controls, cx| {
            controls.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx)
        });
        assert_eq!(location, PaneToolbarItemLocation::PrimaryLeft);
        let focus = view.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.refresh().unwrap();
    cx.dispatch_action(DeployDocumentFind);
    let query_focus = view.read_with(cx, |view, cx| {
        let bar = view.find_bar.read(cx);
        assert!(bar.visible());
        bar.query_focus_handle(cx)
    });
    cx.update(|window, _| assert!(query_focus.is_focused(window)));
}

/// 行高必须跟随内容字号通道：内容字号放大后行高应变大。
/// 若走错通道，`cmd-=`（workspace::IncreaseContentZoom）对版本控制图没有任何可见效果。
#[gpui::test]
fn row_height_follows_content_font_size(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        // 先测量默认字号的字体度量，确保基准和还原后的行高按同一规则计算。
        typography::set_base_typography(cx, None, None, None);
        let original = f32::from(typography::content_size(cx));
        let baseline = row_height(typography::content_line(cx), typography::ui_size(cx));

        typography::set_base_typography(cx, Some(original + 4.), None, None);
        let enlarged = row_height(typography::content_line(cx), typography::ui_size(cx));
        typography::set_base_typography(cx, Some(original), None, None);

        assert!(
            enlarged > baseline,
            "内容字号 {original} → {} 应放大行高，实际 {baseline:?} → {enlarged:?}",
            original + 4.
        );
        assert_eq!(
            row_height(typography::content_line(cx), typography::ui_size(cx)),
            baseline,
            "还原内容字号后行高应回到原值"
        );
    });
}

#[test]
fn column_resize_preserves_total_width_and_minimums() {
    let mut widths = [px(140.0), px(400.0), px(100.0), px(120.0), px(100.0)];
    let total_before: f32 = widths.iter().map(|width| f32::from(*width)).sum();

    resize_column_widths(&mut widths, 0, px(-500.0));

    let total_after: f32 = widths.iter().map(|width| f32::from(*width)).sum();
    assert!((total_before - total_after).abs() < f32::EPSILON);
    assert_eq!(widths[0], COLUMN_MIN_WIDTH);
    assert_eq!(widths[1], px(524.0));
}

#[test]
fn graph_column_width_uses_only_actual_lane_count() {
    let graph_column_width = |rows: &[GraphRow]| {
        rows.iter()
            .map(|row| row.layout.max_lanes)
            .max()
            .unwrap_or_default() as f32
            * LANE_WIDTH
    };
    let row = |max_lanes| GraphRow {
        commit: GraphCommit {
            oid: String::new(),
            parents: Vec::new(),
            author_name: String::new(),
            timestamp: 0,
            subject: String::new(),
            refs: Vec::new(),
        },
        layout: GraphRowLayout {
            dot_lane: 0,
            dot_color: 0,
            lines: Vec::new(),
            max_lanes,
        },
    };

    assert_eq!(graph_column_width(&[row(1)]), px(16.0));
    assert_eq!(graph_column_width(&[row(1), row(3)]), px(48.0));
    assert_eq!(graph_column_width(&[]), px(0.0));
}

#[test]
fn column_resize_respects_maximums_on_both_sides() {
    let mut widths = [px(100.0), px(500.0), px(100.0), px(120.0), px(100.0)];
    resize_column_widths(&mut widths, 0, px(500.0));
    assert_eq!(widths[0], COLUMN_RESIZE_MAX_WIDTHS[0]);
    assert_eq!(widths[1], px(280.0));

    let mut widths = [px(200.0), px(700.0), px(100.0), px(120.0), px(100.0)];
    resize_column_widths(&mut widths, 0, px(-500.0));
    assert_eq!(widths[0], px(100.0));
    assert_eq!(widths[1], COLUMN_RESIZE_MAX_WIDTHS[1]);
}

#[test]
fn column_resize_ignores_an_invalid_existing_pair() {
    let mut widths = [px(8.0), px(8.0), px(100.0), px(120.0), px(100.0)];
    assert_eq!(resize_column_widths(&mut widths, 0, px(10.0)), px(0.0));
    assert_eq!(widths[0], px(8.0));
    assert_eq!(widths[1], px(8.0));
}

#[test]
fn double_click_reset_restores_left_column_and_preserves_total_width() {
    let mut widths = [px(220.0), px(420.0), px(120.0), px(112.0), px(96.0)];
    let total_before: f32 = widths.iter().map(|width| f32::from(*width)).sum();

    reset_column_width(&mut widths, 0, px(160.0));

    let total_after: f32 = widths.iter().map(|width| f32::from(*width)).sum();
    assert_eq!(widths[0], px(160.0));
    assert_eq!(widths[1], px(480.0));
    assert!((total_before - total_after).abs() < f32::EPSILON);
}

/// 回归：提交图视图与其搜索栏之间不得互相强引用。
///
/// C4 后视图持有 FindBar，FindBar 又强持有视图作为搜索目标，构成环；
/// 关闭标签/面板（不触发活动 Item 变化、因而不会清 target）时两者都无法释放。
/// 目标改为弱句柄后，释放外部强引用即可让视图与搜索栏一起释放。
#[gpui::test]
fn git_graph_view_and_find_bar_release_together(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project = test_project(directory.path().to_path_buf(), cx);
    let view = cx.new(|cx| GitGraphView::new(project, cx));
    let find_bar = cx.read_entity(&view, |view, _| view.find_bar.clone());
    let weak_view = view.downgrade();
    let weak_find_bar = find_bar.downgrade();

    // 模拟工具项激活：搜索栏把视图登记为自搜索目标。
    let (_, visual) = cx.add_window_view(|window, cx| {
        let controls = cx.new(FindToolbar::<GitGraphView>::new);
        controls.update(cx, |controls, cx| {
            controls.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx);
        });
        gpui::Empty
    });
    visual.run_until_parked();

    drop(find_bar);
    drop(view);
    // 实体释放分多轮 effect 完成：逐轮刷新直到视图与搜索栏都被回收。
    for _ in 0..4 {
        visual.update(|_, _| {});
        visual.run_until_parked();
    }

    assert!(
        weak_view.upgrade().is_none(),
        "提交图视图在外部强引用释放后应被回收（不再被搜索栏强持有）"
    );
    assert!(weak_find_bar.upgrade().is_none(), "搜索栏应随视图一起释放");
}

#[gpui::test]
fn commit_context_menu_copies_oid_short_sha_subject_and_author(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _directory) = git_repo("菜单操作");
    let project = test_project(root, cx);
    let (view, visual) = cx.add_window_view(|_, cx| GitGraphView::new(project, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let oid = view.read_with(visual, |view, _| view.rows[0].commit.oid.clone());
    let expected = ["菜单操作", "Test User", oid.as_str(), &oid[..7]];
    for (entry_index, want) in expected.iter().enumerate() {
        let position = visual.debug_bounds("git-graph-row-0").unwrap().center();
        visual.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
        visual.simulate_mouse_up(position, MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        assert_eq!(view.read_with(visual, |view, _| view.selected), Some(0));
        assert!(view.read_with(visual, |view, _| view.context_menu.is_open()));

        for _ in 0..=entry_index {
            visual.dispatch_action(zcv_actions::menu::SelectNext);
        }
        visual.dispatch_action(zcv_actions::menu::Confirm);
        visual.run_until_parked();

        assert!(!view.read_with(visual, |view, _| view.context_menu.is_open()));
        assert_eq!(
            visual.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
            Some((*want).to_owned())
        );
    }
}

#[gpui::test]
fn column_resize_ends_when_released_outside_graph(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _directory) = git_repo("调整列宽");
    let project = test_project(root, cx);
    let (view, visual) = cx.add_window_view(|_, cx| GitGraphView::new(project, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let handle = visual.debug_bounds("git-graph-column-resize-0").unwrap();
    visual.simulate_mouse_down(handle.center(), MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    assert!(view.read_with(visual, |view, _| view.column_resize.is_some()));
    visual.simulate_mouse_up(
        point(px(-10.), px(-10.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    visual.run_until_parked();
    assert!(view.read_with(visual, |view, _| view.column_resize.is_none()));
}
