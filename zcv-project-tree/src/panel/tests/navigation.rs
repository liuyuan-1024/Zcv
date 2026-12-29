use std::{collections::HashSet, fs, path::PathBuf, sync::Arc};

use gpui::{
    AppContext, ClipboardEntry, ClipboardItem, Entity, ExternalPaths, KeyBinding, Modifiers,
    MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext, VisualTestContext,
    point, px,
};

use zcv_actions::project_tree;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};

use super::{
    super::{ProjectTreePanel, transfer::TreeClipboard},
    support::*,
};

fn click_with_count(cx: &mut VisualTestContext, position: Point<Pixels>, click_count: usize) {
    cx.simulate_event(MouseDownEvent {
        position,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        position,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count,
    });
    cx.run_until_parked();
}

fn open_expanded_tree(
    project: Entity<Project>,
    cx: &mut TestAppContext,
) -> (Entity<ProjectTreePanel>, &mut VisualTestContext) {
    let (tree, vcx) = cx.add_window_view(move |_, cx| {
        let mut tree = test_tree(project, cx);
        let root = tree.roots[0].clone();
        tree.state.borrow_mut().expand(root);
        tree.rebuild_rows(cx);
        tree
    });
    vcx.run_until_parked();
    (tree, vcx)
}

#[gpui::test]
fn reveal_empty_project_snapshot_and_external_paste(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. reveal 展开祖先并独立于键盘游标维护活动文件标记
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let nested = root.join("src").join("feature");
    fs::create_dir_all(&nested).unwrap();
    let file = nested.join("mod.rs");
    fs::write(&file, "content").unwrap();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |t, cx| t.reveal_active_path(Some(file.clone()), cx));
    cx.run_until_parked();
    cx.read_entity(&tree, |t, _| {
        assert_eq!(t.active_path.as_deref(), Some(abs(&file).as_path()));
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&file).as_path())
        );
        assert!(
            t.state
                .borrow()
                .rows()
                .iter()
                .any(|r| r.path.as_path() == file)
        );
        assert!(t.state.borrow().expanded().contains(&abs(root.join("src"))));
        assert!(t.state.borrow().expanded().contains(&abs(&nested)));
        t.state.borrow_mut().select_up();
        assert_ne!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&file).as_path())
        );
        assert_eq!(t.active_path.as_deref(), Some(file.as_path()));
    });

    // 2. reveal 项目外路径清空活动标记
    tree.update(cx, |t, cx| {
        t.reveal_active_path(Some(PathBuf::from("/outside/project.txt")), cx);
    });
    cx.read_entity(&tree, |t, _| assert!(t.active_path.is_none()));

    // 3. 空项目无根且行模型为空
    let empty_project = cx.update(|cx| {
        cx.new(|cx| Project::empty_with_watcher(test_languages(), Arc::new(TestWatcher::new()), cx))
    });
    let (empty_tree, vcx) = cx.add_window_view(move |_, cx| test_tree(empty_project, cx));
    vcx.read_entity(&empty_tree, |t, _| {
        assert!(t.roots.is_empty() && t.state.borrow().rows().is_empty());
    });

    // 4. worktree 快照变化自动刷新行模型
    let (temp, project, _, _, _) = three_file_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    let new_file = abs(temp.path()).into_path_buf().join("new.txt");
    project.update(cx, |p, cx| p.create_path(&new_file, false, cx).unwrap());
    cx.run_until_parked();
    assert!(cx.read_entity(&tree, |t, _| {
        t.state
            .borrow()
            .rows()
            .iter()
            .any(|r| r.path.as_path() == new_file)
    }));

    // 5. 粘贴系统外部文件优先于内部剪贴板并落入选中目录
    let (_t, project, _root, file_a, _b, target) = paste_project(cx);
    let external = tempfile::tempdir().unwrap();
    let source = external.path().join("外部.txt");
    fs::write(&source, "导入内容").unwrap();
    let sel = target.clone();
    let (tree, vcx) = cx.add_window_view(move |_, cx| {
        let mut t = test_tree(project, cx);
        t.clipboard = Some(TreeClipboard::Copied(vec![abs(file_a)]));
        t.state.borrow_mut().select(abs(sel));
        t
    });
    vcx.run_until_parked();
    vcx.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            [source.clone()].into_iter().collect(),
        ))],
    });
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_paste(&project_tree::Paste, w, cx)
    });
    vcx.run_until_parked();
    assert_eq!(
        fs::read_to_string(target.join("外部.txt")).unwrap(),
        "导入内容"
    );
    assert!(source.exists() && !target.join("a.txt").exists());
}

#[gpui::test]
fn click_and_keyboard_selection_behaviors(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));

    // 1. 未聚焦项目树首击即聚焦并打开文件
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").unwrap();
    let (tree, workspace, vcx) = workspace_tree(test_project(root, cx), cx);
    let row_y = tree_row_y(vcx);
    vcx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&workspace, |ws, cx| {
        assert_eq!(
            ws.active_pane().read(cx).active_path(cx).as_deref(),
            Some(file.as_path())
        );
    });
    vcx.update(|w, cx| assert!(tree.read(cx).focus.contains_focused(w, cx)));

    // 2. 快速连点目录每次切换展开/折叠（不吞掉 click_count >= 2）
    let (root, _temp) = test_git_repo();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("file.txt"), "x\n").unwrap();
    let project = test_project(root, cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    let pos = point(px(100.), tree_row_y(vcx)(1));
    for (count, expanded) in [(1, true), (2, false), (3, true)] {
        click_with_count(vcx, pos, count);
        vcx.read_entity(&tree, |t, _| {
            assert_eq!(t.state.borrow().expanded().contains(&abs(&sub)), expanded);
        });
    }

    // 3. 点击已标记文件：单选收拢并保持树焦点，双击聚焦编辑器
    let (_t, project, file_a, file_b, _) = three_file_project(cx);
    let (tree, workspace, vcx) = workspace_tree(project, cx);
    let row_y = tree_row_y(vcx);
    vcx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    let row2 = point(px(10.), row_y(2));
    vcx.simulate_mouse_down(row2, MouseButton::Left, secondary);
    vcx.simulate_mouse_up(row2, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&workspace, |ws, cx| {
        assert_eq!(
            ws.active_pane().read(cx).active_path(cx).as_deref(),
            Some(file_a.as_path())
        );
    });
    vcx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&workspace, |ws, cx| {
        assert_eq!(
            ws.active_pane().read(cx).active_path(cx).as_deref(),
            Some(file_a.as_path())
        );
    });
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(t.state.borrow().selected_set().len(), 0);
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file_a.as_path())
        );
    });
    vcx.update(|w, cx| assert!(tree.read(cx).focus.is_focused(w)));
    click_with_count(vcx, point(px(10.), row_y(1)), 2);
    vcx.update(|w, cx| {
        let pane = workspace.read(cx).active_pane().read(cx);
        assert_eq!(pane.active_path(cx).as_deref(), Some(file_a.as_path()));
        assert!(
            pane.active_item()
                .unwrap()
                .item_focus_handle(cx)
                .contains_focused(w, cx)
        );
    });
    assert!(file_b.exists());

    // 4. 点击已标记目录：切换点击行展开并收拢为单选
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let (dir_a, dir_b) = (root.join("a"), root.join("b"));
    fs::create_dir(&dir_a).unwrap();
    fs::create_dir(&dir_b).unwrap();
    let project = test_project(root, cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    let row_y = tree_row_y(vcx);
    vcx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    vcx.simulate_click(point(px(10.), row_y(2)), secondary);
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert!(s.expanded().contains(&abs(&dir_a)) && !s.expanded().contains(&abs(&dir_b)));
        assert_eq!(s.selected_set().len(), 2);
    });
    vcx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert!(!s.expanded().contains(&abs(&dir_a)) && !s.expanded().contains(&abs(&dir_b)));
        assert_eq!(
            s.selected().map(AbsolutePathBuf::as_path),
            Some(abs(&dir_a).as_path())
        );
        assert!(s.selected_set().is_empty());
    });

    // 5. Shift 点击区间扩展、Secondary 点击增删多选、Shift+Down 键盘扩展
    let (_t, project, file_a, file_b, file_c) = three_file_project(cx);
    let (tree, vcx) = open_expanded_tree(project, cx);
    vcx.update(|_, cx| {
        cx.bind_keys([KeyBinding::new(
            "shift-down",
            project_tree::SelectNextExtend,
            Some("ProjectTree && not_editing"),
        )]);
    });
    focus_tree(&tree, vcx);
    let row_y = tree_row_y(vcx);
    vcx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    vcx.simulate_click(
        point(px(10.), row_y(3)),
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert_eq!(
            s.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
        assert_eq!(
            s.selected_set(),
            &HashSet::from([abs(&file_a), abs(&file_b), abs(&file_c)])
        );
    });

    vcx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    vcx.simulate_click(point(px(10.), row_y(2)), secondary);
    vcx.simulate_click(point(px(10.), row_y(3)), secondary);
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert_eq!(
            s.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
        assert_eq!(
            s.selected_set(),
            &HashSet::from([abs(&file_a), abs(&file_b), abs(&file_c)])
        );
    });
    vcx.simulate_click(point(px(10.), row_y(3)), secondary);
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert_eq!(
            s.selected_set(),
            &HashSet::from([abs(&file_a), abs(&file_b)])
        );
        assert_eq!(
            s.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
    });

    tree.update(vcx, |t, _| t.state.borrow_mut().select(abs(&file_a)));
    vcx.simulate_keystrokes("shift-down");
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert_eq!(
            s.selected().map(AbsolutePathBuf::as_path),
            Some(file_b.as_path())
        );
        assert_eq!(
            s.selected_set(),
            &HashSet::from([abs(&file_a), abs(&file_b)])
        );
    });
}

#[gpui::test]
fn blank_area_click_keeps_empty_and_clears_selection_with_focus(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").unwrap();
    let (tree, vcx) = open_expanded_tree(test_project(root, cx), cx);
    let row_y = tree_row_y(vcx);

    // 1. 初始无选中，空白点击保持空选中
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert!(s.selected().is_none() && s.selected_set().is_empty());
    });
    vcx.simulate_click(point(px(10.), row_y(3)), Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert!(s.selected().is_none() && s.selected_set().is_empty());
    });

    // 2. 选中文件并失焦后，空白点击清空选中并聚焦面板
    vcx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file.as_path())
        );
    });
    vcx.update(|w, cx| w.blur(cx));
    assert!(!vcx.update(|w, cx| tree.read(cx).focus.contains_focused(w, cx)));
    vcx.simulate_click(point(px(10.), row_y(3)), Modifiers::default());
    vcx.run_until_parked();
    assert!(vcx.update(|w, cx| tree.read(cx).focus.is_focused(w)));
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert!(s.selected().is_none() && s.selected_set().is_empty());
    });
}
