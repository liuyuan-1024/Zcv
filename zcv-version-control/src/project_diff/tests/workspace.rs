use std::{cell::Cell, fs, rc::Rc};

use gpui::{Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px};
use serde_json::json;

use zcv_actions::DeployDocumentFind;
use zcv_editor::DiffHunkDelegate;
use zcv_find::FindToolbar;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::{PaneToolbarItemEvent, PaneToolbarItemView, Panel, PanelEvent};

use super::{super::*, support::*};
use crate::{VersionControlPanel, test_support::test_project};

fn assert_project_diff_find_seeds_query_from_editor_selection(
    kind: ProjectDiffKind,
    cx: &mut TestAppContext,
) {
    let (directory, root) = repository_with_files(&[("a.rs", b""), ("b.rs", b"")]);
    for (name, text) in [("a.rs", "alpha\n"), ("b.rs", "beta\n")] {
        fs::write(root.join(name), text).unwrap();
    }
    if kind == ProjectDiffKind::Staged {
        run_in(&root, &["git", "add", "."]);
    }
    let project = test_project(root, cx);
    let (host, cx) = cx.add_window_view(move |_, cx| DiffFindHost {
        view: cx.new(|cx| DiffView::new(kind, project, cx)),
        controls: cx.new(FindToolbar::<DiffView>::new),
    });
    let (view, controls) = host.read_with(cx, |host, _| (host.view.clone(), host.controls.clone()));
    let _directory = directory;
    cx.refresh().unwrap();
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.editor.update(cx, |editor, cx| {
            assert!(<Editor as Item>::navigate_to_byte_range(editor, 7..11, cx));
        });
    });
    cx.update(|window, cx| {
        controls.update(cx, |controls, cx| {
            controls.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx)
        });
        window.focus(&view.read(cx).editor.read(cx).focus_handle(), cx);
    });
    cx.refresh().unwrap();
    cx.dispatch_action(DeployDocumentFind);
    let query = view.read_with(cx, |view, cx| view.find_bar.read(cx).query_text(cx));
    assert_eq!(query, "beta");

    view.update(cx, |view, cx| {
        view.editor.update(cx, |editor, cx| {
            assert!(<Editor as Item>::navigate_to_byte_range(editor, 0..5, cx));
        });
    });
    cx.dispatch_action(DeployDocumentFind);
    let query = view.read_with(cx, |view, cx| view.find_bar.read(cx).query_text(cx));
    assert_eq!(query, "alpha");

    view.update(cx, |view, cx| {
        view.editor.update(cx, |editor, cx| {
            assert!(<Editor as Item>::navigate_to_byte_range(editor, 0..0, cx));
        });
    });
    cx.dispatch_action(DeployDocumentFind);
    let query = view.read_with(cx, |view, cx| view.find_bar.read(cx).query_text(cx));
    assert_eq!(query, "alpha");
}

/// 活动 Item 是非空差异视图时工具栏显示在右侧；空差异视图或其他 Item 时隐藏。
#[gpui::test]
fn project_diff_controls_follow_active_item(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let empty_dir = tempfile::tempdir().expect("应创建临时项目目录");
    let empty_project = test_project(empty_dir.path().to_path_buf(), cx);
    let controls = cx.new(FindToolbar::<DiffView>::new);
    let (empty_view, cx) =
        cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Staged, empty_project, cx));
    cx.update(|window, cx| {
        let location = controls.update(cx, |controls, cx| {
            controls.set_active_pane_item(Some(&empty_view as &dyn ItemHandle), window, cx)
        });
        assert_eq!(location, PaneToolbarItemLocation::Hidden);
        let target = empty_view
            .read(cx)
            .as_searchable(&empty_view, cx)
            .expect("空集合保留搜索入口");
        assert!(!target.supports_search(cx), "无文本来源时搜索能力不可用");

        let handle: &dyn ItemHandle = &empty_view;
        assert!(
            handle.act_as::<Editor>(cx).is_none(),
            "空视图不暴露隐藏编辑器"
        );
    });

    let (_dir, root) = repository_with_files(&[("a.rs", b"old\n")]);
    fs::write(root.join("a.rs"), "new\n").unwrap();
    run_in(&root, &["git", "add", "."]);
    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let location = controls.update(cx, |controls, cx| {
            controls.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx)
        });
        assert_eq!(location, PaneToolbarItemLocation::PrimaryRight);
    });
    let last_location = Rc::new(Cell::new(None));
    let observed = last_location.clone();
    let _subscription = cx.update(|_, cx| {
        cx.subscribe(&controls, move |_, event: &PaneToolbarItemEvent, _| {
            let PaneToolbarItemEvent::ChangeLocation(location) = event;
            observed.set(Some(*location));
        })
    });
    for (command, expected) in [
        ("reset", PaneToolbarItemLocation::Hidden),
        ("add", PaneToolbarItemLocation::PrimaryRight),
    ] {
        run_in(&root, &["git", command, "--", "a.rs"]);
        store.update(&mut *cx, |store, cx| {
            store.refresh_statuses_for_paths(&[root.join(".git/index")], cx);
        });
        cx.run_until_parked();
        assert_eq!(last_location.take(), Some(expected));
    }
    cx.update(|window, cx| {
        let hidden = controls.update(cx, |controls, cx| {
            controls.set_active_pane_item(None, window, cx)
        });
        assert_eq!(hidden, PaneToolbarItemLocation::Hidden);
    });
}

#[gpui::test]
fn unstaged_project_diff_find_seeds_query_from_editor_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    assert_project_diff_find_seeds_query_from_editor_selection(ProjectDiffKind::Unstaged, cx);
}

#[gpui::test]
fn staged_project_diff_find_seeds_query_from_editor_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    assert_project_diff_find_seeds_query_from_editor_selection(ProjectDiffKind::Staged, cx);
}

#[gpui::test]
fn diff_view_scroll_keeps_host_quiet_and_folding_notifies(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    let base = "old\n".repeat(100);
    let (_directory, root) =
        repository_with_files(&[("0.rs", base.as_bytes()), ("1.rs", base.as_bytes())]);
    for name in ["0.rs", "1.rs"] {
        fs::write(root.join(name), "line\n".repeat(100)).unwrap();
    }
    run_in(&root, &["git", "add", "."]);
    let project = test_project(root, cx);
    let (view, visual) =
        cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let notifications = Rc::new(Cell::new(0));
    let observed = notifications.clone();
    let _subscription =
        visual.update(|_, cx| cx.observe(&view, move |_, _| observed.set(observed.get() + 1)));
    for delta in [-120., -1_000., 120., 1_000.] {
        visual.simulate_event(ScrollEvent {
            position: point(px(300.), px(300.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
            ..Default::default()
        });
        visual.refresh().unwrap();
        visual.run_until_parked();
    }
    assert_eq!(notifications.get(), 0, "滚动重绘不得通知宿主重建工具栏");
    let editor = visual.read_entity(&view, |view, _| view.editor.clone());
    editor.update(&mut *visual, |editor, cx| {
        editor.set_all_buffers_folded(true, cx)
    });
    visual.run_until_parked();
    assert!(notifications.get() > 0, "文件折叠语义变化必须刷新宿主");
    assert!(!visual.read_entity(&view, |view, cx| {
        view.editor.read(cx).has_expanded_buffers(cx)
    }));
}

#[gpui::test]
fn notice_controls_keep_collection_find_session_and_focus(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    let path = root.join("text.txt");
    fs::write(&path, "changed\n").unwrap();
    fs::write(root.join("binary.dat"), b"binary\0").unwrap();
    let project = test_project(root.clone(), cx);
    let (host, visual) = cx.add_window_view(move |_, cx| DiffFindHost {
        view: cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx)),
        controls: cx.new(FindToolbar::<DiffView>::new),
    });
    visual.run_until_parked();
    let (view, controls) =
        host.read_with(visual, |host, _| (host.view.clone(), host.controls.clone()));
    view.update(&mut *visual, |view, cx| view.move_to_path(path.clone(), cx));
    visual.update(|window, cx| {
        controls.update(cx, |controls, cx| {
            controls.set_active_pane_item(Some(&view as &dyn ItemHandle), window, cx);
        });
        let bar = view.read(cx).find_bar.clone();
        bar.update(cx, |bar, cx| bar.deploy(Some("changed".into()), window, cx));
        window.focus(&view.read(cx).editor.read(cx).focus_handle(), cx);
    });
    view.update(&mut *visual, |view, cx| {
        view.move_to_path(root.join("binary.dat"), cx)
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    let tools = visual
        .debug_bounds("project-diff-file-tools")
        .expect("应显示集合工具栏");
    let search = visual
        .debug_bounds("collection-find-region")
        .expect("应显示搜索区域");
    assert!(
        search.size.width > tools.size.width / 2.,
        "搜索区域应占用工具栏剩余空间，不能收缩到按钮宽度"
    );
    visual.update(|window, cx| {
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle()
                .is_focused(window)
        )
    });
    assert!(visual.debug_bounds("unsupported-file-content").is_some());
    assert!(
        visual.debug_bounds("project-diff-file-tools").is_some(),
        "选中非文本文件时文件工具栏仍须显示"
    );
    visual.update(|window, cx| {
        let delegate = ProjectDiffHunkDelegate {
            view: view.downgrade(),
        };
        let editor = view.read(cx).editor.clone();
        assert!(
            delegate
                .render_file_header_controls(
                    &root.join("binary.dat"),
                    false,
                    0,
                    &editor,
                    window,
                    cx,
                )
                .is_some(),
            "非文本文件头必须具有文件级暂存控件"
        );
    });
    let notice_header = visual
        .debug_bounds("file-header")
        .expect("说明页必须使用共享文件头");
    visual.update(|window, cx| {
        let target = view
            .read(cx)
            .as_searchable(&view, cx)
            .expect("集合搜索保持绑定");
        assert_eq!(
            target.search_count(cx).0,
            1,
            "选中非文本文件不清空其他文本匹配"
        );
        let bar = view.read(cx).find_bar.clone();
        bar.update(cx, |bar, cx| bar.find_next(window, cx));
    });
    view.read_with(visual, |view, cx| {
        assert_eq!(view.active_path(cx), Some(path.clone()))
    });
    view.update(&mut *visual, |view, cx| view.move_to_path(path, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(visual.debug_bounds("collection-find-region").is_some());
    let text_header = visual
        .debug_bounds("file-header")
        .expect("文本差异必须使用共享文件头");
    assert_eq!(
        notice_header.size.height, text_header.size.height,
        "两种内容使用相同文件头布局契约"
    );
    view.read_with(visual, |view, cx| {
        assert_eq!(view.find_bar.read(cx).query_text(cx), "changed")
    });
    visual.update(|window, cx| {
        assert!(
            view.read(cx)
                .editor
                .read(cx)
                .focus_handle()
                .is_focused(window)
        )
    });
}

#[gpui::test]
fn panel_layout_restores_shared_grouping_before_opening_diff(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_editor::init(cx, Arc::new(zcv_language::LanguageRegistry::new())));
    let (_dir, root) = repository_with_files(&[("a.md", b"old\n"), ("z.rs", b"old\n")]);
    for name in ["a.md", "z.rs"] {
        fs::write(root.join(name), "new\n").unwrap();
    }
    let project = test_project(root.clone(), cx);
    let (tree, role) = {
        let (panel, visual) =
            cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
        visual.run_until_parked();
        visual.refresh().unwrap();
        let tree = panel.read_with(visual, |panel, cx| panel.serialized_state(cx).unwrap());
        let changed = Rc::new(Cell::new(false));
        let captured = changed.clone();
        let _subscription = visual.update(|_, cx| {
            cx.subscribe(&panel, move |_, event: &PanelEvent, _| {
                if matches!(event, PanelEvent::StateChanged) {
                    captured.set(true);
                }
            })
        });
        let button = visual
            .debug_bounds("version-control-grouping-button")
            .unwrap();
        visual.simulate_click(button.center(), Modifiers::default());
        visual.run_until_parked();
        assert!(changed.get(), "切换分组应通知工作区保存布局");
        let role = panel.read_with(visual, |panel, cx| panel.serialized_state(cx).unwrap());
        assert_eq!(role, json!({"grouping":"role"}));
        (tree, role)
    };
    let project = test_project(root.clone(), cx);
    let owner = project.clone();
    let (panel, visual) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(owner, window, cx));
    let restore = |state, visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.restore_state(state, window, cx))
        })
    };
    restore(role, visual).unwrap();
    let view = visual.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    let paths = |visual: &mut VisualTestContext| {
        visual.run_until_parked();
        view.update(visual, |view, cx| {
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .excerpts()
                .map(|e| e.path().to_path_buf())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(paths(visual), [root.join("z.rs"), root.join("a.md")]);
    assert!(restore(json!({"grouping":"invalid"}), visual).is_err());
    assert_eq!(paths(visual), [root.join("z.rs"), root.join("a.md")]);
    restore(tree, visual).unwrap();
    assert_eq!(paths(visual), [root.join("a.md"), root.join("z.rs")]);
}
