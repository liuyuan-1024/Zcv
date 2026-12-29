use std::{cell::RefCell, fs, rc::Rc, sync::Arc};

use gpui::{Empty, Entity, TestAppContext};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::ExcerptRange;
use zcv_path::AbsolutePathBuf;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_workspace::ItemHandle;

use super::*;
use crate::test_support::TestWatcher;

fn temp_project(
    files: &[(&str, &str)],
    cx: &mut TestAppContext,
) -> (tempfile::TempDir, PathBuf, Entity<Project>) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let root = AbsolutePathBuf::canonicalize(directory.path())
        .expect("临时目录应可规范化")
        .into_path_buf();
    for (name, content) in files {
        fs::write(root.join(name), content).expect("应写入测试文件");
    }
    let project = cx.new(|cx| {
        Project::new_with_watcher(
            vec![root.clone()],
            Arc::new(TestWatcher),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
        .expect("应创建测试项目")
    });
    (directory, root, project)
}

fn open_singleton(
    project: &Entity<Project>,
    path: &Path,
    cx: &mut TestAppContext,
) -> (Entity<LanguageBuffer>, Entity<Editor>) {
    let source = project
        .update(cx, |project, cx| project.open_buffer(path, cx))
        .expect("应打开源文件");
    let editor = cx.new(|cx| {
        let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
        Editor::for_multi_buffer(combined, cx)
    });
    (source, editor)
}

/// 编辑、脏状态与路径变化必须映射为各自的 ItemEvent。
#[test]
fn item_events_preserve_distinct_semantics() {
    let cases = [
        (
            EditorEvent::Edited {
                transaction_id: zcv_text::TransactionId::INITIAL,
            },
            vec![ItemEvent::Edit],
        ),
        (EditorEvent::DirtyChanged, vec![ItemEvent::UpdateTab]),
        (
            EditorEvent::SelectionsChanged,
            vec![ItemEvent::UpdateBreadcrumbs],
        ),
        (
            EditorEvent::DocumentChanged,
            vec![ItemEvent::UpdateBreadcrumbs],
        ),
        (
            EditorEvent::PathChanged,
            vec![
                ItemEvent::PathChanged,
                ItemEvent::UpdateTab,
                ItemEvent::UpdateBreadcrumbs,
            ],
        ),
    ];
    for (input, expected) in cases {
        let mut events = Vec::new();
        Editor::to_item_events(&input, &mut |event| events.push(event));
        assert_eq!(events, expected);
    }
}

#[gpui::test]
fn breadcrumbs_and_dirty_events_track_source_buffer(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let editor = cx.new(|cx| Editor::single_line(Arc::new(LanguageRegistry::new()), cx));
    let source = cx.read_entity(&editor, |editor, cx| {
        editor.multi_buffer().read(cx).singleton_source().unwrap()
    });
    source.update(cx, |buffer, cx| {
        buffer.file_updated(
            FileHandle::new(
                PathBuf::from("/project/src/main.rs"),
                FileDiskState::Historic,
            ),
            cx,
        );
    });
    let segments = cx
        .read_entity(&editor, |editor, cx| {
            Item::breadcrumbs(editor, Some(Path::new("src/main.rs")), cx)
        })
        .expect("编辑器应提供面包屑")
        .0;
    assert_eq!(
        segments.as_slice(),
        &[SharedString::from("src"), SharedString::from("main.rs")]
    );

    let events = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&events);
    let _sub = cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            observed.borrow_mut().push(event.clone());
        })
    });
    editor.update(cx, |editor, cx| editor.set_text("未保存", cx));
    cx.run_until_parked();
    assert!(events.borrow().contains(&EditorEvent::DirtyChanged));

    events.borrow_mut().clear();
    source.update(cx, |buf, cx| buf.did_save(&buf.text_snapshot(), cx));
    cx.run_until_parked();
    assert!(events.borrow().contains(&EditorEvent::DirtyChanged));
}

#[gpui::test]
fn composite_and_clean_singleton_save_behavior(cx: &mut TestAppContext) {
    // 1. 组合文档保存脏源文件。
    let (_dir, root, project) = temp_project(
        &[("source.txt", "旧内容\n"), ("document.txt", "内容  ")],
        cx,
    );
    let path = root.join("source.txt");
    let source = project
        .update(cx, |p, cx| p.open_buffer(&path, cx))
        .unwrap();
    let source_len = cx.read_entity(&source, |s, _| s.text_snapshot().len_bytes());
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![ExcerptRange::new(
                source,
                zcv_text::TextRange::new(zcv_text::ByteOffset::ZERO, source_len).unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    editor.update(cx, |editor, cx| editor.set_text("新内容\n", cx));
    let item: Box<dyn ItemHandle> = Box::new(editor);
    cx.update(|cx| {
        assert!(item.can_save(cx));
        assert!(item.is_dirty(cx));
    });
    let window = cx.add_window(|_, _| Empty);
    let _save = window
        .update(cx, |_, window, cx| {
            item.save(project.clone(), FileSaveConflictPolicy::Reject, window, cx)
        })
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "新内容\n");
    cx.update(|cx| assert!(!item.is_dirty(cx)));

    // 2. 干净单文件保存时仍应用保存格式化（去尾空格 + 补末尾换行）。
    let doc_path = root.join("document.txt");
    let (_, editor) = open_singleton(&project, &doc_path, cx);
    let item: Box<dyn ItemHandle> = Box::new(editor);
    cx.update(|cx| {
        assert!(item.can_save(cx));
        assert!(!item.is_dirty(cx));
    });
    let _save = window
        .update(cx, |_, window, cx| {
            item.save(project, FileSaveConflictPolicy::Reject, window, cx)
        })
        .unwrap();
    assert_eq!(fs::read_to_string(&doc_path).unwrap(), "内容\n");
    cx.update(|cx| assert!(!item.is_dirty(cx)));
}

#[gpui::test]
fn editor_item_exposes_conflict_and_restores_the_same_source_document(cx: &mut TestAppContext) {
    let (_dir, root, project) = temp_project(&[("source.txt", "原内容")], cx);
    let path = root.join("source.txt");
    let (source, editor) = open_singleton(&project, &path, cx);
    editor.update(cx, |editor, cx| editor.set_text("本地编辑", cx));
    fs::write(&path, "磁盘改动").unwrap();
    source.update(cx, |source, cx| source.file_changed_on_disk(cx));

    let item: Box<dyn ItemHandle> = Box::new(editor);
    cx.update(|cx| assert_eq!(item.conflicted_file_paths(cx), vec![path.clone()]));
    let window = cx.add_window(|_, _| Empty);
    let blocked = window
        .update(cx, |_, window, cx| {
            item.save(project.clone(), FileSaveConflictPolicy::Reject, window, cx)
        })
        .unwrap();
    assert!(cx.foreground_executor().block_test(blocked).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "磁盘改动");

    let reload = window
        .update(cx, |_, window, cx| {
            item.reload_conflicted_files(project.clone(), window, cx)
        })
        .unwrap();
    cx.foreground_executor().block_test(reload).unwrap();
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

/// 复现「重命名后保存失败」：重命名必须同步 Editor 的路径且不带尾随斜杠。
#[gpui::test]
fn rename_then_save_writes_to_new_path(cx: &mut TestAppContext) {
    let (_dir, root, project) = temp_project(&[("foo.rs", "旧内容")], cx);
    let old_path = root.join("foo.rs");
    let new_path = root.join("bar.rs");
    let (_, editor) = open_singleton(&project, &old_path, cx);

    project
        .update(cx, |p, cx| p.rename_path(&old_path, &new_path, cx))
        .unwrap();
    let path = cx.read_entity(&editor, |e, cx| e.file_path(cx).unwrap());
    assert_eq!(path, new_path);
    assert_eq!(path.file_name(), Some(std::ffi::OsStr::new("bar.rs")));

    editor.update(cx, |e, cx| e.set_text("新内容", cx));
    let buffers = cx.read_entity(&editor, |e, cx| e.multi_buffer().read(cx).file_buffers(cx));
    project
        .update(cx, |p, cx| {
            p.save_file_buffers(buffers, FileSaveConflictPolicy::Reject, cx)
        })
        .unwrap();
    assert_eq!(fs::read_to_string(&new_path).unwrap(), "新内容\n");
    assert!(!old_path.exists());
}

#[gpui::test]
fn shared_source_rename_updates_single_and_composite_editors(cx: &mut TestAppContext) {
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
    let (source, first) = open_singleton(&project, &old, cx);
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
    let second = cx.new(|cx| Editor::for_multi_buffer(composite, cx));
    for editor in [&first, &second] {
        editor.update(cx, |editor, cx| editor.select_byte_range(2..5, cx));
    }
    let assert_path_and_selection = |cx: &mut TestAppContext, expected: &PathBuf| {
        for editor in [&first, &second] {
            editor.read_with(cx, |editor, cx| {
                assert_eq!(editor.file_path(cx), Some(expected.clone()));
                assert_eq!(editor.selections(cx).primary().head().get(), 5);
                assert_eq!(editor.selections(cx).primary().tail().get(), 2);
            });
        }
    };

    project
        .update(cx, |p, cx| p.rename_path(&old, &new, cx))
        .unwrap();
    cx.run_until_parked();
    assert_path_and_selection(cx, &new);
    assert_eq!(
        project.update(cx, |p, cx| p.open_buffer(&new, cx)).unwrap(),
        source
    );

    let moved = other_root.join("moved.rs");
    project
        .update(cx, |p, cx| p.move_path(&new, &moved, false, cx))
        .unwrap();
    cx.run_until_parked();
    let file = source.read_with(cx, |s, _| s.file().unwrap());
    assert_eq!(file.project_path().unwrap().relative().as_str(), "moved.rs");
    assert_path_and_selection(cx, &moved);

    let roots: Vec<_> = project.read_with(cx, |p, _| p.roots().map(Path::to_path_buf).collect());
    for root in roots {
        project
            .update(cx, |p, cx| p.remove_worktree(&root, cx))
            .unwrap();
    }
    cx.run_until_parked();
    assert!(source.read_with(cx, |s, _| s.file().unwrap().project_path().is_none()));

    project
        .update(cx, |p, cx| p.add_worktree(other_root.clone(), cx))
        .unwrap();
    cx.run_until_parked();
    let composite = second.read_with(cx, |e, _| e.multi_buffer());
    let snapshot = composite.update(cx, |b, cx| b.snapshot(cx));
    assert_eq!(
        snapshot.excerpts().next().unwrap().path(),
        Path::new("moved.rs")
    );
    assert_eq!(
        snapshot.excerpts().next().unwrap().display_path(),
        Path::new("second/moved.rs")
    );
    second.read_with(cx, |e, cx| {
        assert_eq!(e.selections(cx).primary().head().get(), 5)
    });
}
