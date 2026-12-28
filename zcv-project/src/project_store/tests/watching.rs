use std::{collections::HashSet, fs, sync::Arc};

use gpui::{AppContext, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::ByteOffset;

use super::{super::*, support::*};
use crate::test_support::{TestWatcher, test_git_repo, test_languages, test_project};

#[gpui::test]
fn initial_file_watcher_error_is_buffered_until_workspace_subscribes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = directory.path().to_path_buf();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.clone()],
            Arc::new(FailingWatcher::new()),
            test_languages(),
            cx,
        )
        .expect("测试项目根目录应可规范化")
    });

    let errors = project.update(cx, |project, _| project.take_pending_file_watcher_errors());

    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].operation, FileWatcherOperation::Add);
    assert_eq!(
        errors[0].path,
        normalize_for_comparison(&root).unwrap().into_path_buf()
    );
    assert_eq!(errors[0].error, "测试监听失败");
    assert!(
        project
            .update(cx, |project, _| {
                project.take_pending_file_watcher_errors()
            })
            .is_empty()
    );
}

#[gpui::test]
fn fs_events_trigger_incremental_git_status_refresh(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    cx.run_until_parked();

    // 初始扫描后文件干净，无 git 状态。
    let file = root.join("tracked.txt");
    assert!(
        project
            .update(cx, |project, cx| git_status_for_path(project, &file, cx))
            .is_none()
    );

    // 文件被外部修改 → fs 事件 → 增量刷新。
    fs::write(&file, "已修改\n").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![
                PathEvent::new(file.clone(), Some(PathEventKind::Changed))
                    .expect("测试事件路径应为绝对路径"),
            ],
            cx,
        );
    });
    cx.run_until_parked();

    let entry = project
        .update(cx, |project, cx| git_status_for_path(project, &file, cx))
        .expect("应有 git 状态");
    assert!(entry.status.is_modified());
}

#[gpui::test]
fn worktree_snapshot_reconciles_changed_events_with_directory_contents(cx: &mut TestAppContext) {
    use std::{cell::Cell, rc::Rc};

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = directory.path().to_path_buf();
    let file = root.join("a.txt");
    fs::write(&file, "x").expect("应创建文件");
    let project = test_project(root.clone(), cx);
    let root_path = AbsolutePathBuf::canonicalize(&root).unwrap();
    project.update(cx, |project, cx| {
        project.request_expanded_directories(HashSet::from([root_path.clone()]), cx);
    });
    cx.run_until_parked();

    let entries_changed = Rc::new(Cell::new(0u32));
    let counter = entries_changed.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&project, move |_, event: &ProjectEvent, _| {
            if matches!(event, ProjectEvent::EntriesChanged) {
                counter.set(counter.get() + 1);
            }
        })
    });

    // 内容事件使目录失效，但核对后条目不变，不发布快照变化。
    fs::write(&file, "y").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(file.clone(), Some(PathEventKind::Changed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(entries_changed.get(), 0, "内容变化不应触发条目快照变化");

    // 创建通知被后续写入覆盖时，Changed 仍须让扫描层发现新条目。
    let new_file = root.join("b.txt");
    fs::write(&new_file, "z").expect("应创建文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(new_file.clone(), Some(PathEventKind::Changed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        entries_changed.get(),
        1,
        "Changed 事件也应使新增条目进入快照"
    );
    let paths = cx.read_entity(&project, |project, _| {
        project.worktrees.entries[0]
            .snapshot
            .visible_entries(&HashSet::from([root_path.clone()]))
            .into_iter()
            .map(|entry| entry.path.into_path_buf())
            .collect::<Vec<_>>()
    });
    assert!(paths.contains(&root_path.join("b.txt")));

    let renamed = root.join("c.txt");
    fs::rename(&new_file, &renamed).unwrap();
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(renamed.clone(), Some(PathEventKind::Changed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(entries_changed.get(), 2, "重命名后的目录内容应进入快照");

    let child = root.join("d.txt");
    fs::write(&child, "目录变化通知").unwrap();
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(root.clone(), Some(PathEventKind::Changed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(entries_changed.get(), 3, "目录 Changed 也应核对其子项");

    fs::remove_file(&renamed).unwrap();
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(renamed.clone(), Some(PathEventKind::Removed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(entries_changed.get(), 4, "删除后应发布条目快照变化");
}

#[gpui::test]
fn changing_scan_exclusions_replaces_cached_directory_contents(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path()).unwrap();
    fs::write(root.join("hidden.txt"), "x").unwrap();
    let project = test_project(root.as_path().to_path_buf(), cx);
    let expanded = HashSet::from([root.clone()]);
    project.update(cx, |project, cx| {
        project.request_expanded_directories(expanded.clone(), cx);
    });
    cx.run_until_parked();
    assert!(cx.read_entity(&project, |project, _| {
        project.worktrees.entries[0]
            .snapshot
            .visible_entries(&expanded)
            .iter()
            .any(|entry| entry.name == "hidden.txt")
    }));

    project.update(cx, |project, cx| {
        project
            .worktrees
            .update_exclusions(&["**/hidden.txt".to_string()], cx);
        project.request_expanded_directories(expanded.clone(), cx);
    });
    cx.run_until_parked();
    assert!(!cx.read_entity(&project, |project, _| {
        project.worktrees.entries[0]
            .snapshot
            .visible_entries(&expanded)
            .iter()
            .any(|entry| entry.name == "hidden.txt")
    }));
}

#[gpui::test]
fn directory_and_rescan_events_reload_open_document(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = directory.path();
    let folder = root.join("nested");
    fs::create_dir(&folder).expect("应创建子目录");
    let file = folder.join("open.txt");
    fs::write(&file, "初始内容").expect("应创建文件");
    let project = test_project(root.to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开文件");

    for (event_path, kind, expected) in [
        (folder.clone(), Some(PathEventKind::Changed), "目录事件"),
        (root.to_path_buf(), Some(PathEventKind::Rescan), "重新扫描"),
        (file.clone(), None, "未知事件"),
    ] {
        fs::write(&file, expected).expect("应修改文件");
        project.update(cx, |project, cx| {
            project.process_fs_events(vec![PathEvent::new(event_path, kind).unwrap()], cx);
        });
        cx.run_until_parked();
        let snapshot = cx.read_entity(&buffer, |buffer, _| buffer.text_snapshot());
        assert_eq!(
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .unwrap()
                .as_str(),
            expected
        );
        assert!(!cx.read_entity(&buffer, |buffer, _| buffer.is_dirty()));
    }
}

#[gpui::test]
fn reload_waits_for_file_recreated_after_transient_read_failure(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let file = directory.path().join("open.txt");
    fs::write(&file, "旧内容").expect("应创建文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开文件");

    fs::remove_file(&file).expect("模拟写入期间文件暂时消失");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(file.clone(), Some(PathEventKind::Removed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&buffer, |buffer, _| {
            let snapshot = buffer.text_snapshot();
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .unwrap()
                .as_str()
                .to_owned()
        }),
        "旧内容"
    );

    fs::write(&file, "重建内容").expect("文件应恢复");
    cx.executor().advance_clock(RELOAD_RETRY_INITIAL);
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&buffer, |buffer, _| {
            let snapshot = buffer.text_snapshot();
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .unwrap()
                .as_str()
                .to_owned()
        }),
        "重建内容",
        "没有第二条文件事件时，待完成的重载也应收敛"
    );
}

#[gpui::test]
fn empty_project_watches_its_open_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let file = directory.path().join("standalone.txt");
    fs::write(&file, "初始内容").expect("应创建文件");
    let project = cx
        .new(|cx| Project::empty_with_watcher(test_languages(), Arc::new(TestWatcher::new()), cx));
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("空工作区应能打开文件");
    project.read_with(cx, |project, _| {
        assert_eq!(project.worktrees.external_watch_counts.len(), 1)
    });

    fs::write(&file, "外部更新").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(file.clone(), Some(PathEventKind::Changed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    let snapshot = cx.read_entity(&buffer, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str(),
        "外部更新"
    );

    drop(snapshot);
    drop(buffer);
    cx.update(|_| {});
    cx.run_until_parked();
    project.read_with(cx, |project, _| {
        assert!(
            project.worktrees.external_watch_counts.is_empty(),
            "外部监听 {}，重载任务 {}，订阅 {}",
            project.worktrees.external_watch_counts.len(),
            project.buffer_store.reload_tasks.len(),
            project.buffer_store.subscriptions.len()
        );
    });
}

#[gpui::test]
fn project_watches_open_file_outside_its_root(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let root = tempfile::tempdir().expect("应创建项目目录");
    let external = tempfile::tempdir().expect("应创建外部目录");
    let file = external.path().join("outside.txt");
    fs::write(&file, "初始内容").expect("应创建文件");
    let project = test_project(root.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开项目外文件");
    project.read_with(cx, |project, _| {
        assert_eq!(project.worktrees.external_watch_counts.len(), 1)
    });

    fs::write(&file, "外部更新").expect("应修改文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(file.clone(), Some(PathEventKind::Changed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    let snapshot = cx.read_entity(&buffer, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str(),
        "外部更新"
    );
}

#[gpui::test]
fn external_files_share_parent_watch_until_last_document_closes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let first_path = directory.path().join("first.txt");
    let second_path = directory.path().join("second.txt");
    fs::write(&first_path, "第一份").expect("应创建文件");
    fs::write(&second_path, "第二份").expect("应创建文件");
    let project = cx
        .new(|cx| Project::empty_with_watcher(test_languages(), Arc::new(TestWatcher::new()), cx));
    let first = project
        .update(cx, |project, cx| project.open_buffer(&first_path, cx))
        .expect("应打开第一份文件");
    let second = project
        .update(cx, |project, cx| project.open_buffer(&second_path, cx))
        .expect("应打开第二份文件");
    project.read_with(cx, |project, _| {
        assert_eq!(
            project
                .worktrees
                .external_watch_counts
                .values()
                .copied()
                .collect::<Vec<_>>(),
            vec![2]
        );
    });

    drop(first);
    cx.update(|_| {});
    project.read_with(cx, |project, _| {
        assert_eq!(
            project
                .worktrees
                .external_watch_counts
                .values()
                .copied()
                .collect::<Vec<_>>(),
            vec![1]
        );
    });
    drop(second);
    cx.update(|_| {});
    project.read_with(cx, |project, _| {
        assert!(project.worktrees.external_watch_counts.is_empty())
    });
}

#[gpui::test]
fn adding_root_transfers_external_file_watch_ownership(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("目录应可规范化");
    let file = root.join("outside.txt");
    fs::write(&file, "内容").expect("应创建文件");
    let watcher = Arc::new(TrackingWatcher::default());
    let project = cx.new(|cx| Project::empty_with_watcher(test_languages(), watcher.clone(), cx));
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开项目外文件");
    assert!(watcher.paths.lock().unwrap().contains(root.as_path()));

    project
        .update(cx, |project, cx| {
            project.add_worktree(root.as_path().to_path_buf(), cx)
        })
        .expect("应将文件目录加入项目根");
    drop(buffer);
    cx.update(|_| {});
    cx.run_until_parked();

    assert!(
        watcher.paths.lock().unwrap().contains(root.as_path()),
        "文档关闭后项目根仍须保持监听"
    );
    project.read_with(cx, |project, _| {
        assert!(project.worktrees.external_document_watches.is_empty());
        assert!(project.worktrees.external_watch_counts.is_empty());
    });
}

#[gpui::test]
fn removing_root_returns_live_file_to_external_watch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("目录应可规范化");
    let file = root.join("outside.txt");
    fs::write(&file, "内容").expect("应创建文件");
    let watcher = Arc::new(TrackingWatcher::default());
    let project = cx.new(|cx| Project::empty_with_watcher(test_languages(), watcher.clone(), cx));
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开项目外文件");

    project
        .update(cx, |project, cx| {
            project.add_worktree(root.as_path().to_path_buf(), cx)
        })
        .expect("应将文件目录加入项目根");
    project
        .update(cx, |project, cx| {
            project.remove_worktree(root.as_path(), cx)
        })
        .expect("应移除项目根");
    assert!(
        watcher.paths.lock().unwrap().contains(root.as_path()),
        "仍打开的文档必须接管目录监听"
    );
    project.read_with(cx, |project, _| {
        assert_eq!(project.worktrees.external_document_watches.len(), 1);
        assert_eq!(project.worktrees.external_watch_counts.len(), 1);
    });

    drop(buffer);
    cx.update(|_| {});
    cx.run_until_parked();
    assert!(watcher.paths.lock().unwrap().is_empty());
}

#[gpui::test]
fn failed_root_watch_does_not_claim_external_file_registration(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("目录应可规范化");
    let file = root.join("outside.txt");
    fs::write(&file, "内容").expect("应创建文件");
    let watcher = Arc::new(TrackingWatcher::default());
    let project = cx.new(|cx| Project::empty_with_watcher(test_languages(), watcher.clone(), cx));
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开项目外文件");
    *watcher.fail_add.lock().unwrap() = Some(root.as_path().to_path_buf());

    project
        .update(cx, |project, cx| {
            project.add_worktree(root.as_path().to_path_buf(), cx)
        })
        .expect("监听失败仍应保留项目根并发出错误事件");
    project.read_with(cx, |project, _| {
        assert_eq!(project.worktrees.external_document_watches.len(), 1);
    });
    project
        .update(cx, |project, cx| {
            project.remove_worktree(root.as_path(), cx)
        })
        .expect("应移除项目根");
    assert!(watcher.paths.lock().unwrap().contains(root.as_path()));

    drop(buffer);
    cx.update(|_| {});
    cx.run_until_parked();
    assert!(watcher.paths.lock().unwrap().is_empty());
}

#[gpui::test]
fn fs_removal_events_remove_obsolete_git_status(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    cx.run_until_parked();

    // 未跟踪文件删除后，定向刷新必须移除旧状态。
    let file = root.join("scratch.txt");
    fs::write(&file, "临时\n").expect("应创建文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![
                PathEvent::new(file.clone(), Some(PathEventKind::Created))
                    .expect("测试事件路径应为绝对路径"),
            ],
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        project
            .update(cx, |project, cx| git_status_for_path(project, &file, cx))
            .is_some()
    );

    fs::remove_file(&file).expect("应删除文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![
                PathEvent::new(file.clone(), Some(PathEventKind::Removed))
                    .expect("测试事件路径应为绝对路径"),
            ],
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        project
            .update(cx, |project, cx| git_status_for_path(project, &file, cx))
            .is_none()
    );
}

#[gpui::test]
fn external_removal_keeps_live_document_for_recreated_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = directory.path().to_path_buf();
    let project = test_project(root.clone(), cx);
    let file = root.join("open.txt");
    fs::write(&file, "打开内容\n").expect("应写入文件");

    let opened = project.update(cx, |project, cx| {
        project.open_buffer(&file, cx).expect("应打开文件")
    });
    cx.read_entity(&opened, |language_buffer, _| {
        let snapshot = language_buffer.text_snapshot();
        let range = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).expect("全文范围应有效");
        assert_eq!(snapshot.slice_text(range).unwrap().as_str(), "打开内容\n");
    });

    // 文件暂时消失时仍保留存活文档的路径身份；重建后更新同一实体。
    fs::remove_file(&file).expect("应删除文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![
                PathEvent::new(file.clone(), Some(PathEventKind::Removed))
                    .expect("测试事件路径应为绝对路径"),
            ],
            cx,
        );
    });
    cx.run_until_parked();

    fs::write(&file, "重建内容\n").expect("应重建文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(file.clone(), Some(PathEventKind::Created)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    let reopened = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应复用文档");
    assert_eq!(opened, reopened);
    let snapshot = cx.read_entity(&opened, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str(),
        "重建内容\n"
    );
}

#[gpui::test]
fn removal_event_after_atomic_replacement_reloads_live_document(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let file = directory.path().join("open.txt");
    fs::write(&file, "旧内容").expect("应创建文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开文件");

    fs::write(&file, "新内容").expect("替换事件交付时文件应已存在");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(file.clone(), Some(PathEventKind::Removed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();

    let snapshot = cx.read_entity(&buffer, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str(),
        "新内容"
    );
    let reopened = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应复用原文档");
    assert_eq!(buffer, reopened);
}

#[gpui::test]
fn fs_rescan_events_discover_unreported_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    cx.run_until_parked();

    // 文件在监听器失步期间出现，没有 Created 事件；Rescan 必须让项目重新发现它。
    let file = root.join("discovered-after-rescan.txt");
    fs::write(&file, "重新扫描发现\n").expect("应创建测试文件");
    assert!(
        project
            .update(cx, |project, cx| git_status_for_path(project, &file, cx))
            .is_none()
    );

    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![
                PathEvent::new(root.clone(), Some(PathEventKind::Rescan))
                    .expect("测试事件路径应为绝对路径"),
            ],
            cx,
        );
    });
    cx.run_until_parked();

    assert!(
        project
            .update(cx, |project, cx| git_status_for_path(project, &file, cx))
            .is_some(),
        "Rescan 后应发现监听器未报告的新文件"
    );
}

#[gpui::test]
async fn project_owns_scan_settings_without_a_tree_panel(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings {
        file_scan_exclusions: vec!["**/hidden.txt".into()],
        ..UserSettings::default()
    }));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    fs::write(root.join("hidden.txt"), "hidden").unwrap();
    fs::write(root.join("visible.txt"), "visible").unwrap();
    let project = test_project(root.clone(), cx);
    let files = project
        .read_with(cx, |project, cx| project.searchable_file_paths(cx))
        .await;
    assert_eq!(files, vec![root.join("visible.txt")]);
    cx.set_global(SettingsStore::new(UserSettings {
        file_scan_exclusions: vec!["**/visible.txt".into()],
        ..UserSettings::default()
    }));
    cx.run_until_parked();
    let files = project
        .read_with(cx, |project, cx| project.searchable_file_paths(cx))
        .await;
    assert_eq!(files, vec![root.join("hidden.txt")]);
}

#[gpui::test]
fn external_text_and_image_release_the_shared_watch_after_both_close(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let text_path = directory.path().join("note.txt");
    let image_path = directory.path().join("image.svg");
    fs::write(&text_path, "原文").unwrap();
    fs::write(
        &image_path,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#,
    )
    .unwrap();
    let project = cx
        .new(|cx| Project::empty_with_watcher(test_languages(), Arc::new(TestWatcher::new()), cx));
    let text = project
        .update(cx, |project, cx| project.open_buffer(&text_path, cx))
        .unwrap();
    let image = project
        .update(cx, |project, cx| project.open_image(&image_path, cx))
        .unwrap();
    cx.run_until_parked();
    project.read_with(cx, |project, _| {
        assert_eq!(
            project
                .worktrees
                .external_watch_counts
                .values()
                .copied()
                .collect::<Vec<_>>(),
            vec![2]
        )
    });
    drop(text);
    cx.update(|_| {});
    project.read_with(cx, |project, _| {
        assert_eq!(
            project
                .worktrees
                .external_watch_counts
                .values()
                .copied()
                .collect::<Vec<_>>(),
            vec![1]
        )
    });
    drop(image);
    cx.update(|_| {});
    project.read_with(cx, |project, _| {
        assert!(project.worktrees.external_watch_counts.is_empty())
    });
}

#[gpui::test]
fn external_removal_emits_document_deleted_after_grace_and_ignores_atomic_replace(
    cx: &mut TestAppContext,
) {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = directory.path().to_path_buf();
    let subdir = root.join("nested");
    fs::create_dir(&subdir).expect("应创建子目录");

    let text_file = root.join("open.txt");
    let nested_file = subdir.join("inside.txt");
    let image_file = root.join("icon.svg");
    let replaced_file = root.join("replaced.txt");
    let dirty_file = root.join("dirty.txt");
    fs::write(&text_file, "正文").expect("应创建文本文件");
    fs::write(&nested_file, "目录内正文").expect("应创建目录内文件");
    fs::write(
        &image_file,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#,
    )
    .expect("应创建图片文件");
    fs::write(&replaced_file, "旧内容").expect("应创建待替换文件");
    fs::write(&dirty_file, "原文").expect("应创建脏文件");

    let project = test_project(root.clone(), cx);
    let text_buf = project
        .update(cx, |project, cx| project.open_buffer(&text_file, cx))
        .expect("应打开文本文件");
    let nested_buf = project
        .update(cx, |project, cx| project.open_buffer(&nested_file, cx))
        .expect("应打开目录内文件");
    let image_doc = project
        .update(cx, |project, cx| project.open_image(&image_file, cx))
        .expect("应打开图片文件");
    let replaced_buf = project
        .update(cx, |project, cx| project.open_buffer(&replaced_file, cx))
        .expect("应打开待替换文件");
    let dirty_buf = project
        .update(cx, |project, cx| project.open_buffer(&dirty_file, cx))
        .expect("应打开脏文件");
    dirty_buf.update(cx, |buffer, cx| {
        buffer
            .edit(
                [zcv_text::Edit::insert(ByteOffset::ZERO, "未保存").unwrap()],
                zcv_text::TransactionMetadata::default(),
                cx,
            )
            .expect("应编辑脏文件");
    });

    let deleted_buffers = Rc::new(RefCell::new(Vec::new()));
    let image_deleted = Rc::new(Cell::new(false));
    let mut subscriptions = Vec::new();
    for (name, buf) in [
        ("text", &text_buf),
        ("nested", &nested_buf),
        ("replaced", &replaced_buf),
        ("dirty", &dirty_buf),
    ] {
        let log = Rc::clone(&deleted_buffers);
        subscriptions.push(cx.update(|cx| {
            cx.subscribe(buf, move |_, event: &LanguageBufferEvent, _| {
                if *event == LanguageBufferEvent::FileDeleted {
                    log.borrow_mut().push(name);
                }
            })
        }));
    }
    let image_flag = Rc::clone(&image_deleted);
    subscriptions.push(cx.update(|cx| {
        cx.subscribe(
            &image_doc,
            move |_, event: &crate::ImageDocumentEvent, _| {
                if *event == crate::ImageDocumentEvent::Deleted {
                    image_flag.set(true);
                }
            },
        )
    }));
    let _subscriptions = subscriptions;

    // 1. 原子替换：收到 Removed 事件时文件仍在磁盘上，不得发射 FileDeleted。
    fs::write(&replaced_file, "新内容").expect("应写入替换内容");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(replaced_file.clone(), Some(PathEventKind::Removed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    cx.executor().advance_clock(RELOAD_RETRY_INITIAL);
    cx.run_until_parked();
    assert!(
        deleted_buffers.borrow().is_empty(),
        "原子替换后文件仍存在，不应发射 FileDeleted"
    );

    // 2. 外部删除干净文本、脏文本与图片文件：宽限期前尚未宣判删除，宽限期后干净文本与图片发射删除事件，脏文本保留。
    fs::remove_file(&text_file).expect("应删除文本文件");
    fs::remove_file(&dirty_file).expect("应删除脏文件");
    fs::remove_file(&image_file).expect("应删除图片文件");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![
                PathEvent::new(text_file.clone(), Some(PathEventKind::Removed)).unwrap(),
                PathEvent::new(dirty_file.clone(), Some(PathEventKind::Removed)).unwrap(),
                PathEvent::new(image_file.clone(), Some(PathEventKind::Removed)).unwrap(),
            ],
            cx,
        );
    });
    cx.run_until_parked();
    assert!(
        deleted_buffers.borrow().is_empty() && !image_deleted.get(),
        "宽限期内不应立即宣判文件已删除"
    );

    cx.executor().advance_clock(RELOAD_RETRY_INITIAL);
    cx.run_until_parked();
    assert_eq!(*deleted_buffers.borrow(), vec!["text"]);
    assert!(image_deleted.get(), "图片文档确认缺失后应发射 Deleted");
    assert!(
        dirty_buf.read_with(cx, |buffer, _| buffer.has_disk_conflict()),
        "脏文档被外部删除后应保留并标记磁盘冲突"
    );

    // 3. 外部删除整个目录（仅报告目录 Removed）：覆盖其下已打开文件并在宽限期后发射 FileDeleted。
    fs::remove_dir_all(&subdir).expect("应删除子目录");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![PathEvent::new(subdir.clone(), Some(PathEventKind::Removed)).unwrap()],
            cx,
        );
    });
    cx.run_until_parked();
    cx.executor().advance_clock(RELOAD_RETRY_INITIAL);
    cx.run_until_parked();
    assert_eq!(*deleted_buffers.borrow(), vec!["text", "nested"]);
}
