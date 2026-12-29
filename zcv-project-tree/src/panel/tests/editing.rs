use std::fs;

use gpui::{AppContext, Entity, KeyBinding, Modifiers, TestAppContext, point, px};

use zcv_actions::project_tree;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};

use super::{
    super::{ProjectTreePanel, editing::EditOperation},
    support::*,
};

fn rename_selected(
    tree: &mut ProjectTreePanel,
    new_name: &str,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<ProjectTreePanel>,
) {
    tree.handle_tree_rename(&project_tree::Rename, window, cx);
    tree.entry_name_editor
        .update(cx, |editor, cx| editor.set_text(new_name, cx));
    tree.handle_tree_confirm_edit(&project_tree::ConfirmEdit, window, cx);
}

fn create_in_selected(
    tree: &mut ProjectTreePanel,
    name: &str,
    expect_dir: bool,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<ProjectTreePanel>,
) {
    tree.handle_tree_new_entry(&project_tree::NewEntry, window, cx);
    tree.entry_name_editor
        .update(cx, |editor, cx| editor.set_text(name, cx));
    assert!(
        tree.display_rows(cx)
            .iter()
            .any(|row| row.is_new && row.is_dir == expect_dir)
    );
    tree.handle_tree_confirm_edit(&project_tree::ConfirmEdit, window, cx);
}

fn expand_and_rebuild(
    tree: &Entity<ProjectTreePanel>,
    dirs: &[AbsolutePathBuf],
    cx: &mut TestAppContext,
) {
    tree.update(cx, |t, cx| {
        for dir in dirs {
            t.state.borrow_mut().expand(dir.clone());
        }
        t.rebuild_rows(cx);
    });
    cx.run_until_parked();
}

async fn trash_and_park(tree: &Entity<ProjectTreePanel>, cx: &mut TestAppContext) {
    let task = tree.update(cx, |t, cx| t.trash_selected(cx));
    task.await.expect("应完成项目树的回收操作");
    cx.run_until_parked();
}

#[gpui::test]
fn rename_migration_editing_and_focus_behaviors(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 重命名目录时同步迁移展开/选中/活动路径与区间锚点
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let old_dir = root.join("old");
    let old_file = old_dir.join("mod.rs");
    let other = old_dir.join("other.rs");
    fs::create_dir(&old_dir).unwrap();
    fs::write(&old_file, "content").unwrap();
    fs::write(&other, "content").unwrap();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    tree.update(cx, |t, cx| t.reveal_active_path(Some(old_file), cx));
    cx.run_until_parked();
    tree.update(cx, |t, _| {
        t.state.borrow_mut().toggle_selection(&abs(&other))
    });
    let new_dir = root.join("new");
    cx.update(|cx| {
        project.update(cx, |p, cx| p.rename_path(&old_dir, &new_dir, cx).unwrap());
    });
    cx.run_until_parked();
    let new_file = new_dir.join("mod.rs");
    let new_other = new_dir.join("other.rs");
    cx.read_entity(&tree, |t, _| {
        assert!(t.state.borrow().expanded().contains(&abs(&new_dir)));
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&new_other).as_path())
        );
        assert_eq!(t.active_path.as_deref(), Some(abs(&new_file).as_path()));
        assert!(
            t.state
                .borrow()
                .rows()
                .iter()
                .any(|r| r.path.as_path() == new_file)
        );
    });
    tree.update(cx, |t, _| {
        let mut s = t.state.borrow_mut();
        assert_eq!(
            s.effective_selection(),
            vec![abs(&new_file), abs(&new_other)]
        );
        s.extend_to(&abs(&new_other));
        assert_eq!(s.effective_selection().len(), 2);
        s.extend_to(&abs(&new_file));
        assert_eq!(s.effective_selection(), vec![abs(&new_file)]);
        s.extend_to(&abs(&new_other));
        assert_eq!(s.effective_selection().len(), 2);
    });

    // 2. 重命名确认更新磁盘路径与选中
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let old_path = root.join("old.txt");
    let new_path = root.join("new.txt");
    fs::write(&old_path, "content").unwrap();
    let project = test_project(root, cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&old_path));
        rename_selected(t, "new.txt", w, cx);
    });
    assert!(!old_path.exists() && new_path.exists());
    vcx.read_entity(&tree, |t, _| {
        assert!(t.edit_state.is_none());
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&new_path).as_path())
        );
    });

    // 3. 取消编辑时若焦点已移走则不抢回焦点
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let path = root.join("entry.txt");
    fs::write(&path, "content").unwrap();
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |t, _| t.state.borrow_mut().select(abs(&path)));
    let (host, vcx) = cx.add_window_view(|_, cx| TreeFocusHost {
        tree: tree.clone(),
        editor_focus: cx.focus_handle(),
    });
    vcx.run_until_parked();
    let external = host.read_with(vcx, |h, _| h.editor_focus.clone());
    vcx.update(|w, cx| {
        tree.update(cx, |t, cx| {
            t.handle_tree_rename(&project_tree::Rename, w, cx);
            w.focus(&external, cx);
            t.handle_tree_cancel_edit(&project_tree::CancelEdit, w, cx);
        });
        assert!(external.is_focused(w));
    });

    // 4. 重命名态按空格编辑名称而非激活行
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").unwrap();
    let (tree, workspace, vcx) = workspace_tree(test_project(root, cx), cx);
    vcx.update(|w, cx| {
        tree.update(cx, |t, cx| {
            t.state.borrow_mut().select(abs(&file));
            t.handle_tree_rename(&project_tree::Rename, w, cx);
        });
        cx.bind_keys([KeyBinding::new(
            "space",
            project_tree::Activate,
            Some("ProjectTree && not_editing"),
        )]);
    });
    vcx.simulate_keystrokes("space");
    vcx.read_entity(&tree, |t, cx| {
        assert!(t.edit_state.is_some());
        assert_eq!(t.entry_name_editor.read(cx).text(cx), " .txt");
    });
    vcx.read_entity(&workspace, |ws, cx| {
        assert!(ws.active_pane().read(cx).is_empty())
    });
}

#[gpui::test]
fn create_entry_paths_viewport_focus_and_blank_click(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 新建视口外条目时自动滚动使输入框可见
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let parent = root.join("zz-target");
    for i in 0..80 {
        fs::create_dir(root.join(format!("dir-{i:03}"))).unwrap();
    }
    fs::create_dir(&parent).unwrap();
    let project = test_project(root.clone(), cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    for selected in [&parent, &root] {
        tree.update_in(vcx, |t, w, cx| {
            t.state.borrow_mut().select(abs(selected));
            t.handle_tree_new_entry(&project_tree::NewEntry, w, cx);
        });
        vcx.run_until_parked();
        vcx.update(|_, cx| {
            let t = tree.read(cx);
            let scroll = t.scroll.handle().0.borrow();
            let size = scroll.last_item_size.expect("列表应完成布局");
            let rows = t.display_rows(cx);
            let idx = rows
                .iter()
                .position(|r| r.is_new)
                .expect("新建输入框应在列表中");
            let rh = size.contents.height.as_f32() / rows.len() as f32;
            let top = -scroll.base_handle.offset().y.as_f32();
            let row_top = idx as f32 * rh;
            assert!(row_top >= top && row_top + rh <= top + size.item.height.as_f32());
        });
        tree.update_in(vcx, |t, w, cx| {
            t.handle_tree_cancel_edit(&project_tree::CancelEdit, w, cx)
        });
    }

    // 2. 统一新建按末尾斜杠区分嵌套文件与目录
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let file = root.join("src/components/button.rs");
    let folder = root.join("assets/icons");
    let project = test_project(root.clone(), cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().ensure_selected();
        create_in_selected(t, "src/components/button.rs", false, w, cx);
        t.state.borrow_mut().select(abs(&root));
        create_in_selected(t, "assets/icons/", true, w, cx);
    });
    assert!(file.is_file() && folder.is_dir());
    vcx.read_entity(&tree, |t, _| {
        assert!(t.edit_state.is_none());
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&folder).as_path())
        );
    });

    // 3. 新建文件后自动打开标签并聚焦编辑器
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    fs::write(root.join("a.txt"), "hello").unwrap();
    let (tree, workspace, vcx) = workspace_tree(test_project(root, cx), cx);
    tree.update_in(vcx, |t, w, cx| {
        let root = t.roots[0].clone();
        t.state.borrow_mut().select(root);
        create_in_selected(t, "new.txt", false, w, cx);
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        let pane = workspace.read(cx).active_pane().read(cx);
        let item = pane.active_item().expect("创建后应打开标签");
        assert_eq!(item.item_path(cx).unwrap().file_name().unwrap(), "new.txt");
        assert!(item.item_focus_handle(cx).contains_focused(w, cx));
    });

    // 4. 空白点击清空选中后新建回退到项目根
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    fs::write(root.join("a.txt"), "hello").unwrap();
    let project = test_project(root.clone(), cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| {
        let mut t = test_tree(project, cx);
        let r = t.roots[0].clone();
        t.state.borrow_mut().expand(r);
        t.rebuild_rows(cx);
        t
    });
    vcx.run_until_parked();
    let row_y = tree_row_y(vcx);
    vcx.simulate_click(point(px(10.), row_y(3)), Modifiers::default());
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, _| assert!(t.state.borrow().selected().is_none()));
    tree.update_in(vcx, |t, w, cx| {
        t.handle_tree_new_entry(&project_tree::NewEntry, w, cx)
    });
    vcx.run_until_parked();
    vcx.read_entity(&tree, |t, cx| {
        match &t.edit_state.as_ref().expect("新建应进入编辑态").operation {
            EditOperation::Create { parent, .. } => assert_eq!(*parent, abs(&root)),
            other => panic!("应为新建编辑态，实际为 {other:?}"),
        }
        assert!(t.display_rows(cx).iter().any(|r| r.is_new));
    });
}

#[gpui::test]
fn trash_action_root_and_final_entry_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 删除忽略根行
    let dir = tempfile::tempdir().unwrap();
    let project = test_project(dir.path().to_path_buf(), cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(dir.path()));
        t.handle_tree_trash(&project_tree::Trash, w, cx);
    });
    assert!(dir.path().exists());

    // 2. 删除最后一项后选中新的最后一行（根目录）
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let only = root.join("only.txt");
    fs::write(&only, "content").unwrap();
    let project = test_project(root.clone(), cx);
    let (tree, vcx) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    vcx.run_until_parked();
    tree.update_in(vcx, |t, w, cx| {
        t.state.borrow_mut().select(abs(&only));
        t.handle_tree_trash(&project_tree::Trash, w, cx);
    });
    vcx.read_entity(&tree, |t, _| {
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(root.as_path())
        );
    });
}

#[gpui::test]
async fn trash_action_selection_recovery_and_batch_deletion(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 删除单行移入回收站并选中邻居
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let trashed = root.join("trash-me.txt");
    let kept = root.join("keep.txt");
    fs::write(&trashed, "content").unwrap();
    fs::write(&kept, "content").unwrap();
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |t, _| t.state.borrow_mut().select(abs(&trashed)));
    cx.run_until_parked();
    trash_and_park(&tree, cx).await;
    assert!(!trashed.exists() && kept.exists());
    cx.read_entity(&tree, |t, _| {
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(kept.as_path())
        );
    });

    // 2. 刷新前即重置选中与 Shift 锚点
    let (_t, project, a, b, c) = three_file_project(cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    cx.run_until_parked();
    let task = tree.update(cx, |t, cx| {
        t.state.borrow_mut().select(abs(&a));
        t.state.borrow_mut().toggle_selection(&abs(&c));
        let task = t.trash_selected(cx);
        let mut s = t.state.borrow_mut();
        assert_eq!(s.effective_selection(), vec![abs(&b)]);
        s.extend_down();
        assert_eq!(s.effective_selection(), vec![abs(&b), abs(&c)]);
        task
    });
    task.await.expect("应删除不连续的选中项");

    // 3. 跨目录多选跟随活动目录，并尊重删除进行中的后续手动选中
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path());
    let folders = ["src", "tests"].map(|n| abs(root.join(n)));
    for f in &folders {
        fs::create_dir(f.as_path()).unwrap();
        for name in ["a.rs", "b.rs", "c.rs"] {
            fs::write(f.join(name), "").unwrap();
        }
    }
    let project = test_project(root.into_path_buf(), cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    expand_and_rebuild(&tree, &folders, cx);
    let [src, tests] = &folders;
    for (start, active, file, next) in [(src, tests, "a.rs", "b.rs"), (tests, src, "b.rs", "c.rs")]
    {
        let task = tree.update(cx, |t, cx| {
            t.state.borrow_mut().select(abs(start.join(file)));
            t.state
                .borrow_mut()
                .toggle_selection(&abs(active.join(file)));
            let task = t.trash_selected(cx);
            assert_eq!(
                t.state.borrow().effective_selection(),
                vec![abs(active.join(next))]
            );
            t.state.borrow_mut().select(start.clone());
            task
        });
        task.await.expect("应完成跨目录删除");
        cx.run_until_parked();
        cx.read_entity(&tree, |t, _| {
            assert_eq!(t.state.borrow().selected(), Some(start))
        });
    }

    // 4. 删除跨目录区间时按已删祖先跳过先前的已删目标
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path());
    let [a, b, c] = ["a", "b", "c"].map(|n| abs(root.join(n)));
    for f in [&a, &b, &c] {
        fs::create_dir(f.as_path()).unwrap();
    }
    let child = abs(c.join("child.txt"));
    fs::write(child.as_path(), "").unwrap();
    let project = test_project(root.into_path_buf(), cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    expand_and_rebuild(&tree, std::slice::from_ref(&c), cx);
    tree.update(cx, |t, _| {
        t.state.borrow_mut().select(b);
        t.state.borrow_mut().extend_to(&child);
        assert_eq!(t.state.borrow().selected(), Some(&child));
    });
    trash_and_park(&tree, cx).await;
    cx.read_entity(&tree, |t, _| {
        assert_eq!(t.state.borrow().effective_selection(), vec![a])
    });

    // 5. 目录内删除末项留在目录内，清空目录后选中空父目录
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path());
    let folder = abs(root.join("src"));
    fs::create_dir(folder.as_path()).unwrap();
    let [a, b, c] = ["a.rs", "b.rs", "c.rs"].map(|n| abs(folder.join(n)));
    for f in [&a, &b, &c] {
        fs::write(f.as_path(), "").unwrap();
    }
    let outside = root.join("outside.txt");
    fs::write(&outside, "").unwrap();
    let project = test_project(root.into_path_buf(), cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    expand_and_rebuild(&tree, std::slice::from_ref(&folder), cx);
    tree.update(cx, |t, _| t.state.borrow_mut().select(c));
    trash_and_park(&tree, cx).await;
    tree.update(cx, |t, _| {
        assert_eq!(t.state.borrow().selected(), Some(&b));
        t.state.borrow_mut().toggle_selection(&a);
    });
    trash_and_park(&tree, cx).await;
    assert!(outside.exists() && fs::read_dir(folder.as_path()).unwrap().count() == 0);
    cx.read_entity(&tree, |t, _| {
        assert_eq!(t.state.borrow().effective_selection(), vec![folder])
    });

    // 6. 删除展开目录时跳过其整个子树选中外部邻居
    let dir = tempfile::tempdir().unwrap();
    let root = abs(dir.path()).into_path_buf();
    let folder = root.join("folder");
    let child = folder.join("child.txt");
    let kept = root.join("keep.txt");
    fs::create_dir(&folder).unwrap();
    fs::write(&child, "").unwrap();
    fs::write(&kept, "").unwrap();
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    expand_and_rebuild(&tree, &[abs(&folder)], cx);
    let task = tree.update(cx, |t, cx| {
        assert!(
            t.state
                .borrow()
                .rows()
                .iter()
                .any(|r| r.path.as_path() == child)
        );
        t.state.borrow_mut().select(abs(&folder));
        let task = t.trash_selected(cx);
        assert_eq!(t.state.borrow().selected(), Some(&abs(&kept)));
        task
    });
    task.await.expect("应删除展开的目录");

    // 7. 批量删除多选行并收拢游标到邻居
    let (_t, project, file_a, file_b, file_c) = three_file_project(cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |t, _| {
        let mut s = t.state.borrow_mut();
        s.select(abs(&file_a));
        s.toggle_selection(&abs(&file_a));
        s.toggle_selection(&abs(&file_b));
    });
    cx.run_until_parked();
    trash_and_park(&tree, cx).await;
    assert!(!file_a.exists() && !file_b.exists() && file_c.exists());
    cx.read_entity(&tree, |t, _| {
        assert_eq!(
            t.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
    });
}
