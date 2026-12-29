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
    let open_count = Rc::new(Cell::new(0));
    let last_focus_opened = Rc::new(Cell::new(true));
    let opened_path = Rc::new(RefCell::new(None));
    let (cb_count, cb_focus, cb_path) = (
        Rc::clone(&open_count),
        Rc::clone(&last_focus_opened),
        Rc::clone(&opened_path),
    );

    let project = test_project(root.clone(), cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |_, path, focus, _, _| {
            cb_count.set(cb_count.get() + 1);
            cb_focus.set(focus);
            *cb_path.borrow_mut() = Some(path);
        });
        panel
    });
    cx.run_until_parked();
    assert_eq!(panel.read_with(cx, |p, _| p.state.borrow().rows().len()), 2);
    flush_frame(cx);

    let position = point(px(100.), list_row_center_y(cx, 1));
    cx.simulate_click(position, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(open_count.get(), 1, "未聚焦首击也应打开文件");
    assert_eq!(
        opened_path.borrow().as_deref(),
        Some(
            AbsolutePathBuf::canonicalize(&root.join("tracked.txt"))
                .unwrap()
                .as_path()
        )
    );
    assert!(
        cx.update(|w, cx| panel.read(cx).focus.contains_focused(w, cx)),
        "首击应聚焦变更面板"
    );
    assert!(!last_focus_opened.get(), "单击打开差异后焦点应留在变更面板");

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
    let open_count = Rc::new(Cell::new(0));
    let last_focus_opened = Rc::new(Cell::new(false));
    let (cb_count, cb_focus) = (Rc::clone(&open_count), Rc::clone(&last_focus_opened));

    let project = test_project(root, cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        cx.bind_keys([
            KeyBinding::new("down", SelectNext, Some("GitPanel > ChangesList")),
            KeyBinding::new("enter", Activate, Some("GitPanel > ChangesList")),
        ]);
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |_, _, focus, _, _| {
            cb_count.set(cb_count.get() + 1);
            cb_focus.set(focus);
        });
        panel
    });
    cx.update(|w, cx| w.focus(&panel.read(cx).changes_tree_focus.clone(), cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    assert_eq!(open_count.get(), 1);
    assert!(last_focus_opened.get(), "enter 打开应激活差异视图");
}

#[gpui::test]
fn header_checkbox_selects_all_when_expanded_or_collapsed(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 折叠态：标题行全选复选框常驻且可整组暂存。
    {
        let (root, _temp) = test_repo();
        let (panel, cx) = open_panel(root, cx);
        panel.update(cx, |p, cx| {
            p.toggle_group_collapsed(ProjectDiffKind::Unstaged, None, cx)
        });
        cx.run_until_parked();
        assert_hover_tooltip(cx, 0);
        panel.update(cx, |p, cx| {
            p.toggle_group_all(ProjectDiffKind::Unstaged, None, cx)
        });
        cx.run_until_parked();
        cx.run_until_parked();
        assert_eq!(
            panel.read_with(cx, |p, _| section_entries(p)),
            vec![(ProjectDiffKind::Staged, "tracked.txt".into())]
        );
    }

    // 展开态多文件：全选暂存再取消暂存。
    let (root, _temp) = test_repo();
    fs::write(root.join("second.txt"), "第二个文件\n").unwrap();
    let (panel, cx) = open_panel(root, cx);
    let count_in = |cx: &VisualTestContext, section| {
        panel
            .read_with(cx, |p, _| section_entries(p))
            .into_iter()
            .filter(|(s, _)| *s == section)
            .count()
    };
    assert_eq!(count_in(cx, ProjectDiffKind::Unstaged), 2);
    for (from, to) in [
        (ProjectDiffKind::Unstaged, ProjectDiffKind::Staged),
        (ProjectDiffKind::Staged, ProjectDiffKind::Unstaged),
    ] {
        panel.update(cx, |p, cx| p.toggle_group_all(from, None, cx));
        cx.run_until_parked();
        cx.run_until_parked();
        assert_eq!(count_in(cx, to), 2);
        assert_eq!(count_in(cx, from), 0);
    }
}

#[gpui::test]
fn space_toggles_staging_and_moves_row_between_sections(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project = test_project(root, cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        cx.bind_keys([
            KeyBinding::new("down", SelectNext, Some("GitPanel > ChangesList")),
            KeyBinding::new("space", ToggleStaged, Some("GitPanel > ChangesList")),
        ]);
        VersionControlPanel::new(project, window, cx)
    });
    cx.update(|w, cx| w.focus(&panel.read(cx).changes_tree_focus.clone(), cx));
    cx.run_until_parked();

    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |p, _| section_entries(p)),
        vec![(ProjectDiffKind::Staged, "tracked.txt".into())]
    );

    flush_frame(cx);
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |p, _| section_entries(p)),
        vec![(ProjectDiffKind::Unstaged, "tracked.txt".into())]
    );
}

#[gpui::test]
fn selection_border_only_shows_when_changes_tree_is_focused(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let (panel, cx) = open_panel(root, cx);

    let changes_tree_focus = panel.read_with(cx, |p, _| p.changes_tree_focus.clone());
    cx.update(|w, cx| w.focus(&changes_tree_focus, cx));
    cx.run_until_parked();
    assert_eq!(
        cx.debug_bounds("version-control-selection-border")
            .expect("变更树聚焦时应显示选中框"),
        cx.debug_bounds("version-control-file-row")
            .expect("应显示选中的文件行")
    );

    let commit_editor_focus =
        panel.read_with(cx, |p, cx| p.test_commit_editor().read(cx).focus_handle());
    cx.update(|w, cx| w.focus(&commit_editor_focus, cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("version-control-selection-border")
            .is_none()
    );
    assert!(panel.read_with(cx, |p, _| p.state.borrow().selected().is_some()));
}

#[gpui::test]
fn checkbox_click_stages_file_without_opening_it(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let open_count = Rc::new(Cell::new(0));
    let cb_count = Rc::clone(&open_count);
    let project = test_project(root, cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        let panel = VersionControlPanel::new(project, window, cx);
        observe_diff_requests(cx, window, move |_, _, _, _, _| {
            cb_count.set(cb_count.get() + 1)
        });
        panel
    });
    cx.run_until_parked();
    flush_frame(cx);

    let y = list_row_center_y(cx, 1);
    cx.simulate_click(point(px(1907.), y), Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        panel.read_with(cx, |p, _| section_entries(p)),
        vec![(ProjectDiffKind::Staged, "tracked.txt".into())]
    );
    assert_eq!(open_count.get(), 0, "点击复选框不应触发行的打开逻辑");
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
    let index = panel.read_with(cx, |p, _| {
        p.state
            .borrow()
            .rows()
            .iter()
            .position(|r| matches!(r, GitRow::Entry(e) if !e.is_dir))
            .unwrap()
    });
    let bounds = cx.debug_bounds("version-control-file-row").unwrap();
    cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    panel.read_with(cx, |panel, _| {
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
    cx.update(|w, cx| w.focus(&panel.read(cx).changes_tree_focus.clone(), cx));
    cx.run_until_parked();

    let row_position = |cx: &mut VisualTestContext, name| {
        let index = panel.read_with(cx, |p, _| {
            p.state
                .borrow()
                .rows()
                .iter()
                .position(|r| matches!(r, GitRow::Entry(e) if e.name == name))
                .unwrap()
        });
        point(px(100.), list_row_center_y(cx, index))
    };
    let (tracked, other) = (
        row_position(cx, "tracked.txt"),
        row_position(cx, "another.txt"),
    );
    let right_click = |cx: &mut VisualTestContext, pos| {
        cx.simulate_mouse_down(pos, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        cx.update(|w, cx| {
            let panel = panel.read(cx);
            assert!(panel.context_menu.is_open());
            assert!(w.focused(cx).is_some_and(|f| f != panel.changes_tree_focus));
        });
    };
    let assert_closed = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            let panel = panel.read(cx);
            assert!(!panel.context_menu.is_open());
            assert!(panel.changes_tree_focus.is_focused(w));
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
    let (panel, cx) = open_panel(root, cx);
    cx.update(|w, cx| {
        panel.update(cx, |panel, cx| {
            let key = panel
                .state
                .borrow()
                .rows()
                .iter()
                .find_map(|r| match r {
                    GitRow::Entry(e) if e.section == ProjectDiffKind::Unstaged && !e.is_dir => {
                        Some((e.section, e.path.clone()))
                    }
                    _ => None,
                })
                .unwrap();
            panel.state.borrow_mut().select(key);
            let other = cx.focus_handle();
            w.focus(&other, cx);
        });
    });
    cx.simulate_keystrokes("cmd-backspace");
    assert!(cx.pending_prompt().is_none());

    let requested = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&requested);
    cx.update(|w, cx| {
        w.focus(&panel.read(cx).changes_tree_focus.clone(), cx);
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
    let (panel, cx) = open_panel(root, cx);
    cx.refresh().unwrap();
    let button = cx.debug_bounds("version-control-grouping-button").unwrap();
    cx.simulate_click(button.center(), Modifiers::default());
    cx.run_until_parked();
    let original = panel.read_with(cx, |p, _| section_entries(p));
    let click = |section, role, x, cx: &mut VisualTestContext| {
        cx.refresh().unwrap();
        let index = panel.read_with(cx, |p, _| {
            p.state
                .borrow()
                .rows()
                .iter()
                .position(|r| matches!(r, GitRow::Header { section: s, role: Some(r), .. } if *s == section && *r == role))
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
        panel.read_with(cx, |p, _| {
            let state = p.state.borrow();
            assert_eq!(section_entries(p).len(), original.len() - names.len());
            assert!(state.rows().iter().any(|r| matches!(r, GitRow::Header {
                section: ProjectDiffKind::Unstaged, role: Some(c), collapsed: true, file_count, ..
            } if *c == role && *file_count == names.len())));
            assert!(state.rows().iter().any(|r| matches!(r, GitRow::Header {
                section: ProjectDiffKind::Unstaged, role: None, file_count, ..
            } if *file_count == original.len())));
        });
        click(ProjectDiffKind::Unstaged, role, 1907., cx);
        let staged: Vec<_> = panel
            .read_with(cx, |p, _| section_entries(p))
            .into_iter()
            .filter_map(|(s, n)| (s == ProjectDiffKind::Staged).then_some(PathBuf::from(n)))
            .collect();
        assert_eq!(
            staged,
            names
                .into_iter()
                .map(|n| PathBuf::from("src").join(n))
                .collect::<Vec<_>>()
        );
        click(ProjectDiffKind::Staged, role, 1907., cx);
        click(ProjectDiffKind::Unstaged, role, 100., cx);
        assert_eq!(panel.read_with(cx, |p, _| section_entries(p)), original);
    }
}
