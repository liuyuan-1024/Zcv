use gpui::{AppContext, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

use zcv_actions::{CopyPath, CopyRelativePath, menu};
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};

use super::{
    super::{transfer::TreeClipboard, *},
    support::*,
};

fn assert_selected_menu_row(cx: &mut VisualTestContext, selector: &'static str) {
    let row = cx.debug_bounds(selector).expect("菜单项应可见");
    cx.update(|window, cx| {
        let center = row.center().scale(window.scale_factor());
        let highlight = zcv_theme::color::current(cx).element_selected.into();
        assert!(
            window.painted_quads().iter().any(|quad| {
                quad.background == highlight
                    && quad.bounds.contains(&center)
                    && quad.content_mask.bounds.contains(&center)
            }),
            "应高亮菜单项 {selector}"
        );
    });
}

/// 右键空白区域：以根为目标部署菜单，选中收拢为根。
#[gpui::test]
fn context_menu_opens_at_blank_area_as_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 先选中 a.txt（行 2），右键行下方空白（共 5 行，y 明显越过 5×行高）。
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_down(
        point(px(10.), row_y(6)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.context_menu.is_open());
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(root.clone()).as_path()),
            "右键空白应把选中收拢为项目根"
        );
    });
    cx.update(|window, cx| {
        assert!(
            window
                .focused(cx)
                .is_some_and(|focus| focus != tree.read(cx).focus),
            "部署后焦点应在菜单面板"
        );
    });
}

// ═══ 右键菜单 ═══════════════════════════════════

/// 右键行部署菜单：右键行不在选中集时收拢为单选，焦点进入菜单面板。
#[gpui::test]
fn context_menu_opens_at_right_clicked_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 先单选 a.txt（行 2），右键 b.txt（行 3，不在选中集）。
    let row_y = tree_row_y(cx);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_down(
        point(px(10.), row_y(3)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.context_menu.is_open());
        assert_eq!(
            tree.state.borrow().selected().cloned(),
            Some(abs(file_b.clone())),
            "右键行不在选中集时应收拢为单选"
        );
    });
    cx.update(|window, cx| {
        assert!(
            window
                .focused(cx)
                .is_some_and(|focus| focus != tree.read(cx).focus),
            "部署后焦点应在菜单面板"
        );
    });
}

/// 菜单开着时右键另一行：会话内换面（面板实体替换、焦点域转移），归还目标保持面板。
#[gpui::test]
fn context_menu_redeploy_switches_face_in_session(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    let right_click = |cx: &mut VisualTestContext, row: usize| {
        cx.simulate_mouse_down(
            point(px(10.), row_y(row)),
            MouseButton::Right,
            Modifiers::default(),
        );
        cx.run_until_parked();
    };

    right_click(cx, 2);
    let first_focus = cx.update(|window, cx| window.focused(cx).expect("右键菜单应取得焦点"));

    // 在已打开的菜单外右键另一行，焦点应移到新菜单。
    right_click(cx, 1);
    cx.read_entity(&tree, |tree, _| assert!(tree.context_menu.is_open()));
    cx.update(|window, cx| {
        let focus = window.focused(cx).expect("新菜单应取得焦点");
        assert_ne!(focus, first_focus);
        assert_ne!(focus, tree.read(cx).focus);
    });

    // 取消新菜单：会话关闭，焦点还给首次打开时记录的面板。
    cx.dispatch_action(menu::Cancel);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(!tree.context_menu.is_open(), "取消后菜单与浮层会话应关闭");
    });
    cx.update(|window, cx| {
        assert!(
            tree.read(cx).focus_handle(cx).is_focused(window),
            "取消后焦点应还给面板"
        );
    });
}

/// 菜单确认在面板派发 Action：导航到「复制」确认后剪贴板更新、菜单关闭、焦点回面板。
#[gpui::test]
fn context_menu_confirm_runs_action_on_panel(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.dispatch_action(menu::SelectFirst);
    for _ in 0..4 {
        cx.dispatch_action(menu::SelectNext);
    }
    assert_selected_menu_row(cx, "context-menu-item-5");
    cx.dispatch_action(menu::Confirm);
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        assert!(!tree.context_menu.is_open(), "确认后菜单应关闭");
        assert!(
            matches!(tree.clipboard, Some(TreeClipboard::Copied(_))),
            "确认复制应更新面板剪贴板"
        );
    });
    cx.update(|window, cx| {
        let focus = cx.read_entity(&tree, |tree, _| tree.focus.clone());
        assert!(focus.is_focused(window), "确认后焦点应回到面板");
    });
}

/// 根行菜单：重命名/剪切/复制/粘贴/删除禁用，「从项目移除」可用，导航只在可用项间移动。
#[gpui::test]
fn context_menu_root_row_disables_entry_actions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(0)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.dispatch_action(menu::SelectFirst);
    assert_selected_menu_row(cx, "context-menu-item-0");
    for expected in [
        "context-menu-item-1",
        "context-menu-item-8",
        "context-menu-item-11",
        "context-menu-item-13",
        "context-menu-item-14",
        "context-menu-item-18",
        "context-menu-item-0",
    ] {
        cx.dispatch_action(menu::SelectNext);
        assert_selected_menu_row(cx, expected);
    }
}

/// 有键位绑定的菜单项显示快捷键尾注（重命名绑定 enter）。
#[gpui::test]
fn context_menu_entries_show_shortcuts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_keymap::init(cx).expect("内置键位应可加载"));
    let (_temp, project, _root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    // 文件行第 3 项是重命名（0=新建文件, 1=新建文件夹, 2=分隔线, 3=重命名）：尾注元素应渲染。
    assert!(
        cx.debug_bounds("context-menu-shortcut-3").is_some(),
        "有键位绑定的菜单项应显示快捷键尾注"
    );
}

/// 复制路径菜单项：确认后系统剪贴板收到对应文本，面板剪贴板会话不受影响。
#[gpui::test]
fn context_menu_copy_paths_to_system_clipboard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let file_a = root.join("a.txt");
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);

    // 右键 a.txt（行 2）→ 导航到「复制相对路径」（第 8 项）确认。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.dispatch_action(menu::SelectFirst);
    for _ in 0..6 {
        cx.dispatch_action(menu::SelectNext);
    }
    assert_selected_menu_row(cx, "context-menu-item-9");
    cx.dispatch_action(menu::Confirm);
    cx.run_until_parked();
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("确认后系统剪贴板应有文本");
        assert_eq!(text, "a.txt", "相对路径应去掉项目根前缀");
    });

    // 再次右键 → 导航到「复制绝对路径」（第 7 项）确认。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.dispatch_action(menu::SelectFirst);
    for _ in 0..5 {
        cx.dispatch_action(menu::SelectNext);
    }
    assert_selected_menu_row(cx, "context-menu-item-8");
    cx.dispatch_action(menu::Confirm);
    cx.run_until_parked();
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("确认后系统剪贴板应有文本");
        assert_eq!(text, file_a.to_string_lossy(), "绝对路径应保留完整前缀");
    });
    // 复制路径只写系统剪贴板文本，不进入文件复制/剪切会话。
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.clipboard.is_none(), "复制路径不应建立面板剪贴板会话");
    });
}

/// 根行复制绝对路径：右键根行确认后将根的绝对路径写入系统剪贴板；单独对根触发相对路径复制不覆盖剪贴板。
#[gpui::test]
fn context_menu_root_row_copies_absolute_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(0)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.dispatch_action(menu::SelectFirst);
    cx.dispatch_action(menu::SelectNext);
    cx.dispatch_action(menu::SelectNext);
    assert_selected_menu_row(cx, "context-menu-item-8");
    cx.dispatch_action(menu::Confirm);
    cx.run_until_parked();
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("确认后系统剪贴板应有根的绝对路径");
        assert_eq!(text, root.to_string_lossy());
    });

    // 仅选中根时直接触发复制相对路径：不产生空串覆盖剪贴板。
    tree.update_in(cx, |tree, window, cx| {
        tree.handle_tree_copy_relative_path(&CopyRelativePath, window, cx);
    });
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("系统剪贴板应保留原内容");
        assert_eq!(
            text,
            root.to_string_lossy(),
            "根行复制相对路径无有效输出，不应覆盖剪贴板"
        );
    });
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.clipboard.is_none(), "复制根路径不应建立面板剪贴板会话");
    });
}

/// 多选同时包含根与子文件：绝对路径保留两行，相对路径仅输出子文件且不产生空行。
#[gpui::test]
fn copy_paths_mixed_root_and_child_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.select(abs(root.clone()));
        state.toggle_selection(&abs(root.clone()));
        state.toggle_selection(&abs(file_a.clone()));
    });

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_tree_copy_absolute_path(&CopyPath, window, cx);
    });
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("多选复制绝对路径应写入剪贴板");
        assert_eq!(
            text,
            format!("{}\n{}", root.to_string_lossy(), file_a.to_string_lossy()),
            "绝对路径应同时包含根与子文件，不做祖先剪枝"
        );
    });

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_tree_copy_relative_path(&CopyRelativePath, window, cx);
    });
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("多选复制相对路径应写入剪贴板");
        assert_eq!(
            text, "a.txt",
            "相对路径应跳过项目根，只输出根下子条目且不产生空行"
        );
    });
}

/// 多根项目树（含重名根）：根行右键菜单允许复制相对路径并复制消歧后的根标签，跨根多选按根标签区分。
#[gpui::test]
fn multi_root_copy_relative_path_includes_disambiguated_root_labels(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let temp = tempfile::tempdir().expect("应创建临时目录");
    let first_dir = temp.path().join("apps/frontend");
    let second_dir = temp.path().join("packages/frontend");
    std::fs::create_dir_all(&first_dir).expect("应创建第一个根");
    std::fs::create_dir_all(&second_dir).expect("应创建第二个根");
    let first_file = first_dir.join("main.rs");
    let second_file = second_dir.join("main.rs");
    std::fs::write(&first_file, "first\n").expect("应创建第一个文件");
    std::fs::write(&second_file, "second\n").expect("应创建第二个文件");

    let first_root = abs(first_dir);
    let second_root = abs(second_dir);
    let first_file = abs(first_file);
    let second_file = abs(second_file);
    let project = cx.new(|cx| {
        zcv_project::Project::new_with_watcher(
            vec![
                first_root.as_path().to_path_buf(),
                second_root.as_path().to_path_buf(),
            ],
            std::sync::Arc::new(TestWatcher::new()),
            test_languages(),
            cx,
        )
        .expect("多根项目应创建成功")
    });
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 对第一个根行右键部署菜单：多根下「复制相对路径」启用，确认后复制消歧根标签。
    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(0)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    // 根行菜单：0=新建文件，1=新建文件夹，重命名/剪切/复制/粘贴禁用，8=复制绝对路径，9=复制相对路径（多根启用）。
    cx.dispatch_action(menu::SelectFirst);
    cx.dispatch_action(menu::SelectNext);
    cx.dispatch_action(menu::SelectNext);
    cx.dispatch_action(menu::SelectNext);
    assert_selected_menu_row(cx, "context-menu-item-9");
    cx.dispatch_action(menu::Confirm);
    cx.run_until_parked();
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("多根下根行复制相对路径应写入剪贴板");
        assert_eq!(text, "apps/frontend");
    });

    // 跨根多选（含根本身与两个同名文件）：每行都带各自消歧后的根标签。
    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.select(first_root.clone());
        state.toggle_selection(&first_root);
        state.toggle_selection(&first_file);
        state.toggle_selection(&second_root);
        state.toggle_selection(&second_file);
    });
    tree.update_in(cx, |tree, window, cx| {
        tree.handle_tree_copy_relative_path(&CopyRelativePath, window, cx);
    });
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("跨根多选复制相对路径应写入剪贴板");
        assert_eq!(
            text,
            "apps/frontend\napps/frontend/main.rs\npackages/frontend\npackages/frontend/main.rs"
        );
    });
}
