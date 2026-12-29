use gpui::{
    AppContext, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px,
};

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

fn right_click_row(cx: &mut VisualTestContext, row: usize) {
    let row_y = tree_row_y(cx);
    cx.simulate_mouse_down(
        point(px(10.), row_y(row)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
}

fn confirm_menu_item(cx: &mut VisualTestContext, steps: usize, expected_selector: &'static str) {
    cx.dispatch_action(menu::SelectFirst);
    for _ in 0..steps {
        cx.dispatch_action(menu::SelectNext);
    }
    assert_selected_menu_row(cx, expected_selector);
    cx.dispatch_action(menu::Confirm);
    cx.run_until_parked();
}

fn clipboard_text(cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .expect("系统剪贴板应有文本")
    })
}

fn open_focused_tree(
    project: Entity<zcv_project::Project>,
    cx: &mut TestAppContext,
) -> (Entity<ProjectTreePanel>, &mut VisualTestContext) {
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    focus_tree(&tree, vcx);
    (tree, vcx)
}

#[gpui::test]
fn context_menu_deployment_navigation_and_actions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 右键空白区域：选中收拢为项目根、焦点进入菜单面板
    let (_t, project, root, _a, file_b, _c, _dst) = drag_project(cx);
    let (tree, vcx) = open_focused_tree(project, cx);
    let row_y = tree_row_y(vcx);
    vcx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    vcx.run_until_parked();
    right_click_row(vcx, 6);
    vcx.read_entity(&tree, |t, _| {
        assert!(t.context_menu.is_open());
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&root).as_path())
        );
    });
    vcx.update(|w, cx| {
        assert!(w.focused(cx).is_some_and(|f| f != tree.read(cx).focus));
    });
    vcx.dispatch_action(menu::Cancel);
    vcx.run_until_parked();

    // 2. 右键未选中行：收拢为单选并焦点进入菜单面板
    vcx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    vcx.run_until_parked();
    right_click_row(vcx, 3);
    vcx.read_entity(&tree, |t, _| {
        assert!(t.context_menu.is_open());
        assert_eq!(t.state.borrow().selected().cloned(), Some(abs(&file_b)));
    });
    vcx.update(|w, cx| {
        assert!(w.focused(cx).is_some_and(|f| f != tree.read(cx).focus));
    });
    vcx.dispatch_action(menu::Cancel);
    vcx.run_until_parked();

    // 3. 菜单开着时右键另一行：会话内换面，取消后焦点还给面板
    right_click_row(vcx, 2);
    let first_focus = vcx.update(|w, cx| w.focused(cx).expect("右键菜单应取得焦点"));
    right_click_row(vcx, 1);
    vcx.read_entity(&tree, |t, _| assert!(t.context_menu.is_open()));
    vcx.update(|w, cx| {
        let focus = w.focused(cx).expect("新菜单应取得焦点");
        assert_ne!(focus, first_focus);
        assert_ne!(focus, tree.read(cx).focus);
    });
    vcx.dispatch_action(menu::Cancel);
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(!t.context_menu.is_open()));
    vcx.update(|w, cx| assert!(tree.read(cx).focus_handle(cx).is_focused(w)));

    // 4. 根行菜单跳过禁用的条目操作，仅在可用项间循环
    right_click_row(vcx, 0);
    vcx.dispatch_action(menu::SelectFirst);
    assert_selected_menu_row(vcx, "context-menu-item-0");
    for expected in [
        "context-menu-item-1",
        "context-menu-item-8",
        "context-menu-item-11",
        "context-menu-item-13",
        "context-menu-item-14",
        "context-menu-item-18",
        "context-menu-item-0",
    ] {
        vcx.dispatch_action(menu::SelectNext);
        assert_selected_menu_row(vcx, expected);
    }
    vcx.dispatch_action(menu::Cancel);
    vcx.run_until_parked();

    // 5. 菜单确认派发「复制」：剪贴板更新、菜单关闭、焦点回面板
    right_click_row(vcx, 2);
    confirm_menu_item(vcx, 4, "context-menu-item-5");
    vcx.read_entity(&tree, |t, _| {
        assert!(!t.context_menu.is_open());
        assert!(matches!(t.clipboard, Some(TreeClipboard::Copied(_))));
    });
    vcx.update(|w, cx| assert!(tree.read(cx).focus.is_focused(w)));

    // 6. 有键位绑定的菜单项渲染快捷键尾注（第 3 项重命名绑定 enter）
    vcx.update(|_, cx| zcv_keymap::init(cx).expect("内置键位应可加载"));
    right_click_row(vcx, 2);
    assert!(vcx.debug_bounds("context-menu-shortcut-3").is_some());
}

#[gpui::test]
fn context_menu_copy_paths_single_mixed_and_multi_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 文件行复制相对路径与绝对路径，不建立面板剪贴板会话
    let (_t, project, root, file_a, _b, _c, _dst) = drag_project(cx);
    let (tree, vcx) = open_focused_tree(project, cx);
    right_click_row(vcx, 2);
    confirm_menu_item(vcx, 6, "context-menu-item-9");
    assert_eq!(clipboard_text(vcx), "a.txt");
    right_click_row(vcx, 2);
    confirm_menu_item(vcx, 5, "context-menu-item-8");
    assert_eq!(clipboard_text(vcx), file_a.to_string_lossy());
    vcx.read_entity(&tree, |t, _| assert!(t.clipboard.is_none()));

    // 2. 根行复制绝对路径；单选根触发复制相对路径不覆盖剪贴板
    right_click_row(vcx, 0);
    confirm_menu_item(vcx, 2, "context-menu-item-8");
    assert_eq!(clipboard_text(vcx), root.to_string_lossy());
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_copy_relative_path(&CopyRelativePath, w, cx);
    });
    assert_eq!(clipboard_text(vcx), root.to_string_lossy());
    vcx.read_entity(&tree, |t, _| assert!(t.clipboard.is_none()));

    // 3. 根与子文件混选：绝对路径保留两行，相对路径跳过根且无空行
    tree.update(vcx, |t, _| {
        let mut s = t.state.borrow_mut();
        s.select(abs(&root));
        s.toggle_selection(&abs(&root));
        s.toggle_selection(&abs(&file_a));
    });
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_copy_absolute_path(&CopyPath, w, cx)
    });
    assert_eq!(
        clipboard_text(vcx),
        format!("{}\n{}", root.to_string_lossy(), file_a.to_string_lossy())
    );
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_copy_relative_path(&CopyRelativePath, w, cx)
    });
    assert_eq!(clipboard_text(vcx), "a.txt");

    // 4. 多根重名项目：根行与跨根多选复制相对路径均带消歧根标签
    let temp = tempfile::tempdir().unwrap();
    let first_dir = temp.path().join("apps/frontend");
    let second_dir = temp.path().join("packages/frontend");
    std::fs::create_dir_all(&first_dir).unwrap();
    std::fs::create_dir_all(&second_dir).unwrap();
    let first_file = first_dir.join("main.rs");
    let second_file = second_dir.join("main.rs");
    std::fs::write(&first_file, "first\n").unwrap();
    std::fs::write(&second_file, "second\n").unwrap();
    let (first_root, second_root) = (abs(first_dir), abs(second_dir));
    let (first_file, second_file) = (abs(first_file), abs(second_file));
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
    let (tree, vcx) = open_focused_tree(project, cx);
    right_click_row(vcx, 0);
    confirm_menu_item(vcx, 3, "context-menu-item-9");
    assert_eq!(clipboard_text(vcx), "apps/frontend");
    tree.update(vcx, |t, _| {
        let mut s = t.state.borrow_mut();
        s.select(first_root.clone());
        for p in [&first_root, &first_file, &second_root, &second_file] {
            s.toggle_selection(p);
        }
    });
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_copy_relative_path(&CopyRelativePath, w, cx)
    });
    assert_eq!(
        clipboard_text(vcx),
        "apps/frontend\napps/frontend/main.rs\npackages/frontend\npackages/frontend/main.rs"
    );
}
