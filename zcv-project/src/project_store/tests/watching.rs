use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    fs,
    rc::Rc,
    sync::Arc,
};

use gpui::{AppContext, TestAppContext};
use zcv_settings::{SettingsStore, UserSettings};

use super::{super::*, support::*};
use crate::test_support::{test_git_repo, test_languages, test_project};

const TINY_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;

fn external_watch_counts(project: &Entity<Project>, cx: &TestAppContext) -> Vec<usize> {
    project.read_with(cx, |project, _| {
        project
            .worktrees
            .external_watch_counts
            .values()
            .copied()
            .collect()
    })
}

#[gpui::test]
fn initial_file_watcher_error_is_buffered_until_workspace_subscribes(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.clone()],
            Arc::new(FailingWatcher::new()),
            test_languages(),
            cx,
        )
        .unwrap()
    });

    let errors = project.update(cx, |p, _| p.take_pending_file_watcher_errors());
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].operation, FileWatcherOperation::Add);
    assert_eq!(
        errors[0].path,
        normalize_for_comparison(&root).unwrap().into_path_buf()
    );
    assert_eq!(errors[0].error, "测试监听失败");
    assert!(
        project
            .update(cx, |p, _| p.take_pending_file_watcher_errors())
            .is_empty()
    );
}

#[gpui::test]
fn fs_events_refresh_git_status_for_changes_removals_and_rescan(cx: &mut TestAppContext) {
    init_settings(cx);
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    cx.run_until_parked();

    let status_of = |path: &Path, cx: &mut TestAppContext| {
        project.update(cx, |p, cx| git_status_for_path(p, path, cx))
    };

    // 1. 初始干净，修改后增量刷新。
    let tracked = root.join("tracked.txt");
    assert!(status_of(&tracked, cx).is_none());
    fs::write(&tracked, "已修改\n").unwrap();
    emit_fs_event(&project, &tracked, Some(PathEventKind::Changed), cx);
    assert!(status_of(&tracked, cx).unwrap().status.is_modified());

    // 2. 未跟踪文件创建与删除，定向刷新新增并清除旧状态。
    let scratch = root.join("scratch.txt");
    fs::write(&scratch, "临时\n").unwrap();
    emit_fs_event(&project, &scratch, Some(PathEventKind::Created), cx);
    assert!(status_of(&scratch, cx).is_some());
    fs::remove_file(&scratch).unwrap();
    emit_fs_event(&project, &scratch, Some(PathEventKind::Removed), cx);
    assert!(status_of(&scratch, cx).is_none());

    // 3. 失步期间出现的新文件由 Rescan 发现。
    let discovered = root.join("discovered-after-rescan.txt");
    fs::write(&discovered, "重新扫描发现\n").unwrap();
    assert!(status_of(&discovered, cx).is_none());
    emit_fs_event(&project, &root, Some(PathEventKind::Rescan), cx);
    assert!(status_of(&discovered, cx).is_some());
}

#[gpui::test]
fn worktree_snapshot_reconciles_changed_events_with_directory_contents(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "x").unwrap();
    let project = test_project(root.clone(), cx);
    let root_path = AbsolutePathBuf::canonicalize(&root).unwrap();
    project.update(cx, |p, cx| {
        p.request_expanded_directories(HashSet::from([root_path.clone()]), cx);
    });
    cx.run_until_parked();

    let entries_changed = Rc::new(Cell::new(0u32));
    let counter = entries_changed.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&project, move |_, event: &ProjectEvent, _| {
            if matches!(event, ProjectEvent::EntriesChanged) {
                counter.set(counter.get() + 1);
            }
        })
    });

    // 内容变化不改变条目集合，不发布快照变化。
    fs::write(&file, "y").unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Changed), cx);
    assert_eq!(entries_changed.get(), 0);

    // Changed 覆盖创建通知时仍应发现新条目。
    let new_file = root.join("b.txt");
    fs::write(&new_file, "z").unwrap();
    emit_fs_event(&project, &new_file, Some(PathEventKind::Changed), cx);
    assert_eq!(entries_changed.get(), 1);
    let paths: Vec<_> = cx.read_entity(&project, |p, _| {
        p.worktrees.entries[0]
            .snapshot
            .visible_entries(&HashSet::from([root_path.clone()]))
            .into_iter()
            .map(|e| e.path.into_path_buf())
            .collect()
    });
    assert!(paths.contains(&root_path.join("b.txt")));

    let renamed = root.join("c.txt");
    fs::rename(&new_file, &renamed).unwrap();
    emit_fs_event(&project, &renamed, Some(PathEventKind::Changed), cx);
    assert_eq!(entries_changed.get(), 2);

    fs::write(root.join("d.txt"), "目录变化通知").unwrap();
    emit_fs_event(&project, &root, Some(PathEventKind::Changed), cx);
    assert_eq!(entries_changed.get(), 3);

    fs::remove_file(&renamed).unwrap();
    emit_fs_event(&project, &renamed, Some(PathEventKind::Removed), cx);
    assert_eq!(entries_changed.get(), 4);
}

#[gpui::test]
fn changing_scan_exclusions_replaces_cached_directory_contents(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path()).unwrap();
    fs::write(root.join("hidden.txt"), "x").unwrap();
    let project = test_project(root.as_path().to_path_buf(), cx);
    let expanded = HashSet::from([root.clone()]);
    let has_hidden = |cx: &TestAppContext| {
        cx.read_entity(&project, |p, _| {
            p.worktrees.entries[0]
                .snapshot
                .visible_entries(&expanded)
                .iter()
                .any(|e| e.name == "hidden.txt")
        })
    };

    project.update(cx, |p, cx| {
        p.request_expanded_directories(expanded.clone(), cx)
    });
    cx.run_until_parked();
    assert!(has_hidden(cx));

    project.update(cx, |p, cx| {
        p.worktrees
            .update_exclusions(&["**/hidden.txt".to_string()], cx);
        p.request_expanded_directories(expanded.clone(), cx);
    });
    cx.run_until_parked();
    assert!(!has_hidden(cx));
}

#[gpui::test]
fn directory_and_rescan_events_reload_open_document(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let folder = root.join("nested");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("open.txt");
    fs::write(&file, "初始内容").unwrap();
    let project = test_project(root.to_path_buf(), cx);
    let buffer = open_buf(&project, &file, cx);

    for (event_path, kind, expected) in [
        (folder.as_path(), Some(PathEventKind::Changed), "目录事件"),
        (root, Some(PathEventKind::Rescan), "重新扫描"),
        (file.as_path(), None, "未知事件"),
    ] {
        fs::write(&file, expected).unwrap();
        emit_fs_event(&project, event_path, kind, cx);
        assert_eq!(buffer_text(&buffer, cx), expected);
        assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));
    }
}

#[gpui::test]
fn reload_waits_for_file_recreated_after_transient_read_failure(cx: &mut TestAppContext) {
    let (_dir, file, project, buffer) = setup_file("open.txt", "旧内容", cx);

    fs::remove_file(&file).unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Removed), cx);
    assert_eq!(buffer_text(&buffer, cx), "旧内容");

    // 没有第二条文件事件时，重试定时应收敛到重建内容。
    fs::write(&file, "重建内容").unwrap();
    cx.executor().advance_clock(RELOAD_RETRY_INITIAL);
    cx.run_until_parked();
    assert_eq!(buffer_text(&buffer, cx), "重建内容");
}

#[gpui::test]
fn removal_events_preserve_identity_across_recreate_and_atomic_replace(cx: &mut TestAppContext) {
    let (_dir, file, project, buffer) = setup_file("open.txt", "打开内容\n", cx);
    assert_eq!(buffer_text(&buffer, cx), "打开内容\n");

    // 暂时消失后重建：复用同一文档实体并更新内容。
    fs::remove_file(&file).unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Removed), cx);
    fs::write(&file, "重建内容\n").unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Created), cx);
    assert_eq!(open_buf(&project, &file, cx), buffer);
    assert_eq!(buffer_text(&buffer, cx), "重建内容\n");

    // 原子替换：Removed 交付时文件已存在，直接重载并复用原实体。
    fs::write(&file, "原子新内容").unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Removed), cx);
    assert_eq!(buffer_text(&buffer, cx), "原子新内容");
    assert_eq!(open_buf(&project, &file, cx), buffer);
}

#[gpui::test]
fn external_open_files_are_watched_and_released_on_close(cx: &mut TestAppContext) {
    init_settings(cx);
    let root = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    let file = external.path().join("outside.txt");

    for project in [
        empty_project(cx),
        test_project(root.path().to_path_buf(), cx),
    ] {
        fs::write(&file, "初始内容").unwrap();
        let buffer = open_buf(&project, &file, cx);
        assert_eq!(external_watch_counts(&project, cx), vec![1]);

        fs::write(&file, "外部更新").unwrap();
        emit_fs_event(&project, &file, Some(PathEventKind::Changed), cx);
        assert_eq!(buffer_text(&buffer, cx), "外部更新");

        drop(buffer);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(external_watch_counts(&project, cx).is_empty());
    }
}

#[gpui::test]
fn external_files_share_parent_watch_until_last_document_closes(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let first_path = dir.path().join("first.txt");
    let second_path = dir.path().join("second.txt");
    let image_path = dir.path().join("image.svg");
    fs::write(&first_path, "第一份").unwrap();
    fs::write(&second_path, "第二份").unwrap();
    fs::write(&image_path, TINY_SVG).unwrap();

    let project = empty_project(cx);
    let first = open_buf(&project, &first_path, cx);
    let second = open_buf(&project, &second_path, cx);
    assert_eq!(external_watch_counts(&project, cx), vec![2]);
    drop(first);
    cx.update(|_| {});
    assert_eq!(external_watch_counts(&project, cx), vec![1]);

    // 文本与图片文档共享同一父目录监听计数。
    let image = project
        .update(cx, |p, cx| p.open_image(&image_path, cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(external_watch_counts(&project, cx), vec![2]);
    drop(second);
    cx.update(|_| {});
    assert_eq!(external_watch_counts(&project, cx), vec![1]);
    drop(image);
    cx.update(|_| {});
    assert!(external_watch_counts(&project, cx).is_empty());
}

#[gpui::test]
fn root_watch_ownership_transfers_with_external_files(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path()).unwrap();
    let file = root.join("outside.txt");
    fs::write(&file, "内容").unwrap();

    // 1. 加入项目根接管外部监听；关闭文档后根仍保持监听。
    let watcher = Arc::new(TrackingWatcher::default());
    let project = cx.new(|cx| Project::empty_with_watcher(test_languages(), watcher.clone(), cx));
    let buffer = open_buf(&project, &file, cx);
    assert!(watcher.paths.lock().unwrap().contains(root.as_path()));
    project
        .update(cx, |p, cx| p.add_worktree(root.as_path().to_path_buf(), cx))
        .unwrap();
    drop(buffer);
    cx.update(|_| {});
    cx.run_until_parked();
    assert!(watcher.paths.lock().unwrap().contains(root.as_path()));
    project.read_with(cx, |p, _| {
        assert!(p.worktrees.external_document_watches.is_empty());
        assert!(p.worktrees.external_watch_counts.is_empty());
    });

    // 2. 移除项目根时，仍打开的文档接回外部监听；文档关闭后彻底释放。
    let buffer = open_buf(&project, &file, cx);
    project
        .update(cx, |p, cx| p.remove_worktree(root.as_path(), cx))
        .unwrap();
    assert!(watcher.paths.lock().unwrap().contains(root.as_path()));
    project.read_with(cx, |p, _| {
        assert_eq!(p.worktrees.external_document_watches.len(), 1);
        assert_eq!(p.worktrees.external_watch_counts.len(), 1);
    });

    // 3. 根监听注册失败时不夺走外部文档监听；移除根后文档仍保活，关闭后释放。
    *watcher.fail_add.lock().unwrap() = Some(root.as_path().to_path_buf());
    project
        .update(cx, |p, cx| p.add_worktree(root.as_path().to_path_buf(), cx))
        .unwrap();
    project.read_with(cx, |p, _| {
        assert_eq!(p.worktrees.external_document_watches.len(), 1);
    });
    project
        .update(cx, |p, cx| p.remove_worktree(root.as_path(), cx))
        .unwrap();
    assert!(watcher.paths.lock().unwrap().contains(root.as_path()));
    drop(buffer);
    cx.update(|_| {});
    cx.run_until_parked();
    assert!(watcher.paths.lock().unwrap().is_empty());
}

#[gpui::test]
async fn project_owns_scan_settings_without_a_tree_panel(cx: &mut TestAppContext) {
    let set_exclusions = |pattern: &str, cx: &mut TestAppContext| {
        cx.set_global(SettingsStore::new(UserSettings {
            file_scan_exclusions: vec![pattern.into()],
            ..UserSettings::default()
        }));
    };
    set_exclusions("**/hidden.txt", cx);
    let dir = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(dir.path())
        .unwrap()
        .into_path_buf();
    fs::write(root.join("hidden.txt"), "hidden").unwrap();
    fs::write(root.join("visible.txt"), "visible").unwrap();
    let project = test_project(root.clone(), cx);

    let files = project
        .read_with(cx, |p, cx| p.searchable_file_paths(cx))
        .await;
    assert_eq!(files, vec![root.join("visible.txt")]);

    set_exclusions("**/visible.txt", cx);
    cx.run_until_parked();
    let files = project
        .read_with(cx, |p, cx| p.searchable_file_paths(cx))
        .await;
    assert_eq!(files, vec![root.join("hidden.txt")]);
}

#[gpui::test]
fn external_removal_emits_document_deleted_after_grace_and_ignores_atomic_replace(
    cx: &mut TestAppContext,
) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let subdir = root.join("nested");
    fs::create_dir(&subdir).unwrap();

    let text_file = root.join("open.txt");
    let nested_file = subdir.join("inside.txt");
    let image_file = root.join("icon.svg");
    let replaced_file = root.join("replaced.txt");
    let dirty_file = root.join("dirty.txt");
    for (p, body) in [
        (&text_file, "正文"),
        (&nested_file, "目录内正文"),
        (&replaced_file, "旧内容"),
        (&dirty_file, "原文"),
    ] {
        fs::write(p, body).unwrap();
    }
    fs::write(&image_file, TINY_SVG).unwrap();

    let project = test_project(root, cx);
    let text_buf = open_buf(&project, &text_file, cx);
    let nested_buf = open_buf(&project, &nested_file, cx);
    let replaced_buf = open_buf(&project, &replaced_file, cx);
    let dirty_buf = open_buf(&project, &dirty_file, cx);
    let image_doc = project
        .update(cx, |p, cx| p.open_image(&image_file, cx))
        .unwrap();
    prepend_text(&dirty_buf, "未保存", cx);

    let deleted_buffers = Rc::new(RefCell::new(Vec::new()));
    let image_deleted = Rc::new(Cell::new(false));
    let mut subs = Vec::new();
    for (name, buf) in [
        ("text", &text_buf),
        ("nested", &nested_buf),
        ("replaced", &replaced_buf),
        ("dirty", &dirty_buf),
    ] {
        let log = Rc::clone(&deleted_buffers);
        subs.push(cx.update(|cx| {
            cx.subscribe(buf, move |_, event: &LanguageBufferEvent, _| {
                if *event == LanguageBufferEvent::FileDeleted {
                    log.borrow_mut().push(name);
                }
            })
        }));
    }
    let flag = Rc::clone(&image_deleted);
    subs.push(cx.update(|cx| {
        cx.subscribe(
            &image_doc,
            move |_, event: &crate::ImageDocumentEvent, _| {
                if *event == crate::ImageDocumentEvent::Deleted {
                    flag.set(true);
                }
            },
        )
    }));
    let _subs = subs;

    // 1. 原子替换：Removed 到达时文件仍在磁盘，不发射 FileDeleted。
    fs::write(&replaced_file, "新内容").unwrap();
    emit_fs_event(&project, &replaced_file, Some(PathEventKind::Removed), cx);
    cx.executor().advance_clock(RELOAD_RETRY_INITIAL);
    cx.run_until_parked();
    assert!(deleted_buffers.borrow().is_empty());

    // 2. 外部删除：宽限期前不宣判，宽限期后干净文本与图片发射删除事件，脏文本保留并标冲突。
    for p in [&text_file, &dirty_file, &image_file] {
        fs::remove_file(p).unwrap();
    }
    emit_fs_events(
        &project,
        [text_file, dirty_file, image_file]
            .into_iter()
            .map(|p| (p, Some(PathEventKind::Removed))),
        cx,
    );
    assert!(deleted_buffers.borrow().is_empty() && !image_deleted.get());

    cx.executor().advance_clock(RELOAD_RETRY_INITIAL);
    cx.run_until_parked();
    assert_eq!(*deleted_buffers.borrow(), vec!["text"]);
    assert!(image_deleted.get());
    assert!(dirty_buf.read_with(cx, |b, _| b.has_disk_conflict()));

    // 3. 外部删除整个目录：覆盖其下已打开文件并在宽限期后发射 FileDeleted。
    fs::remove_dir_all(&subdir).unwrap();
    emit_fs_event(&project, &subdir, Some(PathEventKind::Removed), cx);
    cx.executor().advance_clock(RELOAD_RETRY_INITIAL);
    cx.run_until_parked();
    assert_eq!(*deleted_buffers.borrow(), vec!["text", "nested"]);
}
