use std::{cell::Cell, fs};

use gpui::{
    KeyBinding, Modifiers, MouseButton, MouseDownEvent, TestAppContext, VisualTestContext, point,
    px, size,
};
use zcv_actions::{DiscardChanges, menu};

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn first_click_on_unfocused_panel_focuses_and_opens(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project_root = root.clone();
    let open_count = Rc::new(Cell::new(0));
    let last_focus_opened = Rc::new(Cell::new(true));
    let opened_path = Rc::new(RefCell::new(None));
    let callback_count = Rc::clone(&open_count);
    let callback_focus = Rc::clone(&last_focus_opened);
    let callback_path = Rc::clone(&opened_path);

    let project = test_project(project_root.clone(), cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |_, path, focus_opened_item, _, _| {
            callback_count.set(callback_count.get() + 1);
            callback_focus.set(focus_opened_item);
            *callback_path.borrow_mut() = Some(path);
        });
        panel
    });
    cx.run_until_parked(); // 扫描完成，行模型就绪。

    // 行布局：三组标题/空提示，加上未暂存组中的一个文件行。
    let row_count = cx.read_entity(&panel, |panel, _| panel.state.borrow().rows().len());
    assert_eq!(row_count, 6);

    // 扫描完成后强制重绘：首帧是空态，点击命中测试需要最新帧的行布局。
    // refresh 只入队 effect，需要一次 update 周期 flush 后窗口才真正重绘。
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // 单击 tracked.txt（第 5 行）内容区（x=100 避开行尾复选框）：
    // 打开差异并保留变更面板焦点（focus_opened_item=false）。
    let click = |cx: &mut VisualTestContext| {
        let y = list_row_center_y(cx, 5);
        cx.simulate_click(point(px(100.), y), Modifiers::default());
        cx.run_until_parked();
    };

    // 首击同时完成聚焦、选中与单击预览，用户无需先额外点击一次聚焦。
    click(cx);
    assert_eq!(open_count.get(), 1, "未聚焦首击也应打开文件");
    assert_eq!(
        opened_path.borrow().as_deref(),
        Some(
            AbsolutePathBuf::canonicalize(&root.join("tracked.txt"))
                .unwrap()
                .as_path(),
        ),
        "首击应把实际点击的文件路径传给打开回调"
    );
    let panel_focused = cx.update(|window, cx| panel.read(cx).focus.contains_focused(window, cx));
    assert!(panel_focused, "首击应聚焦变更面板");

    assert!(!last_focus_opened.get(), "单击打开差异后焦点应留在变更面板");

    let position = point(px(100.), list_row_center_y(cx, 5));
    cx.simulate_event(MouseDownEvent {
        position,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(open_count.get(), 2);
    assert!(last_focus_opened.get(), "双击应请求聚焦差异视图");
}

#[gpui::test]
fn keyboard_navigation_opens_file_as_active(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project_root = root.clone();
    let open_count = Rc::new(Cell::new(0));
    let last_focus_opened = Rc::new(Cell::new(false));
    let callback_count = Rc::clone(&open_count);
    let callback_focus = Rc::clone(&last_focus_opened);

    let project = test_project(project_root.clone(), cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        cx.bind_keys([
            KeyBinding::new("down", SelectNext, Some("GitPanel > ChangesList")),
            KeyBinding::new("enter", Activate, Some("GitPanel > ChangesList")),
        ]);
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |_, _, focus_opened_item, _, _| {
            callback_count.set(callback_count.get() + 1);
            callback_focus.set(focus_opened_item);
        });
        panel
    });
    cx.update(|window, cx| {
        let focus = panel.read(cx).changes_tree_focus.clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();

    // down 选中第一个条目行（跳过分组头），enter 激活打开。
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");

    assert_eq!(open_count.get(), 1, "enter 应打开选中的文件");
    assert!(
        last_focus_opened.get(),
        "enter 打开应为激活（focus_opened_item=true）"
    );
}

#[gpui::test]
fn collapsed_section_keeps_header_checkbox_and_select_all(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 分组折叠只隐藏条目行；只要该组仍有文件，标题行全选复选框就必须常驻且可整组暂存。
    let (root, _temp) = test_repo();
    fs::write(root.join("tracked.txt"), "改动\n").expect("应写入文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();

    cx.update_entity(&panel, |panel, cx| {
        panel.toggle_group_collapsed(ProjectDiffKind::Unstaged, None, cx);
    });
    cx.run_until_parked();

    // 冲突组固定在顶部，折叠后的未暂存标题行是第 6 个列表行。
    assert_hover_tooltip(cx, 4);

    // 折叠态下整组操作也必须生效（不能因条目不可见而找不到路径）。
    cx.update_entity(&panel, |panel, cx| {
        panel.toggle_group_all(ProjectDiffKind::Unstaged, None, cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(
        entries,
        vec![(ProjectDiffKind::Staged, "tracked.txt".into())],
        "折叠态标题行全选应把该组文件全部暂存"
    );
}

#[gpui::test]
fn header_checkbox_selects_all_entries_in_section(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 两个未暂存文件：header 全选 → 全部暂存，未暂存组清空、已暂存组出现两项。
    let (root, _temp) = test_repo();
    fs::write(root.join("tracked.txt"), "改动\n").expect("应写入文件");
    fs::write(root.join("second.txt"), "第二个文件\n").expect("应写入文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();

    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(
        entries
            .iter()
            .filter(|(s, _)| *s == ProjectDiffKind::Unstaged)
            .count(),
        2,
        "两个文件都在未暂存组"
    );

    cx.update_entity(&panel, |panel, cx| {
        panel.toggle_group_all(ProjectDiffKind::Unstaged, None, cx);
    });
    cx.run_until_parked(); // stage job 完成
    cx.run_until_parked(); // 其触发的重扫落地
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(
        entries
            .iter()
            .filter(|(s, _)| *s == ProjectDiffKind::Staged)
            .count(),
        2,
        "全选后两个文件都应进入已暂存组"
    );
    assert!(
        entries.iter().all(|(s, _)| *s == ProjectDiffKind::Staged),
        "未暂存组应清空"
    );

    // 已暂存组 header 全选：全部取消暂存，回到未暂存组。
    cx.update_entity(&panel, |panel, cx| {
        panel.toggle_group_all(ProjectDiffKind::Staged, None, cx);
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let entries = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(
        entries
            .iter()
            .filter(|(s, _)| *s == ProjectDiffKind::Unstaged)
            .count(),
        2,
        "取消全选后两个文件都应回到未暂存组"
    );
}

#[gpui::test]
fn space_toggles_staging_and_moves_row_between_sections(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        cx.bind_keys([
            KeyBinding::new("down", SelectNext, Some("GitPanel > ChangesList")),
            KeyBinding::new("space", ToggleStaged, Some("GitPanel > ChangesList")),
        ]);
        VersionControlPanel::new(project, window, cx)
    });
    cx.update(|window, cx| {
        let focus = panel.read(cx).changes_tree_focus.clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();

    // down 选中未暂存组的 tracked.txt → space 暂存 → 行移到已暂存组。
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("space");
    cx.run_until_parked(); // stage job 完成
    cx.run_until_parked(); // 其触发的重扫落地
    let sections = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(
        sections,
        vec![(ProjectDiffKind::Staged, "tracked.txt".into())]
    );

    // 再 space：取消暂存 → 回到未暂存组。
    // 只有一行时没有相邻行，重绘后由 ensure_selected 选择唯一的文件行。
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    cx.run_until_parked();
    let sections = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(
        sections,
        vec![(ProjectDiffKind::Unstaged, "tracked.txt".into())]
    );
}

#[gpui::test]
fn selection_border_only_shows_when_changes_tree_is_focused(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project = test_project(root, cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    let changes_tree_focus = cx.read_entity(&panel, |panel, _| panel.changes_tree_focus.clone());
    cx.update(|window, cx| window.focus(&changes_tree_focus, cx));
    cx.run_until_parked();
    let border = cx
        .debug_bounds("version-control-selection-border")
        .expect("变更树聚焦时应显示选中框");
    let row = cx
        .debug_bounds("version-control-file-row")
        .expect("应显示选中的文件行");
    assert_eq!(border, row, "选中框应贴合整行边界");

    let commit_editor_focus = cx.read_entity(&panel, |panel, cx| {
        panel.test_commit_editor().read(cx).focus_handle()
    });
    cx.update(|window, cx| window.focus(&commit_editor_focus, cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("version-control-selection-border")
            .is_none(),
        "提交信息编辑器聚焦时不应显示变更树选中框"
    );
    assert!(
        cx.read_entity(&panel, |panel, _| panel.state.borrow().selected().is_some()),
        "切换焦点只隐藏选中框，不应清除变更树选中状态"
    );
}

#[gpui::test]
fn checkbox_click_stages_file_without_opening_it(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project_root = root.clone();
    let open_count = Rc::new(Cell::new(0));
    let callback_count = Rc::clone(&open_count);
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |_, _, _, _, _| {
            callback_count.set(callback_count.get() + 1);
        });
        panel
    });
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    // tracked.txt（未暂存组，第 5 行）行尾复选框：窗口 1920 宽，右边缘 6px + 复选框半宽 7px。
    let y = list_row_center_y(cx, 5);
    cx.simulate_click(point(px(1907.), y), Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();

    let sections = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(
        sections,
        vec![(ProjectDiffKind::Staged, "tracked.txt".into())],
        "点击复选框应暂存文件"
    );
    assert_eq!(
        open_count.get(),
        0,
        "点击复选框不应触发行的打开逻辑（stop_propagation）"
    );
}

#[gpui::test]
fn context_menu_right_click_selects_file_without_opening_diff(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project = test_project(root, cx);
    let opened = Rc::new(Cell::new(0));
    let callback = opened.clone();
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |_, _, _, _, _| {
            callback.set(callback.get() + 1)
        });
        panel
    });
    cx.simulate_resize(size(px(420.), px(740.)));
    cx.run_until_parked();
    let index = cx.read_entity(&panel, |panel, _| {
        panel
            .state
            .borrow()
            .rows()
            .iter()
            .position(|row| matches!(row,GitRow::Entry(entry) if !entry.is_dir))
            .unwrap()
    });
    let bounds = cx.debug_bounds("version-control-file-row").unwrap();
    cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&panel, |panel, _| {
        assert!(panel.context_menu.is_open());
        assert_eq!(panel.state.borrow().selected_idx(), Some(index));
    });
    assert_eq!(opened.get(), 0);
}

#[gpui::test]
fn context_menu_replaces_target_and_restores_focus(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let other_file = root.join("another.txt");
    fs::write(&other_file, "新增内容\n").unwrap();
    let other_path = AbsolutePathBuf::canonicalize(&other_file).unwrap();
    let project = test_project(root, cx);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let callback = opened.clone();
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        cx.bind_keys([KeyBinding::new("escape", menu::Cancel, Some("menu"))]);
        cx.subscribe_in(&cx.entity(), window, move |_, _, event, _, _| {
            if let VersionControlEvent::OpenFile(path) = event {
                callback.borrow_mut().push(path.clone());
            }
        })
        .detach();
        VersionControlPanel::new(project, window, cx)
    });
    cx.update(|window, cx| window.focus(&panel.read(cx).changes_tree_focus.clone(), cx));
    cx.run_until_parked();

    let row_position = |cx: &mut VisualTestContext, name| {
        let index = cx.read_entity(&panel, |panel, _| {
            panel
                .state
                .borrow()
                .rows()
                .iter()
                .position(|row| matches!(row, GitRow::Entry(entry) if entry.name == name))
                .unwrap()
        });
        point(px(100.), list_row_center_y(cx, index))
    };
    let tracked = row_position(cx, "tracked.txt");
    let other = row_position(cx, "another.txt");
    let right_click = |cx: &mut VisualTestContext, position| {
        cx.simulate_mouse_down(position, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let panel = panel.read(cx);
            assert!(panel.context_menu.is_open());
            assert!(
                window
                    .focused(cx)
                    .is_some_and(|focus| focus != panel.changes_tree_focus)
            );
        });
    };
    let assert_closed = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let panel = panel.read(cx);
            assert!(!panel.context_menu.is_open());
            assert!(panel.changes_tree_focus.is_focused(window));
        });
    };

    right_click(cx, tracked);
    right_click(cx, other);
    cx.dispatch_action(menu::SelectFirst);
    cx.dispatch_action(menu::Confirm);
    cx.run_until_parked();
    assert_eq!(opened.borrow().as_slice(), &[other_path.into_path_buf()]);
    assert_closed(cx);

    right_click(cx, other);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_closed(cx);

    right_click(cx, other);
    cx.simulate_click(point(px(1.), other.y), Modifiers::default());
    cx.run_until_parked();
    assert_closed(cx);
    assert_eq!(opened.borrow().len(), 1);
}

#[gpui::test]
fn discard_shortcut_requires_tree_focus_and_keeps_confirmation(cx: &mut TestAppContext) {
    init_test_context(cx);
    cx.update(|cx| {
        cx.bind_keys([KeyBinding::new(
            "cmd-backspace",
            DiscardChanges,
            Some("GitPanel > ChangesList"),
        )]);
    });
    let (root, _temp) = test_repo();
    let file = root.join("tracked.txt");
    let project = test_project(root, cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            let key = panel
                .state
                .borrow()
                .rows()
                .iter()
                .find_map(|row| match row {
                    GitRow::Entry(entry)
                        if entry.section == ProjectDiffKind::Unstaged && !entry.is_dir =>
                    {
                        Some((entry.section, entry.path.clone()))
                    }
                    _ => None,
                })
                .unwrap();
            panel.state.borrow_mut().select(key);
            let other_focus = cx.focus_handle();
            window.focus(&other_focus, cx);
        })
    });
    cx.simulate_keystrokes("cmd-backspace");
    assert!(cx.pending_prompt().is_none());
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| window.focus(&panel.changes_tree_focus, cx))
    });
    let requested = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&requested);
    cx.update(|_, cx| {
        cx.subscribe(&panel, move |_, event, _| {
            if let VersionControlEvent::DiscardFiles { paths, .. } = event {
                captured.borrow_mut().extend(paths.iter().cloned());
            }
        })
        .detach();
    });
    cx.simulate_keystrokes("cmd-backspace");
    assert!(cx.pending_prompt().is_none(), "放弃修改不应弹阻塞式系统框");
    assert_eq!(requested.borrow().len(), 1);
    assert_eq!(fs::read_to_string(&file).unwrap(), "修改后的内容\n");
}

#[gpui::test]
fn role_checkbox_stages_and_unstages_only_matching_files(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::create_dir(root.join("src")).unwrap();
    for name in ["a.rs", "b.rs", "a_test.rs"] {
        fs::write(root.join("src").join(name), "new\n").unwrap();
    }
    let project = test_project(root, cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    cx.refresh().unwrap();
    let button = cx.debug_bounds("version-control-grouping-button").unwrap();
    cx.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();
    let original = panel.read_with(cx, |panel, _| section_entries(panel));
    let click = |section, role, x, cx: &mut VisualTestContext| {
        cx.refresh().unwrap();
        let index = panel.read_with(cx, |panel, _| {
            panel
                .state
                .borrow()
                .rows()
                .iter()
                .position(
                    |row| matches!(row,GitRow::Header{section:s,role:Some(r),..} if *s==section && *r==role),
                )
                .unwrap()
        });
        let y = list_row_center_y(cx, index);
        cx.simulate_click(point(px(x), y), Modifiers::default());
        cx.run_until_parked();
        cx.run_until_parked();
    };
    for (role, names) in [
        (Role::Source, vec!["a.rs", "b.rs"]),
        (Role::Test, vec!["a_test.rs"]),
    ] {
        click(ProjectDiffKind::Unstaged, role, 100., cx);
        panel.read_with(cx, |panel, _| {
            let state = panel.state.borrow();
            assert_eq!(section_entries(panel).len(), original.len() - names.len());
            assert!(state.rows().iter().any(|row| matches!(row, GitRow::Header {
                section:ProjectDiffKind::Unstaged,role:Some(current),collapsed:true,file_count,..
            } if *current==role && *file_count==names.len())));
            assert!(state.rows().iter().any(|row| matches!(row, GitRow::Header {
                section:ProjectDiffKind::Unstaged,role:None,file_count,..
            } if *file_count==original.len())));
        });
        click(ProjectDiffKind::Unstaged, role, 1907., cx);
        let staged = panel
            .read_with(cx, |panel, _| section_entries(panel))
            .into_iter()
            .filter_map(|(section, name)| {
                (section == ProjectDiffKind::Staged).then_some(PathBuf::from(name))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            staged,
            names
                .into_iter()
                .map(|name| PathBuf::from("src").join(name))
                .collect::<Vec<_>>()
        );
        click(ProjectDiffKind::Staged, role, 1907., cx);
        click(ProjectDiffKind::Unstaged, role, 100., cx);
        assert_eq!(
            panel.read_with(cx, |panel, _| section_entries(panel)),
            original
        );
    }
}
