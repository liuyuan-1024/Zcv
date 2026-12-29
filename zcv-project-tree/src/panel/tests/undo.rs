use std::{fs, path::Path};

use gpui::{Entity, TestAppContext, VisualTestContext};
use zcv_actions::{Redo, Undo, project_tree};
use zcv_settings::{SettingsStore, UserSettings};

use super::{super::ProjectTreePanel, support::*};

fn rename_file(
    tree: &Entity<ProjectTreePanel>,
    from: &Path,
    to_name: &str,
    cx: &mut VisualTestContext,
) {
    tree.update_in(cx, |t, w, cx| {
        t.state.borrow_mut().select(abs(from));
        t.handle_tree_rename(&project_tree::Rename, w, cx);
        t.entry_name_editor
            .update(cx, |e, cx| e.set_text(to_name, cx));
        t.handle_tree_confirm_edit(&project_tree::ConfirmEdit, w, cx);
    });
    cx.run_until_parked();
}

fn cut_paste(tree: &Entity<ProjectTreePanel>, src: &Path, dst: &Path, cx: &mut VisualTestContext) {
    tree.update_in(cx, |t, w, cx| {
        t.state.borrow_mut().select(abs(src));
        t.handle_tree_cut(&project_tree::Cut, w, cx);
        t.state.borrow_mut().select(abs(dst));
        t.handle_tree_paste(&project_tree::Paste, w, cx);
    });
    cx.run_until_parked();
}

fn undo(tree: &Entity<ProjectTreePanel>, cx: &mut VisualTestContext) {
    tree.update_in(cx, |t, w, cx| t.handle_undo(&Undo, w, cx));
    cx.run_until_parked();
}

fn redo(tree: &Entity<ProjectTreePanel>, cx: &mut VisualTestContext) {
    tree.update_in(cx, |t, w, cx| t.handle_redo(&Redo, w, cx));
    cx.run_until_parked();
}

#[gpui::test]
fn undo_and_redo_rename_move_truncation_failure_and_edit_guard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 重命名撤销/重做
    let (_t, project, root, file_a, _b, _dst) = paste_project(cx);
    let renamed = root.join("renamed.txt");
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    rename_file(&tree, &file_a, "renamed.txt", vcx);
    assert!(!file_a.exists() && renamed.is_file());
    undo(&tree, vcx);
    assert!(file_a.is_file() && !renamed.exists());
    redo(&tree, vcx);
    assert!(!file_a.exists() && renamed.is_file());

    // 2. 编辑态忽略面板级 Undo
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&renamed));
        t.handle_tree_rename(&project_tree::Rename, w, cx);
        t.handle_undo(&Undo, w, cx);
    });
    vcx.run_until_parked();
    assert!(renamed.is_file() && !file_a.exists());

    // 3. 跨目录移动撤销/重做
    let (_t, project, _root, file_a, _b, target) = paste_project(cx);
    let moved = target.join("a.txt");
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    cut_paste(&tree, &file_a, &target, vcx);
    assert!(!file_a.exists() && moved.is_file());
    undo(&tree, vcx);
    assert!(file_a.is_file() && !moved.exists());
    redo(&tree, vcx);
    assert!(!file_a.exists() && moved.is_file());

    // 4. 撤销后执行新操作截断旧重做分支
    let (_t, project, root, file_a, _b, _dst) = paste_project(cx);
    let (branch_old, branch_new) = (root.join("old-branch.txt"), root.join("new-branch.txt"));
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    rename_file(&tree, &file_a, "old-branch.txt", vcx);
    undo(&tree, vcx);
    assert!(file_a.is_file());
    rename_file(&tree, &file_a, "new-branch.txt", vcx);
    assert!(branch_new.is_file());
    redo(&tree, vcx);
    assert!(branch_new.is_file() && !branch_old.exists());

    // 5. 外部已失效的撤销记录被丢弃，更早历史仍可回滚
    let (_t, project, root, file_a, file_b, target) = paste_project(cx);
    let (moved_a, renamed_b) = (target.join("a.txt"), root.join("b2.txt"));
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    cut_paste(&tree, &file_a, &target, vcx);
    rename_file(&tree, &file_b, "b2.txt", vcx);
    fs::remove_file(&renamed_b).unwrap();
    undo(&tree, vcx);
    assert!(moved_a.is_file());
    undo(&tree, vcx);
    assert!(file_a.is_file() && !moved_a.exists());
}

/// 涉及系统回收站的端到端撤销／重做：多级新建、复制粘贴与删除。
#[gpui::test]
fn undo_and_redo_trash_create_and_copy_via_system_trash(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_t, project, root, file_a, _b, target) = paste_project(cx);
    let nested_dir = root.join("nested");
    let created = nested_dir.join("dir").join("new.txt");
    let copied = target.join("a.txt");
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();

    // 1. 多级新建：撤销清理空祖先目录，重做恢复
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&root));
        t.handle_tree_new_entry(&project_tree::NewEntry, w, cx);
        t.entry_name_editor
            .update(cx, |e, cx| e.set_text("nested/dir/new.txt", cx));
        t.handle_tree_confirm_edit(&project_tree::ConfirmEdit, w, cx);
    });
    vcx.run_until_parked();
    assert!(created.is_file());
    undo(&tree, vcx);
    assert!(!created.exists() && !nested_dir.exists());
    redo(&tree, vcx);
    assert!(created.is_file());

    // 2. 复制粘贴：撤销移除副本，重做恢复
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&file_a));
        t.handle_tree_copy(&project_tree::Copy, w, cx);
        t.state.borrow_mut().select(abs(&target));
        t.handle_tree_paste(&project_tree::Paste, w, cx);
    });
    vcx.run_until_parked();
    assert!(copied.is_file());
    undo(&tree, vcx);
    assert!(!copied.exists() && file_a.is_file());
    redo(&tree, vcx);
    assert!(copied.is_file());

    // 3. 删除：撤销恢复原内容，重做再次移入回收站
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&file_a));
        t.handle_tree_trash(&project_tree::Trash, w, cx);
    });
    vcx.run_until_parked();
    assert!(!file_a.exists());
    undo(&tree, vcx);
    assert_eq!(fs::read_to_string(&file_a).unwrap(), "a");
    redo(&tree, vcx);
    assert!(!file_a.exists());
}
