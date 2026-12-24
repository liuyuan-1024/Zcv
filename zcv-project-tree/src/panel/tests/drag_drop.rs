use std::fs;

use gpui::{
    AppContext, ExternalPaths, FileDropEvent, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, point, px,
};

use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};

use super::{
    super::{drag::HOVER_EXPAND_DELAY, transfer::TreeClipboard, *},
    support::*,
};

// ═══ M4：树内拖拽移动 ═══════════════════════════════════

/// 模拟一次拖拽手势：按住源行 → 移动（越过拖拽阈值）→ 在目标行释放。
/// 行 i 的 y 坐标为 ui_line * i + 1（与既有点击测试的坐标约定一致）。
fn simulate_drag(cx: &mut VisualTestContext, from_row: usize, to_row: usize) {
    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(from_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    // 小幅度移动越过拖拽阈值：发起拖拽。
    cx.simulate_mouse_move(
        point(px(14.), row_y(from_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    // 移动到目标行：触发目标行的 drag_over / on_drag_move。
    cx.simulate_mouse_move(
        point(px(10.), row_y(to_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    // 释放：触发目标行的 drop。
    cx.simulate_mouse_up(
        point(px(10.), row_y(to_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
}

#[gpui::test]
fn dropping_multi_selection_on_its_own_directory_cancels_entire_move(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, _file_c, target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);
    cx.update(|_, cx| {
        tree.update(cx, |tree, cx| {
            let mut state = tree.state.borrow_mut();
            state.select(abs(target.clone()));
            state.toggle_selection(&abs(file_a.clone()));
            cx.notify();
        });
    });
    cx.run_until_parked();

    // 行序 [根, dst, a.txt, ...]。拖回起点，以及落到多选中的另一行都应取消。
    let row_y = tree_row_y(cx);
    let directory_row = point(px(10.), row_y(1));
    cx.simulate_mouse_down(directory_row, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(px(14.), directory_row.y),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(directory_row, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hover_expand_task.is_none())
        );
    });
    cx.executor().advance_clock(HOVER_EXPAND_DELAY * 2);
    cx.run_until_parked();
    cx.simulate_mouse_up(directory_row, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone()))
        );
    });
    simulate_drag(cx, 1, 1);
    simulate_drag(cx, 2, 2);
    simulate_drag(cx, 2, 1);
    assert!(file_a.is_file());
    assert!(!target.join("a.txt").exists());
}

#[gpui::test]
fn dragging_file_does_not_consume_cut_clipboard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, file_c, target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = test_tree(project, cx);

        tree.clipboard = Some(TreeClipboard::Cut(vec![abs(file_c)]));
        tree
    });
    cx.run_until_parked();

    simulate_drag(cx, 2, 1);
    assert!(target.join("a.txt").is_file());
    assert!(!file_a.exists());
    cx.read_entity(&tree, |tree, _| {
        assert!(matches!(tree.clipboard, Some(TreeClipboard::Cut(_))));
    });
}

#[gpui::test]
fn dragging_external_file_into_directory_copies_it(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, target) = paste_project(cx);
    let external = tempfile::tempdir().expect("应创建外部目录");
    let source = external.path().join("拖入.txt");
    fs::write(&source, "拖入内容").expect("应创建外部文件");
    let (_tree, cx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    cx.run_until_parked();

    let row_y = tree_row_y(cx);
    let position = point(px(10.), row_y(1));
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([source.clone()].into_iter().collect()),
    });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.run_until_parked();

    assert_eq!(
        fs::read_to_string(target.join("拖入.txt")).expect("应复制到放下目录"),
        "拖入内容"
    );
    assert!(source.exists(), "外部源文件应保留");
}

#[gpui::test]
fn edge_scroll_sleeps_at_boundary_and_resumes_when_directory_expands(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path().join("folder");
    fs::create_dir(&folder).unwrap();
    for index in 0..100 {
        fs::write(folder.join(format!("{index}.txt")), "").unwrap();
    }
    let project = test_project(directory.path().to_path_buf(), cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    cx.run_until_parked();
    let bounds = cx.update(|window, _| window.bounds());
    let bottom = point(px(10.), bounds.bottom() - px(3.));
    cx.simulate_event(FileDropEvent::Entered {
        position: bottom,
        paths: ExternalPaths([folder.join("0.txt")].into_iter().collect()),
    });
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| assert!(tree.drag_scroll_task.is_none()));
    tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().expand(abs(folder));
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();
    cx.executor().advance_clock(DRAG_SCROLL_INTERVAL);
    cx.run_until_parked();
    let handle = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.clone()
    });
    assert!(
        handle.offset().y < Pixels::ZERO,
        "指针不动时新增可滚动内容应恢复滚动"
    );
    handle.set_offset(point(px(0.), -handle.max_offset().y + px(2.)));
    cx.executor().advance_clock(DRAG_SCROLL_INTERVAL);
    cx.run_until_parked();
    assert!((handle.offset().y + handle.max_offset().y).abs() < px(1.));
    cx.read_entity(&tree, |tree, _| assert!(tree.drag_scroll_task.is_none()));
    cx.simulate_event(FileDropEvent::Pending {
        position: point(px(10.), bounds.top() + px(3.)),
    });
    cx.run_until_parked();
    assert!(
        handle.offset().y > -handle.max_offset().y,
        "反向拖动应立即恢复滚动"
    );
    handle.set_offset(point(px(0.), px(-2.)));
    cx.executor().advance_clock(DRAG_SCROLL_INTERVAL);
    cx.run_until_parked();
    assert_eq!(handle.offset().y, Pixels::ZERO);
    cx.read_entity(&tree, |tree, _| assert!(tree.drag_scroll_task.is_none()));
    cx.simulate_event(FileDropEvent::Exited);
    cx.run_until_parked();
}

#[gpui::test]
fn external_drag_keeps_scrolling_at_edge_and_stops_on_exit(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建项目目录");
    for index in 0..100 {
        fs::write(
            directory.path().join(format!("file-{index:03}.txt")),
            "内容",
        )
        .expect("应创建项目文件");
    }
    let external = tempfile::tempdir().expect("应创建外部目录");
    let source = external.path().join("外部.txt");
    fs::write(&source, "外部内容").expect("应创建外部文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    cx.run_until_parked();

    let bounds = cx.update(|window, _| window.bounds());
    let position = point(px(10.), bounds.bottom_left().y - px(3.));
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([source].into_iter().collect()),
    });
    cx.run_until_parked();
    let first_offset = cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_some(), "靠近底边应启动滚动任务");
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    cx.executor().advance_clock(Duration::from_millis(16));
    cx.run_until_parked();
    let next_offset = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert!(next_offset < first_offset, "指针不动时列表仍应继续向下滚动");

    let slow_position = point(px(10.), bounds.bottom_left().y - bounds.size.height * 0.1);
    cx.simulate_event(FileDropEvent::Pending {
        position: slow_position,
    });
    cx.run_until_parked();
    let before_next_tick = cx.read_entity(&tree, |tree, _| {
        assert_eq!(tree.drag_scroll_step, px(-5.));
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert_eq!(before_next_tick, next_offset, "更新速度不应重启滚动任务");
    cx.executor().advance_clock(DRAG_SCROLL_INTERVAL);
    cx.run_until_parked();
    let slowed_offset = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert_eq!(
        slowed_offset,
        next_offset - px(5.),
        "下一帧应采用新的滚动速度"
    );

    let center = point(px(10.), bounds.origin.y + bounds.size.height / 2.);
    cx.simulate_event(FileDropEvent::Pending { position: center });
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_none(), "离开边缘后应停止滚动");
    });
    cx.simulate_event(FileDropEvent::Pending { position });
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_some(), "回到边缘应重新启动滚动");
    });

    cx.simulate_event(FileDropEvent::Exited);
    cx.run_until_parked();
    let exit_offset = cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_none(), "外部拖拽离开后应停止滚动");
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    cx.executor().advance_clock(Duration::from_millis(32));
    cx.run_until_parked();
    let stopped_offset = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert_eq!(stopped_offset, exit_offset, "离开后滚动位置应保持不变");
}

#[gpui::test]
fn internal_drag_keeps_scrolling_at_edge(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建项目目录");
    for index in 0..100 {
        fs::write(
            directory.path().join(format!("file-{index:03}.txt")),
            "内容",
        )
        .expect("应创建项目文件");
    }
    let project = test_project(directory.path().to_path_buf(), cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    cx.run_until_parked();

    let row_y = tree_row_y(cx)(1);
    cx.simulate_mouse_down(
        point(px(10.), row_y),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y),
        MouseButton::Left,
        Modifiers::default(),
    );
    let bounds = cx.update(|window, _| window.bounds());
    let edge = point(px(10.), bounds.bottom_left().y - px(3.));
    cx.simulate_mouse_move(edge, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let first_offset = cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_some(), "内部拖拽也应启动滚动任务");
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    cx.executor().advance_clock(Duration::from_millis(16));
    cx.run_until_parked();
    let next_offset = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert!(next_offset < first_offset, "内部拖拽停在边缘时应继续滚动");

    cx.simulate_mouse_up(edge, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_none(), "放下后应停止滚动");
    });
}

#[gpui::test]
fn drag_file_into_directory_moves_it_via_move_pipeline(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 行序 [根, dst, a.txt, b.txt]：拖 a.txt（行 2）放到 dst（行 1）。
    simulate_drag(cx, 2, 1);

    assert!(!file_a.exists(), "拖拽移动后源文件应消失");
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取移动后的文件"),
        "a",
        "拖拽放下应把文件移入目标目录"
    );
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.conflict.is_none(), "无冲突放下不应进入会话");
        assert!(tree.drag_session.is_none(), "放下后拖拽会话应清理");
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone())),
            "放下不会改变目标目录的展开意图"
        );
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.as_path()),
            "目标仍折叠时游标应停在可见目录"
        );
    });
}

#[gpui::test]
fn drag_from_marked_row_moves_the_whole_multi_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, target) = paste_project(cx);
    // move 闭包捕获选中路径的克隆，原值留给闭包后的文件系统断言。
    let select_a = file_a.clone();
    let toggle_a = file_a.clone();
    let toggle_b = file_b.clone();
    let (_tree, cx) = cx.add_window_view(move |_, cx| {
        let tree = test_tree(project.clone(), cx);

        // 多选 a.txt 与 b.txt（标记集合）。
        let mut state = tree.state.borrow_mut();
        state.select(abs(select_a));
        state.toggle_selection(&abs(toggle_a));
        state.toggle_selection(&abs(toggle_b));
        drop(state);
        tree
    });
    cx.run_until_parked();

    // 从已标记的 a.txt（行 2）拖起：载荷应为净化后的全部选中项。
    simulate_drag(cx, 2, 1);

    assert!(!file_a.exists() && !file_b.exists(), "多选各项都应被移动");
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归：按下即打开文件会在拖动时误开预览——打开文件经
/// reveal_active_path 的 select() 清空多选集合，选区拖拽随之中途退化为单项；
/// 拖动目录行也会误展开/折叠。修复后打开/展开动作延迟到 click（mouse_up
/// 未拖拽）派发，拖动不打开文件、不破坏选区。
#[gpui::test]
fn drag_does_not_open_file_preview_and_keeps_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let (tree, workspace, cx) = workspace_tree(project, cx);
    let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    let before = cx.read_entity(&workspace, |workspace, cx| {
        workspace.active_pane().read(cx).tabs().len()
    });
    simulate_drag(cx, 2, 1);
    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(workspace.active_pane().read(cx).tabs().len(), before)
    });
    assert!(!file_a.exists() && !file_b.exists());
    assert!(target.join("a.txt").is_file() && target.join("b.txt").is_file());
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.as_path())
        );
    });
}

#[gpui::test]
fn drag_directory_row_does_not_toggle_expansion(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = directory.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir(&src).expect("应创建源目录");
    fs::write(src.join("inner.txt"), "x").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 行序 [根, src]（src 折叠，子项不可见）：拖 src（行 1）放到根行（行 0）。
    simulate_drag(cx, 1, 0);

    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree.state.borrow().expanded().contains(&abs(src.clone())),
            "拖动目录行不应触发展开"
        );
    });
    assert!(src.join("inner.txt").is_file(), "目录不应被移动");
}

/// 缺陷回归：真实用户路径「先普通点击首项、再逐个 cmd 点击」建立多选后，
/// 从选中行拖起必须移动全部选中项。
///
/// 缺陷机理：旧实现中 `toggle_selection` 首次打标记时不把当前游标行并入集合，
/// 普通点击的首项（游标）留在集合之外；随后按下该行时 `in_set` 为假被收拢为单选，
/// 拖拽载荷也只含该行，表现为「多选拖拽只移动一项」。既有通过测试是手工把首项
/// 也 toggle 进集合构造的，与用户真实点击序列不一致，故未能暴露。
#[gpui::test]
fn drag_after_cmd_click_multi_selection_moves_all_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, file_c, target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 行序 [根, dst, a, b, c]：真实点击序列——普通点击 a 后逐个 cmd 点击 b、c。
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.simulate_click(point(px(10.), row_y(4)), secondary);
    cx.run_until_parked();

    // 从首个点选行（a，行 2）拖起放到 dst（行 1）：a 必须仍在多选集合内。
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.state
                .borrow()
                .is_in_selection_set(&abs(file_a.clone())),
            "普通点击的首项应随首次 cmd 点击并入多选集合"
        );
    });
    simulate_drag(cx, 2, 1);

    assert!(
        !file_a.exists() && !file_b.exists() && !file_c.exists(),
        "多选各项都应被移动，不应只移动拖起的一行"
    );
    assert!(
        target.join("a.txt").is_file()
            && target.join("b.txt").is_file()
            && target.join("c.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

#[gpui::test]
fn drag_uses_updated_selection_with_same_item_count(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, file_c, target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();

    cx.simulate_click(point(px(10.), row_y(2)), secondary);
    cx.simulate_click(point(px(10.), row_y(4)), secondary);
    cx.run_until_parked();
    simulate_drag(cx, 3, 1);

    assert!(file_a.is_file(), "移出选区的文件不应被移动");
    assert!(!file_b.exists() && !file_c.exists(), "当前选区应随拖拽移动");
    assert!(
        target.join("b.txt").is_file() && target.join("c.txt").is_file(),
        "同数量的新选区应取代旧拖拽载荷"
    );
}

/// 缺陷回归：放下信任发起时冻结的载荷，拖拽期间选区如何变化都不影响移动清单。
///
/// 缺陷机理（用户可感知）：「选区还在、拖拽却只移动一项」的根因之一是旧实现放下时实时读 selected_set——拖拽期间集合被清空/剪枝后，被拖行不在集合内即退化为单项；
/// 而载荷（发起时所见）与行为（放下时）时基分裂。修复后载荷在渲染期冻结完整多选快照（与视觉同帧），发起与放下都信任它。
///
/// 时序设计：建立多选 {a, b} 并完成渲染（载荷冻结含两项）→ 从 a 拖起 → 拖拽移动中把集合清空（模拟拖拽期间任何选区变化，不 notify 使场景最极端） → 放下到 dst：仍应移动发起时载荷中的 {a, b}。
#[gpui::test]
fn drop_trusts_snapshot_frozen_at_drag_start(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    // 普通点击 a（行 2）+ cmd 点击 b（行 3）：建立多选 {a, b} 并完成渲染。
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected_set().len(),
            2,
            "预置：多选 {{a, b}}"
        );
    });

    // 从 a 行拖起（按下时 a 在集合内：实时判定保持多选，载荷冻结含两项）。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();

    // 拖拽移动中清空多选集合（不 notify，使「放下时实时读」的旧实现必然退化为单项）。
    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.toggle_selection(&abs(file_a.clone()));
        state.toggle_selection(&abs(file_b.clone()));
        assert!(state.selected_set().is_empty(), "预置：拖拽中集合被清空");
    });

    cx.simulate_mouse_up(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();

    assert!(
        !file_a.exists() && !file_b.exists(),
        "拖拽期间集合被清空，放下仍应移动发起时冻结的载荷，不得退化为单项"
    );
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归：未聚焦时首次 cmd 点击也应直接执行多选语义，后续拖拽移动全部选中项。
#[gpui::test]
fn drag_after_unfocused_first_cmd_click_moves_all_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let (_tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    // 不预先聚焦，模拟用户从编辑器转向项目树的真实入口。
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(2)), secondary);
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();

    // 从首项 a（行 2）拖起放到 dst（行 1）：a、b 都应被移动。
    simulate_drag(cx, 2, 1);

    assert!(
        !file_a.exists() && !file_b.exists(),
        "未聚焦首击选中的首项也应参与多选拖拽，不应只移动单项"
    );
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归：shift 点击建立区间多选后，从区间中部行拖起应移动整个区间。
#[gpui::test]
fn drag_after_shift_range_selection_moves_all_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, file_c, target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 普通点击 a（行 2）建立锚点，shift 点击 c（行 4）扩展区间 {a, b, c}。
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(
        point(px(10.), row_y(4)),
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    cx.run_until_parked();

    // 从区间中部 b（行 3）拖起放到 dst（行 1）。
    simulate_drag(cx, 3, 1);

    assert!(
        !file_a.exists() && !file_b.exists() && !file_c.exists(),
        "shift 区间多选各项都应被移动"
    );
    assert!(
        target.join("a.txt").is_file()
            && target.join("b.txt").is_file()
            && target.join("c.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归（间歇性线索）：首次多选拖拽成功后不重建面板，等待防抖刷新到期重建行模型，
/// 再次多选并拖拽仍应移动全部选中项——验证首次移动后的选区/行模型无状态残留。
#[gpui::test]
fn second_drag_after_successful_move_still_moves_multi_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    // 第一轮：普通点击 a（行 2）+ cmd 点击 b（行 3），拖到 dst（行 1）。
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    simulate_drag(cx, 2, 1);
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "首轮多选拖拽应移动全部选中项"
    );

    // 目录快照变化会自行重建行模型，选区键随之迁移或剪枝。
    cx.run_until_parked();

    // 拖拽成功后保持目标目录折叠；显式展开后再选两个已移入文件。
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.run_until_parked();
    // 第二轮行序为 [根, dst, dst/a.txt, dst/b.txt]，拖回根目录行（行 0）。
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    simulate_drag(cx, 3, 0);

    assert!(
        file_a.is_file() && file_b.is_file(),
        "第二轮多选拖拽后文件应回到项目根，首次移动不得残留干扰状态"
    );
    assert!(
        !target.join("a.txt").exists() && !target.join("b.txt").exists(),
        "第二轮多选各项都应被移动，不应退化为单项"
    );
}

#[gpui::test]
fn drag_directory_into_its_own_subtree_is_rejected(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = directory.path().to_path_buf();
    let src = root.join("src");
    let inner = src.join("inner.txt");
    fs::create_dir(&src).expect("应创建源目录");
    fs::write(&inner, "inner").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let (tree, cx) = cx.add_window_view({
        let src = src.clone();
        move |_, cx| {
            let mut tree = test_tree(project.clone(), cx);

            // 展开 src 使 inner.txt 行可见；
            // 目录切换延迟到 click，拖拽不会触发，因而拖拽全程行序稳定。
            tree.state.borrow_mut().expand(abs(src));
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();

    // 行序 [根, src, src/inner.txt]：拖 src（行 1）放到 inner.txt（行 2）。
    simulate_drag(cx, 1, 2);

    assert!(inner.is_file(), "文件应保持原位");
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.conflict.is_none(), "非法落点不应进入冲突会话");
    });
}

#[gpui::test]
fn drag_hover_expansion_is_temporary_after_cancel_and_drop(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, target) = paste_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 拖起 a.txt（行 2）后悬停在折叠的 dst 行（行 1）上不释放。
    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(
        cx.read_entity(&tree, |tree, _| tree
            .drag_session
            .as_ref()
            .is_some_and(|session| session.hover_expand_task.is_some())),
        "悬停折叠目录行应调度展开计时器"
    );

    // 未到点：保持折叠。
    cx.executor().advance_clock(HOVER_EXPAND_DELAY / 2);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone())),
            "未到延迟时不应展开"
        );
    });

    // 到点：只在拖拽会话内临时展开，计时器清理。
    cx.executor().advance_clock(HOVER_EXPAND_DELAY / 2);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.temporary_expanded.contains(&abs(target.clone()))),
            "悬停约 500ms 后目录应在会话中临时展开"
        );
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone()))
        );
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hover_expand_task.is_none())
        );
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hovered_directory.is_none())
        );
    });
    cx.simulate_mouse_move(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_session.is_none());
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone()))
        );
        assert!(
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path == abs(target.clone()) && !row.expanded)
        );
    });

    // 再次拖到同一目录，悬停展开后成功放下，也应恢复用户的折叠意图。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.executor().advance_clock(HOVER_EXPAND_DELAY);
    cx.run_until_parked();
    cx.simulate_mouse_up(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(target.join("a.txt").is_file());
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_session.is_none());
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone()))
        );
        assert!(
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path == abs(target.clone()) && !row.expanded)
        );
    });
}

/// 多选建立后点击行下方空白区域：多选集合被清空，
/// 随后从原选中行拖起的拖拽退化为单项移动（载荷从清空后的选中集派生）。
#[gpui::test]
fn blank_click_clears_multi_selection_before_drag(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 行序 [根, dst, a, b, c]：普通点击 a（行 2）+ cmd 点击 b（行 3）建立多选。
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();

    // 点击行下方空白（共 5 行，y 明显越过 5×行高）。
    cx.simulate_click(point(px(10.), row_y(6)), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(
            !state.is_in_selection_set(&abs(file_a.clone())),
            "空白点击应清空多选集合（a 项）"
        );
        assert!(
            !state.is_in_selection_set(&abs(file_b.clone())),
            "空白点击应清空多选集合（b 项）"
        );
        assert!(state.selected().is_none(), "空白点击应清空选中游标");
    });

    // 空白点击后从 a（行 2）拖起放到 dst（行 1）：集合已清空，退化为单项移动。
    simulate_drag(cx, 2, 1);
    assert!(!file_a.exists(), "拖拽应移动被拖的 a.txt");
    assert!(file_b.exists(), "b.txt 已不在集合内，不应被移动");
    assert!(target.join("a.txt").is_file(), "a.txt 应落入目标目录");
    assert!(!target.join("b.txt").exists(), "b.txt 不应落入目标目录");
}

/// 拖拽行放到空白区域：目标为项目根，条目移入根目录。
#[gpui::test]
fn dropping_on_blank_area_moves_entry_to_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let target = root.join("dst");
    fs::create_dir(&target).expect("应创建目标目录");
    let file = target.join("a.txt");
    fs::write(&file, "a").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = test_tree(project, cx);

            // 展开 dst 使 a.txt 可见：行序 [根, dst, a.txt]。
            tree.state.borrow_mut().expand(abs(target.clone()));
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 从 a.txt（行 2）拖起，越过拖拽阈值后移到行下方空白并释放。
    let row_y = tree_row_y(cx);
    let blank = point(px(10.), row_y(4));
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(blank, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(blank, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();

    assert!(!file.exists(), "拖到空白应把 a.txt 移出原目录");
    assert!(
        root.join("a.txt").is_file(),
        "拖到空白应把 a.txt 移入项目根"
    );
}

/// 拖拽悬停折叠目录后移到空白区域：悬停展开计时被清掉，到期不展开旧行。
#[gpui::test]
fn drag_moving_to_blank_area_cancels_hover_expand(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, target) = paste_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 拖起 a.txt（行 2）后悬停在折叠的 dst 行（行 1）上：调度展开计时器。
    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(
        cx.read_entity(&tree, |tree, _| tree
            .drag_session
            .as_ref()
            .is_some_and(|session| session.hover_expand_task.is_some())),
        "悬停折叠目录行应调度展开计时器"
    );

    // 移到行下方空白（共 4 行，y 明显越过 4×行高）：悬停计时清掉。
    cx.simulate_mouse_move(
        point(px(10.), row_y(5)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hover_expand_task.is_none()),
            "移到空白应清掉悬停展开计时"
        );
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hovered_directory.is_none()),
            "移到空白应清掉悬停记录"
        );
    });

    // 越过延迟后：折叠目录不被展开。
    cx.executor().advance_clock(HOVER_EXPAND_DELAY * 2);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone())),
            "移到空白后到期不应展开旧行"
        );
    });
}
