use std::{collections::HashSet, fs};

use gpui::{AppContext, ClipboardEntry, ClipboardItem, ExternalPaths, KeyBinding, TestAppContext};

use zcv_actions::{Cancel, project_tree};
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::ConfirmAnswer;

use super::{
    super::transfer::{TransferMode, TransferOrigin, TreeClipboard},
    support::*,
};

#[gpui::test]
fn external_paste_conflict_uses_existing_confirmation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, target) = paste_project(cx);
    let external = tempfile::tempdir().expect("应创建外部目录");
    let source = external.path().join("a.txt");
    fs::write(&source, "新内容").expect("应创建外部文件");
    fs::write(target.join("a.txt"), "旧内容").expect("应创建目标文件");
    let selected = target.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let tree = test_tree(project, cx);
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
        tree.handle_tree_paste(&project_tree::Paste, window, cx);
    });

    cx.read_entity(&tree, |tree, _| {
        assert!(matches!(
            tree.conflict.as_ref().map(|session| session.mode),
            Some(TransferMode::CopyExternal)
        ));
    });
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取目标文件"),
        "旧内容",
        "确认前不应覆盖"
    );

    tree.update(cx, |tree, cx| {
        tree.resolve_conflict(ConfirmAnswer::Confirm, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取覆盖后的文件"),
        "新内容"
    );
    assert!(source.exists(), "覆盖后外部源文件应保留");
}

#[gpui::test]
fn copy_paste_duplicates_files_into_selected_directory(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, target) = paste_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 多选 a.txt 与 b.txt 后复制，选中目标目录粘贴。
    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.select(abs(file_a.clone()));
        state.toggle_selection(&abs(file_a.clone()));
        state.toggle_selection(&abs(file_b.clone()));
    });
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            let system_clipboard = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("复制项目条目应写入系统剪贴板");
            assert!(system_clipboard.contains(&file_a.to_string_lossy().to_string()));
            assert!(system_clipboard.contains(&file_b.to_string_lossy().to_string()));
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();

    // Copy 语义：目标出现副本、源文件仍在。
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取复制出的文件"),
        "a"
    );
    assert_eq!(
        fs::read_to_string(target.join("b.txt")).expect("应读取复制出的文件"),
        "b"
    );
    assert!(file_a.is_file(), "复制不删除源文件");
    assert!(file_b.is_file(), "复制不删除源文件");
    // 完成后回到单选态：选中首个成功目标、进度清零。
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.join("a.txt").as_path()),
            "粘贴完成后应选中首个成功目标"
        );
        assert!(
            tree.state.borrow().selected_set().is_empty(),
            "粘贴完成后应回到单选态"
        );
        assert!(tree.active_transfer.is_none(), "复制完成后进度应清零");
    });
}

#[gpui::test]
fn copy_paste_reports_progress_middle_state_and_clears_on_completion(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, target) = paste_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 直接驱动两项复制（粘贴的 Copy 执行入口）：派发后后台任务尚未被驱动，
    // 此刻读取可稳定卡住复制进行中的 Some((n, total)) 中间态。
    tree.update(cx, |tree, cx| {
        // 粘贴入口负责展开目标；直接驱动执行入口时先建立相同的可见状态。
        tree.state.borrow_mut().expand(abs(target.clone()));
        tree.execute_copy(
            TransferMode::Copy,
            TransferOrigin::Paste,
            vec![
                (abs(file_a.clone()), abs(target.join("a.txt"))),
                (abs(file_b.clone()), abs(target.join("b.txt"))),
            ],
            &HashSet::new(),
            cx,
        );
    });

    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.active_transfer,
            Some((0, 2)),
            "复制进行中应报告 (已完成, 总数) 中间态"
        );
    });

    cx.run_until_parked();
    // 进度值单调递增至总数后清零；两项副本落地。
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.active_transfer.is_none(), "复制完成后进度应清零");
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.join("a.txt").as_path()),
            "完成后应选中首个成功目标"
        );
    });
    assert!(target.join("a.txt").is_file(), "第一项应复制完成");
    assert!(target.join("b.txt").is_file(), "第二项应复制完成");
}

#[gpui::test]
fn paste_during_active_copy_is_ignored(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 模拟进行中的异步传输：进度 0/3 与剪贴板单项不同，便于观察进度是否被新传输重置。
    tree.update(cx, |tree, _| {
        tree.active_transfer = Some((0, 3));
        tree.clipboard = Some(TreeClipboard::Copied(vec![abs(file_a.clone())]));
        tree.state.borrow_mut().select(abs(target.clone()));
    });
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });

    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.active_transfer,
            Some((0, 3)),
            "进行中粘贴应被忽略，进度不被重置"
        );
        assert!(tree.conflict.is_none(), "进行中粘贴不应进入冲突会话");
    });
    assert!(!target.join("a.txt").exists(), "进行中粘贴不应产生副本");

    // 传输结束后粘贴恢复正常语义。
    tree.update(cx, |tree, _| tree.active_transfer = None);
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();
    assert!(target.join("a.txt").is_file(), "传输结束后粘贴应正常执行");
}

#[gpui::test]
fn copy_paste_recurses_into_directories_with_chinese_names(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = directory.path().to_path_buf();
    let source_dir = root.join("源码");
    fs::create_dir_all(source_dir.join("嵌套")).expect("应创建嵌套目录");
    fs::write(source_dir.join("嵌套").join("中文文件.txt"), "内容").expect("应创建测试文件");
    let target = root.join("备份");
    fs::create_dir(&target).expect("应创建目标目录");
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(source_dir.clone()));
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();

    assert_eq!(
        fs::read_to_string(target.join("源码").join("嵌套").join("中文文件.txt"))
            .expect("应递归复制出嵌套中文文件"),
        "内容"
    );
    assert!(
        source_dir.join("嵌套").join("中文文件.txt").is_file(),
        "复制不删除源目录"
    );
}

#[gpui::test]
fn cut_paste_moves_file_and_degrades_clipboard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(file_a.clone()));
            tree.handle_tree_cut(&project_tree::Cut, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();

    // Move 语义：原路径消失、新路径存在。
    assert!(!file_a.exists(), "剪切粘贴后原路径应消失");
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取移动后的文件"),
        "a"
    );
    cx.read_entity(&tree, |tree, _| {
        // 首次粘贴后剪切降级为复制。
        assert!(
            matches!(tree.clipboard, Some(TreeClipboard::Copied(_))),
            "剪切首次粘贴后应降级为复制"
        );
        // 游标收拢到成功目标（selected 未指向成功项时选中首个目标）。
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.join("a.txt").as_path())
        );
    });
}

#[gpui::test]
fn paste_into_file_row_targets_parent_directory(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = directory.path().to_path_buf();
    let anchor = root.join("a.txt");
    let source = root.join("src").join("x.txt");
    fs::write(&anchor, "anchor").expect("应创建测试文件");
    fs::create_dir_all(root.join("src")).expect("应创建源目录");
    fs::write(&source, "x").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(source.clone()));
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            // 选中文件行 a.txt：粘贴目标应取其父目录（根）。
            tree.state.borrow_mut().select(abs(anchor.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();

    assert!(root.join("x.txt").is_file(), "粘贴到文件行应落到其父目录");
    assert!(source.is_file(), "Copy 语义源不动");
}

#[gpui::test]
fn paste_conflict_confirm_overwrites_target_item_by_item(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, target) = paste_project(cx);
    // 预置两个同名冲突目标。
    fs::write(target.join("a.txt"), "旧 a").expect("应创建冲突目标");
    fs::write(target.join("b.txt"), "旧 b").expect("应创建冲突目标");
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            let mut state = tree.state.borrow_mut();
            state.select(abs(file_a.clone()));
            state.toggle_selection(&abs(file_a.clone()));
            state.toggle_selection(&abs(file_b.clone()));
            drop(state);
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();

    // 两项全冲突：进入会话，决策前不写入。
    cx.read_entity(&tree, |tree, _| {
        let conflict = tree.conflict.as_ref().expect("应进入冲突会话");
        assert_eq!(conflict.len(), 2);
    });
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取目标文件"),
        "旧 a",
        "决策前不应写入"
    );

    // 第一项确认：会话未结束，仍停留在第二项。
    tree.update(cx, |tree, cx| {
        tree.resolve_conflict(ConfirmAnswer::Confirm, cx)
    });
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.conflict.is_some(), "剩余项待决策时会话应保留");
    });

    // 第二项确认：会话出队执行，两项均被覆盖。
    tree.update(cx, |tree, cx| {
        tree.resolve_conflict(ConfirmAnswer::Confirm, cx)
    });
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.conflict.is_none(), "全部决策完成后会话应结束");
    });
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取覆盖后的目标"),
        "a",
        "确认后目标应被覆盖"
    );
    assert_eq!(
        fs::read_to_string(target.join("b.txt")).expect("应读取覆盖后的目标"),
        "b"
    );
    assert!(file_a.is_file() && file_b.is_file(), "Copy 语义源不动");
}

#[gpui::test]
fn conflict_session_defers_clean_items_until_resolved(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, target) = paste_project(cx);
    // 仅 b.txt 与目标同名冲突；a.txt 为非冲突项。
    fs::write(target.join("b.txt"), "旧 b").expect("应创建冲突目标");
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            let mut state = tree.state.borrow_mut();
            state.select(abs(file_a.clone()));
            state.toggle_selection(&abs(file_a.clone()));
            state.toggle_selection(&abs(file_b.clone()));
            drop(state);
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();

    // 会话只含冲突项 b.txt；非冲突项 a.txt 也暂不执行。
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.conflict.as_ref().expect("应进入冲突会话").len(),
            1,
            "会话只装冲突项"
        );
    });
    assert!(!target.join("a.txt").exists(), "决策完成前非冲突项不应执行");

    // 决策完成后非冲突项与冲突项合成完整清单统一执行。
    tree.update(cx, |tree, cx| {
        tree.resolve_conflict(ConfirmAnswer::Confirm, cx)
    });
    cx.run_until_parked();

    assert!(target.join("a.txt").is_file(), "非冲突项应在决策后执行");
    assert_eq!(
        fs::read_to_string(target.join("b.txt")).expect("应读取覆盖后的目标"),
        "b",
        "冲突项应按覆盖决策执行"
    );
}

#[gpui::test]
fn paste_conflict_skip_keeps_both_sides(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    fs::write(target.join("a.txt"), "旧 a").expect("应创建冲突目标");
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(file_a.clone()));
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();
    assert!(cx.read_entity(&tree, |tree, _| tree.conflict.is_some()));

    tree.update(cx, |tree, cx| {
        tree.resolve_conflict(ConfirmAnswer::Skip, cx)
    });
    cx.run_until_parked();

    assert!(cx.read_entity(&tree, |tree, _| tree.conflict.is_none()));
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取目标文件"),
        "旧 a",
        "跳过项目标不应变化"
    );
    assert_eq!(
        fs::read_to_string(&file_a).expect("应读取源文件"),
        "a",
        "跳过项源不应变化"
    );
}

#[gpui::test]
fn paste_conflict_cancel_changes_nothing(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, target) = paste_project(cx);
    fs::write(target.join("b.txt"), "旧 b").expect("应创建冲突目标");
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            let mut state = tree.state.borrow_mut();
            state.select(abs(file_a.clone()));
            state.toggle_selection(&abs(file_a.clone()));
            state.toggle_selection(&abs(file_b.clone()));
            drop(state);
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();
    assert!(cx.read_entity(&tree, |tree, _| tree.conflict.is_some()));

    tree.update(cx, |tree, cx| {
        tree.resolve_conflict(ConfirmAnswer::Cancel, cx)
    });
    cx.run_until_parked();

    // 整体中止：无任何项被执行（含非冲突项）。
    assert!(cx.read_entity(&tree, |tree, _| tree.conflict.is_none()));
    assert!(!target.join("a.txt").exists(), "取消后非冲突项不应执行");
    assert_eq!(
        fs::read_to_string(target.join("b.txt")).expect("应读取目标文件"),
        "旧 b",
        "取消后目标不应变化"
    );
    assert!(file_a.is_file() && file_b.is_file(), "取消后源不应变化");
}

#[gpui::test]
fn paste_without_clipboard_is_noop(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, target) = paste_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
        TestView
    });
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.clipboard.is_none());
        assert!(tree.conflict.is_none());
        assert!(tree.active_transfer.is_none());
    });
    assert!(
        !target.join("a.txt").exists(),
        "空剪贴板粘贴不应产生任何写入"
    );
}

#[gpui::test]
fn escape_keystroke_cancels_conflict_session(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    fs::write(target.join("a.txt"), "旧 a").expect("应创建冲突目标");

    // 面板作为窗口根视图（key_context 才能进入按键分发链），
    // 同时注册 escape 绑定（keymap 的 ProjectTree && conflict 分组）。
    let (tree, cx) = cx.add_window_view(|_window, cx| {
        cx.bind_keys([KeyBinding::new(
            "escape",
            project_tree::CancelConflict,
            Some("ProjectTree && conflict"),
        )]);
        let tree = test_tree(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    // 行模型就绪后制造冲突会话。
    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.read_entity(&tree, |tree, _| tree.conflict.is_some()));

    focus_tree(&tree, cx);
    cx.simulate_keystrokes("escape");

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.conflict.is_none(), "escape 应取消冲突会话");
    });
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取目标文件"),
        "旧 a",
        "escape 取消后目标不应变化"
    );
}

#[gpui::test]
fn cut_marks_clipboard_paths_for_dimming(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, _target) = paste_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.select(abs(file_a.clone()));
        state.toggle_selection(&abs(file_a.clone()));
        state.toggle_selection(&abs(file_b.clone()));
    });
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_cut(&project_tree::Cut, window, cx);
        });
        TestView
    });

    // 淡显数据源：cut 后剪贴板携带路径且选中集保持（视觉基础）。
    cx.read_entity(&tree, |tree, _| {
        match &tree.clipboard {
            Some(TreeClipboard::Cut(paths)) => {
                assert_eq!(paths, &vec![abs(file_a.clone()), abs(file_b.clone())]);
            }
            other => panic!("cut 后剪贴板应为 Cut，实际 {other:?}"),
        }
        assert_eq!(
            tree.state.borrow().selected_set().len(),
            2,
            "cut 应保持选中集作淡显视觉基础"
        );
    });

    // copy 则为 Copied（无淡显）。
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_copy(&project_tree::Copy, window, cx)
        });
        TestView
    });
    cx.read_entity(&tree, |tree, _| {
        assert!(matches!(tree.clipboard, Some(TreeClipboard::Copied(_))));
    });
}

#[gpui::test]
fn escape_clears_cut_clipboard_and_dimming(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, _target) = paste_project(cx);
    // 面板作为窗口根视图（key_context 才能进入按键分发链），
    // 注册 escape 清空绑定（keymap 的 ProjectTree && not_editing 分组）。
    let (tree, cx) = cx.add_window_view(|_window, cx| {
        cx.bind_keys([KeyBinding::new(
            "escape",
            Cancel,
            Some("ProjectTree && not_editing"),
        )]);
        let tree = test_tree(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_cut(&project_tree::Cut, window, cx)
        });
    });
    cx.read_entity(&tree, |tree, _| {
        assert!(matches!(tree.clipboard, Some(TreeClipboard::Cut(_))));
    });

    focus_tree(&tree, cx);
    cx.simulate_keystrokes("escape");

    // 剪贴板置空：淡显数据源（渲染时从 clipboard 派生的 Cut 路径集）随之为空，行不再淡显。
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.clipboard.is_none(), "escape 应清空剪贴板");
    });
}

#[gpui::test]
fn escape_clears_copied_clipboard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, _target) = paste_project(cx);
    let (tree, cx) = cx.add_window_view(|_window, cx| {
        cx.bind_keys([KeyBinding::new(
            "escape",
            Cancel,
            Some("ProjectTree && not_editing"),
        )]);
        let tree = test_tree(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_copy(&project_tree::Copy, window, cx)
        });
    });
    cx.read_entity(&tree, |tree, _| {
        assert!(matches!(tree.clipboard, Some(TreeClipboard::Copied(_))));
    });

    focus_tree(&tree, cx);
    cx.simulate_keystrokes("escape");

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.clipboard.is_none(), "escape 应清空剪贴板");
    });
}

#[gpui::test]
fn escape_without_clipboard_is_noop(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, _target) = paste_project(cx);
    let (tree, cx) = cx.add_window_view(|_window, cx| {
        cx.bind_keys([KeyBinding::new(
            "escape",
            Cancel,
            Some("ProjectTree && not_editing"),
        )]);
        let tree = test_tree(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    focus_tree(&tree, cx);
    cx.simulate_keystrokes("escape");

    // 无剪贴板时按 escape：无副作用（无冲突会话、选中不变）。
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.clipboard.is_none());
        assert!(tree.conflict.is_none());
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file_a.as_path())
        );
    });
}

#[gpui::test]
fn escape_during_conflict_cancels_conflict_and_keeps_clipboard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    fs::write(target.join("a.txt"), "旧 a").expect("应创建冲突目标");

    // 与 keymap 一致的分组与顺序：not_editing 先注册、conflict 后注册，
    // 同深度命中时后注册者优先——冲突态下 escape 仍取消冲突而非清空剪贴板。
    let (tree, cx) = cx.add_window_view(|_window, cx| {
        cx.bind_keys([
            KeyBinding::new("escape", Cancel, Some("ProjectTree && not_editing")),
            KeyBinding::new(
                "escape",
                project_tree::CancelConflict,
                Some("ProjectTree && conflict"),
            ),
        ]);
        let tree = test_tree(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    // 行模型就绪后制造冲突会话。
    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_copy(&project_tree::Copy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&project_tree::Paste, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.read_entity(&tree, |tree, _| tree.conflict.is_some()));

    focus_tree(&tree, cx);
    cx.simulate_keystrokes("escape");

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.conflict.is_none(), "escape 应取消冲突会话");
        assert!(
            matches!(tree.clipboard, Some(TreeClipboard::Copied(_))),
            "冲突取消不应清空剪贴板"
        );
    });
}
