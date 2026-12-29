use std::{collections::HashSet, fs, path::Path};

use gpui::{
    AppContext, ClipboardEntry, ClipboardItem, Entity, ExternalPaths, KeyBinding, TestAppContext,
    VisualTestContext,
};

use zcv_actions::{Cancel, project_tree};
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::ConfirmAnswer;

use super::{
    super::{
        ProjectTreePanel,
        transfer::{TransferMode, TransferOrigin, TreeClipboard},
    },
    support::*,
};

fn open_tree(
    project: Entity<zcv_project::Project>,
    cx: &mut TestAppContext,
) -> (Entity<ProjectTreePanel>, &mut VisualTestContext) {
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    (tree, vcx)
}

fn select_multi(tree: &Entity<ProjectTreePanel>, paths: &[&Path], cx: &mut VisualTestContext) {
    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.select(abs(paths[0]));
        for path in paths {
            state.toggle_selection(&abs(path));
        }
    });
}

fn copy_and_paste(
    tree: &Entity<ProjectTreePanel>,
    sources: &[&Path],
    target: &Path,
    cx: &mut VisualTestContext,
) {
    if sources.len() == 1 {
        tree.update(cx, |t, _| t.state.borrow_mut().select(abs(sources[0])));
    } else {
        select_multi(tree, sources, cx);
    }
    tree.update_in(cx, |tree, window, cx| {
        tree.handle_tree_copy(&project_tree::Copy, window, cx);
        tree.state.borrow_mut().select(abs(target));
        tree.handle_tree_paste(&project_tree::Paste, window, cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn copy_cut_paste_and_progress_behaviors(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 多选复制粘贴到目录：写入系统剪贴板、保留源文件、回到单选并清零进度
    let (_t, project, _root, file_a, file_b, target) = paste_project(cx);
    let (tree, vcx) = open_tree(project, cx);
    select_multi(&tree, &[&file_a, &file_b], vcx);
    tree.update_in(vcx, |tree, window, cx| {
        tree.handle_tree_copy(&project_tree::Copy, window, cx);
        let clip = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("复制项目条目应写入系统剪贴板");
        assert!(clip.contains(&file_a.to_string_lossy().to_string()));
        assert!(clip.contains(&file_b.to_string_lossy().to_string()));
        tree.state.borrow_mut().select(abs(&target));
        tree.handle_tree_paste(&project_tree::Paste, window, cx);
    });
    vcx.run_until_parked();
    assert_eq!(fs::read_to_string(target.join("a.txt")).unwrap(), "a");
    assert_eq!(fs::read_to_string(target.join("b.txt")).unwrap(), "b");
    assert!(file_a.is_file() && file_b.is_file());
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.join("a.txt").as_path())
        );
        assert!(t.state.borrow().selected_set().is_empty());
        assert!(t.active_transfer.is_none());
    });

    // 2. 复制进度中间态与完成后清零
    let (_t, project, _root, file_a, file_b, target) = paste_project(cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    cx.run_until_parked();
    tree.update(cx, |t, cx| {
        t.state.borrow_mut().expand(abs(&target));
        t.execute_copy(
            TransferMode::Copy,
            TransferOrigin::Paste,
            vec![
                (abs(&file_a), abs(target.join("a.txt"))),
                (abs(&file_b), abs(target.join("b.txt"))),
            ],
            &HashSet::new(),
            cx,
        );
    });
    cx.read_entity(&tree, |t, _| assert_eq!(t.active_transfer, Some((0, 2))));
    cx.run_until_parked();
    cx.read_entity(&tree, |t, _| {
        assert!(t.active_transfer.is_none());
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.join("a.txt").as_path())
        );
    });
    assert!(target.join("a.txt").is_file() && target.join("b.txt").is_file());

    // 3. 传输进行中忽略粘贴，结束后恢复
    let (_t, project, _root, file_a, _b, target) = paste_project(cx);
    let (tree, vcx) = open_tree(project, cx);
    tree.update(vcx, |t, _| {
        t.active_transfer = Some((0, 3));
        t.clipboard = Some(TreeClipboard::Copied(vec![abs(&file_a)]));
        t.state.borrow_mut().select(abs(&target));
    });
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_paste(&project_tree::Paste, w, cx)
    });
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(t.active_transfer, Some((0, 3)));
        assert!(t.conflict.is_none());
    });
    assert!(!target.join("a.txt").exists());
    tree.update(vcx, |t, _| t.active_transfer = None);
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_paste(&project_tree::Paste, w, cx)
    });
    vcx.run_until_parked();
    assert!(target.join("a.txt").is_file());

    // 4. 递归复制含中文名的嵌套目录
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let src_dir = root.join("源码");
    let backup = root.join("备份");
    fs::create_dir_all(src_dir.join("嵌套")).unwrap();
    fs::write(src_dir.join("嵌套").join("中文文件.txt"), "内容").unwrap();
    fs::create_dir(&backup).unwrap();
    let project = test_project(root, cx);
    let (tree, vcx) = open_tree(project, cx);
    copy_and_paste(&tree, &[&src_dir], &backup, vcx);
    assert_eq!(
        fs::read_to_string(backup.join("源码").join("嵌套").join("中文文件.txt")).unwrap(),
        "内容"
    );
    assert!(src_dir.join("嵌套").join("中文文件.txt").is_file());

    // 5. 剪切粘贴移动文件并降级剪贴板为 Copied
    let (_t, project, _root, file_a, _b, target) = paste_project(cx);
    let (tree, vcx) = open_tree(project, cx);
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&file_a));
        t.handle_tree_cut(&project_tree::Cut, w, cx);
        t.state.borrow_mut().select(abs(&target));
        t.handle_tree_paste(&project_tree::Paste, w, cx);
    });
    vcx.run_until_parked();
    assert!(!file_a.exists() && fs::read_to_string(target.join("a.txt")).unwrap() == "a");
    vcx.read_entity(&tree, |t, _| {
        assert!(matches!(t.clipboard, Some(TreeClipboard::Copied(_))));
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.join("a.txt").as_path())
        );
    });

    // 6. 粘贴到文件行时落到其父目录
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let anchor = root.join("a.txt");
    let source = root.join("src").join("x.txt");
    fs::write(&anchor, "anchor").unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(&source, "x").unwrap();
    let project = test_project(root.clone(), cx);
    let (tree, vcx) = open_tree(project, cx);
    copy_and_paste(&tree, &[&source], &anchor, vcx);
    assert!(root.join("x.txt").is_file() && source.is_file());

    // 7. 空剪贴板粘贴为无操作
    let (_t, project, _root, _a, _b, target) = paste_project(cx);
    let (tree, vcx) = open_tree(project, cx);
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&target));
        t.handle_tree_paste(&project_tree::Paste, w, cx);
    });
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| {
        assert!(t.clipboard.is_none() && t.conflict.is_none() && t.active_transfer.is_none());
    });
    assert!(!target.join("a.txt").exists());

    // 8. 剪切保留选中集作为淡显数据源，复制切换为 Copied
    let (_t, project, _root, file_a, file_b, _target) = paste_project(cx);
    let (tree, vcx) = open_tree(project, cx);
    select_multi(&tree, &[&file_a, &file_b], vcx);
    tree.update_in(vcx, |t, w, cx| t.handle_tree_cut(&project_tree::Cut, w, cx));
    vcx.read_entity(&tree, |t, _| {
        match &t.clipboard {
            Some(TreeClipboard::Cut(paths)) => {
                assert_eq!(paths, &vec![abs(&file_a), abs(&file_b)]);
            }
            other => panic!("cut 后剪贴板应为 Cut，实际 {other:?}"),
        }
        assert_eq!(t.state.borrow().selected_set().len(), 2);
    });
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_copy(&project_tree::Copy, w, cx)
    });
    vcx.read_entity(&tree, |t, _| {
        assert!(matches!(t.clipboard, Some(TreeClipboard::Copied(_))));
    });
}

#[gpui::test]
fn paste_conflict_resolution_and_external_paste(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 全冲突逐项确认覆盖
    let (_t, project, _root, file_a, file_b, target) = paste_project(cx);
    fs::write(target.join("a.txt"), "旧 a").unwrap();
    fs::write(target.join("b.txt"), "旧 b").unwrap();
    let (tree, vcx) = open_tree(project, cx);
    copy_and_paste(&tree, &[&file_a, &file_b], &target, vcx);
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(t.conflict.as_ref().expect("应进入冲突会话").len(), 2);
    });
    assert_eq!(fs::read_to_string(target.join("a.txt")).unwrap(), "旧 a");
    tree.update(vcx, |t, cx| t.resolve_conflict(ConfirmAnswer::Confirm, cx));
    vcx.read_entity(&tree, |t, _| assert!(t.conflict.is_some()));
    tree.update(vcx, |t, cx| t.resolve_conflict(ConfirmAnswer::Confirm, cx));
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.conflict.is_none()));
    assert_eq!(fs::read_to_string(target.join("a.txt")).unwrap(), "a");
    assert_eq!(fs::read_to_string(target.join("b.txt")).unwrap(), "b");
    assert!(file_a.is_file() && file_b.is_file());

    // 2. 部分冲突：决策完成前暂缓非冲突项，确认后一并执行
    let (_t, project, _root, file_a, file_b, target) = paste_project(cx);
    fs::write(target.join("b.txt"), "旧 b").unwrap();
    let (tree, vcx) = open_tree(project, cx);
    copy_and_paste(&tree, &[&file_a, &file_b], &target, vcx);
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(t.conflict.as_ref().expect("应进入冲突会话").len(), 1);
    });
    assert!(!target.join("a.txt").exists());
    tree.update(vcx, |t, cx| t.resolve_conflict(ConfirmAnswer::Confirm, cx));
    vcx.run_until_parked();
    assert!(target.join("a.txt").is_file());
    assert_eq!(fs::read_to_string(target.join("b.txt")).unwrap(), "b");

    // 3. 跳过：保留源与目标
    let (_t, project, _root, file_a, _b, target) = paste_project(cx);
    fs::write(target.join("a.txt"), "旧 a").unwrap();
    let (tree, vcx) = open_tree(project, cx);
    copy_and_paste(&tree, &[&file_a], &target, vcx);
    assert!(vcx.read_entity(&tree, |t, _| t.conflict.is_some()));
    tree.update(vcx, |t, cx| t.resolve_conflict(ConfirmAnswer::Skip, cx));
    vcx.run_until_parked();
    assert!(vcx.read_entity(&tree, |t, _| t.conflict.is_none()));
    assert_eq!(fs::read_to_string(target.join("a.txt")).unwrap(), "旧 a");
    assert_eq!(fs::read_to_string(&file_a).unwrap(), "a");

    // 4. 取消：整体中止，非冲突项也不执行
    let (_t, project, _root, file_a, file_b, target) = paste_project(cx);
    fs::write(target.join("b.txt"), "旧 b").unwrap();
    let (tree, vcx) = open_tree(project, cx);
    copy_and_paste(&tree, &[&file_a, &file_b], &target, vcx);
    assert!(vcx.read_entity(&tree, |t, _| t.conflict.is_some()));
    tree.update(vcx, |t, cx| t.resolve_conflict(ConfirmAnswer::Cancel, cx));
    vcx.run_until_parked();
    assert!(vcx.read_entity(&tree, |t, _| t.conflict.is_none()));
    assert!(!target.join("a.txt").exists());
    assert_eq!(fs::read_to_string(target.join("b.txt")).unwrap(), "旧 b");
    assert!(file_a.is_file() && file_b.is_file());

    // 5. 外部路径粘贴冲突复用同一确认会话（放最后避免影响内部剪贴板用例）
    let (_t, project, _root, _a, _b, target) = paste_project(cx);
    let external = tempfile::tempdir().unwrap();
    let source = external.path().join("a.txt");
    fs::write(&source, "新内容").unwrap();
    fs::write(target.join("a.txt"), "旧内容").unwrap();
    let (tree, vcx) = open_tree(project, cx);
    tree.update(vcx, |t, _| t.state.borrow_mut().select(abs(&target)));
    vcx.write_to_clipboard(ClipboardItem {
        entries: vec![ClipboardEntry::ExternalPaths(ExternalPaths(
            [source.clone()].into_iter().collect(),
        ))],
    });
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_paste(&project_tree::Paste, w, cx)
    });
    vcx.read_entity(&tree, |t, _| {
        assert!(matches!(
            t.conflict.as_ref().map(|s| s.mode),
            Some(TransferMode::CopyExternal)
        ));
    });
    assert_eq!(fs::read_to_string(target.join("a.txt")).unwrap(), "旧内容");
    tree.update(vcx, |t, cx| t.resolve_conflict(ConfirmAnswer::Confirm, cx));
    vcx.run_until_parked();
    assert_eq!(fs::read_to_string(target.join("a.txt")).unwrap(), "新内容");
    assert!(source.exists());
}

#[gpui::test]
fn escape_handles_conflict_priority_and_clipboard_clearing(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_t, project, _root, file_a, _b, target) = paste_project(cx);
    fs::write(target.join("a.txt"), "旧 a").unwrap();

    // 与 keymap 一致：not_editing 先注册、conflict 后注册，冲突态下 CancelConflict 优先。
    let (tree, vcx) = cx.add_window_view(|_, cx| {
        cx.bind_keys([
            KeyBinding::new("escape", Cancel, Some("ProjectTree && not_editing")),
            KeyBinding::new(
                "escape",
                project_tree::CancelConflict,
                Some("ProjectTree && conflict"),
            ),
        ]);
        test_tree(project, cx)
    });
    vcx.run_until_parked();
    focus_tree(&tree, vcx);

    // 1. 冲突态下 escape：取消冲突、目标不变且保留剪贴板
    copy_and_paste(&tree, &[&file_a], &target, vcx);
    assert!(vcx.read_entity(&tree, |t, _| t.conflict.is_some()));
    vcx.simulate_keystrokes("escape");
    vcx.read_entity(&tree, |t, _| {
        assert!(t.conflict.is_none());
        assert!(matches!(t.clipboard, Some(TreeClipboard::Copied(_))));
    });
    assert_eq!(fs::read_to_string(target.join("a.txt")).unwrap(), "旧 a");

    // 2. 非冲突态下 escape 清空 Copied 剪贴板
    vcx.simulate_keystrokes("escape");
    vcx.read_entity(&tree, |t, _| assert!(t.clipboard.is_none()));

    // 3. 非冲突态下 escape 清空 Cut 剪贴板（淡显数据源随空）
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&file_a));
        t.handle_tree_cut(&project_tree::Cut, w, cx);
    });
    vcx.read_entity(&tree, |t, _| {
        assert!(matches!(t.clipboard, Some(TreeClipboard::Cut(_))));
    });
    vcx.simulate_keystrokes("escape");
    vcx.read_entity(&tree, |t, _| assert!(t.clipboard.is_none()));

    // 4. 无剪贴板时 escape 无副作用，选中不变
    vcx.simulate_keystrokes("escape");
    vcx.read_entity(&tree, |t, _| {
        assert!(t.clipboard.is_none() && t.conflict.is_none());
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file_a.as_path())
        );
    });
}
