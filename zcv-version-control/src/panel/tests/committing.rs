use std::fs;

use gpui::{Modifiers, TestAppContext, point, px};

use zcv_keymap::init;

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn space_in_commit_editor_inserts_text_without_toggling_staging(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project = test_project(root, cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        init(cx).expect("应注册内置快捷键");
        VersionControlPanel::new(project, window, cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();

    let editor_focus = panel.read_with(cx, |p, cx| p.test_commit_editor().read(cx).focus_handle());
    cx.update(|w, cx| w.focus(&editor_focus, cx));
    flush_frame(cx);

    let before = panel.read_with(cx, |p, _| section_entries(p));
    cx.simulate_keystrokes("space");
    cx.run_until_parked();

    assert_eq!(
        panel.read_with(cx, |p, cx| p.test_commit_editor().read(cx).text(cx)),
        " "
    );
    assert_eq!(panel.read_with(cx, |p, _| section_entries(p)), before);
}

#[gpui::test]
fn commit_triggers_clear_editor_and_refresh_last_commit(cx: &mut TestAppContext) {
    init_test_context(cx);
    #[derive(Clone, Copy)]
    enum Trigger {
        ButtonUnfocused,
        DirectCall,
        Shortcut,
    }
    for (trigger, msg) in [
        (Trigger::ButtonUnfocused, "按钮提交"),
        (Trigger::DirectCall, "改动提交"),
        (Trigger::Shortcut, "快捷键提交"),
    ] {
        let (root, _temp) = test_repo();
        run_in(&root, &["git", "add", "tracked.txt"]);
        let project = test_project(root, cx);
        let (panel, cx) = cx.add_window_view(move |window, cx| {
            if matches!(trigger, Trigger::Shortcut) {
                init(cx).expect("应注册内置快捷键");
            }
            VersionControlPanel::new(project, window, cx)
        });
        cx.run_until_parked();
        cx.run_until_parked();
        assert_eq!(
            panel
                .read_with(cx, |p, cx| p.test_last_commit_message(cx))
                .as_deref(),
            Some("initial")
        );

        let editor_focus = panel.update(cx, |p, cx| {
            p.test_commit_editor()
                .update(cx, |e, cx| e.set_text(msg, cx));
            p.test_commit_editor().read(cx).focus_handle()
        });
        match trigger {
            Trigger::ButtonUnfocused => {
                assert!(!cx.update(|w, cx| panel.read(cx).focus.contains_focused(w, cx)));
                flush_frame(cx);
                click_bounds(cx, "version-control-commit-button");
            }
            Trigger::DirectCall => {
                cx.update(|w, cx| {
                    panel.update(cx, |p, cx| p.commit_repository(&p.test_workdir(), w, cx))
                });
            }
            Trigger::Shortcut => {
                cx.update(|w, cx| w.focus(&editor_focus, cx));
                #[cfg(target_os = "macos")]
                cx.simulate_keystrokes("cmd-enter");
                #[cfg(not(target_os = "macos"))]
                cx.simulate_keystrokes("ctrl-enter");
            }
        }
        cx.run_until_parked();
        cx.run_until_parked();

        panel.read_with(cx, |panel, cx| {
            assert_eq!(panel.test_last_commit_message(cx).as_deref(), Some(msg));
            assert!(panel.test_commit_editor().read(cx).text(cx).is_empty());
            let statuses = panel
                .project
                .read(cx)
                .git_store()
                .read(cx)
                .repositories()
                .next()
                .and_then(|(_, s)| s.ready())
                .map(|s| s.statuses_by_path.len());
            assert_eq!(statuses, Some(0));
        });
    }
}

#[gpui::test]
fn commit_without_staged_changes_is_ignored(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::write(root.join("untracked.txt"), "新文件\n").unwrap();
    let (panel, cx) = open_panel(root, cx);

    cx.update(|w, cx| {
        panel.update(cx, |panel, cx| {
            panel
                .test_commit_editor()
                .update(cx, |e, cx| e.set_text("改动提交", cx));
            panel.commit_repository(&panel.test_workdir(), w, cx);
        });
    });
    cx.run_until_parked();
    cx.run_until_parked();

    panel.read_with(cx, |panel, cx| {
        assert!(
            panel
                .commit_states
                .values()
                .all(|s| s.pending_message.is_none())
        );
        assert_eq!(panel.test_commit_editor().read(cx).text(cx), "改动提交");
        assert_eq!(
            panel.test_last_commit_message(cx).as_deref(),
            Some("initial")
        );
        let store = panel.project.read(cx).git_store();
        let snapshot = store
            .read(cx)
            .repositories()
            .next()
            .and_then(|(_, s)| s.ready())
            .unwrap();
        assert!(
            snapshot
                .statuses_by_path
                .get(&relative("tracked.txt"))
                .is_some_and(|e| e.status.has_unstaged())
        );
        assert!(
            snapshot
                .statuses_by_path
                .get(&relative("untracked.txt"))
                .is_some_and(|e| matches!(e.status, zcv_git::FileStatus::Untracked))
        );
    });
}

#[gpui::test]
fn uncommit_restores_previous_message_via_method_and_unfocused_button(cx: &mut TestAppContext) {
    init_test_context(cx);
    for via_button in [false, true] {
        let (root, _temp) = test_repo();
        fs::write(root.join("tracked.txt"), "第二次内容\n").unwrap();
        run_in(&root, &["git", "add", "tracked.txt"]);
        run_in(
            &root,
            &["git", "commit", "-qm", "第二次提交", "-m", "详细说明"],
        );
        fs::write(root.join("tracked.txt"), "第三次内容\n").unwrap();
        let (panel, cx) = open_panel(root, cx);

        if via_button {
            assert!(!cx.update(|w, cx| panel.read(cx).focus.contains_focused(w, cx)));
            flush_frame(cx);
            click_bounds(cx, "version-control-uncommit-button");
        } else {
            panel.update(cx, |p, cx| p.uncommit(cx));
        }
        cx.run_until_parked();
        cx.run_until_parked();

        panel.read_with(cx, |panel, cx| {
            assert_eq!(
                panel.test_commit_editor().read(cx).text(cx),
                "第二次提交\n\n详细说明"
            );
            assert_eq!(
                panel.test_last_commit_message(cx).as_deref(),
                Some("initial")
            );
        });
    }
}

#[gpui::test]
fn commit_section_reserves_editor_lines_and_footer_across_font_sizes(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project = test_project(root, cx);
    let (_, cx) = cx.add_window_view(move |window, cx| {
        init(cx).expect("应注册内置快捷键");
        VersionControlPanel::new(project, window, cx)
    });
    cx.run_until_parked();
    for size in [14., 17.] {
        let (line, top_pad, bar) = cx.update(|window, cx| {
            window.set_rem_size(px(size));
            window.draw(cx).clear(cx);
            (
                zcv_workspace::typography_for_window(window, cx).ui_line(),
                zcv_theme::scale::to_pixels(zcv_theme::scale::S8, window),
                zcv_ui::bar_height(window, cx),
            )
        });
        let section = cx.debug_bounds("version-control-commit-section").unwrap();
        let footer = cx.debug_bounds("version-control-commit-footer").unwrap();
        let editor = footer.top() - section.top() - zcv_theme::fixed::HAIRLINE - top_pad;
        assert!((editor - line * COMMIT_LINES).abs() < px(1.));
        assert_eq!(
            section.bottom() - footer.bottom(),
            bar + zcv_theme::fixed::HAIRLINE
        );
    }
}

#[gpui::test]
fn clicking_commit_footer_blank_area_focuses_and_keeps_commit_editor(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project = test_project(root, cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        init(cx).expect("应注册内置快捷键");
        VersionControlPanel::new(project, window, cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    flush_frame(cx);

    let (tree_focus, editor_focus) = panel.read_with(cx, |p, cx| {
        (
            p.changes_tree_focus.clone(),
            p.test_commit_editor().read(cx).focus_handle(),
        )
    });
    let footer = cx.debug_bounds("version-control-commit-footer").unwrap();
    let blank_point = point(footer.left() + px(12.0), footer.center().y);

    for initial_focus in [&editor_focus, &tree_focus] {
        cx.update(|w, cx| w.focus(initial_focus, cx));
        cx.simulate_click(blank_point, Modifiers::default());
        cx.run_until_parked();
        cx.update(|w, _| {
            assert!(editor_focus.is_focused(w), "点击提交区空白应聚焦编辑器");
            assert!(!tree_focus.is_focused(w), "不应把焦点切到变更树");
        });
    }
}
