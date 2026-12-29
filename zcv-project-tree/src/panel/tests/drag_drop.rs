use std::{fs, path::Path};

use gpui::{
    AppContext, Entity, ExternalPaths, FileDropEvent, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px,
};

use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};

use super::{
    super::{drag::HOVER_EXPAND_DELAY, transfer::TreeClipboard, *},
    support::*,
};

fn click_row(cx: &mut VisualTestContext, row: usize, mods: Modifiers) {
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(row)), mods);
}

fn begin_drag_to(cx: &mut VisualTestContext, from_row: usize, to_row: usize) {
    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(from_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(from_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(to_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
}

fn simulate_drag(cx: &mut VisualTestContext, from_row: usize, to_row: usize) {
    let row_y = tree_row_y(cx);
    begin_drag_to(cx, from_row, to_row);
    cx.simulate_mouse_up(
        point(px(10.), row_y(to_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
}

fn scroll_y(tree: &Entity<ProjectTreePanel>, cx: &mut VisualTestContext) -> Pixels {
    cx.read_entity(tree, |t, _| {
        t.scroll.handle().0.borrow().base_handle.offset().y
    })
}

fn is_expanded(tree: &Entity<ProjectTreePanel>, path: &Path, cx: &mut VisualTestContext) -> bool {
    cx.read_entity(tree, |t, _| {
        t.state.borrow().expanded().contains(&abs(path))
    })
}

#[gpui::test]
fn internal_drag_moves_files_preserves_clipboard_and_rejects_invalid_drops(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 单文件拖入目录走移动管线，不改变折叠意图，游标停在目标目录
    let (_t, project, _root, file_a, _file_b, target) = paste_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    simulate_drag(vcx, 2, 1);
    assert!(!file_a.exists() && fs::read_to_string(target.join("a.txt")).unwrap() == "a");
    vcx.read_entity(&tree, |t, _| {
        assert!(t.conflict.is_none() && t.drag_session.is_none());
        assert!(!t.state.borrow().expanded().contains(&abs(&target)));
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.as_path())
        );
    });

    // 2. 拖拽文件不消费剪切板
    let (_t, project, _root, file_a, _file_b, file_c, target) = drag_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| {
        let mut tree = test_tree(project, cx);
        tree.clipboard = Some(TreeClipboard::Cut(vec![abs(file_c)]));
        tree
    });
    vcx.run_until_parked();
    simulate_drag(vcx, 2, 1);
    assert!(target.join("a.txt").is_file() && !file_a.exists());
    vcx.read_entity(&tree, |t, _| {
        assert!(matches!(t.clipboard, Some(TreeClipboard::Cut(_))))
    });

    // 3. 多选包含目录自身时落回起点或选中项取消整次移动且不触发悬停展开
    let (_t, project, _root, file_a, _b, _c, target) = drag_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    tree.update(vcx, |t, cx| {
        let mut state = t.state.borrow_mut();
        state.select(abs(&target));
        state.toggle_selection(&abs(&file_a));
        cx.notify();
    });
    vcx.run_until_parked();
    begin_drag_to(vcx, 1, 1);
    vcx.read_entity(&tree, |t, _| {
        assert!(
            t.drag_session
                .as_ref()
                .is_some_and(|s| s.hover_expand_task.is_none())
        )
    });
    vcx.executor().advance_clock(HOVER_EXPAND_DELAY * 2);
    vcx.run_until_parked();
    let row_y = tree_row_y(vcx);
    vcx.simulate_mouse_up(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    assert!(!is_expanded(&tree, &target, vcx));
    for (from, to) in [(1, 1), (2, 2), (2, 1)] {
        simulate_drag(vcx, from, to);
    }
    assert!(file_a.is_file() && !target.join("a.txt").exists());

    // 4. 拖动目录行不触发展开；拖入自身子树被拒绝
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let src = root.join("src");
    let inner = src.join("inner.txt");
    fs::create_dir(&src).unwrap();
    fs::write(&inner, "inner").unwrap();
    let project = test_project(root, cx);
    let (tree, vcx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| test_tree(project, cx)
    });
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    simulate_drag(vcx, 1, 0);
    assert!(!is_expanded(&tree, &src, vcx) && inner.is_file());

    let (tree2, vcx) = cx.add_window_view({
        let src = src.clone();
        move |_, cx| {
            let mut tree = test_tree(project, cx);
            tree.state.borrow_mut().expand(abs(src));
            tree.rebuild_rows(cx);
            tree
        }
    });
    vcx.run_until_parked();
    simulate_drag(vcx, 1, 2);
    assert!(inner.is_file());
    vcx.read_entity(&tree2, |t, _| assert!(t.conflict.is_none()));
}

#[gpui::test]
fn multi_selection_drag_across_click_modes_frozen_payload_and_repeated_moves(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };

    // 1. 预置标记集合拖起移动全部选中项
    let (_t, project, _root, file_a, file_b, target) = paste_project(cx);
    let (sa, sb) = (file_a.clone(), file_b.clone());
    let (_tree, vcx) = cx.add_window_view(move |_, cx| {
        let tree = test_tree(project, cx);
        let mut state = tree.state.borrow_mut();
        state.select(abs(&sa));
        state.toggle_selection(&abs(&sa));
        state.toggle_selection(&abs(&sb));
        drop(state);
        tree
    });
    vcx.run_until_parked();
    simulate_drag(vcx, 2, 1);
    assert!(
        !file_a.exists()
            && !file_b.exists()
            && target.join("a.txt").is_file()
            && target.join("b.txt").is_file()
    );

    // 2. 拖拽不误开文件预览并保持多选
    let (_t, project, _root, file_a, file_b, _c, target) = drag_project(cx);
    let (tree, workspace, vcx) = workspace_tree(project, cx);
    click_row(vcx, 2, Modifiers::default());
    click_row(vcx, 3, secondary);
    vcx.run_until_parked();
    let tabs_before = vcx.read_entity(&workspace, |w, cx| w.active_pane().read(cx).tabs().len());
    simulate_drag(vcx, 2, 1);
    assert_eq!(
        vcx.read_entity(&workspace, |w, cx| w.active_pane().read(cx).tabs().len()),
        tabs_before
    );
    assert!(
        !file_a.exists()
            && !file_b.exists()
            && target.join("a.txt").is_file()
            && target.join("b.txt").is_file()
    );
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.as_path())
        );
    });

    // 3. 普通点击 + cmd 多选（含未聚焦首击、shift 区间多选）
    for mode in ["cmd", "unfocused_cmd", "shift"] {
        let (_t, project, _root, file_a, file_b, file_c, target) = drag_project(cx);
        let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
        vcx.run_until_parked();
        match mode {
            "cmd" => {
                focus_tree(&tree, vcx);
                click_row(vcx, 2, Modifiers::default());
                click_row(vcx, 3, secondary);
                click_row(vcx, 4, secondary);
                vcx.run_until_parked();
                vcx.read_entity(&tree, |t, _| {
                    assert!(t.state.borrow().is_in_selection_set(&abs(&file_a)))
                });
                simulate_drag(vcx, 2, 1);
                assert!(!file_a.exists() && !file_b.exists() && !file_c.exists());
                assert!(
                    target.join("a.txt").is_file()
                        && target.join("b.txt").is_file()
                        && target.join("c.txt").is_file()
                );
            }
            "unfocused_cmd" => {
                click_row(vcx, 2, secondary);
                click_row(vcx, 3, secondary);
                vcx.run_until_parked();
                simulate_drag(vcx, 2, 1);
                assert!(
                    !file_a.exists()
                        && !file_b.exists()
                        && target.join("a.txt").is_file()
                        && target.join("b.txt").is_file()
                );
            }
            _ => {
                focus_tree(&tree, vcx);
                click_row(vcx, 2, Modifiers::default());
                click_row(vcx, 4, shift);
                vcx.run_until_parked();
                simulate_drag(vcx, 3, 1);
                assert!(!file_a.exists() && !file_b.exists() && !file_c.exists());
                assert!(
                    target.join("a.txt").is_file()
                        && target.join("b.txt").is_file()
                        && target.join("c.txt").is_file()
                );
            }
        }
    }

    // 4. 等数量替换选区使用新载荷
    let (_t, project, _root, file_a, file_b, file_c, target) = drag_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    click_row(vcx, 2, Modifiers::default());
    click_row(vcx, 3, secondary);
    vcx.run_until_parked();
    click_row(vcx, 2, secondary);
    click_row(vcx, 4, secondary);
    vcx.run_until_parked();
    simulate_drag(vcx, 3, 1);
    assert!(file_a.is_file() && !file_b.exists() && !file_c.exists());
    assert!(target.join("b.txt").is_file() && target.join("c.txt").is_file());

    // 5. 放下信任发起时冻结的载荷（拖拽期间清空集合不退化为单项）
    let (_t, project, _root, file_a, file_b, _c, target) = drag_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    click_row(vcx, 2, Modifiers::default());
    click_row(vcx, 3, secondary);
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(t.state.borrow().selected_set().len(), 2)
    });
    begin_drag_to(vcx, 2, 1);
    tree.update(vcx, |t, _| {
        let mut state = t.state.borrow_mut();
        state.toggle_selection(&abs(&file_a));
        state.toggle_selection(&abs(&file_b));
        assert!(state.selected_set().is_empty());
    });
    let row_y = tree_row_y(vcx);
    vcx.simulate_mouse_up(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    assert!(
        !file_a.exists()
            && !file_b.exists()
            && target.join("a.txt").is_file()
            && target.join("b.txt").is_file()
    );

    // 6. 首轮多选移动后再展开并多选移回根目录，无状态残留
    let (_t, project, _root, file_a, file_b, _c, target) = drag_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    click_row(vcx, 2, Modifiers::default());
    click_row(vcx, 3, secondary);
    vcx.run_until_parked();
    simulate_drag(vcx, 2, 1);
    assert!(target.join("a.txt").is_file() && target.join("b.txt").is_file());
    vcx.run_until_parked();
    click_row(vcx, 1, Modifiers::default());
    vcx.run_until_parked();
    click_row(vcx, 2, Modifiers::default());
    click_row(vcx, 3, secondary);
    vcx.run_until_parked();
    simulate_drag(vcx, 3, 0);
    assert!(
        file_a.is_file()
            && file_b.is_file()
            && !target.join("a.txt").exists()
            && !target.join("b.txt").exists()
    );
}

#[gpui::test]
fn hover_expand_and_blank_area_drag_interactions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));

    // 1. 悬停折叠目录临时展开，取消与放下后均恢复折叠意图
    let (_t, project, _root, _a, _b, target) = paste_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    begin_drag_to(vcx, 2, 1);
    vcx.read_entity(&tree, |t, _| {
        assert!(
            t.drag_session
                .as_ref()
                .is_some_and(|s| s.hover_expand_task.is_some())
        )
    });
    vcx.executor().advance_clock(HOVER_EXPAND_DELAY / 2);
    vcx.run_until_parked();
    assert!(!is_expanded(&tree, &target, vcx));
    vcx.executor().advance_clock(HOVER_EXPAND_DELAY / 2);
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        let s = t.drag_session.as_ref().unwrap();
        assert!(
            s.temporary_expanded.contains(&abs(&target))
                && s.hover_expand_task.is_none()
                && s.hovered_directory.is_none()
        );
        assert!(!t.state.borrow().expanded().contains(&abs(&target)));
    });
    let row_y = tree_row_y(vcx);
    vcx.simulate_mouse_move(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.simulate_mouse_up(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        assert!(t.drag_session.is_none() && !t.state.borrow().expanded().contains(&abs(&target)));
        assert!(
            t.state
                .borrow()
                .rows()
                .iter()
                .any(|r| r.path == abs(&target) && !r.expanded)
        );
    });

    begin_drag_to(vcx, 2, 1);
    vcx.executor().advance_clock(HOVER_EXPAND_DELAY);
    vcx.run_until_parked();
    vcx.simulate_mouse_up(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    assert!(target.join("a.txt").is_file());
    vcx.read_entity(&tree, |t, _| {
        assert!(t.drag_session.is_none() && !t.state.borrow().expanded().contains(&abs(&target)));
        assert!(
            t.state
                .borrow()
                .rows()
                .iter()
                .any(|r| r.path == abs(&target) && !r.expanded)
        );
    });

    // 2. 悬停折叠目录后移到空白区域取消悬停计时
    let (_t, project, _root, _a, _b, target) = paste_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    begin_drag_to(vcx, 2, 1);
    vcx.read_entity(&tree, |t, _| {
        assert!(
            t.drag_session
                .as_ref()
                .is_some_and(|s| s.hover_expand_task.is_some())
        )
    });
    let row_y = tree_row_y(vcx);
    vcx.simulate_mouse_move(
        point(px(10.), row_y(5)),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        let s = t.drag_session.as_ref().unwrap();
        assert!(s.hover_expand_task.is_none() && s.hovered_directory.is_none());
    });
    vcx.executor().advance_clock(HOVER_EXPAND_DELAY * 2);
    vcx.run_until_parked();
    assert!(!is_expanded(&tree, &target, vcx));

    // 3. 点击空白清空多选，随后拖拽退化为单项
    let (_t, project, _root, file_a, file_b, _c, target) = drag_project(cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    click_row(vcx, 2, Modifiers::default());
    click_row(vcx, 3, secondary);
    vcx.run_until_parked();
    click_row(vcx, 6, Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        let s = t.state.borrow();
        assert!(
            !s.is_in_selection_set(&abs(&file_a))
                && !s.is_in_selection_set(&abs(&file_b))
                && s.selected().is_none()
        );
    });
    simulate_drag(vcx, 2, 1);
    assert!(
        !file_a.exists()
            && file_b.exists()
            && target.join("a.txt").is_file()
            && !target.join("b.txt").exists()
    );

    // 4. 拖到空白区域移入项目根
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let dst = root.join("dst");
    fs::create_dir(&dst).unwrap();
    let file = dst.join("a.txt");
    fs::write(&file, "a").unwrap();
    let project = test_project(root.clone(), cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| {
        let mut tree = test_tree(project, cx);
        tree.state.borrow_mut().expand(abs(dst));
        tree.rebuild_rows(cx);
        tree
    });
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    simulate_drag(vcx, 2, 4);
    assert!(!file.exists() && root.join("a.txt").is_file());
}

#[gpui::test]
fn external_drop_and_edge_autoscroll_behavior(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 拖入外部文件复制到目标目录且保留源文件
    let (_t, project, _root, _a, _b, target) = paste_project(cx);
    let ext = tempfile::tempdir().unwrap();
    let src = ext.path().join("拖入.txt");
    fs::write(&src, "拖入内容").unwrap();
    let (_tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    let pos = point(px(10.), tree_row_y(vcx)(1));
    vcx.simulate_event(FileDropEvent::Entered {
        position: pos,
        paths: ExternalPaths([src.clone()].into_iter().collect()),
    });
    vcx.simulate_event(FileDropEvent::Submit { position: pos });
    vcx.run_until_parked();
    assert_eq!(
        fs::read_to_string(target.join("拖入.txt")).unwrap(),
        "拖入内容"
    );
    assert!(src.exists());

    // 2. 边界休眠并在目录展开或反向拖动时恢复滚动
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    for i in 0..100 {
        fs::write(folder.join(format!("{i}.txt")), "").unwrap();
    }
    let project = test_project(dir.path().to_path_buf(), cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    let bounds = vcx.update(|w, _| w.bounds());
    let bottom = point(px(10.), bounds.bottom() - px(3.));
    vcx.simulate_event(FileDropEvent::Entered {
        position: bottom,
        paths: ExternalPaths([folder.join("0.txt")].into_iter().collect()),
    });
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_none()));
    tree.update(vcx, |t, cx| {
        t.state.borrow_mut().expand(abs(folder));
        t.rebuild_rows(cx);
    });
    vcx.run_until_parked();
    vcx.executor().advance_clock(AUTOSCROLL_INTERVAL);
    vcx.run_until_parked();
    let handle = vcx.read_entity(&tree, |t, _| {
        t.scroll.handle().0.borrow().base_handle.clone()
    });
    assert!(handle.offset().y < Pixels::ZERO);
    handle.set_offset(point(px(0.), -handle.max_offset().y + px(2.)));
    vcx.executor().advance_clock(AUTOSCROLL_INTERVAL);
    vcx.run_until_parked();
    assert!((handle.offset().y + handle.max_offset().y).abs() < px(1.));
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_none()));
    vcx.simulate_event(FileDropEvent::Pending {
        position: point(px(10.), bounds.top() + px(3.)),
    });
    vcx.run_until_parked();
    assert!(handle.offset().y > -handle.max_offset().y);
    handle.set_offset(point(px(0.), px(-2.)));
    vcx.executor().advance_clock(AUTOSCROLL_INTERVAL);
    vcx.run_until_parked();
    assert_eq!(handle.offset().y, Pixels::ZERO);
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_none()));
    vcx.simulate_event(FileDropEvent::Exited);
    vcx.run_until_parked();

    // 3. 外部与内部拖拽在边缘持续滚动、变速、离开中心/退出/放下后停止
    let dir = tempfile::tempdir().unwrap();
    for i in 0..100 {
        fs::write(dir.path().join(format!("file-{i:03}.txt")), "内容").unwrap();
    }
    let ext_src = ext.path().join("外部.txt");
    fs::write(&ext_src, "外部内容").unwrap();
    let project = test_project(dir.path().to_path_buf(), cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();

    let bounds = vcx.update(|w, _| w.bounds());
    let edge = point(px(10.), bounds.bottom_left().y - px(3.));
    vcx.simulate_event(FileDropEvent::Entered {
        position: edge,
        paths: ExternalPaths([ext_src].into_iter().collect()),
    });
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_some()));
    let first_y = scroll_y(&tree, vcx);
    vcx.executor().advance_clock(AUTOSCROLL_INTERVAL);
    vcx.run_until_parked();
    let next_y = scroll_y(&tree, vcx);
    assert!(next_y < first_y);

    vcx.simulate_event(FileDropEvent::Pending {
        position: point(px(10.), bounds.bottom_left().y - bounds.size.height * 0.1),
    });
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert_eq!(t.drag_scroll_step, px(-5.)));
    assert_eq!(scroll_y(&tree, vcx), next_y);
    vcx.executor().advance_clock(AUTOSCROLL_INTERVAL);
    vcx.run_until_parked();
    assert_eq!(scroll_y(&tree, vcx), next_y - px(5.));

    vcx.simulate_event(FileDropEvent::Pending {
        position: point(px(10.), bounds.origin.y + bounds.size.height / 2.),
    });
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_none()));
    vcx.simulate_event(FileDropEvent::Pending { position: edge });
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_some()));
    vcx.simulate_event(FileDropEvent::Exited);
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_none()));
    let exit_y = scroll_y(&tree, vcx);
    vcx.executor().advance_clock(AUTOSCROLL_INTERVAL * 2);
    vcx.run_until_parked();
    assert_eq!(scroll_y(&tree, vcx), exit_y);

    // 内部拖拽边缘滚动与放下停止
    let row_y = tree_row_y(vcx)(1);
    vcx.simulate_mouse_down(
        point(px(10.), row_y),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.simulate_mouse_move(
        point(px(14.), row_y),
        MouseButton::Left,
        Modifiers::default(),
    );
    vcx.simulate_mouse_move(edge, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_some()));
    let first_y = scroll_y(&tree, vcx);
    vcx.executor().advance_clock(AUTOSCROLL_INTERVAL);
    vcx.run_until_parked();
    assert!(scroll_y(&tree, vcx) < first_y);
    vcx.simulate_mouse_up(edge, MouseButton::Left, Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.drag_scroll_task.is_none()));
}
