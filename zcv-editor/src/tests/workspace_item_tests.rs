use std::{cell::RefCell, fs, rc::Rc, sync::Arc, time::Duration};

use gpui::{Empty, TestAppContext};
use zcv_fs_watch::{FsEventStream, Watcher};
use zcv_language::{FileDiskState, FileHandle, LanguageRegistry};
use zcv_multi_buffer::ExcerptRange;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};

use zcv_workspace::ItemHandle;

use super::*;

/// 无事件监听器：文件变化由测试显式通知，避免真实 OS 监听线程在测试调度器上投递事件。
struct TestWatcher;

impl Watcher for TestWatcher {
    fn add(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn remove(&self, _path: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    fn watch(&self, _latency: Duration) -> FsEventStream {
        Box::pin(futures::stream::pending())
    }
}

/// 编辑、脏状态与路径变化必须映射为各自的 ItemEvent。
#[test]
fn item_events_preserve_distinct_semantics() {
    let mut events = Vec::new();
    Editor::to_item_events(
        &EditorEvent::Edited {
            transaction_id: zcv_text::TransactionId::INITIAL,
        },
        &mut |event| events.push(event),
    );
    assert_eq!(events, vec![ItemEvent::Edit]);

    events.clear();
    Editor::to_item_events(&EditorEvent::DirtyChanged, &mut |event| events.push(event));
    assert_eq!(events, vec![ItemEvent::UpdateTab]);

    for event in [EditorEvent::SelectionsChanged, EditorEvent::DocumentChanged] {
        events.clear();
        Editor::to_item_events(&event, &mut |event| events.push(event));
        assert_eq!(events, vec![ItemEvent::UpdateBreadcrumbs]);
    }

    events.clear();
    Editor::to_item_events(&EditorEvent::PathChanged, &mut |event| events.push(event));
    assert_eq!(
        events,
        vec![
            ItemEvent::PathChanged,
            ItemEvent::UpdateTab,
            ItemEvent::UpdateBreadcrumbs
        ]
    );
}

#[gpui::test]
fn breadcrumbs_use_the_supplied_relative_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    cx.update_entity(&editor, |editor, cx| {
        editor
            .multi_buffer()
            .read(cx)
            .singleton_source()
            .expect("测试应为单文件文档")
            .update(cx, |buffer, cx| {
                buffer.file_updated(
                    FileHandle::new(
                        PathBuf::from("/project/src/main.rs"),
                        FileDiskState::Historic,
                    ),
                    cx,
                )
            });
    });

    let breadcrumbs = cx.read_entity(&editor, |editor, cx| {
        Item::breadcrumbs(editor, Some(Path::new("src/main.rs")), cx)
    });
    let segments = breadcrumbs.expect("编辑器应提供面包屑").0;
    assert_eq!(
        segments.as_slice(),
        &[SharedString::from("src"), SharedString::from("main.rs")]
    );
}

#[gpui::test]
fn editor_emits_dirty_changes_after_edit_and_save(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let events = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&events);
    let _subscription = cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            observed.borrow_mut().push(event.clone());
        })
    });

    cx.update_entity(&editor, |editor, cx| editor.set_text("未保存", cx));
    cx.run_until_parked();
    assert!(events.borrow().contains(&EditorEvent::DirtyChanged));

    events.borrow_mut().clear();
    // dirty 的权威来源是工作区源 Buffer；
    // 投影 Buffer 只由组合文档重建，不参与保存状态。
    let language_buffer = cx.read_entity(&editor, |editor, cx| {
        editor
            .multi_buffer()
            .read(cx)
            .singleton_source()
            .expect("单行编辑器的整文件源应可取回")
    });
    cx.update_entity(&language_buffer, |language_buffer, cx| {
        language_buffer.did_save(&language_buffer.text_snapshot(), cx);
    });
    cx.run_until_parked();
    assert!(events.borrow().contains(&EditorEvent::DirtyChanged));
}

#[gpui::test]
fn composite_editor_saves_dirty_source_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("临时目录应可规范化");
    let path = root.join("source.txt");
    fs::write(&path, "旧内容\n").expect("应创建源文件");
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.to_path_buf()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("应创建测试项目")
    });
    let source = project.update(cx, |project, cx| {
        project.open_buffer(&path, cx).expect("应打开源文件")
    });
    let source_len = cx.read_entity(&source, |source, _| source.text_snapshot().len_bytes());
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![ExcerptRange::new(
                source,
                zcv_text::TextRange::new(zcv_text::ByteOffset::ZERO, source_len)
                    .expect("完整范围应有效"),
                Vec::new(),
            )],
            cx,
        )
    });
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    editor.update(cx, |editor, cx| editor.set_text("新内容\n", cx));

    let item: Box<dyn ItemHandle> = Box::new(editor.clone());
    cx.update(|cx| {
        assert!(item.can_save(cx));
        assert!(item.is_dirty(cx));
    });
    let window = cx.add_window(|_, _| Empty);
    let _save = window
        .update(cx, |_, window, cx| {
            item.save(project, FileSaveConflictPolicy::Reject, window, cx)
        })
        .expect("测试窗口应保持可用");

    assert_eq!(
        fs::read_to_string(path).expect("应读取已保存文件"),
        "新内容\n"
    );
    cx.update(|cx| assert!(!item.is_dirty(cx)));
}

#[gpui::test]
fn saving_clean_singleton_applies_save_format(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("临时目录应可规范化");
    let path = root.join("document.txt");
    fs::write(&path, "内容  ").expect("应创建文件");
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.to_path_buf()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("应创建测试项目")
    });
    let source = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .expect("应打开文件");
    let editor = cx.new(|cx| {
        let combined = cx.new(|cx| MultiBuffer::singleton(source, cx));
        Editor::for_multi_buffer(combined, cx)
    });
    let item: Box<dyn ItemHandle> = Box::new(editor);
    cx.update(|cx| {
        assert!(item.can_save(cx));
        assert!(!item.is_dirty(cx));
    });

    let window = cx.add_window(|_, _| Empty);
    let _save = window
        .update(cx, |_, window, cx| {
            item.save(project, FileSaveConflictPolicy::Reject, window, cx)
        })
        .expect("测试窗口应保持可用");
    assert_eq!(fs::read_to_string(&path).unwrap(), "内容\n");
    cx.update(|cx| assert!(!item.is_dirty(cx)));
}

#[gpui::test]
fn editor_item_exposes_conflict_and_restores_the_same_source_document(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("临时目录应可规范化");
    let path = root.join("source.txt");
    fs::write(&path, "原内容").expect("应创建源文件");
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.to_path_buf()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("应创建测试项目")
    });
    let source = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .expect("应打开源文件");
    let editor = cx.new(|cx| {
        let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
        Editor::for_multi_buffer(combined, cx)
    });
    editor.update(cx, |editor, cx| editor.set_text("本地编辑", cx));
    fs::write(&path, "磁盘改动").expect("应外部修改文件");
    source.update(cx, |source, cx| source.file_changed_on_disk(cx));

    let item: Box<dyn ItemHandle> = Box::new(editor);
    cx.update(|cx| assert_eq!(item.conflicted_file_paths(cx), vec![path.clone()]));
    let window = cx.add_window(|_, _| Empty);
    let blocked = window
        .update(cx, |_, window, cx| {
            item.save(project.clone(), FileSaveConflictPolicy::Reject, window, cx)
        })
        .expect("测试窗口应保持可用");
    assert!(cx.foreground_executor().block_test(blocked).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "磁盘改动");

    let reload = window
        .update(cx, |_, window, cx| {
            item.reload_conflicted_files(project.clone(), window, cx)
        })
        .expect("测试窗口应保持可用");
    cx.foreground_executor()
        .block_test(reload)
        .expect("还原应成功");
    let snapshot = cx.read_entity(&source, |source, _| source.text_snapshot());
    assert_eq!(
        snapshot
            .slice_byte_range(zcv_text::ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str(),
        "磁盘改动"
    );
    cx.update(|cx| {
        assert!(item.conflicted_file_paths(cx).is_empty());
        assert!(!item.is_dirty(cx));
    });
}

/// 复现「重命名后保存失败」：重命名必须同步 Editor 的路径，否则保存会落到旧路径（旧路径已不存在 → IO 失败）。
#[gpui::test]
fn rename_then_save_writes_to_new_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 项目根与打开路径统一走 canonical 形式（与真实装配一致）。
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let root = AbsolutePathBuf::canonicalize(directory.path()).expect("临时目录应可规范化");
    let old_path = root.join("foo.rs");
    let new_path = root.join("bar.rs");
    fs::write(&old_path, "旧内容").expect("应创建测试文件");

    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.to_path_buf()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("应创建测试项目")
    });
    // open_buffer 返回已承载规范路径的 LanguageBuffer（与 item_provider 同路径包装成组合文档）。
    let language_buffer = project.update(cx, |project, cx| {
        project.open_buffer(&old_path, cx).expect("应打开测试文件")
    });
    let editor = cx.new(|cx| {
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(language_buffer, cx));
        Editor::for_multi_buffer(multi_buffer, cx)
    });

    // 项目先迁移，再逐个 item 迁移路径（走真实 ItemHandle 实现）。
    project
        .update(cx, |project, cx| {
            project.rename_path(&old_path, &new_path, cx)
        })
        .expect("应重命名文件");
    let path = cx.read_entity(&editor, |editor, cx| {
        editor.file_path(cx).expect("重命名后应有路径")
    });
    assert_eq!(path, new_path, "编辑器路径应迁移到稳定的新路径");
    // 保存路径不得带尾随斜杠：join 空后缀生成的 `new_path/` 会导致 Not a directory。
    assert_eq!(path.file_name(), Some(std::ffi::OsStr::new("bar.rs")));

    // 编辑后保存：应写入新路径。
    cx.update_entity(&editor, |editor, cx| editor.set_text("新内容", cx));
    let buffers = cx.read_entity(&editor, |editor, cx| {
        editor.multi_buffer().read(cx).file_buffers(cx)
    });
    project
        .update(cx, |project, cx| {
            project.save_file_buffers(buffers, FileSaveConflictPolicy::Reject, cx)
        })
        .expect("保存应成功");
    assert_eq!(
        fs::read_to_string(&new_path).expect("新路径应有保存内容"),
        "新内容\n"
    );
    assert!(!old_path.exists(), "旧路径不应再存在");
}

#[gpui::test]
fn shared_source_rename_updates_single_and_composite_editors(cx: &mut TestAppContext) {
    use zcv_multi_buffer::ExcerptRange;
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .unwrap()
        .into_path_buf();
    let other_root = root.join("second");
    fs::create_dir(&other_root).unwrap();
    let old = root.join("old.rs");
    let new = root.join("new.rs");
    fs::write(&old, "abcdef\n").unwrap();
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root, other_root.clone()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .unwrap()
    });
    let source = project
        .update(cx, |project, cx| project.open_buffer(&old, cx))
        .unwrap();
    let single = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let composite = cx.new(MultiBuffer::empty_tree_ordered);
    composite.update(cx, |buffer, cx| {
        let file = source.read(cx).file().unwrap();
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx)
                    .with_project_path(file.project_path().unwrap().clone())
                    .with_display_path(PathBuf::from(
                        file.display_path().unwrap().to_display_string(),
                    )),
            ],
            cx,
        );
    });
    let first = cx.new(|cx| Editor::for_multi_buffer(single, cx));
    let second = cx.new(|cx| Editor::for_multi_buffer(composite, cx));
    for editor in [&first, &second] {
        editor.update(cx, |editor, cx| editor.select_byte_range(2..5, cx));
    }
    project
        .update(cx, |project, cx| project.rename_path(&old, &new, cx))
        .unwrap();
    cx.run_until_parked();
    for editor in [&first, &second] {
        editor.read_with(cx, |editor, cx| {
            assert_eq!(editor.file_path(cx), Some(new.clone()));
            assert_eq!(editor.selections(cx).primary().head().get(), 5);
            assert_eq!(editor.selections(cx).primary().tail().get(), 2);
        });
    }
    assert_eq!(
        project
            .update(cx, |project, cx| project.open_buffer(&new, cx))
            .unwrap(),
        source
    );
    let moved = other_root.join("moved.rs");
    project
        .update(cx, |project, cx| project.move_path(&new, &moved, false, cx))
        .unwrap();
    cx.run_until_parked();
    let file = source.read_with(cx, |source, _| source.file().unwrap());
    assert_eq!(file.project_path().unwrap().relative().as_str(), "moved.rs");
    for editor in [&first, &second] {
        editor.read_with(cx, |editor, cx| {
            assert_eq!(editor.file_path(cx), Some(moved.clone()));
            assert_eq!(editor.selections(cx).primary().head().get(), 5);
            assert_eq!(editor.selections(cx).primary().tail().get(), 2);
        });
    }

    let roots = project.read_with(cx, |project, _| {
        project.roots().map(Path::to_path_buf).collect::<Vec<_>>()
    });
    for root in roots {
        project
            .update(cx, |project, cx| project.remove_worktree(&root, cx))
            .unwrap();
    }
    cx.run_until_parked();
    assert!(source.read_with(cx, |source, _| {
        source.file().unwrap().project_path().is_none()
    }));
    project
        .update(cx, |project, cx| {
            project.add_worktree(other_root.clone(), cx)
        })
        .unwrap();
    cx.run_until_parked();
    let composite = second.read_with(cx, |editor, _| editor.multi_buffer());
    let snapshot = composite.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        snapshot.excerpts().next().unwrap().path(),
        Path::new("moved.rs")
    );
    assert_eq!(
        snapshot.excerpts().next().unwrap().display_path(),
        Path::new("second/moved.rs")
    );
    second.read_with(cx, |editor, cx| {
        assert_eq!(editor.selections(cx).primary().head().get(), 5)
    });
}
