use gpui::{
    AppContext, Focusable, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
};

use zcv_actions::{TreeCopyAbsolutePath, TreeCopyRelativePath, menu};
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::tree_row_height;

use super::{
    super::{transfer::TreeClipboard, *},
    support::*,
};

/// 右键空白区域：以根为目标部署菜单，选中收拢为根。
#[gpui::test]
fn context_menu_opens_at_blank_area_as_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 先选中 a.txt（行 2），右键行下方空白（共 5 行，y 明显越过 5×行高）。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_down(
        point(px(10.), px(f32::from(row_height) * 5. + 10.)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    let menu = cx.read_entity(&tree, |tree, _| {
        let deployed = tree.context_menu.as_ref().expect("右键空白应部署菜单");
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(root.clone()).as_path()),
            "右键空白应把选中收拢为项目根"
        );
        deployed.menu.clone()
    });
    cx.update(|window, cx| {
        assert!(
            menu.read(cx).focus_handle(cx).is_focused(window),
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
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_down(
        point(px(10.), row_y(3)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    let menu = cx.read_entity(&tree, |tree, _| {
        let deployed = tree.context_menu.as_ref().expect("右键应部署菜单");
        assert_eq!(
            tree.state.borrow().selected().cloned(),
            Some(abs(file_b.clone())),
            "右键行不在选中集时应收拢为单选"
        );
        deployed.menu.clone()
    });
    cx.update(|window, cx| {
        assert!(
            menu.read(cx).focus_handle(cx).is_focused(window),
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

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    let right_click = |cx: &mut VisualTestContext, row: usize| {
        cx.simulate_mouse_down(
            point(px(10.), row_y(row)),
            MouseButton::Right,
            Modifiers::default(),
        );
        cx.run_until_parked();
    };

    right_click(cx, 2);
    let first_menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键 a.txt 应部署菜单")
            .menu
            .clone()
    });

    // 菜单开着时右键浮层外的行（菜单从行 2 向下展开，行 1 不被遮挡）：换面而不是先关再开。
    right_click(cx, 1);
    let second_menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("再次右键应部署新菜单")
            .menu
            .clone()
    });
    assert_ne!(
        first_menu.entity_id(),
        second_menu.entity_id(),
        "会话内换面应替换菜单面板实体"
    );
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.menu_host.is_open(), "换面应保持浮层会话打开");
    });
    cx.update(|window, cx| {
        assert!(
            second_menu.read(cx).focus_handle(cx).is_focused(window),
            "换面后焦点应转移到新菜单"
        );
    });

    // 取消新菜单：会话关闭，焦点还给首次打开时记录的面板。
    cx.dispatch_action(menu::Cancel);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.context_menu.is_none(), "取消后菜单应清除");
        assert!(!tree.menu_host.is_open(), "取消后浮层会话应关闭");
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

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键应部署菜单")
            .menu
            .clone()
    });

    // 文件行菜单项序：新建(0) | 重命名(2) 剪切(3) 复制(4) 粘贴(5) | 删除(7)。
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        menu.select_next(&menu::SelectNext, window, cx);
        menu.select_next(&menu::SelectNext, window, cx);
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(4), "应导航到复制项");
        menu.confirm(&menu::Confirm, window, cx);
    });
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.context_menu.is_none(), "确认后菜单应关闭");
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

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(0)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键根行应部署菜单")
            .menu
            .clone()
    });

    // 根目录支持复制绝对路径与在系统文件管理器中打开；重命名、传输、复制相对路径和删除仍禁用。
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        assert_eq!(menu.selected_index(), Some(0), "首个可用项应为新建");
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(7), "根目录应可复制绝对路径");
        // 复制相对路径对根行仍禁用，跳过后到达系统文件管理器入口。
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(
            menu.selected_index(),
            Some(10),
            "根目录可在系统文件管理器中打开"
        );
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(12), "展开应可选");
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(13), "折叠应可选");
        // 删除对根行禁用；「从项目移除」可用：导航先到移除项。
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(
            menu.selected_index(),
            Some(17),
            "根行可从项目移除，删除仍禁用"
        );
        // 越过移除项后环绕回首项。
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(0), "导航应环绕回首项");
    });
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

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    // 文件行第 2 项是重命名（绑定 enter）：尾注元素应渲染。
    assert!(
        cx.debug_bounds("context-menu-shortcut-2").is_some(),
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

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);

    // 右键 a.txt（行 2）→ 导航到「复制相对路径」（第 8 项）确认。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键应部署菜单")
            .menu
            .clone()
    });
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        // 粘贴在无剪贴板时禁用被跳过：0→2→3→4→7→8 共 5 次。
        for _ in 0..5 {
            menu.select_next(&menu::SelectNext, window, cx);
        }
        assert_eq!(menu.selected_index(), Some(8), "应导航到复制相对路径项");
        menu.confirm(&menu::Confirm, window, cx);
    });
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
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("再次右键应重新部署菜单")
            .menu
            .clone()
    });
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        // 同上，0→2→3→4→7 共 4 次。
        for _ in 0..4 {
            menu.select_next(&menu::SelectNext, window, cx);
        }
        assert_eq!(menu.selected_index(), Some(7), "应导航到复制绝对路径项");
        menu.confirm(&menu::Confirm, window, cx);
    });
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

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(0)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键根行应部署菜单")
            .menu
            .clone()
    });
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(7), "应导航到复制绝对路径项");
        menu.confirm(&menu::Confirm, window, cx);
    });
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
        tree.handle_tree_copy_relative_path(&TreeCopyRelativePath, window, cx);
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
        tree.handle_tree_copy_absolute_path(&TreeCopyAbsolutePath, window, cx);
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
        tree.handle_tree_copy_relative_path(&TreeCopyRelativePath, window, cx);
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
