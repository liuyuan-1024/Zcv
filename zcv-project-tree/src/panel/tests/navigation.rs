use std::{collections::HashSet, fs, path::PathBuf, sync::Arc};

use gpui::{
    AppContext, ClipboardEntry, ClipboardItem, ExternalPaths, KeyBinding, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, TestAppContext, point, px,
};

use zcv_actions::{TreePaste, TreeSelectNextExtend};
use zcv_fs_watch::FsWatcher;
use zcv_path::AbsolutePathBuf;
use zcv_project::Project;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::row_height;

use super::{super::transfer::TreeClipboard, support::*};

#[gpui::test]
fn revealing_active_file_expands_ancestors_and_keeps_mark_separate_from_selection(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let nested = root.join("src").join("feature");
    fs::create_dir_all(&nested).expect("应创建嵌套目录");
    let file = nested.join("mod.rs");
    fs::write(&file, "content").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));

    tree.update(cx, |tree, cx| {
        tree.reveal_active_path(Some(file.clone()), cx)
    });
    // 行重建异步进行：跑完事件循环后行模型才包含目标文件。
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(tree.active_path.as_deref(), Some(abs(&file).as_path()));
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&file).as_path())
        );
        assert!(
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path.as_path() == file)
        );
        assert!(
            tree.state
                .borrow()
                .expanded()
                .contains(&abs(root.join("src")))
        );
        assert!(
            tree.state
                .borrow()
                .expanded()
                .contains(&abs(nested.clone()))
        );

        // 键盘游标移动不应改变活动文件标记。
        tree.state.borrow_mut().select_up();
        assert_ne!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&file).as_path())
        );
        assert_eq!(tree.active_path.as_deref(), Some(file.as_path()));
    });
}

#[gpui::test]
fn revealing_path_outside_project_clears_active_mark(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let file = directory.path().join("active.txt");
    fs::write(&file, "content").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));

    tree.update(cx, |tree, cx| {
        tree.reveal_active_path(Some(file.clone()), cx)
    });
    tree.update(cx, |tree, cx| {
        tree.reveal_active_path(Some(PathBuf::from("/outside/project.txt")), cx);
    });
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.active_path.is_none());
    });
}

#[gpui::test]
fn first_click_on_unfocused_tree_focuses_and_opens(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");
    let project = test_project(root, cx);
    let (tree, workspace, cx) = workspace_tree(project, cx);
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(
            workspace.active_pane().read(cx).active_path(cx).as_deref(),
            Some(file.as_path())
        )
    });
    cx.update(|window, cx| assert!(tree.read(cx).focus.contains_focused(window, cx)));
}

/// 无 worktree 的空项目：面板照常构造，root 为空、行模型为空（渲染空态提示）。
#[gpui::test]
fn empty_project_has_no_root_and_empty_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let project = cx.update(|cx| {
        cx.new(|cx| Project::empty_with_watcher(test_languages(), Arc::new(FsWatcher::new()), cx))
    });
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project, cx));

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.roots.is_empty());
        assert!(tree.state.borrow().rows().is_empty());
    });
}

#[gpui::test]
fn rapid_clicks_toggle_directory_each_click(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 快速连点：每次点击目录都切换展开/折叠（click_count 递增，不能吞掉 2+ 次点击）。
    let (root, _temp) = test_git_repo();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("应创建目录");
    fs::write(sub.join("file.txt"), "x\n").expect("应创建文件");

    let project = test_project(root.clone(), cx);
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| test_tree(project, cx)
    });
    cx.run_until_parked();

    let position = point(px(100.), tree_row_y(cx)(1));
    for (click_count, expanded) in [(1, true), (2, false), (3, true)] {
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
        cx.read_entity(&tree, |tree, _| {
            assert_eq!(
                tree.state.borrow().expanded().contains(&abs(sub.clone())),
                expanded
            );
        });
    }
}

#[gpui::test]
fn clicking_marked_file_activates_clicked_row_and_collapses_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, file_a, file_b, _) = three_file_project(cx);
    let (tree, workspace, cx) = workspace_tree(project, cx);
    let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    let second_row = point(px(10.), row_y(2));
    cx.simulate_mouse_down(second_row, MouseButton::Left, secondary);
    cx.simulate_mouse_up(second_row, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(
            workspace.active_pane().read(cx).active_path(cx).as_deref(),
            Some(file_a.as_path())
        );
    });
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&workspace, |workspace, cx| {
        assert_eq!(
            workspace.active_pane().read(cx).active_path(cx).as_deref(),
            Some(file_a.as_path())
        )
    });
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(tree.state.borrow().selected_set().len(), 0);
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file_a.as_path())
        );
    });
    cx.update(|window, cx| assert!(tree.read(cx).focus.is_focused(window)));

    let first_row = point(px(10.), row_y(1));
    cx.simulate_event(MouseDownEvent {
        position: first_row,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        position: first_row,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let pane = workspace.read(cx).active_pane().read(cx);
        assert_eq!(pane.active_path(cx).as_deref(), Some(file_a.as_path()));
        let item = pane.active_item().expect("应激活点击的文件");
        assert!(item.item_focus_handle(cx).contains_focused(window, cx));
    });
    assert!(file_b.exists());
}

#[gpui::test]
fn clicking_marked_directory_toggles_clicked_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let dir_a = root.join("a");
    let dir_b = root.join("b");
    fs::create_dir(&dir_a).expect("应创建目录 a");
    fs::create_dir(&dir_b).expect("应创建目录 b");
    let project = test_project(root, cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(2)), secondary);
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(state.expanded().contains(&abs(dir_a.clone())));
        assert!(!state.expanded().contains(&abs(dir_b.clone())));
        assert_eq!(state.selected_set().len(), 2);
    });

    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(!state.expanded().contains(&abs(dir_a.clone())));
        assert!(!state.expanded().contains(&abs(dir_b)));
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(abs(dir_a).as_path())
        );
        assert!(state.selected_set().is_empty());
    });
}

#[gpui::test]
fn shift_click_extends_selection_range(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, file_a, file_b, file_c) = three_file_project(cx);

    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = test_tree(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 行序 [根, a.txt, b.txt, c.txt]。
    let row_y = tree_row_y(cx);
    // 先普通点击 a.txt（行 1）建立单选锚点。
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.run_until_parked();
    // shift 点击 c.txt（行 3）：区间扩展为 {a, b, c}。
    cx.simulate_click(
        point(px(10.), row_y(3)),
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
        assert_eq!(
            state.selected_set(),
            &HashSet::from([
                abs(file_a.clone()),
                abs(file_b.clone()),
                abs(file_c.clone())
            ]),
            "shift 点击应把锚点到目标行之间的全部行收入集合"
        );
    });
}

#[gpui::test]
fn secondary_click_toggles_selection_membership(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, file_a, file_b, file_c) = three_file_project(cx);

    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = test_tree(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    // 普通点击 a.txt（行 1）建立单选。
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    // secondary 点击 b.txt（行 2）与 c.txt（行 3）：逐项加入集合。
    cx.simulate_click(point(px(10.), row_y(2)), secondary);
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
        assert_eq!(
            state.selected_set(),
            &HashSet::from([
                abs(file_a.clone()),
                abs(file_b.clone()),
                abs(file_c.clone())
            ]),
            "首次标记并入普通点击的首项，后续逐项加入多选集合"
        );
    });

    // 再次 secondary 点击 c.txt：移除标记，游标留在该行，并入的首项保留。
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected_set(),
            &HashSet::from([abs(file_a.clone()), abs(file_b.clone())])
        );
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
    });
}

#[gpui::test]
fn shift_down_keystroke_extends_selection_to_next_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, file_a, file_b, _file_c) = three_file_project(cx);

    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        let selected = file_a.clone();
        move |_, cx| {
            cx.bind_keys([KeyBinding::new(
                "shift-down",
                TreeSelectNextExtend,
                Some("ProjectTree && not_editing"),
            )]);
            let mut tree = test_tree(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree.state.borrow_mut().select(abs(selected));
            tree
        }
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    cx.simulate_keystrokes("shift-down");

    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(file_b.as_path())
        );
        assert_eq!(
            state.selected_set(),
            &HashSet::from([abs(file_a.clone()), abs(file_b.clone())]),
            "shift-down 应把锚点到新游标的区间收入集合"
        );
    });
}

#[gpui::test]
fn project_tree_updates_when_worktree_snapshot_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (temp, project, _file_a, _file_b, _file_c) = three_file_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 新建条目经 Project 的扫描层进入快照，面板订阅快照变化自行更新。
    let file = abs(temp.path()).into_path_buf().join("new.txt");
    project.update(cx, |project, cx| {
        project.create_path(&file, false, cx).unwrap()
    });
    cx.run_until_parked();

    let contains_new_file = |cx: &mut TestAppContext| {
        cx.read_entity(&tree, |tree, _| {
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path.as_path() == file)
        })
    };
    assert!(contains_new_file(cx), "目录快照变化后应显示新文件");
}

#[gpui::test]
fn pasting_external_file_uses_selected_directory(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    let external = tempfile::tempdir().expect("应创建外部目录");
    let source = external.path().join("外部.txt");
    fs::write(&source, "导入内容").expect("应创建外部文件");
    let selected = target.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = test_tree(project, cx);
        tree.clipboard = Some(TreeClipboard::Copied(vec![abs(file_a)]));
        tree.state.borrow_mut().select(abs(selected));
        tree
    });
    cx.run_until_parked();
    cx.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            [source.clone()].into_iter().collect(),
        ))],
    });

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_tree_paste(&TreePaste, window, cx);
    });
    cx.run_until_parked();

    assert_eq!(
        fs::read_to_string(target.join("外部.txt")).expect("应复制到选中目录"),
        "导入内容"
    );
    assert!(source.exists(), "外部源文件应保留");
    assert!(
        !target.join("a.txt").exists(),
        "系统文件输入应优先于旧的内部剪贴板"
    );
}

// ═══ 空白区域交互 ═══════════════════════════════════
//
// 列表按内容自适应高度（Infer），行数不足时行下方存在空白区域；
// 空白区域的交互语义统一为「视为项目根目录」：
// 左键点击清空选中并聚焦面板，右键以根为目标部署菜单，拖放以根为落点。

#[gpui::test]
fn clicking_blank_area_clears_selection_and_focuses_panel(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");
    let project = test_project(root, cx);
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = test_tree(project, cx);
            // 展开根目录使文件行可见：仅 [根, a.txt] 两行，填不满面板。
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();

    // 先显式点击 a.txt（行 1）建立期望选中（首击聚焦并选中该行）。
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file.as_path()),
            "预置：点击行应选中该行"
        );
    });

    // 移走焦点，使「空白点击聚焦面板」的断言有判别力。
    cx.update(|window, cx| window.blur(cx));
    let focused_before = cx.update(|window, cx| tree.read(cx).focus.contains_focused(window, cx));
    assert!(!focused_before, "预置：失焦后面板不应处于聚焦态");

    // 点击行区域以下的空白：y 明显大于 行数(2) × 行高，x 在面板内。
    let blank = point(px(10.), row_y(3));
    cx.simulate_click(blank, Modifiers::default());
    cx.run_until_parked();

    // 空白点击：根容器（track_focus）获得焦点，选中（游标、集合、锚点）清空。
    let focused_after = cx.update(|window, cx| tree.read(cx).focus.is_focused(window));
    assert!(focused_after, "空白点击应聚焦面板根容器");
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(state.selected().is_none(), "空白点击应清空选中游标");
        assert!(state.selected_set().is_empty(), "空白点击应清空多选集合");
    });
}

/// 从未点击任何行时面板无选中（渲染期不再兜底填首行）；空白点击保持空选中。
#[gpui::test]
fn panel_starts_unselected_and_blank_click_keeps_selection_empty(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let file = directory.path().join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = test_tree(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();

    // 无点击历史：选中为空，不再有渲染期兜底。
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(state.selected().is_none(), "无点击历史时不应有选中");
        assert!(state.selected_set().is_empty(), "多选集合应为空");
    });

    // 点击行区域以下的空白：保持空选中。
    let row_height = cx.update(|window, cx| row_height(window, cx));
    let blank = point(px(10.), px(f32::from(row_height) * 2. + 10.));
    cx.simulate_click(blank, Modifiers::default());
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(state.selected().is_none(), "空白点击后选中应保持为空");
        assert!(state.selected_set().is_empty(), "空白点击后多选集合应为空");
    });
}
