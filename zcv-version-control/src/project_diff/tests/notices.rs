use std::{fs, slice};

use gpui::{TestAppContext, px};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn renaming_files_reconciles_membership_before_loading(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    let tracked = root.join("text.txt");
    let untracked = root.join("untracked.txt");
    fs::write(&tracked, "changed\n").unwrap();
    fs::write(&untracked, "new\n").unwrap();
    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    let errors = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let observed = errors.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&view, move |_, event, _| {
            if let DiffViewEvent::Editor(EditorEvent::Error(error)) = event {
                observed.borrow_mut().push(error.clone());
            }
        })
    });
    cx.run_until_parked();

    for (old, name) in [
        (tracked, "renamed.txt"),
        (root.join("renamed.txt"), "renamed-again.txt"),
        (untracked, "renamed-new.txt"),
        (root.join("renamed-new.txt"), "renamed-new-again.txt"),
    ] {
        let new = root.join(name);
        let source = project.update(cx, |project, cx| project.open_buffer(&old, cx).unwrap());
        project.update(cx, |project, cx| {
            project.rename_path(&old, &new, cx).unwrap()
        });
        view.update(cx, |view, cx| {
            view.refresh_files(cx);
        });
        cx.run_until_parked();
        let relocated = project.update(cx, |project, cx| project.open_buffer(&new, cx).unwrap());
        assert_eq!(
            source.entity_id(),
            relocated.entity_id(),
            "重命名必须保留文档身份"
        );
        view.read_with(cx, |view, _| {
            assert!(matches!(
                view.document.content(&new),
                Some(FileContent::Text(_))
            ));
            assert!(!matches!(
                view.document.content(&old),
                Some(FileContent::Failed(_))
            ));
        });
        assert!(
            errors.borrow().is_empty(),
            "不应发布失效路径的加载错误：{:?}",
            errors.borrow()
        );
    }
}

#[gpui::test]
fn binary_files_remain_selectable_without_text_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    fs::write(root.join("keep.txt"), "原始内容\n").unwrap();
    run_in(&root, &["git", "add", "keep.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);

    fs::write(root.join("keep.txt"), "已暂存文本\n").unwrap();
    fs::write(root.join("staged.ico"), b"\0\0\x01\0\xff\xfe\0\x01").unwrap();
    run_in(&root, &["git", "add", "keep.txt", "staged.ico"]);
    fs::write(root.join("keep.txt"), "未暂存文本\n").unwrap();
    fs::write(root.join("untracked.icns"), b"icns\0\0\x01\0\xff\xfe").unwrap();

    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let staged = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project.clone(), cx));
    let unstaged = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    cx.run_until_parked();

    for view in [&staged, &unstaged] {
        view.update(cx, |view, cx| {
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let paths = snapshot
                .excerpts()
                .map(|excerpt| excerpt.display_path().to_path_buf())
                .collect::<Vec<_>>();
            assert_eq!(paths, vec![PathBuf::from("keep.txt")]);
            let binary = root.join(if view.kind == ProjectDiffKind::Staged {
                "staged.ico"
            } else {
                "untracked.icns"
            });
            assert!(
                view.document
                    .file_list()
                    .files
                    .iter()
                    .any(|file| file.path == binary)
            );
            view.move_to_path(binary.clone(), cx);
            assert_eq!(view.active_path(cx), Some(binary.clone()));
            assert!(matches!(
                view.document.content(&binary),
                Some(FileContent::Unsupported)
            ));
            assert!(!view.text_active(cx));
            assert!(view.as_searchable(&cx.entity(), cx).is_some());
            assert!(!view.can_save(cx));
            let serialized = view.serialized_pane_item(cx).unwrap();
            let SerializedPaneItem::Custom { state, .. } = serialized else {
                panic!("应持久化为差异标签");
            };
            assert_eq!(project_diff_state(&state).unwrap().1, Some(binary));
            view.move_to_path(root.join("keep.txt"), cx);
            assert!(view.text_active(cx));
            assert_eq!(
                view.editor.read(cx).excerpt_location(cx).unwrap().path,
                root.join("keep.txt")
            );
        });
    }
    for name in ["staged.ico", "untracked.icns"] {
        assert!(store.read_with(cx, |store, _| {
            store.status_for_path(&root.join(name)).is_some()
        }));
    }
}

#[gpui::test]
fn unstaged_diff_switches_notice_and_text_when_content_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("tracked.txt");
    fs::write(&path, "原始内容\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(&path, "修改内容\n").unwrap();

    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .excerpts()
                .count(),
            1
        );
    });

    fs::write(&path, b"binary\0content").unwrap();
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .excerpts()
                .count(),
            0
        );
    });
    assert!(store.read_with(cx, |store, _| store.status_for_path(&path).is_some()));

    fs::write(&path, "再次修改\n").unwrap();
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .excerpts()
                .count(),
            1
        );
    });
}

#[gpui::test]
fn staged_diff_tracks_revision_text_support_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("tracked.txt");
    fs::write(&path, "原始内容\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(&path, "已暂存修改\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);

    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    cx.run_until_parked();
    cx.run_until_parked();
    let excerpt_count = |view: &Entity<DiffView>, cx: &mut TestAppContext| {
        view.update(cx, |view, cx| {
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .excerpts()
                .count()
        })
    };
    assert_eq!(excerpt_count(&view, cx), 1);

    fs::write(&path, b"binary\0content").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(excerpt_count(&view, cx), 0);
    assert!(store.read_with(cx, |store, _| store.status_for_path(&path).is_some()));

    fs::write(&path, "重新暂存文本\n").unwrap();
    run_in(&root, &["git", "add", "tracked.txt"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(excerpt_count(&view, cx), 1);
}

#[gpui::test]
fn empty_project_diff_renders_focusable_notice(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let project = test_project(directory.path().to_path_buf(), cx);
    let (view, cx) =
        cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    cx.run_until_parked();
    let _ = cx.refresh();
    cx.update(|_, _| {});
    cx.run_until_parked();

    let focus = cx.read_entity(&view, |view, cx| {
        assert!(view.document.file_list().files.is_empty());
        assert!(view.focus_handle(cx) == view.empty_focus);
        assert!(
            view.editor.read(cx).cursor_text(cx).is_empty(),
            "无变更文件时底栏不应显示光标行列"
        );
        view.focus_handle(cx)
    });
    assert!(
        cx.debug_bounds("empty-project-diff-view").is_some(),
        "空项目差异应显示明确空状态"
    );
    assert!(
        cx.debug_bounds("project-diff-view").is_none(),
        "空项目差异不应渲染 Editor"
    );
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.update(|window, _| {
        assert!(focus.is_focused(window), "空白区域仍应能持有 Item 焦点");
    });
}

#[gpui::test]
fn unsupported_revisions_and_working_files_keep_file_navigation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    fs::write(root.join("old.bin"), b"old\0binary").unwrap();
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-qm", "二进制基准"]);
    fs::remove_file(root.join("old.bin")).unwrap();
    run_in(&root, &["git", "add", "old.bin"]);
    fs::write(root.join("index.dat"), [0x80, 0xff]).unwrap();
    run_in(&root, &["git", "add", "index.dat"]);
    fs::write(root.join("working.dat"), [0x80, 0xff]).unwrap();
    let project = test_project(root.clone(), cx);
    let staged = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project.clone(), cx));
    let unstaged = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    for (view, name) in [
        (&staged, "old.bin"),
        (&staged, "index.dat"),
        (&unstaged, "working.dat"),
    ] {
        view.update(cx, |view, cx| {
            let path = root.join(name);
            view.move_to_path(path.clone(), cx);
            assert_eq!(
                view.editor.read(cx).active_file_block_path(cx),
                Some(path.clone())
            );
            assert_eq!(view.active_path(cx), Some(path));
            assert!(!view.text_active(cx));
        });
    }
    assert!(
        !root.join("old.bin").is_file(),
        "删除文件不能提供默认应用打开入口"
    );
}

#[gpui::test]
fn conflict_notice_distinguishes_unsupported_failure_and_retry(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) =
        repository_with_files(&[("binary.dat", b"binary\0"), ("missing.txt", b"base\n")]);
    mark_conflicted(&root, &["binary.dat", "missing.txt"]);
    let binary = root.join("binary.dat");
    let missing = root.join("missing.txt");
    fs::remove_file(&missing).unwrap();
    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Conflict, project, cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(
            view.document.file_list().files.len(),
            2,
            "实际成员：{:?}",
            view.document.file_list()
        );
        assert_eq!(
            view.document.content(&binary),
            Some(&FileContent::Unsupported)
        );
        assert!(matches!(
            view.document.content(&missing),
            Some(FileContent::Failed(_))
        ));
        assert!(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .excerpts()
                .next()
                .is_none()
        );
        view.move_to_path(missing.clone(), cx);
    });
    fs::write(&missing, "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n").unwrap();
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(std::slice::from_ref(&missing), cx)
    });
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert!(view.text_active(cx));
        assert_eq!(view.active_path(cx), Some(missing));
        assert_eq!(
            view.document.file_list().files.len(),
            2,
            "实际成员：{:?}",
            view.document.file_list()
        );
    });
    run_in(&root, &["git", "add", "binary.dat", "missing.txt"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join(".git/index")], cx)
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert!(view.document.file_list().files.is_empty());
        assert!(
            view.document.file_buffers(cx).is_empty(),
            "退出集合应释放冲突源文档"
        );
        assert!(view.active_path(cx).is_none());
        assert!(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .excerpts()
                .next()
                .is_none(),
            "冲突集合清空时必须移除旧投影"
        );
    });
}

#[gpui::test]
fn late_loads_preserve_notice_and_live_editor_navigation_selects_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    fs::write(root.join("text.txt"), "changed\n").unwrap();
    fs::write(root.join("binary.dat"), b"binary\0").unwrap();
    fs::write(root.join("other.txt"), "other\n").unwrap();
    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    view.update(cx, |view, cx| {
        view.move_to_path(root.join("text.txt"), cx);
        view.move_to_path(root.join("binary.dat"), cx);
    });
    cx.run_until_parked();
    let editor = view.read_with(cx, |view, cx| {
        assert_eq!(view.active_path(cx), Some(root.join("binary.dat")));
        assert!(!view.text_active(cx));
        assert!(view.pending_navigation.is_none());
        assert_eq!(
            view.editor.read(cx).active_file_block_path(cx),
            Some(root.join("binary.dat"))
        );
        view.editor.clone()
    });
    view.update(cx, |view, cx| view.refresh_files(cx));
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert_eq!(view.active_path(cx), Some(root.join("binary.dat")))
    });
    editor.update(cx, |editor, cx| {
        <Editor as Item>::navigate_to_byte_range(editor, 0..0, cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(view.active_path(cx), Some(root.join("other.txt")));
        assert!(view.text_active(cx));
        view.move_to_path(root.join("text.txt"), cx);
        assert!(view.text_active(cx));
        assert_eq!(view.editor.entity_id(), editor.entity_id());
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let offset = snapshot
            .excerpts()
            .find(|excerpt| excerpt.path() == root.join("other.txt"))
            .unwrap()
            .output_range()
            .start()
            .get();
        view.editor.update(cx, |editor, cx| {
            <Editor as Item>::navigate_to_byte_range(editor, offset..offset, cx);
        });
    });
    cx.run_until_parked();
    view.read_with(cx, |view, cx| {
        assert_eq!(view.active_path(cx), Some(root.join("other.txt")))
    });
}

#[gpui::test]
fn notice_file_actions_stage_and_unstage_without_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    let path = root.join("binary.dat");
    fs::write(&path, b"binary\0").unwrap();
    let project = test_project(root.clone(), cx);
    let unstaged = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    let staged = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    cx.run_until_parked();
    unstaged.update(cx, |view, cx| {
        view.move_to_path(path.clone(), cx);
        assert!(!view.text_active(cx));
        view.toggle_file_staged(&path, GitHunkOperation::Stage, cx);
    });
    cx.run_until_parked();
    staged.update(cx, |view, cx| {
        assert!(
            view.document
                .file_list()
                .files
                .iter()
                .any(|file| file.path == path)
        );
        assert!(matches!(
            view.document.content(&path),
            Some(&FileContent::Unsupported)
        ));
        view.toggle_file_staged(&path, GitHunkOperation::Unstage, cx);
    });
    cx.run_until_parked();
    unstaged.read_with(cx, |view, _| {
        assert!(
            view.document
                .file_list()
                .files
                .iter()
                .any(|file| file.path == path)
        )
    });
    staged.read_with(cx, |view, cx| {
        assert!(view.document.file_list().files.is_empty());
        assert!(view.active_path(cx).is_none());
        assert!(view.pending_navigation.is_none());
    });
}

#[gpui::test]
fn notice_switch_preserves_dirty_documents_after_projection_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    let path = root.join("text.txt");
    fs::write(&path, "changed\n").unwrap();
    fs::write(root.join("binary.dat"), b"binary\0").unwrap();
    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    let source = view.read_with(cx, |view, cx| {
        view.file_buffers(cx)
            .into_iter()
            .find(|(_, file)| file == &path)
            .unwrap()
            .0
    });
    source.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "unsaved\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.move_to_path(root.join("binary.dat"), cx);
        assert!(view.is_dirty(cx));
        assert!(view.can_save(cx), "保存能力应包含退出投影后仍承载的脏源");
    });
    fs::write(&path, b"disk\0binary").unwrap();
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert!(matches!(
            view.document.content(&path),
            Some(&FileContent::Unsupported)
        ));
        assert!(view.is_dirty(cx));
        let buffers = view.file_buffers(cx);
        assert!(
            buffers
                .iter()
                .any(|(buffer, file)| file == &path && buffer.entity_id() == source.entity_id()),
            "关闭仍应消费移出投影的真实文档"
        );
        assert_eq!(
            fs::read(&path).unwrap(),
            b"disk\0binary",
            "说明页切换不能保存隐藏文本"
        );
    });
}

#[gpui::test]
fn text_without_hunks_shows_notice_instead_of_previous_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    run_in(&root, &["git", "update-index", "--chmod=+x", "text.txt"]);
    fs::write(root.join("other.txt"), "added\n").unwrap();
    run_in(&root, &["git", "add", "other.txt"]);
    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Staged, project, cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.move_to_path(root.join("other.txt"), cx);
        assert!(view.text_active(cx));
        view.move_to_path(root.join("text.txt"), cx);
        assert_eq!(
            view.editor.read(cx).active_file_block_path(cx),
            Some(root.join("text.txt"))
        );
        assert!(!view.text_active(cx));
        assert_eq!(view.active_path(cx), Some(root.join("text.txt")));
        assert!(!view.can_save(cx));
    });

    for content in ["changed\n", "base\n"] {
        fs::write(root.join("text.txt"), content).unwrap();
        run_in(&root, &["git", "add", "text.txt"]);
        run_in(&root, &["git", "update-index", "--chmod=+x", "text.txt"]);
        store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(&[root.join(".git/index")], cx)
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            let path = root.join("text.txt");
            assert_eq!(view.active_path(cx), Some(path.clone()));
            if content == "base\n" {
                assert_eq!(view.editor.read(cx).active_file_block_path(cx), Some(path));
                assert!(!view.text_active(cx));
            } else {
                assert_eq!(
                    view.editor.read(cx).excerpt_location(cx).unwrap().path,
                    path
                );
                assert!(view.text_active(cx));
            }
        });
    }
}

#[gpui::test]
fn restored_notice_reloads_content_and_closing_cancels_view_assembly(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    let path = root.join("binary.dat");
    fs::write(&path, b"binary\0").unwrap();
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    cx.run_until_parked();
    let state = view.update(cx, |view, cx| {
        view.move_to_path(path.clone(), cx);
        let Some(SerializedPaneItem::Custom { state, .. }) = view.serialized_pane_item(cx) else {
            panic!("应保存差异视图状态");
        };
        state
    });
    let weak = view.downgrade();
    view.update(cx, |view, cx| view.refresh_files(cx));
    drop(view);
    cx.run_until_parked();
    assert!(weak.upgrade().is_none(), "视图装配任务不得延长视图生命周期");
    let (kind, selected) = project_diff_state(&state).unwrap();
    let restored = cx.new(|cx| DiffView::new(kind, project, cx));
    restored.update(cx, |view, cx| view.move_to_path(selected.unwrap(), cx));
    cx.run_until_parked();
    restored.read_with(cx, |view, cx| {
        assert_eq!(view.active_path(cx), Some(path.clone()));
        assert!(matches!(
            view.document.content(&path),
            Some(&FileContent::Unsupported)
        ));
        assert!(!view.text_active(cx));
    });
}

#[gpui::test]
fn closing_notice_saves_dirty_documents_that_left_the_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings {
        autosave: zcv_settings::AutosaveSetting::OnWindowChange,
        ..UserSettings::default()
    }));
    let (_directory, root) = notice_repository();
    let path = root.join("text.txt");
    fs::write(&path, "changed\n").unwrap();
    fs::write(root.join("binary.dat"), b"binary\0").unwrap();
    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    let (pane, visual) = cx.add_window_view(move |_, cx| zcv_workspace::Pane::new(project, cx));
    visual.update(|window, cx| {
        pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(view.clone()), false, window, cx);
        });
    });
    visual.run_until_parked();
    let source = view.read_with(visual, |view, cx| {
        view.file_buffers(cx)
            .into_iter()
            .find(|(_, file)| file == &path)
            .unwrap()
            .0
    });
    source.update(&mut *visual, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "unsaved\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    view.update(&mut *visual, |view, cx| {
        view.move_to_path(root.join("binary.dat"), cx)
    });
    run_in(&root, &["git", "add", "text.txt"]);
    store.update(&mut *visual, |store, cx| {
        store.refresh_statuses_for_paths(slice::from_ref(&path), cx)
    });
    visual.run_until_parked();
    view.update(&mut *visual, |view, cx| {
        assert!(
            !view
                .document
                .file_list()
                .files
                .iter()
                .any(|file| file.path == path)
        );
        assert!(view.is_dirty(cx));
        assert!(view.can_save(cx), "保存能力应包含退出投影后仍承载的脏源");
        assert!(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx))
                .excerpts()
                .next()
                .is_none()
        );
    });
    visual.refresh().unwrap();
    visual.update(|window, cx| window.focus(&view.read(cx).focus_handle(cx), cx));
    visual.dispatch_action(zcv_actions::CloseTab);
    visual.run_until_parked();
    pane.read_with(visual, |pane, _| assert!(pane.is_empty()));
    assert_eq!(fs::read_to_string(&path).unwrap(), "unsaved\nchanged\n");
    assert!(!source.read_with(visual, |source, _| source.is_dirty()));
}

#[gpui::test]
fn text_and_unsupported_files_remain_in_one_continuous_change_list(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_directory, root) = notice_repository();
    fs::write(root.join("a.txt"), "first\n").unwrap();
    fs::write(root.join("b.bin"), b"binary\0").unwrap();
    fs::write(root.join("c.txt"), "last\n").unwrap();
    let project = test_project(root.clone(), cx);
    let (view, visual) =
        cx.add_window_view(move |_, cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    visual.run_until_parked();
    visual.refresh().unwrap();
    let header_a = visual
        .debug_bounds("file-header-a.txt")
        .expect("文本文件 a 应在列表内");
    let header_b = visual
        .debug_bounds("file-header-b.bin")
        .expect("二进制文件应在相同列表内");
    assert!(
        visual.debug_bounds("unsupported-file-content").is_some(),
        "变更正文必须复用独立 tab 的不支持文件默认内容"
    );
    let header_c = visual
        .debug_bounds("file-header-c.txt")
        .expect("文本文件 c 应在列表内");
    assert!(
        header_a.top() < header_b.top() && header_b.top() < header_c.top(),
        "文件条目按变更树顺序连续排列"
    );
    visual.simulate_click(header_b.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    view.read_with(visual, |view, cx| {
        assert_eq!(view.active_path(cx), Some(root.join("b.bin")));
        assert!(!view.can_save(cx));
        assert_eq!(
            view.file_buffers(cx).len(),
            2,
            "说明条目不能创建伪文本 Buffer"
        );
    });
    visual.refresh().unwrap();
    assert!(visual.debug_bounds("file-header-a.txt").is_some());
    assert!(visual.debug_bounds("file-header-c.txt").is_some());
    let typography = visual.update(|window, cx| zcv_workspace::typography_for_window(window, cx));
    visual.simulate_click(
        gpui::point(
            header_a.left() + px(100.),
            header_a.bottom() + typography.content_line() / 2.,
        ),
        gpui::Modifiers::default(),
    );
    visual.run_until_parked();
    view.read_with(visual, |view, cx| {
        assert_eq!(view.active_path(cx), Some(root.join("a.txt")));
        assert!(view.text_active(cx));
    });
    let grouping = view.read_with(visual, |view, cx| {
        view.project.read(cx).git_store().read(cx).diff_grouping()
    });
    grouping.update(&mut *visual, |mode, cx| {
        *mode = DiffGrouping::Role;
        cx.notify();
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    let mut top = |name| visual.debug_bounds(name).unwrap().top();
    assert!(top("file-header-b.bin") < top("file-header-a.txt"));
    assert!(top("file-header-a.txt") < top("file-header-c.txt"));
}
