use std::fs;

use gpui::{AppContext, KeyBinding, Modifiers, TestAppContext, point, px};

use zcv_actions::{
    TreeActivate, TreeCancelEdit, TreeConfirmEdit, TreeNewEntry, TreeRename, TreeTrash,
};
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::row_height;

use super::{super::editing::EditOperation, support::*};

#[gpui::test]
fn applying_directory_rename_migrates_tree_paths(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let old_directory = root.join("old");
    let old_file = old_directory.join("mod.rs");
    fs::create_dir(&old_directory).expect("应创建待重命名目录");
    fs::write(&old_file, "content").expect("应创建测试文件");
    let other = old_directory.join("other.rs");
    fs::write(&other, "content").expect("应写入第二个测试文件");
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));

    // reveal 展开祖先并标记活动文件。
    tree.update(cx, |tree, cx| {
        tree.reveal_active_path(Some(old_file.clone()), cx)
    });

    cx.run_until_parked();
    tree.update(cx, |tree, _| {
        tree.state.borrow_mut().toggle_selection(&abs(&other))
    });

    let new_directory = root.join("new");
    cx.update(|cx| {
        project.update(cx, |project, cx| {
            project
                .rename_path(&old_directory, &new_directory, cx)
                .expect("应通过项目重命名目录");
        });
    });
    // 行重建异步进行：跑完事件循环后新路径行才出现。
    cx.run_until_parked();

    let new_file = new_directory.join("mod.rs");
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.state
                .borrow()
                .expanded()
                .contains(&abs(new_directory.clone()))
        );
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(new_directory.join("other.rs")).as_path())
        );
        assert_eq!(tree.active_path.as_deref(), Some(abs(&new_file).as_path()));
        assert!(
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path.as_path() == new_file)
        );
    });
    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        assert_eq!(
            state.effective_selection(),
            vec![abs(&new_file), abs(new_directory.join("other.rs"))]
        );
        state.extend_to(&abs(new_directory.join("other.rs")));
        assert_eq!(state.effective_selection().len(), 2);
        state.extend_to(&abs(&new_file));
        assert_eq!(state.effective_selection(), vec![abs(&new_file)]);
        state.extend_to(&abs(new_directory.join("other.rs")));
        assert_eq!(state.effective_selection().len(), 2);
    });
}

#[gpui::test]
fn space_edits_the_name_instead_of_activating_the_row_while_renaming(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");
    let project = test_project(root, cx);
    let (tree, workspace, cx) = workspace_tree(project, cx);
    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(&file));
            tree.handle_tree_rename(&TreeRename, window, cx);
        });
        cx.bind_keys([KeyBinding::new(
            "space",
            TreeActivate,
            Some("ProjectTree && not_editing"),
        )]);
    });
    cx.simulate_keystrokes("space");
    cx.read_entity(&tree, |tree, cx| {
        assert!(tree.edit_state.is_some());
        assert_eq!(tree.entry_name_editor.read(cx).text(cx), " .txt");
    });
    cx.read_entity(&workspace, |workspace, cx| {
        assert!(workspace.active_pane().read(cx).is_empty())
    });
}

#[gpui::test]
fn rename_actions_edit_and_confirm_the_selected_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let old_path = root.join("old.txt");
    let new_path = root.join("new.txt");
    fs::write(&old_path, "content").expect("应创建测试文件");
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    tree.update(cx, |tree, _| {
        tree.state.borrow_mut().select(abs(old_path.clone()));
    });
    // 面板初始行重建异步完成，选中键才能解析到行。
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_rename(&TreeRename, window, cx);
            tree.entry_name_editor
                .update(cx, |editor, cx| editor.set_text("new.txt", cx));
            tree.handle_tree_confirm_edit(&TreeConfirmEdit, window, cx);
        });
        TestView
    });

    assert!(!old_path.exists());
    assert!(new_path.exists());
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.edit_state.is_none());
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&new_path).as_path())
        );
    });
}

#[gpui::test]
fn canceling_tree_edit_keeps_focus_that_already_moved_elsewhere(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let path = root.join("entry.txt");
    fs::write(&path, "content").expect("应创建测试文件");
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |tree, _| tree.state.borrow_mut().select(abs(path)));
    let (host, visual) = cx.add_window_view(|_, cx| TreeFocusHost {
        tree: tree.clone(),
        editor_focus: cx.focus_handle(),
    });
    visual.run_until_parked();
    let external = host.read_with(visual, |host, _| host.editor_focus.clone());

    visual.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_rename(&TreeRename, window, cx);
            window.focus(&external, cx);
            tree.handle_tree_cancel_edit(&TreeCancelEdit, window, cx);
        });
        assert!(external.is_focused(window));
    });
}

#[gpui::test]
fn creating_entry_reveals_the_name_editor_outside_the_viewport(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let parent = root.join("zz-target");
    for index in 0..80 {
        fs::create_dir(root.join(format!("dir-{index:03}"))).expect("应创建测试目录");
    }
    fs::create_dir(&parent).expect("应创建目标目录");
    let project = test_project(root.clone(), cx);
    let (tree, visual) = cx.add_window_view(move |_, cx| test_tree(project, cx));
    visual.run_until_parked();

    for selected in [&parent, &root] {
        visual.update(|window, cx| {
            tree.update(cx, |tree, cx| {
                tree.state.borrow_mut().select(abs(selected));
                tree.handle_tree_new_entry(&TreeNewEntry, window, cx);
                let new_row_index = tree
                    .display_rows(cx)
                    .iter()
                    .position(|row| row.is_new)
                    .expect("新建输入框应有可见行");
                let pending = tree.scroll_handle.0.borrow().deferred_scroll_to_item;
                assert_eq!(pending.map(|scroll| scroll.item_index), Some(new_row_index));
            });
        });
        visual.run_until_parked();
        visual.update(|_, cx| {
            let tree = tree.read(cx);
            let scroll = tree.scroll_handle.0.borrow();
            let size = scroll.last_item_size.expect("列表应完成布局");
            let rows = tree.display_rows(cx);
            let row_index = rows
                .iter()
                .position(|row| row.is_new)
                .expect("新建输入框应保留在列表中");
            let row_height = size.contents.height.as_f32() / rows.len() as f32;
            let scroll_top = -scroll.base_handle.offset().y.as_f32();
            let row_top = row_index as f32 * row_height;
            assert!(row_top >= scroll_top, "输入框顶部应在视口内");
            assert!(
                row_top + row_height <= scroll_top + size.item.height.as_f32(),
                "输入框底部应在视口内"
            );
        });
        visual.update(|window, cx| {
            tree.update(cx, |tree, cx| {
                tree.handle_tree_cancel_edit(&TreeCancelEdit, window, cx);
            });
        });
    }
}

#[gpui::test]
fn one_create_action_infers_nested_files_and_directories_from_the_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("src/components/button.rs");
    let folder = root.join("assets/icons");
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    // 面板初始行重建异步完成，ensure_selected 才有可选行。
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().ensure_selected();
            tree.handle_tree_new_entry(&TreeNewEntry, window, cx);
            tree.entry_name_editor.update(cx, |editor, cx| {
                editor.set_text("src/components/button.rs", cx)
            });
            assert!(
                tree.display_rows(cx)
                    .iter()
                    .any(|row| row.is_new && !row.is_dir)
            );
            tree.handle_tree_confirm_edit(&TreeConfirmEdit, window, cx);

            tree.state.borrow_mut().select(abs(root.clone()));
            tree.handle_tree_new_entry(&TreeNewEntry, window, cx);
            tree.entry_name_editor
                .update(cx, |editor, cx| editor.set_text("assets/icons/", cx));
            assert!(
                tree.display_rows(cx)
                    .iter()
                    .any(|row| row.is_new && row.is_dir)
            );
            tree.handle_tree_confirm_edit(&TreeConfirmEdit, window, cx);
        });
        TestView
    });

    assert!(file.is_file());
    assert!(folder.is_dir());
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.edit_state.is_none());
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&folder).as_path())
        );
    });
}

#[gpui::test]
fn creating_file_leaves_focus_in_the_opened_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");
    let project = test_project(root, cx);
    let (tree, workspace, cx) = workspace_tree(project, cx);
    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            let root = tree.roots[0].clone();
            tree.state.borrow_mut().select(root);
            tree.handle_tree_new_entry(&TreeNewEntry, window, cx);
            tree.entry_name_editor
                .update(cx, |editor, cx| editor.set_text("new.txt", cx));
            tree.handle_tree_confirm_edit(&TreeConfirmEdit, window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let pane = workspace.read(cx).active_pane().read(cx);
        let item = pane.active_item().expect("创建后应打开标签");
        assert_eq!(item.item_path(cx).unwrap().file_name().unwrap(), "new.txt");
        assert!(item.item_focus_handle(cx).contains_focused(window, cx));
    });
}

#[gpui::test]
async fn trash_action_moves_the_selected_row_to_trash_and_selects_the_next_row(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let trashed_file = root.join("trash-me.txt");
    let kept_file = root.join("keep.txt");
    fs::write(&trashed_file, "content").expect("应创建测试文件");
    fs::write(&kept_file, "content").expect("应创建测试文件");
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    tree.update(cx, |tree, _| {
        tree.state.borrow_mut().select(abs(trashed_file.clone()));
    });
    // 面板初始行重建异步完成，删除前才能定位被删行与邻居。
    cx.run_until_parked();

    let task = tree.update(cx, |tree, cx| tree.trash_selected(cx));
    task.await.expect("应完成项目树的回收操作");
    cx.run_until_parked();
    assert!(!trashed_file.exists());
    assert!(kept_file.exists());
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(kept_file.as_path()),
            "删除后应选中原位置的下一个条目"
        );
    });
}

#[gpui::test]
fn trash_action_ignores_the_root_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project = test_project(directory.path().to_path_buf(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    tree.update(cx, |tree, _| {
        tree.state
            .borrow_mut()
            .select(abs(directory.path().to_path_buf()));
    });

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_trash(&TreeTrash, window, cx);
        });
        TestView
    });

    assert!(directory.path().exists());
}

#[gpui::test]
fn trash_action_selects_the_last_row_after_deleting_the_final_entry(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let only_file = root.join("only.txt");
    fs::write(&only_file, "content").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    tree.update(cx, |tree, _| {
        tree.state.borrow_mut().select(abs(only_file.clone()));
    });
    // 面板初始行重建异步完成，删除前才能定位被删行与邻居。
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_trash(&TreeTrash, window, cx);
        });
        TestView
    });

    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(root.as_path()),
            "删除最后一项后应选中新的最后一行（根目录）"
        );
    });
}

#[gpui::test]
async fn trash_action_resets_selection_and_shift_anchor_before_refresh(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, a, b, c) = three_file_project(cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    cx.run_until_parked();
    let task = tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().select(abs(a));
        tree.state.borrow_mut().toggle_selection(&abs(c.clone()));
        let task = tree.trash_selected(cx);
        let mut state = tree.state.borrow_mut();
        assert_eq!(state.effective_selection(), vec![abs(b.clone())]);
        state.extend_down();
        assert_eq!(state.effective_selection(), vec![abs(b), abs(c)]);
        task
    });
    task.await.expect("应删除不连续的选中项");
}

#[gpui::test]
async fn trash_action_follows_active_directory_and_respects_later_selection(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = abs(directory.path());
    let folders = ["src", "tests"].map(|name| abs(root.join(name)));
    for folder in &folders {
        fs::create_dir(folder.as_path()).unwrap();
        for file in ["a.rs", "b.rs", "c.rs"] {
            fs::write(folder.join(file), "").unwrap();
        }
    }
    let project = test_project(root.into_path_buf(), cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |tree, cx| {
        for folder in &folders {
            tree.state.borrow_mut().expand(folder.clone());
        }
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();
    let [src, tests] = &folders;
    for (start, active, file, next) in [(src, tests, "a.rs", "b.rs"), (tests, src, "b.rs", "c.rs")]
    {
        let task = tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(start.join(file)));
            tree.state
                .borrow_mut()
                .toggle_selection(&abs(active.join(file)));
            let task = tree.trash_selected(cx);
            assert_eq!(
                tree.state.borrow().effective_selection(),
                vec![abs(active.join(next))]
            );
            tree.state.borrow_mut().select(start.clone());
            task
        });
        task.await.expect("应完成跨目录删除");
        cx.run_until_parked();
        cx.read_entity(&tree, |tree, _| {
            assert_eq!(tree.state.borrow().selected(), Some(start));
        });
    }
}

#[gpui::test]
async fn trash_action_uses_deleted_ancestor_and_skips_previous_targets(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = abs(directory.path());
    let [a, b, c] = ["a", "b", "c"].map(|name| abs(root.join(name)));
    for folder in [&a, &b, &c] {
        fs::create_dir(folder.as_path()).unwrap();
    }
    let child = abs(c.join("child.txt"));
    fs::write(child.as_path(), "").unwrap();
    let project = test_project(root.into_path_buf(), cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().expand(c);
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();
    let task = tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().select(b);
        tree.state.borrow_mut().extend_to(&child);
        assert_eq!(tree.state.borrow().selected(), Some(&child));
        tree.trash_selected(cx)
    });
    task.await.expect("应删除选中的两个目录");
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(tree.state.borrow().effective_selection(), vec![a]);
    });
}

#[gpui::test]
async fn trash_action_stays_in_directory_then_selects_empty_parent(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = abs(directory.path());
    let folder = abs(root.join("src"));
    fs::create_dir(folder.as_path()).unwrap();
    let [a, b, c] = ["a.rs", "b.rs", "c.rs"].map(|name| abs(folder.join(name)));
    for file in [&a, &b, &c] {
        fs::write(file.as_path(), "").unwrap();
    }
    let outside = root.join("outside.txt");
    fs::write(&outside, "").unwrap();
    let project = test_project(root.into_path_buf(), cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().expand(folder.clone());
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();

    let task = tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().select(c);
        tree.trash_selected(cx)
    });
    task.await.expect("应删除目录末项");
    cx.run_until_parked();
    let task = tree.update(cx, |tree, cx| {
        assert_eq!(tree.state.borrow().selected(), Some(&b));
        tree.state.borrow_mut().toggle_selection(&a);
        tree.trash_selected(cx)
    });
    task.await.expect("应删除剩余子项");
    cx.run_until_parked();
    assert!(outside.exists());
    assert_eq!(fs::read_dir(folder.as_path()).unwrap().count(), 0);
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(tree.state.borrow().effective_selection(), vec![folder]);
    });
}

#[gpui::test]
async fn trash_action_skips_expanded_subtree(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = abs(directory.path()).into_path_buf();
    let folder = root.join("folder");
    let child = folder.join("child.txt");
    let kept = root.join("keep.txt");
    fs::create_dir(&folder).unwrap();
    fs::write(&child, "").unwrap();
    fs::write(&kept, "").unwrap();
    let project = test_project(root, cx);
    let tree = cx.new(|cx| test_tree(project, cx));
    tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().expand(abs(folder.clone()));
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();
    let task = tree.update(cx, |tree, cx| {
        assert!(
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path.as_path() == child)
        );
        tree.state.borrow_mut().select(abs(folder));
        let task = tree.trash_selected(cx);
        assert_eq!(tree.state.borrow().selected(), Some(&abs(kept)));
        task
    });
    task.await.expect("应删除展开的目录");
}

#[gpui::test]
async fn trash_action_deletes_multiple_selected_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, file_a, file_b, file_c) = three_file_project(cx);
    let tree = cx.new(|cx| test_tree(project.clone(), cx));
    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.select(abs(file_a.clone()));
        state.toggle_selection(&abs(file_a.clone()));
        state.toggle_selection(&abs(file_b.clone()));
    });
    // 面板初始行重建异步完成，有效选中集才能从行模型解析。
    cx.run_until_parked();

    let task = tree.update(cx, |tree, cx| tree.trash_selected(cx));
    task.await.expect("应完成项目树的回收操作");
    cx.run_until_parked();
    assert!(!file_a.exists());
    assert!(!file_b.exists());
    assert!(file_c.exists(), "未选中文件不应被删除");
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path()),
            "批量删除后游标应收拢到原位置邻居"
        );
    });
}

/// 空白点击清空选中后新建条目：回退到项目根，占位行出现在根行之后。
#[gpui::test]
fn new_entry_after_blank_click_creates_in_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = test_tree(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();

    // 点击行区域以下的空白，清空选中。
    let row_height = cx.update(|window, cx| row_height(window, cx));
    let blank = point(px(10.), px(f32::from(row_height) * 2. + 10.));
    cx.simulate_click(blank, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.state.borrow().selected().is_none(),
            "预置：空白点击后选中应为空"
        );
    });

    // 新建条目：无选中时回退项目根。
    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_new_entry(&TreeNewEntry, window, cx)
        });
    });
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, cx| {
        let parent = match &tree
            .edit_state
            .as_ref()
            .expect("新建应进入编辑态")
            .operation
        {
            EditOperation::Create { parent } => parent.clone(),
            other => panic!("应为新建编辑态，实际为 {other:?}"),
        };
        assert_eq!(parent, abs(root.clone()), "无选中时新建应回退项目根");
        assert!(
            tree.display_rows(cx).iter().any(|row| row.is_new),
            "占位行应出现在显示行中"
        );
    });
}
