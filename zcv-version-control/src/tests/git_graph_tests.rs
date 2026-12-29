use std::{fs, path::PathBuf, process::Command};

use gpui::{Modifiers, MouseButton, TestAppContext};
use tempfile::TempDir;
use zcv_actions::DeployDocumentFind;
use zcv_find::FindToolbar;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{PaneToolbarItemLocation, PaneToolbarItemView};

use super::*;
use crate::test_support::{test_project, test_project_roots};

struct GitGraphFindHost {
    view: Entity<GitGraphView>,
    controls: Entity<FindToolbar<GitGraphView>>,
}

impl Render for GitGraphFindHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.controls.clone()).child(self.view.clone())
    }
}

fn git_repo(subject: &str) -> (PathBuf, TempDir) {
    let temp_dir = tempfile::tempdir().unwrap();
    let root = temp_dir.path().to_path_buf();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} 失败：{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-q", "-b", "master"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Test User"]);
    fs::write(root.join("file.txt"), "内容\n").unwrap();
    run(&["add", "file.txt"]);
    run(&["commit", "-qm", subject]);
    (root, temp_dir)
}

#[gpui::test]
fn git_graph_follows_active_repository_after_switch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root_a, _temp_a) = git_repo("仓库 A 的提交");
    let (root_b, _temp_b) = git_repo("仓库 B 的提交");
    let project = test_project_roots(vec![root_a, root_b.clone()], cx);
    let git_store = project.read_with(cx, |p, _| p.git_store());
    let view = cx.new(|cx| GitGraphView::new(project, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    let subjects = |cx: &mut TestAppContext| {
        view.read_with(cx, |v, _| {
            v.rows
                .iter()
                .map(|r| r.commit.subject.clone())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(subjects(cx), vec!["仓库 A 的提交"]);

    git_store.update(cx, |s, cx| {
        s.set_active_repository(AbsolutePathBuf::canonicalize(&root_b).unwrap(), cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(subjects(cx), vec!["仓库 B 的提交"]);
}

#[gpui::test]
fn git_graph_find_from_content_focuses_its_find_bar(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let project = test_project(directory.path().to_path_buf(), cx);
    let (host, cx) = cx.add_window_view(move |_, cx| GitGraphFindHost {
        view: cx.new(|cx| GitGraphView::new(project, cx)),
        controls: cx.new(FindToolbar::<GitGraphView>::new),
    });
    let (view, controls) = host.read_with(cx, |h, _| (h.view.clone(), h.controls.clone()));
    cx.update(|window, cx| {
        let loc = controls.update(cx, |c, cx| {
            c.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx)
        });
        assert_eq!(loc, PaneToolbarItemLocation::PrimaryLeft);
        window.focus(&view.read(cx).focus.clone(), cx);
    });
    cx.refresh().unwrap();
    cx.dispatch_action(DeployDocumentFind);
    let query_focus = view.read_with(cx, |v, cx| {
        let bar = v.find_bar.read(cx);
        assert!(bar.visible());
        bar.query_focus_handle(cx)
    });
    cx.update(|w, _| assert!(query_focus.is_focused(w)));
}

/// 行高必须跟随内容字号通道（`cmd-=` 缩放应生效）。
#[gpui::test]
fn row_height_follows_content_font_size(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| {
        typography::set_base_typography(cx, None, None, None);
        let original = f32::from(typography::content_size(cx));
        let baseline = row_height(typography::content_line(cx), typography::ui_size(cx));

        typography::set_base_typography(cx, Some(original + 4.), None, None);
        let enlarged = row_height(typography::content_line(cx), typography::ui_size(cx));
        typography::set_base_typography(cx, Some(original), None, None);

        assert!(enlarged > baseline);
        assert_eq!(
            row_height(typography::content_line(cx), typography::ui_size(cx)),
            baseline
        );
    });
}

#[test]
fn column_widths_resize_and_reset_respect_bounds() {
    let total = |w: &[Pixels]| -> f32 { w.iter().map(|v| f32::from(*v)).sum() };

    let mut widths = [px(140.0), px(400.0), px(100.0), px(120.0), px(100.0)];
    let before = total(&widths);
    resize_column_widths(&mut widths, 0, px(-500.0));
    assert!((before - total(&widths)).abs() < f32::EPSILON);
    assert_eq!((widths[0], widths[1]), (COLUMN_MIN_WIDTH, px(524.0)));

    let mut widths = [px(100.0), px(500.0), px(100.0), px(120.0), px(100.0)];
    resize_column_widths(&mut widths, 0, px(500.0));
    assert_eq!(
        (widths[0], widths[1]),
        (COLUMN_RESIZE_MAX_WIDTHS[0], px(280.0))
    );

    let mut widths = [px(200.0), px(700.0), px(100.0), px(120.0), px(100.0)];
    resize_column_widths(&mut widths, 0, px(-500.0));
    assert_eq!(
        (widths[0], widths[1]),
        (px(100.0), COLUMN_RESIZE_MAX_WIDTHS[1])
    );

    let mut invalid = [px(8.0), px(8.0), px(100.0), px(120.0), px(100.0)];
    assert_eq!(resize_column_widths(&mut invalid, 0, px(10.0)), px(0.0));
    assert_eq!((invalid[0], invalid[1]), (px(8.0), px(8.0)));

    let mut widths = [px(220.0), px(420.0), px(120.0), px(112.0), px(96.0)];
    let before = total(&widths);
    reset_column_width(&mut widths, 0, px(160.0));
    assert_eq!((widths[0], widths[1]), (px(160.0), px(480.0)));
    assert!((before - total(&widths)).abs() < f32::EPSILON);

    let graph_width = |rows: &[GraphRow]| {
        rows.iter()
            .map(|r| r.layout.max_lanes)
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
    assert_eq!(graph_width(&[row(1)]), px(16.0));
    assert_eq!(graph_width(&[row(1), row(3)]), px(48.0));
    assert_eq!(graph_width(&[]), px(0.0));
}

/// 回归：提交图视图与其搜索栏之间不得互相强引用（弱句柄释放后应一起回收）。
#[gpui::test]
fn git_graph_view_and_find_bar_release_together(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let project = test_project(directory.path().to_path_buf(), cx);
    let view = cx.new(|cx| GitGraphView::new(project, cx));
    let find_bar = view.read_with(cx, |v, _| v.find_bar.clone());
    let (weak_view, weak_bar) = (view.downgrade(), find_bar.downgrade());

    let (_, visual) = cx.add_window_view(|window, cx| {
        let controls = cx.new(FindToolbar::<GitGraphView>::new);
        controls.update(cx, |c, cx| {
            c.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx)
        });
        gpui::Empty
    });
    visual.run_until_parked();

    drop(find_bar);
    drop(view);
    for _ in 0..4 {
        visual.update(|_, _| {});
        visual.run_until_parked();
    }
    assert!(weak_view.upgrade().is_none(), "提交图视图应被回收");
    assert!(weak_bar.upgrade().is_none(), "搜索栏应随视图一起释放");
}

#[gpui::test]
fn commit_context_menu_copies_oid_short_sha_subject_and_author(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _directory) = git_repo("菜单操作");
    let project = test_project(root, cx);
    let (view, visual) = cx.add_window_view(|_, cx| GitGraphView::new(project, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let oid = view.read_with(visual, |v, _| v.rows[0].commit.oid.clone());
    for (entry_index, want) in ["菜单操作", "Test User", oid.as_str(), &oid[..7]]
        .into_iter()
        .enumerate()
    {
        let pos = visual.debug_bounds("git-graph-row-0").unwrap().center();
        visual.simulate_mouse_down(pos, MouseButton::Right, Modifiers::default());
        visual.simulate_mouse_up(pos, MouseButton::Right, Modifiers::default());
        visual.run_until_parked();
        view.read_with(visual, |v, _| {
            assert_eq!(v.selected, Some(0));
            assert!(v.context_menu.is_open());
        });
        for _ in 0..=entry_index {
            visual.dispatch_action(zcv_actions::menu::SelectNext);
        }
        visual.dispatch_action(zcv_actions::menu::Confirm);
        visual.run_until_parked();
        assert!(!view.read_with(visual, |v, _| v.context_menu.is_open()));
        assert_eq!(
            visual.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text())),
            Some(want.to_owned())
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
    let initial_width = view.read_with(visual, |v, _| v.column_widths[0]);
    let handle = visual.debug_bounds("git-graph-column-resize-0").unwrap();
    let start = handle.center();
    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(
        point(start.x + px(24.), start.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    visual.run_until_parked();
    let resized_width = view.read_with(visual, |v, _| v.column_widths[0]);
    assert_ne!(resized_width, initial_width);

    visual.simulate_mouse_up(
        point(px(-10.), px(-10.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    visual.simulate_mouse_move(
        point(start.x + px(80.), start.y),
        None,
        Modifiers::default(),
    );
    visual.run_until_parked();
    assert_eq!(
        view.read_with(visual, |v, _| v.column_widths[0]),
        resized_width
    );
}
