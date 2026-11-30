use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
    slice,
    sync::Arc,
};

use gpui::{
    App, AppContext, AvailableSpace, ClipboardEntry, ClipboardItem, Context, Entity, ExternalPaths,
    FileDropEvent, FocusHandle, Focusable, KeyBinding, Modifiers, MouseButton, Render,
    TestAppContext, VisualTestContext, Window, div, point, px,
};
use zcv_actions::{
    TreeActivate, TreeCancelConflict, TreeCancelEdit, TreeClearClipboard, TreeConfirmEdit,
    TreeCopy, TreeCut, TreeNewEntry, TreePaste, TreeRename, TreeSelectNextExtend, TreeTrash, menu,
};
use zcv_fs_watch::{FsEventStream, FsWatcher, Watcher};

use zcv_git::FileStatus;
use zcv_language::LanguageRegistry;
use zcv_path::AbsolutePathBuf;
use zcv_project::{GitStoreEvent, Project};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::{ConfirmAnswer, tree_row_height};

use super::{
    drag::HOVER_EXPAND_DELAY,
    editing::EditOperation,
    transfer::{TransferMode, TransferOrigin, TreeClipboard},
};

use super::*;

/// 项目树测试使用的无事件监听器，避免真实 OS 事件从后台线程唤醒 GPUI 测试调度器。
struct TestWatcher {
    watcher: FsWatcher,
}

impl TestWatcher {
    fn new() -> Self {
        Self {
            watcher: FsWatcher::new(),
        }
    }
}

impl Watcher for TestWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, latency: std::time::Duration) -> FsEventStream {
        self.watcher.watch(latency)
    }
}

/// 测试用语言注册表；生产装配层创建应用级唯一实例，测试各自提供一份。
fn test_languages() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::new())
}

fn test_project(root: PathBuf, cx: &mut TestAppContext) -> Entity<Project> {
    cx.new(|cx| {
        Project::new_with_watcher(
            vec![root],
            Arc::new(TestWatcher::new()),
            test_languages(),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    })
}

fn abs(path: impl Into<PathBuf>) -> AbsolutePathBuf {
    let path = path.into();
    AbsolutePathBuf::canonicalize(&path)
        .or_else(|_| AbsolutePathBuf::new(path))
        .expect("测试树路径必须是绝对路径")
}

struct TestView;

impl Render for TestView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

struct TreeFocusHost {
    tree: Entity<ProjectTreePanel>,
    editor_focus: FocusHandle,
}

impl Render for TreeFocusHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(self.tree.clone())
            .child(div().track_focus(&self.editor_focus))
    }
}

fn focus_tree(tree: &Entity<ProjectTreePanel>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let focus = tree.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
}

#[gpui::test]
#[ignore]
fn project_tree_visible_render_cost(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use std::time::Instant;

    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let project = test_project(root.clone(), cx);
    let (tree, visual) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project, cx));
    visual.run_until_parked();
    tree.update(&mut *visual, |tree, cx| {
        let rows = (0..8_192)
            .map(|index| ProjectTreeRow {
                path: abs(root.join(format!("file_{index:05}.rs"))),
                name: format!("file_{index:05}.rs"),
                depth: 1,
                is_dir: false,
                expanded: false,
                is_new: false,
                is_ignored: false,
                git_status: None,
            })
            .collect::<Vec<_>>();
        let mut state = tree.state.borrow_mut();
        state.replace_rows(rows);
        for index in (0..8_192).step_by(1_024) {
            let key = state.rows()[index].path.clone();
            state.toggle_selection(&key);
        }
        cx.notify();
    });
    let mut render = || {
        visual.draw(
            point(px(0.), px(0.)),
            gpui::size(
                AvailableSpace::Definite(px(400.)),
                AvailableSpace::Definite(px(600.)),
            ),
            |_, _| tree.clone().into_any_element(),
        );
    };
    for _ in 0..5 {
        render();
    }
    let mut samples = Vec::new();
    for _ in 0..30 {
        let start = Instant::now();
        render();
        samples.push(start.elapsed().as_secs_f64() * 1_000.);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "项目树 8192 行 / 8 个标记，刷新中位数 {:.3} ms，范围 {:.3}..{:.3} ms",
        samples[15], samples[0], samples[29]
    );
}

#[test]
fn rows_are_cached_until_rebuild_reinjects_them() {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("cached.txt");
    fs::write(&file, "content").expect("应创建测试文件");
    let mut state = TreeState::new(|row: &ProjectTreeRow| Some(row.path.clone()));
    let rows = vec![
        ProjectTreeRow {
            path: abs(root.clone()),
            name: root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            depth: 0,
            is_dir: true,
            expanded: true,
            is_new: false,
            is_ignored: false,
            git_status: None,
        },
        ProjectTreeRow {
            path: abs(file.clone()),
            name: "cached.txt".to_string(),
            depth: 1,
            is_dir: false,
            expanded: false,
            is_new: false,
            is_ignored: false,
            git_status: None,
        },
    ];
    state.replace_rows(rows);

    // 渲染读取的是注入的缓存：文件系统变化不影响行模型。
    fs::remove_file(&file).expect("应删除测试文件");
    assert!(state.rows().iter().any(|row| row.path.as_path() == file));

    // 只有显式重建（由 ProjectTreePanel 调 worktree 遍历）才会反映文件系统。
    state.replace_rows(vec![ProjectTreeRow {
        path: abs(root),
        name: "root".to_string(),
        depth: 0,
        is_dir: true,
        expanded: true,
        is_new: false,
        is_ignored: false,
        git_status: None,
    }]);
    assert!(!state.rows().iter().any(|row| row.path.as_path() == file));
}

#[gpui::test]
fn revealing_active_file_expands_ancestors_and_keeps_mark_separate_from_selection(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let nested = root.join("src").join("feature");
    fs::create_dir_all(&nested).expect("应创建嵌套目录");
    let file = nested.join("mod.rs");
    fs::write(&file, "content").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));

    tree.update(cx, |tree, cx| {
        tree.reveal_active_path(Some(file.clone()), cx)
    });
    // 行重建异步进行：跑完事件循环后行模型才包含目标文件。
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(tree.active_path.as_deref(), Some(abs(&file).as_path()));
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&file).as_path())
        );
        assert!(
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path.as_path() == file)
        );
        assert!(
            tree.state
                .borrow()
                .expanded()
                .contains(&abs(root.join("src")))
        );
        assert!(
            tree.state
                .borrow()
                .expanded()
                .contains(&abs(nested.clone()))
        );

        // 键盘游标移动不应改变活动文件标记。
        tree.state.borrow_mut().select_up();
        assert_ne!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(&file).as_path())
        );
        assert_eq!(tree.active_path.as_deref(), Some(file.as_path()));
    });
}

#[gpui::test]
fn revealing_path_outside_project_clears_active_mark(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let file = directory.path().join("active.txt");
    fs::write(&file, "content").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));

    tree.update(cx, |tree, cx| {
        tree.reveal_active_path(Some(file.clone()), cx)
    });
    tree.update(cx, |tree, cx| {
        tree.reveal_active_path(Some(PathBuf::from("/outside/project.txt")), cx);
    });
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.active_path.is_none());
    });
}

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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));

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
        tree.update(cx, |tree, cx| {
            tree.apply_rename(&old_directory, &new_directory, cx)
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
    let file = root.join("old.txt");
    fs::write(&file, "content").expect("应创建测试文件");
    let project_root = root;
    let selected_file = file.clone();
    let open_count = Rc::new(Cell::new(0));
    let callback_count = Rc::clone(&open_count);

    let project = test_project(project_root.clone(), cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        cx.bind_keys([
            KeyBinding::new("enter", TreeRename, Some("ProjectTree && not_editing")),
            KeyBinding::new("space", TreeActivate, Some("ProjectTree && not_editing")),
        ]);
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_open_file(Rc::new(move |_, _, _, _| {
            callback_count.set(callback_count.get() + 1);
        }));
        tree.state.borrow_mut().select(abs(selected_file.clone()));
        tree
    });
    focus_tree(&tree, cx);

    cx.simulate_keystrokes("enter");
    let entry_name_editor = cx.read_entity(&tree, |tree, _| {
        assert!(matches!(
            tree.edit_state.as_ref().map(|state| &state.operation),
            Some(EditOperation::Rename { source, .. }) if source.as_path() == file
        ));
        tree.entry_name_editor.clone()
    });
    cx.simulate_keystrokes("space");

    assert_eq!(open_count.get(), 0);
    cx.read_entity(&tree, |tree, _| assert!(tree.edit_state.is_some()));
    cx.read_entity(&entry_name_editor, |editor, cx| {
        assert_eq!(editor.text(cx), " .txt");
    });
}

#[gpui::test]
fn first_click_on_unfocused_tree_focuses_and_opens(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project_root = abs(directory.path()).into_path_buf();
    let file = project_root.join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");

    // 记录每次打开回调的 focus_opened_item：单击临时打开应为 false，双击激活应为 true。
    let open_count = Rc::new(Cell::new(0));
    let last_focus_opened = Rc::new(Cell::new(true));
    let callback_count = Rc::clone(&open_count);
    let callback_focus = Rc::clone(&last_focus_opened);

    let project = test_project(project_root.clone(), cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_open_file(Rc::new(move |_, focus_opened_item, _, _| {
            callback_count.set(callback_count.get() + 1);
            callback_focus.set(focus_opened_item);
        }));
        // 展开根目录使文件行可见；不聚焦项目树（模拟焦点在别处）。
        let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
        tree.state.borrow_mut().expand(root);
        tree.rebuild_rows(cx);
        tree
    });
    cx.run_until_parked();

    // 单击第二行（a.txt，depth 1）：行高为 ui_line()。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let click = |cx: &mut VisualTestContext| {
        cx.simulate_click(
            point(px(10.), px(f32::from(row_height) + 1.)),
            Modifiers::default(),
        );
        cx.run_until_parked();
    };

    // 首击同时完成聚焦、选中与单击预览，用户无需先额外点击一次聚焦。
    click(cx);
    assert_eq!(open_count.get(), 1, "未聚焦首击也应打开文件");
    let tree_focused = cx.update(|window, cx| tree.read(cx).focus.contains_focused(window, cx));
    assert!(tree_focused, "首击应聚焦项目树");
    let selected = cx.read_entity(&tree, |tree, _| tree.state.borrow().selected().cloned());
    assert_eq!(
        selected.as_deref(),
        Some(file.as_path()),
        "首击应选中被点行"
    );

    assert!(
        !last_focus_opened.get(),
        "单击文件应打开临时标签但焦点留在项目树（focus_opened_item=false）"
    );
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    let project_for_rename = project.clone();
    tree.update(cx, |tree, _| {
        tree.set_on_rename(Rc::new(move |from, to, cx| {
            project_for_rename.update(cx, |project, cx| project.rename_path(&from, &to, cx))
        }));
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project, cx));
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
    let (tree, visual) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project, cx));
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    let project_for_create = project.clone();
    tree.update(cx, |tree, _| {
        tree.set_on_create(Rc::new(move |path, is_dir, cx| {
            project_for_create.update(cx, |project, cx| project.create_path(&path, is_dir, cx))
        }));
    });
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
    let file = root.join("new.txt");
    let project = test_project(root.clone(), cx);
    let project_tree = cx.new(|cx| ProjectTreePanel::new(project, cx));
    let editor_focus = Rc::new(RefCell::new(None));
    let (_host, visual) = cx.add_window_view({
        let tree = project_tree.clone();
        let saved_focus = Rc::clone(&editor_focus);
        move |_, cx| {
            let editor_focus = cx.focus_handle();
            *saved_focus.borrow_mut() = Some(editor_focus.clone());
            tree.update(cx, |tree, _| {
                tree.set_on_create(Rc::new(|path, is_dir, _| {
                    assert!(!is_dir);
                    File::create(path)?;
                    Ok(())
                }));
                let editor_focus = editor_focus.clone();
                tree.set_on_open_file(Rc::new(move |_, focus_opened_item, window, cx| {
                    assert!(focus_opened_item);
                    window.focus(&editor_focus, cx);
                }));
            });
            TreeFocusHost {
                tree: tree.clone(),
                editor_focus,
            }
        }
    });
    let editor_focus = editor_focus
        .borrow()
        .clone()
        .expect("测试编辑器应创建焦点句柄");
    visual.run_until_parked();

    visual.update(|window, cx| {
        project_tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().ensure_selected();
            tree.handle_tree_new_entry(&TreeNewEntry, window, cx);
        });
    });
    visual.run_until_parked();
    let name_editor_focus = visual.update(|window, cx| {
        let focus = project_tree
            .read(cx)
            .entry_name_editor
            .read(cx)
            .focus_handle();
        assert!(focus.is_focused(window), "新建条目时应先聚焦名称输入框");
        focus
    });

    visual.update(|window, cx| {
        project_tree.update(cx, |tree, cx| {
            tree.entry_name_editor
                .update(cx, |editor, cx| editor.set_text("new.txt", cx));
            tree.handle_tree_confirm_edit(&TreeConfirmEdit, window, cx);
        });
    });

    assert!(file.is_file());
    visual.run_until_parked();
    visual.update(|window, _| {
        assert!(
            !name_editor_focus.is_focused(window),
            "打开文件后名称输入框应失焦"
        );
        assert!(
            editor_focus.is_focused(window),
            "新建文件后应保留打开编辑器的焦点"
        );
    });
}

#[gpui::test]
fn trash_action_moves_the_selected_row_to_trash_and_selects_the_next_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let trashed_file = root.join("trash-me.txt");
    let kept_file = root.join("keep.txt");
    fs::write(&trashed_file, "content").expect("应创建测试文件");
    fs::write(&kept_file, "content").expect("应创建测试文件");
    let project = test_project(root, cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    let trashed = Rc::new(RefCell::new(None));
    let trashed_path = Rc::clone(&trashed);
    tree.update(cx, |tree, _| {
        tree.set_on_trash(Rc::new(move |path, _, _| {
            fs::remove_file(&path).expect("应删除测试文件");
            *trashed_path.borrow_mut() = Some(path);
        }));
        tree.state.borrow_mut().select(abs(trashed_file.clone()));
    });
    // 面板初始行重建异步完成，删除前才能定位被删行与邻居。
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_trash(&TreeTrash, window, cx);
        });
        TestView
    });

    assert_eq!(trashed.borrow().as_deref(), Some(trashed_file.as_path()));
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    let called = Rc::new(Cell::new(false));
    let callback_called = Rc::clone(&called);
    tree.update(cx, |tree, _| {
        tree.set_on_trash(Rc::new(move |_, _, _| {
            callback_called.set(true);
        }));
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

    assert!(!called.get(), "根目录行不应触发删除");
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    tree.update(cx, |tree, _| {
        tree.set_on_trash(Rc::new(|path, _, _| {
            fs::remove_file(path).expect("应删除测试文件");
        }));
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
fn git_status_events_update_row_colors(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // 修改文件 → git 增量刷新 → StatusesChanged 事件 → 行颜色更新。
    let file = root.join("tracked.txt");
    fs::write(&file, "已修改\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&file), cx);
        });
    });
    cx.run_until_parked();

    let status = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == file)
            .and_then(|row| row.git_status)
    });
    assert!(
        status.is_some_and(|status| status.is_modified()),
        "行应携带 modified 状态"
    );
}

#[gpui::test]
fn unchanged_git_status_refresh_keeps_row_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    let file = root.join("tracked.txt");
    fs::write(&file, "已修改\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&file), cx);
        });
    });
    cx.run_until_parked();

    let before = cx.read_entity(&tree, |tree, _| tree.state.borrow().row_snapshot());
    // 状态未变化时再次刷新：不得重建行快照，否则会触发无意义整树重绘（视觉抖动）。
    tree.update(cx, |tree, cx| tree.refresh_git_statuses(cx));
    cx.run_until_parked();
    let after = cx.read_entity(&tree, |tree, _| tree.state.borrow().row_snapshot());
    assert!(
        Rc::ptr_eq(&before, &after),
        "Git 状态无变化时不应重建行快照"
    );
}

#[gpui::test]
fn irrelevant_git_events_do_not_rebuild_tree_snapshot(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    let file = root.join("tracked.txt");
    fs::write(&file, "已修改\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&file), cx);
        });
    });
    cx.run_until_parked();

    let before = cx.read_entity(&tree, |tree, _| tree.state.borrow().row_snapshot());
    let status_before = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == file)
            .and_then(|row| row.git_status)
    });
    assert!(status_before.is_some_and(|status| status.is_modified()));

    // 与颜色无关的 Git 事件不得触发树重绘。
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |_, cx| {
            cx.emit(GitStoreEvent::JobsUpdated);
            cx.emit(GitStoreEvent::Head);
            cx.emit(GitStoreEvent::ActiveRepositoryChanged);
            cx.emit(GitStoreEvent::Statuses);
        });
    });
    cx.run_until_parked();

    let after = cx.read_entity(&tree, |tree, _| tree.state.borrow().row_snapshot());
    assert!(
        Rc::ptr_eq(&before, &after),
        "无关或状态未变化的 Git 事件不应重建行快照"
    );
    let status_after = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == file)
            .and_then(|row| row.git_status)
    });
    assert_eq!(status_before, status_after, "颜色状态不能在无关事件中丢失");
}

#[gpui::test]
fn git_status_events_color_directories_with_changed_children(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    // 建子目录并提交一个文件。
    let src = root.join("src");
    fs::create_dir_all(&src).expect("应创建目录");
    let src_file = src.join("main.rs");
    fs::write(&src_file, "fn main() {}\n").expect("应创建文件");
    let run = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .expect("应执行成功");
        assert!(output.status.success(), "git {:?} 失败", args);
    };
    run(&["add", "src/main.rs"]);
    run(&["commit", "-q", "-m", "add src"]);

    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // 修改目录内文件 → 增量刷新 → 目录行聚合为 modified。
    fs::write(&src_file, "fn main() { println!(); }\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.git_store().update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&src_file), cx);
        });
    });
    cx.run_until_parked();

    let status = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == src)
            .and_then(|row| row.git_status)
    });
    assert!(
        status.is_some_and(|status| status.is_modified()),
        "目录行应聚合子项状态"
    );
}

#[gpui::test]
fn expanding_directory_fills_git_status_for_new_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 回归：展开目录产生的新行此前未查询过，git 状态缓存需在展开时补齐。
    let (root, _temp) = test_git_repo();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("应创建目录");
    let sub_file = sub.join("untracked.txt");
    fs::write(&sub_file, "x\n").expect("应创建文件");

    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // 展开 sub 目录（模拟 handle_tree_expand 的行重建路径）。
    // 行重建本身应携带 Git 状态，无需再补一次状态刷新。
    tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().expand(abs(sub.clone()));
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();

    let status = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == sub_file)
            .and_then(|row| row.git_status)
    });
    assert!(
        status.is_some_and(|status| matches!(status, FileStatus::Untracked)),
        "展开后新出现的文件行应补齐 git 状态"
    );
}

#[gpui::test]
fn activating_directory_fills_git_status_for_new_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 展开后的新行 git 状态需在激活时补齐。
    let (root, _temp) = test_git_repo();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("应创建目录");
    let sub_file = sub.join("untracked.txt");
    fs::write(&sub_file, "x\n").expect("应创建文件");

    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // 键盘激活当前选中行。
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, _| {
            tree.state.borrow_mut().select(abs(sub.clone()));
        });
        tree.update(cx, |tree, cx| {
            tree.handle_tree_activate(&TreeActivate, window, cx);
        });
        TestView
    });

    let status = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .find(|row| row.path.as_path() == sub_file)
            .and_then(|row| row.git_status)
    });
    assert!(
        status.is_some_and(|status| matches!(status, FileStatus::Untracked)),
        "激活展开后新出现的文件行应补齐 git 状态"
    );
}

/// 创建带一个初始提交的临时 git 仓库，返回 (仓库根, 目录句柄)。
fn test_git_repo() -> (PathBuf, tempfile::TempDir) {
    let temp_dir = tempfile::tempdir().expect("应创建临时目录");
    let root = abs(temp_dir.path()).into_path_buf();
    let run = |args: &[&str]| {
        let output = Command::new("git")
            .args(args)
            .current_dir(&root)
            .output()
            .expect("应执行成功");
        assert!(
            output.status.success(),
            "git {:?} 失败：{}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    };
    run(&["init", "-q", "-b", "master"]);
    run(&["config", "user.email", "test@example.com"]);
    run(&["config", "user.name", "Test User"]);
    fs::write(root.join("tracked.txt"), "第一行\n第二行\n").expect("应写入初始文件");
    run(&["add", "tracked.txt"]);
    run(&["commit", "-q", "-m", "initial"]);
    (root, temp_dir)
}

/// gitignored 目录（如 .gitignore 命中 tmp/）可展开，子项进入行模型并继承忽略状态淡显。
///
/// 回归：此前被忽略目录的展开被拦截（防 node_modules 撑爆行模型的旧方案）， 表现为"点了没反应"；现展开正常，重型目录由扫描排除名单治理。
#[gpui::test]
fn ignored_directory_expands_with_ignored_children(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join(".gitignore"), "tmp/\n").expect("应写入 .gitignore");
    let tmp = root.join("tmp");
    let child = tmp.join("cordis-tutorial");
    fs::create_dir_all(&child).expect("应创建 tmp/子目录");
    fs::write(child.join("note.md"), "x\n").expect("应创建文件");

    let project = test_project(root.clone(), cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // 模拟鼠标/键盘逐级展开 tmp 与子目录。
    // 行重建本身应携带状态，被忽略项在首帧即可淡显，无需补状态刷新。
    tree.update(cx, |tree, cx| {
        tree.state.borrow_mut().expand(abs(tmp.clone()));
        tree.state.borrow_mut().expand(abs(child.clone()));
        tree.rebuild_rows(cx);
    });
    cx.run_until_parked();

    let rows = cx.read_entity(&tree, |tree, _| {
        tree.state
            .borrow()
            .rows()
            .iter()
            .map(|row| (row.path.clone(), row.is_ignored))
            .collect::<Vec<_>>()
    });
    // tmp、其子目录与文件都应进入行模型，且全部携带 Ignored 状态（淡显）。
    for expected in [&tmp, &child, &child.join("note.md")] {
        let found = rows
            .iter()
            .find(|(path, _)| path.as_path() == expected)
            .unwrap_or_else(|| panic!("{expected:?} 应在行模型中，实际：{rows:?}"));
        assert!(
            found.1,
            "{expected:?} 应标记为被忽略（淡显），实际：{:?}",
            found.1
        );
    }
}

/// 无 worktree 的空项目：面板照常构造，root 为空、行模型为空（渲染空态提示）。
#[gpui::test]
fn empty_project_has_no_root_and_empty_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let project = cx.update(|cx| {
        cx.new(|cx| Project::empty_with_watcher(test_languages(), Arc::new(FsWatcher::new()), cx))
    });
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project, cx));

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.roots.is_empty());
        assert!(tree.state.borrow().rows().is_empty());
    });
}

#[gpui::test]
fn rapid_clicks_toggle_directory_each_click(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 快速连点：每次点击目录都切换展开/折叠（click_count 递增，不能吞掉 2+ 次点击）。
    let (root, _temp) = test_git_repo();
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("应创建目录");
    fs::write(sub.join("file.txt"), "x\n").expect("应创建文件");

    let project = test_project(root.clone(), cx);
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| ProjectTreePanel::new(project, cx)
    });
    cx.run_until_parked();

    let click = |tree: &Entity<ProjectTreePanel>, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            tree.update(cx, |tree, _| {
                tree.state.borrow_mut().select(abs(sub.clone()))
            });
            tree.update(cx, |tree, cx| {
                tree.handle_tree_activate(&TreeActivate, window, cx)
            });
        });
    };

    // 第 1 次：展开；第 2 次：折叠；第 3 次：展开。
    click(&tree, cx);
    click(&tree, cx);
    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree.state.borrow().expanded().contains(&abs(sub.clone())),
            "连点两次后应回到折叠"
        );
    });
    click(&tree, cx);
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.state.borrow().expanded().contains(&abs(sub.clone())),
            "连点三次后应保持展开"
        );
    });
}

/// 创建含 a/b/c 三个文件的项目并返回 (临时目录, Project, 各文件路径)。
/// 行序固定为 [根, a.txt, b.txt, c.txt]，供点击坐标计算。
fn three_file_project(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<Project>,
    PathBuf,
    PathBuf,
    PathBuf,
) {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file_a = root.join("a.txt");
    let file_b = root.join("b.txt");
    let file_c = root.join("c.txt");
    fs::write(&file_a, "a").expect("应创建测试文件");
    fs::write(&file_b, "b").expect("应创建测试文件");
    fs::write(&file_c, "c").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    (directory, project, file_a, file_b, file_c)
}

#[gpui::test]
fn clicking_marked_file_activates_clicked_row_and_collapses_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, file_a, file_b, _) = three_file_project(cx);
    let opened = Rc::new(RefCell::new(Vec::new()));
    let opened_for_callback = Rc::clone(&opened);
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project, cx);
        tree.set_on_open_file(Rc::new(move |path, focus, _, _| {
            opened_for_callback.borrow_mut().push((path, focus));
        }));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(2)), secondary);
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(file_b.clone()).as_path())
        );
        assert_eq!(tree.state.borrow().selected_set().len(), 2);
    });

    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    assert_eq!(opened.borrow().last(), Some(&(file_a.clone(), false)));
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(abs(file_a).as_path())
        );
        assert!(state.selected_set().is_empty());
    });
}

#[gpui::test]
fn clicking_marked_directory_toggles_clicked_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let dir_a = root.join("a");
    let dir_b = root.join("b");
    fs::create_dir(&dir_a).expect("应创建目录 a");
    fs::create_dir(&dir_b).expect("应创建目录 b");
    let project = test_project(root, cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project, cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(2)), secondary);
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(state.expanded().contains(&abs(dir_a.clone())));
        assert!(!state.expanded().contains(&abs(dir_b.clone())));
        assert_eq!(state.selected_set().len(), 2);
    });

    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(!state.expanded().contains(&abs(dir_a.clone())));
        assert!(!state.expanded().contains(&abs(dir_b)));
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(abs(dir_a).as_path())
        );
        assert!(state.selected_set().is_empty());
    });
}

#[gpui::test]
fn shift_click_extends_selection_range(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, file_a, file_b, file_c) = three_file_project(cx);

    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = ProjectTreePanel::new(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 行序 [根, a.txt, b.txt, c.txt]；行高为 ui_line()。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    // 先普通点击 a.txt（行 1）建立单选锚点。
    cx.simulate_click(
        point(px(10.), px(f32::from(row_height) * 1.0 + 1.)),
        Modifiers::default(),
    );
    cx.run_until_parked();
    // shift 点击 c.txt（行 3）：区间扩展为 {a, b, c}。
    cx.simulate_click(
        point(px(10.), px(f32::from(row_height) * 3.0 + 1.)),
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
        assert_eq!(
            state.selected_set(),
            &HashSet::from([
                abs(file_a.clone()),
                abs(file_b.clone()),
                abs(file_c.clone())
            ]),
            "shift 点击应把锚点到目标行之间的全部行收入集合"
        );
    });
}

#[gpui::test]
fn secondary_click_toggles_selection_membership(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, file_a, file_b, file_c) = three_file_project(cx);

    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = ProjectTreePanel::new(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    // 普通点击 a.txt（行 1）建立单选。
    cx.simulate_click(
        point(px(10.), px(f32::from(row_height) * 1.0 + 1.)),
        Modifiers::default(),
    );
    // secondary 点击 b.txt（行 2）与 c.txt（行 3）：逐项加入集合。
    cx.simulate_click(
        point(px(10.), px(f32::from(row_height) * 2.0 + 1.)),
        secondary,
    );
    cx.simulate_click(
        point(px(10.), px(f32::from(row_height) * 3.0 + 1.)),
        secondary,
    );
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
        assert_eq!(
            state.selected_set(),
            &HashSet::from([
                abs(file_a.clone()),
                abs(file_b.clone()),
                abs(file_c.clone())
            ]),
            "首次标记并入普通点击的首项，后续逐项加入多选集合"
        );
    });

    // 再次 secondary 点击 c.txt：移除标记，游标留在该行，并入的首项保留。
    cx.simulate_click(
        point(px(10.), px(f32::from(row_height) * 3.0 + 1.)),
        secondary,
    );
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected_set(),
            &HashSet::from([abs(file_a.clone()), abs(file_b.clone())])
        );
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(file_c.as_path())
        );
    });
}

#[gpui::test]
fn shift_down_keystroke_extends_selection_to_next_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, file_a, file_b, _file_c) = three_file_project(cx);

    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        let selected = file_a.clone();
        move |_, cx| {
            cx.bind_keys([KeyBinding::new(
                "shift-down",
                TreeSelectNextExtend,
                Some("ProjectTree && not_editing"),
            )]);
            let mut tree = ProjectTreePanel::new(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree.state.borrow_mut().select(abs(selected));
            tree
        }
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    cx.simulate_keystrokes("shift-down");

    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert_eq!(
            state.selected().map(AbsolutePathBuf::as_path),
            Some(file_b.as_path())
        );
        assert_eq!(
            state.selected_set(),
            &HashSet::from([abs(file_a.clone()), abs(file_b.clone())]),
            "shift-down 应把锚点到新游标的区间收入集合"
        );
    });
}

#[gpui::test]
fn trash_action_deletes_multiple_selected_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, file_a, file_b, file_c) = three_file_project(cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    let trashed_paths = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&trashed_paths);
    tree.update(cx, |tree, _| {
        tree.set_on_trash(Rc::new(move |path, _, _| {
            fs::remove_file(&path).expect("应删除测试文件");
            recorded.borrow_mut().push(path);
        }));
        let mut state = tree.state.borrow_mut();
        state.select(abs(file_a.clone()));
        state.toggle_selection(&abs(file_a.clone()));
        state.toggle_selection(&abs(file_b.clone()));
    });
    // 面板初始行重建异步完成，有效选中集才能从行模型解析。
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_trash(&TreeTrash, window, cx);
        });
        TestView
    });

    let trashed = trashed_paths.borrow().clone();
    assert_eq!(trashed.len(), 2, "应删除两条路径");
    assert!(trashed.contains(&file_a), "应包含 {}", file_a.display());
    assert!(trashed.contains(&file_b), "应包含 {}", file_b.display());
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

#[gpui::test]
fn project_tree_updates_when_worktree_snapshot_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (temp, project, _file_a, _file_b, _file_c) = three_file_project(cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // 新建条目经 Project 的扫描层进入快照，面板订阅快照变化自行更新。
    let file = abs(temp.path()).into_path_buf().join("new.txt");
    project.update(cx, |project, cx| {
        project.create_path(&file, false, cx).unwrap()
    });
    cx.run_until_parked();

    let contains_new_file = |cx: &mut TestAppContext| {
        cx.read_entity(&tree, |tree, _| {
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path.as_path() == file)
        })
    };
    assert!(contains_new_file(cx), "目录快照变化后应显示新文件");
}

// ═══ M3：剪贴板、粘贴与冲突确认 ═══════════════════════════

/// 构造含目标目录的测试项目：root/{a.txt, b.txt, dst/}，返回
/// (临时目录, project, root, a.txt, b.txt, dst)。
fn paste_project(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<Project>,
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
) {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file_a = root.join("a.txt");
    let file_b = root.join("b.txt");
    let target = root.join("dst");
    fs::write(&file_a, "a").expect("应创建测试文件");
    fs::write(&file_b, "b").expect("应创建测试文件");
    fs::create_dir(&target).expect("应创建目标目录");
    let project = test_project(root.clone(), cx);
    (directory, project, root, file_a, file_b, target)
}

#[gpui::test]
fn pasting_external_file_uses_selected_directory(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    let external = tempfile::tempdir().expect("应创建外部目录");
    let source = external.path().join("外部.txt");
    fs::write(&source, "导入内容").expect("应创建外部文件");
    let selected = target.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project, cx);
        tree.clipboard = Some(TreeClipboard::Copied(vec![abs(file_a)]));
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
        tree.handle_tree_paste(&TreePaste, window, cx);
    });
    cx.run_until_parked();

    assert_eq!(
        fs::read_to_string(target.join("外部.txt")).expect("应复制到选中目录"),
        "导入内容"
    );
    assert!(source.exists(), "外部源文件应保留");
    assert!(
        !target.join("a.txt").exists(),
        "系统文件输入应优先于旧的内部剪贴板"
    );
}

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
        let tree = ProjectTreePanel::new(project, cx);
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
        tree.handle_tree_paste(&TreePaste, window, cx);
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

/// 构造含三个文件与目标目录的拖拽测试项目：root/{a.txt, b.txt, c.txt, dst/}，返回
/// (临时目录, project, root, a.txt, b.txt, c.txt, dst)。
/// 行序固定为 [根, dst, a.txt, b.txt, c.txt]（目录先于文件），供点击/拖拽坐标计算。
fn drag_project(
    cx: &mut TestAppContext,
) -> (
    tempfile::TempDir,
    Entity<Project>,
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
    PathBuf,
) {
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file_a = root.join("a.txt");
    let file_b = root.join("b.txt");
    let file_c = root.join("c.txt");
    let target = root.join("dst");
    fs::write(&file_a, "a").expect("应创建测试文件");
    fs::write(&file_b, "b").expect("应创建测试文件");
    fs::write(&file_c, "c").expect("应创建测试文件");
    fs::create_dir(&target).expect("应创建目标目录");
    let project = test_project(root.clone(), cx);
    (directory, project, root, file_a, file_b, file_c, target)
}

#[gpui::test]
fn copy_paste_duplicates_files_into_selected_directory(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, target) = paste_project(cx);
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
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
            tree.handle_tree_copy(&TreeCopy, window, cx);
            let system_clipboard = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("复制项目条目应写入系统剪贴板");
            assert!(system_clipboard.contains(&file_a.to_string_lossy().to_string()));
            assert!(system_clipboard.contains(&file_b.to_string_lossy().to_string()));
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // 模拟进行中的异步传输：进度 0/3 与剪贴板单项不同，便于观察进度是否被新传输重置。
    tree.update(cx, |tree, _| {
        tree.active_transfer = Some((0, 3));
        tree.clipboard = Some(TreeClipboard::Copied(vec![abs(file_a.clone())]));
        tree.state.borrow_mut().select(abs(target.clone()));
    });
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_paste(&TreePaste, window, cx);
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
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(source_dir.clone()));
            tree.handle_tree_copy(&TreeCopy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // on_move 转发数据层 move_path（装配层注入的真实回调）。
    let project_for_move = project.clone();
    tree.update(cx, |tree, _| {
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
    });

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(file_a.clone()));
            tree.handle_tree_cut(&TreeCut, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(source.clone()));
            tree.handle_tree_copy(&TreeCopy, window, cx);
            // 选中文件行 a.txt：粘贴目标应取其父目录（根）。
            tree.state.borrow_mut().select(abs(anchor.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            let mut state = tree.state.borrow_mut();
            state.select(abs(file_a.clone()));
            state.toggle_selection(&abs(file_a.clone()));
            state.toggle_selection(&abs(file_b.clone()));
            drop(state);
            tree.handle_tree_copy(&TreeCopy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            let mut state = tree.state.borrow_mut();
            state.select(abs(file_a.clone()));
            state.toggle_selection(&abs(file_a.clone()));
            state.toggle_selection(&abs(file_b.clone()));
            drop(state);
            tree.handle_tree_copy(&TreeCopy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(file_a.clone()));
            tree.handle_tree_copy(&TreeCopy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            let mut state = tree.state.borrow_mut();
            state.select(abs(file_a.clone()));
            state.toggle_selection(&abs(file_a.clone()));
            state.toggle_selection(&abs(file_b.clone()));
            drop(state);
            tree.handle_tree_copy(&TreeCopy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
            TreeCancelConflict,
            Some("ProjectTree && conflict"),
        )]);
        let tree = ProjectTreePanel::new(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    // 行模型就绪后制造冲突会话。
    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_copy(&TreeCopy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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
    let tree = cx.new(|cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.select(abs(file_a.clone()));
        state.toggle_selection(&abs(file_a.clone()));
        state.toggle_selection(&abs(file_b.clone()));
    });
    cx.add_window_view(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_cut(&TreeCut, window, cx);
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
        tree.update(cx, |tree, cx| tree.handle_tree_copy(&TreeCopy, window, cx));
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
            TreeClearClipboard,
            Some("ProjectTree && not_editing"),
        )]);
        let tree = ProjectTreePanel::new(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| tree.handle_tree_cut(&TreeCut, window, cx));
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
            TreeClearClipboard,
            Some("ProjectTree && not_editing"),
        )]);
        let tree = ProjectTreePanel::new(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| tree.handle_tree_copy(&TreeCopy, window, cx));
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
            TreeClearClipboard,
            Some("ProjectTree && not_editing"),
        )]);
        let tree = ProjectTreePanel::new(project, cx);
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
            KeyBinding::new(
                "escape",
                TreeClearClipboard,
                Some("ProjectTree && not_editing"),
            ),
            KeyBinding::new(
                "escape",
                TreeCancelConflict,
                Some("ProjectTree && conflict"),
            ),
        ]);
        let tree = ProjectTreePanel::new(project, cx);
        tree.state.borrow_mut().select(abs(file_a.clone()));
        tree
    });
    cx.run_until_parked();

    // 行模型就绪后制造冲突会话。
    cx.update(|window, cx| {
        tree.update(cx, |tree, cx| {
            tree.handle_tree_copy(&TreeCopy, window, cx);
            tree.state.borrow_mut().select(abs(target.clone()));
            tree.handle_tree_paste(&TreePaste, window, cx);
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

// ═══ M4：树内拖拽移动 ═══════════════════════════════════

/// 模拟一次拖拽手势：按住源行 → 移动（越过拖拽阈值）→ 在目标行释放。
/// 行 i 的 y 坐标为 ui_line * i + 1（与既有点击测试的坐标约定一致）。
fn simulate_drag(cx: &mut VisualTestContext, from_row: usize, to_row: usize) {
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(from_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    // 小幅度移动越过拖拽阈值：发起拖拽。
    cx.simulate_mouse_move(
        point(px(14.), row_y(from_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    // 移动到目标行：触发目标行的 drag_over / on_drag_move。
    cx.simulate_mouse_move(
        point(px(10.), row_y(to_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    // 释放：触发目标行的 drop。
    cx.simulate_mouse_up(
        point(px(10.), row_y(to_row)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
}

#[gpui::test]
fn dropping_multi_selection_on_its_own_directory_cancels_entire_move(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, _file_c, target) = drag_project(cx);
    let move_count = Rc::new(Cell::new(0));
    let move_count_for_callback = Rc::clone(&move_count);
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project, cx);
        tree.set_on_move(Rc::new(move |_, _, _, _| {
            move_count_for_callback.set(move_count_for_callback.get() + 1);
            Ok(())
        }));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);
    cx.update(|_, cx| {
        tree.update(cx, |tree, cx| {
            let mut state = tree.state.borrow_mut();
            state.select(abs(target.clone()));
            state.toggle_selection(&abs(file_a.clone()));
            cx.notify();
        });
    });
    cx.run_until_parked();

    // 行序 [根, dst, a.txt, ...]。拖回起点，以及落到多选中的另一行都应取消。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let directory_row = point(px(10.), px(f32::from(row_height) + 1.));
    cx.simulate_mouse_down(directory_row, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(px(14.), directory_row.y),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(directory_row, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hover_expand_task.is_none())
        );
    });
    cx.executor().advance_clock(HOVER_EXPAND_DELAY * 2);
    cx.run_until_parked();
    cx.simulate_mouse_up(directory_row, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone()))
        );
    });
    simulate_drag(cx, 1, 1);
    simulate_drag(cx, 2, 2);
    simulate_drag(cx, 2, 1);
    assert_eq!(move_count.get(), 0);
    assert!(file_a.is_file());
    assert!(!target.join("a.txt").exists());
}

#[gpui::test]
fn dragging_file_does_not_consume_cut_clipboard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project, cx);
        tree.set_on_move(Rc::new(move |from, to, overwrite, cx| {
            project_for_move.update(cx, |project, cx| {
                project.move_path(&from, &to, overwrite, cx)
            })
        }));
        tree.clipboard = Some(TreeClipboard::Cut(vec![abs(file_c)]));
        tree
    });
    cx.run_until_parked();

    simulate_drag(cx, 2, 1);
    assert!(target.join("a.txt").is_file());
    assert!(!file_a.exists());
    cx.read_entity(&tree, |tree, _| {
        assert!(matches!(tree.clipboard, Some(TreeClipboard::Cut(_))));
    });
}

#[gpui::test]
fn dragging_external_file_into_directory_copies_it(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, target) = paste_project(cx);
    let external = tempfile::tempdir().expect("应创建外部目录");
    let source = external.path().join("拖入.txt");
    fs::write(&source, "拖入内容").expect("应创建外部文件");
    let (_tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project, cx));
    cx.run_until_parked();

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let position = point(px(10.), px(f32::from(row_height) + 1.));
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([source.clone()].into_iter().collect()),
    });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.run_until_parked();

    assert_eq!(
        fs::read_to_string(target.join("拖入.txt")).expect("应复制到放下目录"),
        "拖入内容"
    );
    assert!(source.exists(), "外部源文件应保留");
}

#[gpui::test]
fn external_drag_keeps_scrolling_at_edge_and_stops_on_exit(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建项目目录");
    for index in 0..100 {
        fs::write(
            directory.path().join(format!("file-{index:03}.txt")),
            "内容",
        )
        .expect("应创建项目文件");
    }
    let external = tempfile::tempdir().expect("应创建外部目录");
    let source = external.path().join("外部.txt");
    fs::write(&source, "外部内容").expect("应创建外部文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project, cx));
    cx.run_until_parked();

    let bounds = cx.update(|window, _| window.bounds());
    let position = point(px(10.), bounds.bottom_left().y - px(3.));
    cx.simulate_event(FileDropEvent::Entered {
        position,
        paths: ExternalPaths([source].into_iter().collect()),
    });
    cx.run_until_parked();
    let first_offset = cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_some(), "靠近底边应启动滚动任务");
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    cx.executor().advance_clock(Duration::from_millis(16));
    cx.run_until_parked();
    let next_offset = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert!(next_offset < first_offset, "指针不动时列表仍应继续向下滚动");

    let slow_position = point(px(10.), bounds.bottom_left().y - bounds.size.height * 0.1);
    cx.simulate_event(FileDropEvent::Pending {
        position: slow_position,
    });
    cx.run_until_parked();
    let before_next_tick = cx.read_entity(&tree, |tree, _| {
        assert_eq!(tree.drag_scroll_step, px(-5.));
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert_eq!(before_next_tick, next_offset, "更新速度不应重启滚动任务");
    cx.executor().advance_clock(DRAG_SCROLL_INTERVAL);
    cx.run_until_parked();
    let slowed_offset = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert_eq!(
        slowed_offset,
        next_offset - px(5.),
        "下一帧应采用新的滚动速度"
    );

    let center = point(px(10.), bounds.origin.y + bounds.size.height / 2.);
    cx.simulate_event(FileDropEvent::Pending { position: center });
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_none(), "离开边缘后应停止滚动");
    });
    cx.simulate_event(FileDropEvent::Pending { position });
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_some(), "回到边缘应重新启动滚动");
    });

    cx.simulate_event(FileDropEvent::Exited);
    cx.run_until_parked();
    let exit_offset = cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_none(), "外部拖拽离开后应停止滚动");
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    cx.executor().advance_clock(Duration::from_millis(32));
    cx.run_until_parked();
    let stopped_offset = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert_eq!(stopped_offset, exit_offset, "离开后滚动位置应保持不变");
}

#[gpui::test]
fn internal_drag_keeps_scrolling_at_edge(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建项目目录");
    for index in 0..100 {
        fs::write(
            directory.path().join(format!("file-{index:03}.txt")),
            "内容",
        )
        .expect("应创建项目文件");
    }
    let project = test_project(directory.path().to_path_buf(), cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project, cx));
    cx.run_until_parked();

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = px(f32::from(row_height) + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y),
        MouseButton::Left,
        Modifiers::default(),
    );
    let bounds = cx.update(|window, _| window.bounds());
    let edge = point(px(10.), bounds.bottom_left().y - px(3.));
    cx.simulate_mouse_move(edge, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let first_offset = cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_some(), "内部拖拽也应启动滚动任务");
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    cx.executor().advance_clock(Duration::from_millis(16));
    cx.run_until_parked();
    let next_offset = cx.read_entity(&tree, |tree, _| {
        tree.scroll_handle.0.borrow().base_handle.offset().y
    });
    assert!(next_offset < first_offset, "内部拖拽停在边缘时应继续滚动");

    cx.simulate_mouse_up(edge, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_scroll_task.is_none(), "放下后应停止滚动");
    });
}

#[gpui::test]
fn drag_file_into_directory_moves_it_via_move_pipeline(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, _file_b, target) = paste_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        // 装配层注入的真实回调：转发数据层 move_path。
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();

    // 行序 [根, dst, a.txt, b.txt]：拖 a.txt（行 2）放到 dst（行 1）。
    simulate_drag(cx, 2, 1);

    assert!(!file_a.exists(), "拖拽移动后源文件应消失");
    assert_eq!(
        fs::read_to_string(target.join("a.txt")).expect("应读取移动后的文件"),
        "a",
        "拖拽放下应把文件移入目标目录"
    );
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.conflict.is_none(), "无冲突放下不应进入会话");
        assert!(tree.drag_session.is_none(), "放下后拖拽会话应清理");
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone())),
            "放下不会改变目标目录的展开意图"
        );
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(target.as_path()),
            "目标仍折叠时游标应停在可见目录"
        );
    });
}

#[gpui::test]
fn drag_from_marked_row_moves_the_whole_multi_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, target) = paste_project(cx);
    let project_for_move = project.clone();
    // move 闭包捕获选中路径的克隆，原值留给闭包后的文件系统断言。
    let select_a = file_a.clone();
    let toggle_a = file_a.clone();
    let toggle_b = file_b.clone();
    let (_tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        // 多选 a.txt 与 b.txt（标记集合）。
        let mut state = tree.state.borrow_mut();
        state.select(abs(select_a));
        state.toggle_selection(&abs(toggle_a));
        state.toggle_selection(&abs(toggle_b));
        drop(state);
        tree
    });
    cx.run_until_parked();

    // 从已标记的 a.txt（行 2）拖起：载荷应为净化后的全部选中项。
    simulate_drag(cx, 2, 1);

    assert!(!file_a.exists() && !file_b.exists(), "多选各项都应被移动");
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归：按下即打开文件会在拖动时误开预览——打开文件经
/// reveal_active_path 的 select() 清空多选集合，选区拖拽随之中途退化为单项；
/// 拖动目录行也会误展开/折叠。修复后打开/展开动作延迟到 click（mouse_up
/// 未拖拽）派发，拖动不打开文件、不破坏选区。
#[gpui::test]
fn drag_does_not_open_file_preview_and_keeps_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let open_count = Rc::new(Cell::new(0));
    let callback_count = Rc::clone(&open_count);
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree.set_on_open_file(Rc::new(move |_, _, _, _| {
            callback_count.set(callback_count.get() + 1);
        }));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 多选 {a, b} 并完成渲染（普通点击 a 预览打开一次属正常点击行为），
    // 记录打开次数后从 a 行拖起放到 dst。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    let opened_before_drag = open_count.get();
    simulate_drag(cx, 2, 1);

    assert_eq!(open_count.get(), opened_before_drag, "拖动不应打开文件预览");
    assert!(!file_a.exists() && !file_b.exists(), "多选各项都应被移动");
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归：拖动目录行不应触发展开/折叠。
/// 展开/折叠动作在 click（mouse_up 未拖拽）派发，拖拽消费了 click 则不执行。
#[gpui::test]
fn drag_directory_row_does_not_toggle_expansion(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = directory.path().to_path_buf();
    let src = root.join("src");
    fs::create_dir(&src).expect("应创建源目录");
    fs::write(src.join("inner.txt"), "x").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 行序 [根, src]（src 折叠，子项不可见）：拖 src（行 1）放到根行（行 0）。
    simulate_drag(cx, 1, 0);

    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree.state.borrow().expanded().contains(&abs(src.clone())),
            "拖动目录行不应触发展开"
        );
    });
    assert!(src.join("inner.txt").is_file(), "目录不应被移动");
}

/// 缺陷回归：真实用户路径「先普通点击首项、再逐个 cmd 点击」建立多选后，
/// 从选中行拖起必须移动全部选中项。
///
/// 缺陷机理：旧实现中 `toggle_selection` 首次打标记时不把当前游标行并入集合，
/// 普通点击的首项（游标）留在集合之外；随后按下该行时 `in_set` 为假被收拢为单选，
/// 拖拽载荷也只含该行，表现为「多选拖拽只移动一项」。既有通过测试是手工把首项
/// 也 toggle 进集合构造的，与用户真实点击序列不一致，故未能暴露。
#[gpui::test]
fn drag_after_cmd_click_multi_selection_moves_all_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 行序 [根, dst, a, b, c]：真实点击序列——普通点击 a 后逐个 cmd 点击 b、c。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.simulate_click(point(px(10.), row_y(4)), secondary);
    cx.run_until_parked();

    // 从首个点选行（a，行 2）拖起放到 dst（行 1）：a 必须仍在多选集合内。
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.state
                .borrow()
                .is_in_selection_set(&abs(file_a.clone())),
            "普通点击的首项应随首次 cmd 点击并入多选集合"
        );
    });
    simulate_drag(cx, 2, 1);

    assert!(
        !file_a.exists() && !file_b.exists() && !file_c.exists(),
        "多选各项都应被移动，不应只移动拖起的一行"
    );
    assert!(
        target.join("a.txt").is_file()
            && target.join("b.txt").is_file()
            && target.join("c.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

#[gpui::test]
fn drag_uses_updated_selection_with_same_item_count(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();

    cx.simulate_click(point(px(10.), row_y(2)), secondary);
    cx.simulate_click(point(px(10.), row_y(4)), secondary);
    cx.run_until_parked();
    simulate_drag(cx, 3, 1);

    assert!(file_a.is_file(), "移出选区的文件不应被移动");
    assert!(!file_b.exists() && !file_c.exists(), "当前选区应随拖拽移动");
    assert!(
        target.join("b.txt").is_file() && target.join("c.txt").is_file(),
        "同数量的新选区应取代旧拖拽载荷"
    );
}

/// 缺陷回归：放下信任发起时冻结的载荷，拖拽期间选区如何变化都不影响移动清单。
///
/// 缺陷机理（用户可感知）：「选区还在、拖拽却只移动一项」的根因之一是旧实现放下时实时读 selected_set——拖拽期间集合被清空/剪枝后，被拖行不在集合内即退化为单项；
/// 而载荷（发起时所见）与行为（放下时）时基分裂。修复后载荷在渲染期冻结完整多选快照（与视觉同帧），发起与放下都信任它。
///
/// 时序设计：建立多选 {a, b} 并完成渲染（载荷冻结含两项）→ 从 a 拖起 → 拖拽移动中把集合清空（模拟拖拽期间任何选区变化，不 notify 使场景最极端） → 放下到 dst：仍应移动发起时载荷中的 {a, b}。
#[gpui::test]
fn drop_trusts_snapshot_frozen_at_drag_start(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    // 普通点击 a（行 2）+ cmd 点击 b（行 3）：建立多选 {a, b} 并完成渲染。
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected_set().len(),
            2,
            "预置：多选 {{a, b}}"
        );
    });

    // 从 a 行拖起（按下时 a 在集合内：实时判定保持多选，载荷冻结含两项）。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();

    // 拖拽移动中清空多选集合（不 notify，使「放下时实时读」的旧实现必然退化为单项）。
    tree.update(cx, |tree, _| {
        let mut state = tree.state.borrow_mut();
        state.toggle_selection(&abs(file_a.clone()));
        state.toggle_selection(&abs(file_b.clone()));
        assert!(state.selected_set().is_empty(), "预置：拖拽中集合被清空");
    });

    cx.simulate_mouse_up(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();

    assert!(
        !file_a.exists() && !file_b.exists(),
        "拖拽期间集合被清空，放下仍应移动发起时冻结的载荷，不得退化为单项"
    );
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归：未聚焦时首次 cmd 点击也应直接执行多选语义，后续拖拽移动全部选中项。
#[gpui::test]
fn drag_after_unfocused_first_cmd_click_moves_all_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let (_tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();
    // 不预先聚焦，模拟用户从编辑器转向项目树的真实入口。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), secondary);
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();

    // 从首项 a（行 2）拖起放到 dst（行 1）：a、b 都应被移动。
    simulate_drag(cx, 2, 1);

    assert!(
        !file_a.exists() && !file_b.exists(),
        "未聚焦首击选中的首项也应参与多选拖拽，不应只移动单项"
    );
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归：shift 点击建立区间多选后，从区间中部行拖起应移动整个区间。
#[gpui::test]
fn drag_after_shift_range_selection_moves_all_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, file_a, file_b, file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 普通点击 a（行 2）建立锚点，shift 点击 c（行 4）扩展区间 {a, b, c}。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(
        point(px(10.), row_y(4)),
        Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    cx.run_until_parked();

    // 从区间中部 b（行 3）拖起放到 dst（行 1）。
    simulate_drag(cx, 3, 1);

    assert!(
        !file_a.exists() && !file_b.exists() && !file_c.exists(),
        "shift 区间多选各项都应被移动"
    );
    assert!(
        target.join("a.txt").is_file()
            && target.join("b.txt").is_file()
            && target.join("c.txt").is_file(),
        "多选各项都应落入目标目录"
    );
}

/// 缺陷回归（间歇性线索）：首次多选拖拽成功后不重建面板，等待防抖刷新到期重建行模型，
/// 再次多选并拖拽仍应移动全部选中项——验证首次移动后的选区/行模型无状态残留。
#[gpui::test]
fn second_drag_after_successful_move_still_moves_multi_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    // 第一轮：普通点击 a（行 2）+ cmd 点击 b（行 3），拖到 dst（行 1）。
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    simulate_drag(cx, 2, 1);
    assert!(
        target.join("a.txt").is_file() && target.join("b.txt").is_file(),
        "首轮多选拖拽应移动全部选中项"
    );

    // 目录快照变化会自行重建行模型，选区键随之迁移或剪枝。
    cx.run_until_parked();

    // 拖拽成功后保持目标目录折叠；显式展开后再选两个已移入文件。
    cx.simulate_click(point(px(10.), row_y(1)), Modifiers::default());
    cx.run_until_parked();
    // 第二轮行序为 [根, dst, dst/a.txt, dst/b.txt]，拖回根目录行（行 0）。
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();
    simulate_drag(cx, 3, 0);

    assert!(
        file_a.is_file() && file_b.is_file(),
        "第二轮多选拖拽后文件应回到项目根，首次移动不得残留干扰状态"
    );
    assert!(
        !target.join("a.txt").exists() && !target.join("b.txt").exists(),
        "第二轮多选各项都应被移动，不应退化为单项"
    );
}

#[gpui::test]
fn drag_directory_into_its_own_subtree_is_rejected(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = directory.path().to_path_buf();
    let src = root.join("src");
    let inner = src.join("inner.txt");
    fs::create_dir(&src).expect("应创建源目录");
    fs::write(&inner, "inner").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let move_called = Rc::new(Cell::new(false));
    let callback_called = Rc::clone(&move_called);
    let (tree, cx) = cx.add_window_view({
        let src = src.clone();
        move |_, cx| {
            let mut tree = ProjectTreePanel::new(project.clone(), cx);
            tree.set_on_move(Rc::new(move |_, _, _, _| {
                callback_called.set(true);
                Ok(())
            }));
            // 展开 src 使 inner.txt 行可见；
            // 目录切换延迟到 click，拖拽不会触发，因而拖拽全程行序稳定。
            tree.state.borrow_mut().expand(abs(src));
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();

    // 行序 [根, src, src/inner.txt]：拖 src（行 1）放到 inner.txt（行 2）。
    simulate_drag(cx, 1, 2);

    assert!(!move_called.get(), "移入自身子树不应触发移动服务");
    assert!(inner.is_file(), "文件应保持原位");
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.conflict.is_none(), "非法落点不应进入冲突会话");
    });
}

#[gpui::test]
fn drag_hover_expansion_is_temporary_after_cancel_and_drop(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, target) = paste_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();

    // 拖起 a.txt（行 2）后悬停在折叠的 dst 行（行 1）上不释放。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(
        cx.read_entity(&tree, |tree, _| tree
            .drag_session
            .as_ref()
            .is_some_and(|session| session.hover_expand_task.is_some())),
        "悬停折叠目录行应调度展开计时器"
    );

    // 未到点：保持折叠。
    cx.executor().advance_clock(HOVER_EXPAND_DELAY / 2);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone())),
            "未到延迟时不应展开"
        );
    });

    // 到点：只在拖拽会话内临时展开，计时器清理。
    cx.executor().advance_clock(HOVER_EXPAND_DELAY / 2);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.temporary_expanded.contains(&abs(target.clone()))),
            "悬停约 500ms 后目录应在会话中临时展开"
        );
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone()))
        );
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hover_expand_task.is_none())
        );
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hovered_directory.is_none())
        );
    });
    cx.simulate_mouse_move(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_session.is_none());
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone()))
        );
        assert!(
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path == abs(target.clone()) && !row.expanded)
        );
    });

    // 再次拖到同一目录，悬停展开后成功放下，也应恢复用户的折叠意图。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.executor().advance_clock(HOVER_EXPAND_DELAY);
    cx.run_until_parked();
    cx.simulate_mouse_up(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(target.join("a.txt").is_file());
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.drag_session.is_none());
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone()))
        );
        assert!(
            tree.state
                .borrow()
                .rows()
                .iter()
                .any(|row| row.path == abs(target.clone()) && !row.expanded)
        );
    });
}

// ═══ 空白区域交互 ═══════════════════════════════════
//
// 列表按内容自适应高度（Infer），行数不足时行下方存在空白区域；
// 空白区域的交互语义统一为「视为项目根目录」：
// 左键点击清空选中并聚焦面板，右键以根为目标部署菜单，拖放以根为落点。

#[gpui::test]
fn clicking_blank_area_clears_selection_and_focuses_panel(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");
    let project = test_project(root, cx);
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = ProjectTreePanel::new(project, cx);
            // 展开根目录使文件行可见：仅 [根, a.txt] 两行，填不满面板。
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();

    // 先显式点击 a.txt（行 1）建立期望选中（首击聚焦并选中该行）。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    cx.simulate_click(
        point(px(10.), px(f32::from(row_height) + 1.)),
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(file.as_path()),
            "预置：点击行应选中该行"
        );
    });

    // 移走焦点，使「空白点击聚焦面板」的断言有判别力。
    cx.update(|window, cx| window.blur(cx));
    let focused_before = cx.update(|window, cx| tree.read(cx).focus.contains_focused(window, cx));
    assert!(!focused_before, "预置：失焦后面板不应处于聚焦态");

    // 点击行区域以下的空白：y 明显大于 行数(2) × 行高，x 在面板内。
    let blank = point(px(10.), px(f32::from(row_height) * 2. + 10.));
    cx.simulate_click(blank, Modifiers::default());
    cx.run_until_parked();

    // 空白点击：根容器（track_focus）获得焦点，选中（游标、集合、锚点）清空。
    let focused_after = cx.update(|window, cx| tree.read(cx).focus.is_focused(window));
    assert!(focused_after, "空白点击应聚焦面板根容器");
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(state.selected().is_none(), "空白点击应清空选中游标");
        assert!(state.selected_set().is_empty(), "空白点击应清空多选集合");
    });
}

/// 多选建立后点击行下方空白区域：多选集合被清空，
/// 随后从原选中行拖起的拖拽退化为单项移动（载荷从清空后的选中集派生）。
#[gpui::test]
fn blank_click_clears_multi_selection_before_drag(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let secondary = cx.update(|cx| Modifiers::secondary_key(cx));
    let (_temp, project, _root, file_a, file_b, _file_c, target) = drag_project(cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view(move |_, cx| {
        let mut tree = ProjectTreePanel::new(project.clone(), cx);
        tree.set_on_move(Rc::new(
            move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                project_for_move.update(cx, |project, cx| {
                    project.move_path(&from, &to, overwrite, cx)
                })
            },
        ));
        tree
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 行序 [根, dst, a, b, c]：普通点击 a（行 2）+ cmd 点击 b（行 3）建立多选。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.simulate_click(point(px(10.), row_y(3)), secondary);
    cx.run_until_parked();

    // 点击行下方空白（共 5 行，y 明显越过 5×行高）。
    cx.simulate_click(
        point(px(10.), px(f32::from(row_height) * 5. + 10.)),
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(
            !state.is_in_selection_set(&abs(file_a.clone())),
            "空白点击应清空多选集合（a 项）"
        );
        assert!(
            !state.is_in_selection_set(&abs(file_b.clone())),
            "空白点击应清空多选集合（b 项）"
        );
        assert!(state.selected().is_none(), "空白点击应清空选中游标");
    });

    // 空白点击后从 a（行 2）拖起放到 dst（行 1）：集合已清空，退化为单项移动。
    simulate_drag(cx, 2, 1);
    assert!(!file_a.exists(), "拖拽应移动被拖的 a.txt");
    assert!(file_b.exists(), "b.txt 已不在集合内，不应被移动");
    assert!(target.join("a.txt").is_file(), "a.txt 应落入目标目录");
    assert!(!target.join("b.txt").exists(), "b.txt 不应落入目标目录");
}

/// 从未点击任何行时面板无选中（渲染期不再兜底填首行）；空白点击保持空选中。
#[gpui::test]
fn panel_starts_unselected_and_blank_click_keeps_selection_empty(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let file = directory.path().join("a.txt");
    fs::write(&file, "hello").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = ProjectTreePanel::new(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();

    // 无点击历史：选中为空，不再有渲染期兜底。
    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(state.selected().is_none(), "无点击历史时不应有选中");
        assert!(state.selected_set().is_empty(), "多选集合应为空");
    });

    // 点击行区域以下的空白：保持空选中。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let blank = point(px(10.), px(f32::from(row_height) * 2. + 10.));
    cx.simulate_click(blank, Modifiers::default());
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        let state = tree.state.borrow();
        assert!(state.selected().is_none(), "空白点击后选中应保持为空");
        assert!(state.selected_set().is_empty(), "空白点击后多选集合应为空");
    });
}

/// 右键空白区域：以根为目标部署菜单，选中收拢为根。
#[gpui::test]
fn context_menu_opens_at_blank_area_as_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 先选中 a.txt（行 2），右键行下方空白（共 5 行，y 明显越过 5×行高）。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_down(
        point(px(10.), px(f32::from(row_height) * 5. + 10.)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    let menu = cx.read_entity(&tree, |tree, _| {
        let deployed = tree.context_menu.as_ref().expect("右键空白应部署菜单");
        assert_eq!(
            tree.state.borrow().selected().map(AbsolutePathBuf::as_path),
            Some(abs(root.clone()).as_path()),
            "右键空白应把选中收拢为项目根"
        );
        deployed.menu.clone()
    });
    cx.update(|window, cx| {
        assert!(
            menu.read(cx).focus_handle(cx).is_focused(window),
            "部署后焦点应在菜单面板"
        );
    });
}

/// 拖拽行放到空白区域：目标为项目根，条目移入根目录。
#[gpui::test]
fn dropping_on_blank_area_moves_entry_to_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = abs(directory.path()).into_path_buf();
    let target = root.join("dst");
    fs::create_dir(&target).expect("应创建目标目录");
    let file = target.join("a.txt");
    fs::write(&file, "a").expect("应创建测试文件");
    let project = test_project(root.clone(), cx);
    let project_for_move = project.clone();
    let (tree, cx) = cx.add_window_view({
        let project = project.clone();
        move |_, cx| {
            let mut tree = ProjectTreePanel::new(project, cx);
            tree.set_on_move(Rc::new(
                move |from: PathBuf, to: PathBuf, overwrite: bool, cx: &mut App| {
                    project_for_move.update(cx, |project, cx| {
                        project.move_path(&from, &to, overwrite, cx)
                    })
                },
            ));
            // 展开 dst 使 a.txt 可见：行序 [根, dst, a.txt]。
            tree.state.borrow_mut().expand(abs(target.clone()));
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 从 a.txt（行 2）拖起，越过拖拽阈值后移到行下方空白并释放。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    let blank = point(px(10.), px(f32::from(row_height) * 3. + 10.));
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(blank, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(blank, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();

    assert!(!file.exists(), "拖到空白应把 a.txt 移出原目录");
    assert!(
        root.join("a.txt").is_file(),
        "拖到空白应把 a.txt 移入项目根"
    );
}

/// 拖拽悬停折叠目录后移到空白区域：悬停展开计时被清掉，到期不展开旧行。
#[gpui::test]
fn drag_moving_to_blank_area_cancels_hover_expand(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, target) = paste_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();

    // 拖起 a.txt（行 2）后悬停在折叠的 dst 行（行 1）上：调度展开计时器。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(14.), row_y(2)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(10.), row_y(1)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(
        cx.read_entity(&tree, |tree, _| tree
            .drag_session
            .as_ref()
            .is_some_and(|session| session.hover_expand_task.is_some())),
        "悬停折叠目录行应调度展开计时器"
    );

    // 移到行下方空白（共 4 行，y 明显越过 4×行高）：悬停计时清掉。
    cx.simulate_mouse_move(
        point(px(10.), px(f32::from(row_height) * 4. + 10.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hover_expand_task.is_none()),
            "移到空白应清掉悬停展开计时"
        );
        assert!(
            tree.drag_session
                .as_ref()
                .is_some_and(|session| session.hovered_directory.is_none()),
            "移到空白应清掉悬停记录"
        );
    });

    // 越过延迟后：折叠目录不被展开。
    cx.executor().advance_clock(HOVER_EXPAND_DELAY * 2);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(
            !tree
                .state
                .borrow()
                .expanded()
                .contains(&abs(target.clone())),
            "移到空白后到期不应展开旧行"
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
            let mut tree = ProjectTreePanel::new(project, cx);
            let root = tree.roots.first().cloned().expect("测试项目应包含根目录");
            tree.state.borrow_mut().expand(root);
            tree.rebuild_rows(cx);
            tree
        }
    });
    cx.run_until_parked();

    // 点击行区域以下的空白，清空选中。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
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

// ═══ 右键菜单 ═══════════════════════════════════

/// 右键行部署菜单：右键行不在选中集时收拢为单选，焦点进入菜单面板。
#[gpui::test]
fn context_menu_opens_at_right_clicked_row(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    // 先单选 a.txt（行 2），右键 b.txt（行 3，不在选中集）。
    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_click(point(px(10.), row_y(2)), Modifiers::default());
    cx.run_until_parked();
    cx.simulate_mouse_down(
        point(px(10.), row_y(3)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    let menu = cx.read_entity(&tree, |tree, _| {
        let deployed = tree.context_menu.as_ref().expect("右键应部署菜单");
        assert_eq!(
            tree.state.borrow().selected().cloned(),
            Some(abs(file_b.clone())),
            "右键行不在选中集时应收拢为单选"
        );
        deployed.menu.clone()
    });
    cx.update(|window, cx| {
        assert!(
            menu.read(cx).focus_handle(cx).is_focused(window),
            "部署后焦点应在菜单面板"
        );
    });
}

/// 菜单开着时右键另一行：会话内换面（面板实体替换、焦点域转移），归还目标保持面板。
#[gpui::test]
fn context_menu_redeploy_switches_face_in_session(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    let right_click = |cx: &mut VisualTestContext, row: usize| {
        cx.simulate_mouse_down(
            point(px(10.), row_y(row)),
            MouseButton::Right,
            Modifiers::default(),
        );
        cx.run_until_parked();
    };

    right_click(cx, 2);
    let first_menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键 a.txt 应部署菜单")
            .menu
            .clone()
    });

    // 菜单开着时右键浮层外的行（菜单从行 2 向下展开，行 1 不被遮挡）：换面而不是先关再开。
    right_click(cx, 1);
    let second_menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("再次右键应部署新菜单")
            .menu
            .clone()
    });
    assert_ne!(
        first_menu.entity_id(),
        second_menu.entity_id(),
        "会话内换面应替换菜单面板实体"
    );
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.menu_host.is_open(), "换面应保持浮层会话打开");
    });
    cx.update(|window, cx| {
        assert!(
            second_menu.read(cx).focus_handle(cx).is_focused(window),
            "换面后焦点应转移到新菜单"
        );
    });

    // 取消新菜单：会话关闭，焦点还给首次打开时记录的面板。
    cx.dispatch_action(menu::Cancel);
    cx.run_until_parked();
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.context_menu.is_none(), "取消后菜单应清除");
        assert!(!tree.menu_host.is_open(), "取消后浮层会话应关闭");
    });
    cx.update(|window, cx| {
        assert!(
            tree.read(cx).focus_handle(cx).is_focused(window),
            "取消后焦点应还给面板"
        );
    });
}

/// 菜单确认在面板派发 Action：导航到「复制」确认后剪贴板更新、菜单关闭、焦点回面板。
#[gpui::test]
fn context_menu_confirm_runs_action_on_panel(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键应部署菜单")
            .menu
            .clone()
    });

    // 文件行菜单项序：新建(0) | 重命名(2) 剪切(3) 复制(4) 粘贴(5) | 删除(7)。
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        menu.select_next(&menu::SelectNext, window, cx);
        menu.select_next(&menu::SelectNext, window, cx);
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(4), "应导航到复制项");
        menu.confirm(&menu::Confirm, window, cx);
    });
    cx.run_until_parked();

    cx.read_entity(&tree, |tree, _| {
        assert!(tree.context_menu.is_none(), "确认后菜单应关闭");
        assert!(
            matches!(tree.clipboard, Some(TreeClipboard::Copied(_))),
            "确认复制应更新面板剪贴板"
        );
    });
    cx.update(|window, cx| {
        let focus = cx.read_entity(&tree, |tree, _| tree.focus.clone());
        assert!(focus.is_focused(window), "确认后焦点应回到面板");
    });
}

/// 根行菜单：重命名/剪切/复制/粘贴/删除禁用，「从项目移除」可用，导航只在可用项间移动。
#[gpui::test]
fn context_menu_root_row_disables_entry_actions(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, _root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(0)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键根行应部署菜单")
            .menu
            .clone()
    });

    // 根目录也可以在系统文件管理器中打开；路径复制和删除仍禁用。
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        assert_eq!(menu.selected_index(), Some(0), "首个可用项应为新建");
        // 重命名、传输和路径复制均禁用，系统文件管理器入口仍可用。
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(
            menu.selected_index(),
            Some(10),
            "根目录可在系统文件管理器中打开"
        );
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(12), "展开应可选");
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(13), "折叠应可选");
        // 删除对根行禁用；「从项目移除」可用：导航先到移除项。
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(
            menu.selected_index(),
            Some(17),
            "根行可从项目移除，删除仍禁用"
        );
        // 越过移除项后环绕回首项。
        menu.select_next(&menu::SelectNext, window, cx);
        assert_eq!(menu.selected_index(), Some(0), "导航应环绕回首项");
    });
}

/// 有键位绑定的菜单项显示快捷键尾注（重命名绑定 enter）。
#[gpui::test]
fn context_menu_entries_show_shortcuts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    cx.update(|cx| zcv_keymap::init(cx).expect("内置键位应可加载"));
    let (_temp, project, _root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();

    // 文件行第 2 项是重命名（绑定 enter）：尾注元素应渲染。
    assert!(
        cx.debug_bounds("context-menu-shortcut-2").is_some(),
        "有键位绑定的菜单项应显示快捷键尾注"
    );
}

/// 复制路径菜单项：确认后系统剪贴板收到对应文本，面板剪贴板会话不受影响。
#[gpui::test]
fn context_menu_copy_paths_to_system_clipboard(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_temp, project, root, _file_a, _file_b, _file_c, _target) = drag_project(cx);
    let file_a = root.join("a.txt");
    let (tree, cx) = cx.add_window_view(move |_, cx| ProjectTreePanel::new(project.clone(), cx));
    cx.run_until_parked();
    focus_tree(&tree, cx);

    let row_height = cx.update(|window, cx| tree_row_height(window, cx));
    let row_y = |row: usize| px(f32::from(row_height) * row as f32 + 1.);

    // 右键 a.txt（行 2）→ 导航到「复制相对路径」（第 8 项）确认。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("右键应部署菜单")
            .menu
            .clone()
    });
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        // 粘贴在无剪贴板时禁用被跳过：0→2→3→4→7→8 共 5 次。
        for _ in 0..5 {
            menu.select_next(&menu::SelectNext, window, cx);
        }
        assert_eq!(menu.selected_index(), Some(8), "应导航到复制相对路径项");
        menu.confirm(&menu::Confirm, window, cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("确认后系统剪贴板应有文本");
        assert_eq!(text, "a.txt", "相对路径应去掉项目根前缀");
    });

    // 再次右键 → 导航到「复制绝对路径」（第 7 项）确认。
    cx.simulate_mouse_down(
        point(px(10.), row_y(2)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    let menu = cx.read_entity(&tree, |tree, _| {
        tree.context_menu
            .as_ref()
            .expect("再次右键应重新部署菜单")
            .menu
            .clone()
    });
    menu.update_in(&mut *cx, |menu, window, cx| {
        menu.select_first(&menu::SelectFirst, window, cx);
        // 同上，0→2→3→4→7 共 4 次。
        for _ in 0..4 {
            menu.select_next(&menu::SelectNext, window, cx);
        }
        assert_eq!(menu.selected_index(), Some(7), "应导航到复制绝对路径项");
        menu.confirm(&menu::Confirm, window, cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("确认后系统剪贴板应有文本");
        assert_eq!(text, file_a.to_string_lossy(), "绝对路径应保留完整前缀");
    });
    // 复制路径只写系统剪贴板文本，不进入文件复制/剪切会话。
    cx.read_entity(&tree, |tree, _| {
        assert!(tree.clipboard.is_none(), "复制路径不应建立面板剪贴板会话");
    });
}
