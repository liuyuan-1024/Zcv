use std::fs;

use gpui::{Modifiers, TestAppContext};

use zcv_keymap::init;

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn space_in_commit_editor_inserts_text_without_toggling_staging(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    let project_root = root.clone();
    let project = test_project(project_root, cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        init(cx).expect("应注册内置快捷键");
        VersionControlPanel::new(project, window, cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();

    let editor_focus = cx.read_entity(&panel, |panel, cx| {
        panel.test_commit_editor().read(cx).focus_handle()
    });
    cx.update(|window, cx| window.focus(&editor_focus, cx));
    let _ = cx.refresh();
    cx.update(|_, _| {});

    let before = cx.read_entity(&panel, |panel, _| section_entries(panel));
    cx.simulate_keystrokes("space");
    cx.run_until_parked();

    cx.update(|_, cx| {
        assert_eq!(
            panel.read(cx).test_commit_editor().read(cx).text(cx),
            " ",
            "提交信息编辑器聚焦时，空格应输入文本"
        );
    });
    let after = cx.read_entity(&panel, |panel, _| section_entries(panel));
    assert_eq!(after, before, "提交信息中的空格不应切换暂存状态");
}

#[gpui::test]
fn commit_button_commits_without_panel_focus(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 回归：焦点不在版本控制面板时，点击"提交"按钮也应生效。
    // dispatch_action 从当前焦点沿焦点链派发，面板 handler 收不到动作，按钮必须直接调用面板方法而不是依赖焦点链。
    let (root, _temp) = test_repo();
    run_in(&root, &["git", "add", "tracked.txt"]);
    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked(); // 首次扫描完成（tracked.txt 已暂存）。
    cx.run_until_parked();

    let panel_focused = cx.update(|window, cx| panel.read(cx).focus.contains_focused(window, cx));
    assert!(!panel_focused, "前置条件：面板不应持有焦点");

    cx.update(|_, cx| {
        panel.update(cx, |panel, cx| {
            panel
                .test_commit_editor()
                .update(cx, |editor, cx| editor.set_text("按钮提交", cx));
        });
    });
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    let bounds = cx
        .debug_bounds("version-control-commit-button")
        .expect("提交按钮应可定位");
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked(); // commit job 完成
    cx.run_until_parked(); // 重扫落地 → Head/Statuses 事件

    cx.update(|_, cx| {
        assert_eq!(
            panel.read(cx).test_last_commit_message(cx).as_deref(),
            Some("按钮提交"),
            "焦点不在面板时点击提交按钮也应提交"
        );
        let text = panel.read(cx).test_commit_editor().read(cx).text(cx);
        assert!(text.is_empty(), "提交成功后编辑器应清空，实际：{text:?}");
    });
}

#[gpui::test]
fn commit_flow_clears_editor_and_refreshes_last_commit(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    run_in(&root, &["git", "add", "tracked.txt"]);
    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked(); // 首次扫描完成（tracked.txt 已暂存）。
    cx.run_until_parked();

    // 底部提交区显示初始提交的 subject。
    let initial = cx.read_entity(&panel, |panel, cx| panel.test_last_commit_message(cx));
    assert_eq!(
        initial.as_deref(),
        Some("initial"),
        "应显示初始提交 subject"
    );

    // 写提交消息并提交（等价于 cmd-enter / 提交按钮的 handler 行为）。
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel
                .test_commit_editor()
                .update(cx, |editor, cx| editor.set_text("改动提交", cx));
            panel.commit_repository(&panel.test_workdir(), window, cx);
        });
    });
    cx.run_until_parked(); // commit job 完成
    cx.run_until_parked(); // 重扫落地 → Head/Statuses 事件

    // 编辑器清空、上次提交信息更新、工作树干净。
    cx.update(|_, cx| {
        let text = panel.read(cx).test_commit_editor().read(cx).text(cx);
        assert!(text.is_empty(), "提交成功后编辑器应清空，实际：{text:?}");
        assert_eq!(
            panel.read(cx).test_last_commit_message(cx).as_deref(),
            Some("改动提交"),
            "上次提交信息应刷新为新提交 subject"
        );
        let statuses = panel
            .read(cx)
            .project
            .read(cx)
            .git_store()
            .read(cx)
            .repositories()
            .next()
            .and_then(|(_, status)| status.ready())
            .map(|snapshot| snapshot.statuses_by_path.len());
        assert_eq!(statuses, Some(0), "已暂存改动应随提交清空");
    });
}

#[gpui::test]
fn commit_shortcut_submits_staged_changes_from_editor(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    run_in(&root, &["git", "add", "tracked.txt"]);
    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) = cx.add_window_view(move |window, cx| {
        init(cx).expect("应注册内置快捷键");
        VersionControlPanel::new(project, window, cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();

    let editor_focus = cx.update(|_, cx| {
        panel.update(cx, |panel, cx| {
            panel
                .test_commit_editor()
                .update(cx, |editor, cx| editor.set_text("快捷键提交", cx));
            panel.test_commit_editor().read(cx).focus_handle()
        })
    });
    cx.update(|window, cx| window.focus(&editor_focus, cx));

    #[cfg(target_os = "macos")]
    cx.simulate_keystrokes("cmd-enter");
    #[cfg(not(target_os = "macos"))]
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    cx.run_until_parked();

    cx.update(|_, cx| {
        assert_eq!(
            panel.read(cx).test_last_commit_message(cx).as_deref(),
            Some("快捷键提交"),
            "提交信息框聚焦时，提交快捷键应提交当前暂存"
        );
    });
}

#[gpui::test]
fn commit_without_staged_changes_is_ignored(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    fs::write(root.join("untracked.txt"), "新文件\n").expect("应创建未跟踪文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel
                .test_commit_editor()
                .update(cx, |editor, cx| editor.set_text("改动提交", cx));
            panel.commit_repository(&panel.test_workdir(), window, cx);
        });
    });
    cx.run_until_parked();
    cx.run_until_parked();

    cx.update(|_, cx| {
        let panel = panel.read(cx);
        assert!(
            panel
                .commit_states
                .values()
                .all(|state| state.pending_message.is_none()),
            "无已暂存改动时不应发起提交"
        );
        assert_eq!(
            panel.test_commit_editor().read(cx).text(cx),
            "改动提交",
            "未发起提交时应保留提交信息"
        );
        assert_eq!(
            panel.test_last_commit_message(cx).as_deref(),
            Some("initial"),
            "无已暂存改动时 HEAD 不应变化"
        );
        let store = panel.project.read(cx).git_store();
        let store = store.read(cx);
        let snapshot = store
            .repositories()
            .next()
            .and_then(|(_, status)| status.ready())
            .expect("应存在仓库快照");
        assert!(
            snapshot
                .statuses_by_path
                .get(&relative("tracked.txt"))
                .is_some_and(|entry| entry.status.has_unstaged()),
            "已跟踪改动应保持未暂存"
        );
        assert!(
            snapshot
                .statuses_by_path
                .get(&relative("untracked.txt"))
                .is_some_and(|entry| matches!(entry.status, zcv_git::FileStatus::Untracked)),
            "未跟踪文件应保持未暂存"
        );
    });
}

#[gpui::test]
fn uncommit_restores_previous_message_into_editor(cx: &mut TestAppContext) {
    init_test_context(cx);
    let (root, _temp) = test_repo();
    // 第二次提交：多行消息（subject + 空行 + body），随后制造未暂存改动。
    fs::write(root.join("tracked.txt"), "第二次内容\n").expect("应修改文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(
        &root,
        &["git", "commit", "-q", "-m", "第二次提交", "-m", "详细说明"],
    );
    fs::write(root.join("tracked.txt"), "第三次内容\n").expect("应再次修改文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    // 触发 uncommit（等价于"撤销"按钮的 handler 行为）。
    cx.update(|_, cx| {
        panel.update(cx, |panel, cx| {
            panel.uncommit(cx);
        });
    });
    cx.run_until_parked(); // uncommit job 完成
    cx.run_until_parked(); // 重扫落地 → Head 事件

    // 被撤销提交的完整消息（含 body）填回编辑器；上次提交信息回到 initial。
    cx.update(|_, cx| {
        let text = panel.read(cx).test_commit_editor().read(cx).text(cx);
        assert_eq!(
            text, "第二次提交\n\n详细说明",
            "uncommit 后应把被撤销提交的完整消息填回编辑器"
        );
        assert_eq!(
            panel.read(cx).test_last_commit_message(cx).as_deref(),
            Some("initial"),
            "上次提交信息应回到被撤销提交之前的提交"
        );
    });
}

#[gpui::test]
fn uncommit_button_restores_message_without_panel_focus(cx: &mut TestAppContext) {
    init_test_context(cx);
    // 回归：焦点不在版本控制面板时，点击"撤销"按钮也应生效（与 commit 按钮同理：不依赖焦点链派发）。
    let (root, _temp) = test_repo();
    fs::write(root.join("tracked.txt"), "第二次内容\n").expect("应修改文件");
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(
        &root,
        &["git", "commit", "-q", "-m", "第二次提交", "-m", "详细说明"],
    );
    fs::write(root.join("tracked.txt"), "第三次内容\n").expect("应再次修改文件");

    let project_root = root.clone();
    let project = test_project(project_root.clone(), cx);
    let (panel, cx) =
        cx.add_window_view(move |window, cx| VersionControlPanel::new(project, window, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    let panel_focused = cx.update(|window, cx| panel.read(cx).focus.contains_focused(window, cx));
    assert!(!panel_focused, "前置条件：面板不应持有焦点");

    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    let bounds = cx
        .debug_bounds("version-control-uncommit-button")
        .expect("撤销按钮应可定位");
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked(); // uncommit job 完成
    cx.run_until_parked(); // 重扫落地 → Head 事件

    cx.update(|_, cx| {
        let text = panel.read(cx).test_commit_editor().read(cx).text(cx);
        assert_eq!(
            text, "第二次提交\n\n详细说明",
            "焦点不在面板时点击撤销按钮也应撤销提交并填回消息"
        );
        assert_eq!(
            panel.read(cx).test_last_commit_message(cx).as_deref(),
            Some("initial"),
            "撤销后上次提交信息应回到 initial"
        );
    });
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
            window.set_rem_size(gpui::px(size));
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
        assert!((editor - line * COMMIT_LINES).abs() < gpui::px(1.));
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
    let _ = cx.refresh();
    cx.update(|_, _| {});

    let (tree_focus, editor_focus) = cx.read_entity(&panel, |panel, cx| {
        (
            panel.changes_tree_focus.clone(),
            panel.test_commit_editor().read(cx).focus_handle(),
        )
    });
    let footer = cx
        .debug_bounds("version-control-commit-footer")
        .expect("提交信息区底部栏应完成布局");
    let blank_point = gpui::point(footer.left() + gpui::px(12.0), footer.center().y);

    // 场景 1：焦点在提交信息编辑器时，点击下方空白保持在编辑器，不跳回变更树。
    cx.update(|window, cx| window.focus(&editor_focus, cx));
    cx.simulate_click(blank_point, Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, _| {
        assert!(
            editor_focus.is_focused(window),
            "点击提交区空白应保持聚焦编辑器"
        );
        assert!(
            !tree_focus.is_focused(window),
            "点击提交区空白不应把焦点切到变更树"
        );
    });

    // 场景 2：焦点在变更树时，点击提交区下方空白应直接聚焦提交信息编辑器。
    cx.update(|window, cx| window.focus(&tree_focus, cx));
    cx.simulate_click(blank_point, Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, _| {
        assert!(
            editor_focus.is_focused(window),
            "从变更树点击提交区空白应聚焦编辑器"
        );
        assert!(!tree_focus.is_focused(window), "变更树应失焦");
    });
}
