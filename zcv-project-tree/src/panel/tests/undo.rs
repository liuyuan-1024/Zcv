use std::fs;

use gpui::TestAppContext;
use zcv_actions::{Redo, Undo, project_tree};
use zcv_settings::{SettingsStore, UserSettings};

use super::support::*;

/// 重命名后撤销恢复原名，重做再次应用新名。
#[gpui::test]
fn undo_and_redo_rename_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, file_a, _file_b, _target) = paste_project(cx);
    let renamed = root.join("renamed.txt");
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree.handle_tree_rename(&project_tree::Rename, window, cx);
        tree.entry_name_editor.update(cx, |editor, cx| {
            editor.set_text("renamed.txt", cx);
        });
        tree.handle_tree_confirm_edit(&project_tree::ConfirmEdit, window, cx);
    });
    cx.run_until_parked();
    assert!(!file_a.exists());
    assert!(renamed.is_file());

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert!(file_a.is_file(), "撤销重命名应恢复原文件名");
    assert!(!renamed.exists());

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_redo(&Redo, window, cx);
    });
    cx.run_until_parked();
    assert!(!file_a.exists());
    assert!(renamed.is_file(), "重做重命名应再次改为新文件名");
}

/// 跨目录移动后撤销移回原目录，重做再次移到目标目录。
#[gpui::test]
fn undo_and_redo_move_across_directories(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    let moved = target.join("a.txt");
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree.handle_tree_cut(&project_tree::Cut, window, cx);
        tree.state.borrow_mut().select(abs(target.clone()));
        tree.handle_tree_paste(&project_tree::Paste, window, cx);
    });
    cx.run_until_parked();
    assert!(!file_a.exists());
    assert!(moved.is_file());

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert!(file_a.is_file(), "撤销移动应把文件移回原位置");
    assert!(!moved.exists());

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_redo(&Redo, window, cx);
    });
    cx.run_until_parked();
    assert!(!file_a.exists());
    assert!(moved.is_file(), "重做移动应把文件再次移到目标目录");
}

/// 撤销后执行新操作会截断重做分支，后续重做不会恢复被覆盖的旧分支。
#[gpui::test]
fn new_operation_truncates_redo_branch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, file_a, _file_b, _target) = paste_project(cx);
    let branch_old = root.join("old-branch.txt");
    let branch_new = root.join("new-branch.txt");
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree.handle_tree_rename(&project_tree::Rename, window, cx);
        tree.entry_name_editor
            .update(cx, |editor, cx| editor.set_text("old-branch.txt", cx));
        tree.handle_tree_confirm_edit(&project_tree::ConfirmEdit, window, cx);
    });
    cx.run_until_parked();

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert!(file_a.is_file());

    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree.handle_tree_rename(&project_tree::Rename, window, cx);
        tree.entry_name_editor
            .update(cx, |editor, cx| editor.set_text("new-branch.txt", cx));
        tree.handle_tree_confirm_edit(&project_tree::ConfirmEdit, window, cx);
    });
    cx.run_until_parked();
    assert!(branch_new.is_file());

    // 旧重做分支已被截断，Redo 应无效果。
    tree.update_in(cx, |tree, window, cx| {
        tree.handle_redo(&Redo, window, cx);
    });
    cx.run_until_parked();
    assert!(branch_new.is_file());
    assert!(!branch_old.exists());
}

/// 撤销遇到外部已失效条目时丢弃该记录，不卡死历史栈，后续撤销仍可继续回滚更早操作。
#[gpui::test]
fn failed_undo_is_discarded_so_earlier_history_remains_undoable(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, file_a, file_b, target) = paste_project(cx);
    let moved_a = target.join("a.txt");
    let renamed_b = root.join("b2.txt");
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 第 1 步：移动 a.txt -> target/a.txt。
    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree.handle_tree_cut(&project_tree::Cut, window, cx);
        tree.state.borrow_mut().select(abs(target.clone()));
        tree.handle_tree_paste(&project_tree::Paste, window, cx);
    });
    cx.run_until_parked();

    // 第 2 步：重命名 b.txt -> b2.txt，随后外部删除 b2.txt 使第 2 步撤销必然失败。
    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_b.clone()));
        tree.handle_tree_rename(&project_tree::Rename, window, cx);
        tree.entry_name_editor
            .update(cx, |editor, cx| editor.set_text("b2.txt", cx));
        tree.handle_tree_confirm_edit(&project_tree::ConfirmEdit, window, cx);
    });
    cx.run_until_parked();
    fs::remove_file(&renamed_b).expect("应模拟外部删除重命名后的文件");

    // 首次撤销针对已失效的第 2 步，失败并丢弃；再次撤销应顺利回滚第 1 步。
    tree.update_in(cx, |tree, window, cx| {
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert!(moved_a.is_file(), "第 1 步尚未被撤销");

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert!(file_a.is_file(), "丢弃失效记录后应继续撤销第 1 步移动");
    assert!(!moved_a.exists());
}

/// 行内名称编辑态中派发面板 Undo 不应误撤销先前的磁盘文件操作。
#[gpui::test]
fn undo_ignored_while_editing_name(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, file_a, _file_b, _target) = paste_project(cx);
    let renamed = root.join("renamed.txt");
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree.handle_tree_rename(&project_tree::Rename, window, cx);
        tree.entry_name_editor
            .update(cx, |editor, cx| editor.set_text("renamed.txt", cx));
        tree.handle_tree_confirm_edit(&project_tree::ConfirmEdit, window, cx);
    });
    cx.run_until_parked();
    assert!(renamed.is_file());

    // 再次进入编辑态，此时面板级 Undo 必须被忽略。
    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(renamed.clone()));
        tree.handle_tree_rename(&project_tree::Rename, window, cx);
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert!(renamed.is_file(), "编辑态中不应撤销先前的文件重命名");
    assert!(!file_a.exists());
}

/// 涉及系统回收站的端到端撤销／重做：多级新建、复制粘贴与删除。
#[gpui::test]
fn undo_and_redo_trash_create_and_copy_via_system_trash(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, file_a, _file_b, target) = paste_project(cx);
    let nested_dir = root.join("nested");
    let created = nested_dir.join("dir").join("new.txt");
    let copied = target.join("a.txt");
    let (tree, cx) = cx.add_window_view(move |_, cx| test_tree(project.clone(), cx));
    cx.run_until_parked();

    // 1. 多级新建：撤销时删文件并清理空祖先目录，重做时恢复目录与文件。
    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(root.clone()));
        tree.handle_tree_new_entry(&project_tree::NewEntry, window, cx);
        tree.entry_name_editor
            .update(cx, |editor, cx| editor.set_text("nested/dir/new.txt", cx));
        tree.handle_tree_confirm_edit(&project_tree::ConfirmEdit, window, cx);
    });
    cx.run_until_parked();
    assert!(created.is_file());

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert!(!created.exists(), "撤销新建应移走新文件");
    assert!(
        !nested_dir.exists(),
        "撤销多级新建应清理空的自动创建祖先目录"
    );

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_redo(&Redo, window, cx);
    });
    cx.run_until_parked();
    assert!(created.is_file(), "重做新建应恢复祖先目录与文件");

    // 2. 复制粘贴：撤销时移走副本，重做时恢复副本。
    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree.handle_tree_copy(&project_tree::Copy, window, cx);
        tree.state.borrow_mut().select(abs(target.clone()));
        tree.handle_tree_paste(&project_tree::Paste, window, cx);
    });
    cx.run_until_parked();
    assert!(copied.is_file());

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert!(!copied.exists(), "撤销复制应移除副本");
    assert!(file_a.is_file(), "源文件保持不变");

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_redo(&Redo, window, cx);
    });
    cx.run_until_parked();
    assert!(copied.is_file(), "重做复制应从回收站恢复副本");

    // 3. 删除：撤销时从回收站恢复原文件与内容，重做时再次移入回收站。
    tree.update_in(cx, |tree, window, cx| {
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree.handle_tree_trash(&project_tree::Trash, window, cx);
    });
    cx.run_until_parked();
    assert!(!file_a.exists());

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_undo(&Undo, window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        fs::read_to_string(&file_a).expect("撤销删除应恢复原文件内容"),
        "a"
    );

    tree.update_in(cx, |tree, window, cx| {
        tree.handle_redo(&Redo, window, cx);
    });
    cx.run_until_parked();
    assert!(!file_a.exists(), "重做删除应再次移入系统回收站");
}
