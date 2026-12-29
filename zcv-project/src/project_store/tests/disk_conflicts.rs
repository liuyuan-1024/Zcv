use std::fs;

use gpui::TestAppContext;

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn external_change_waits_for_unsaved_edits_to_be_undone(cx: &mut TestAppContext) {
    let (_dir, file, project, buffer) = setup_file("open.txt", "磁盘旧内容", cx);
    append_text(&buffer, " 本地编辑", cx);

    fs::write(&file, "磁盘新内容").unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Changed), cx);
    assert_eq!(buffer_text(&buffer, cx), "磁盘旧内容 本地编辑");

    buffer.update(cx, |b, cx| b.undo(cx)).unwrap().unwrap();
    cx.run_until_parked();
    assert_eq!(buffer_text(&buffer, cx), "磁盘新内容");
    assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));
}

#[gpui::test]
fn external_change_requires_explicit_choice_before_saving(cx: &mut TestAppContext) {
    let (_dir, file, project, buffer) = setup_file("open.txt", "磁盘旧内容", cx);
    append_text(&buffer, " 本地编辑", cx);

    fs::write(&file, "磁盘新内容").unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Changed), cx);
    assert!(buffer.read_with(cx, |b, _| b.has_disk_conflict()));

    let result = save_buf(&project, &buffer, &file, FileSaveConflictPolicy::Reject, cx);
    assert!(matches!(result, Err(BufferSaveError::Conflict(path)) if path == file));
    assert_eq!(fs::read_to_string(&file).unwrap(), "磁盘新内容");
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));

    save_buf(
        &project,
        &buffer,
        &file,
        FileSaveConflictPolicy::Overwrite,
        cx,
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "磁盘旧内容 本地编辑\n");
    buffer.read_with(cx, |b, _| {
        assert!(!b.has_disk_conflict());
        assert!(!b.is_dirty());
    });
}

#[gpui::test]
fn restore_conflicted_file_reads_disk_without_replacing_the_document_entity(
    cx: &mut TestAppContext,
) {
    let (_dir, file, project, buffer) = setup_file("open.txt", "磁盘旧内容", cx);
    append_text(&buffer, " 本地编辑", cx);
    fs::write(&file, "磁盘新内容").unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Changed), cx);

    let task = project.update(cx, |p, cx| {
        p.reload_conflicted_file_buffers(vec![(buffer.clone(), file.clone())], cx)
    });
    cx.foreground_executor().block_test(task).unwrap();
    assert_eq!(open_buf(&project, &file, cx), buffer);
    assert_eq!(buffer_text(&buffer, cx), "磁盘新内容");
    buffer.read_with(cx, |b, _| {
        assert!(!b.is_dirty());
        assert!(!b.has_disk_conflict());
    });
}

#[gpui::test]
fn conflict_in_a_later_source_prevents_partial_multi_file_save(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let second = dir.path().join("second.txt");
    fs::write(&first, "第一份原内容").unwrap();
    fs::write(&second, "第二份原内容").unwrap();
    let project = test_project(dir.path().to_path_buf(), cx);
    let first_buf = open_buf(&project, &first, cx);
    let second_buf = open_buf(&project, &second, cx);
    for buf in [&first_buf, &second_buf] {
        append_text(buf, " 本地编辑", cx);
    }
    fs::write(&second, "第二份磁盘改动").unwrap();
    second_buf.update(cx, |b, cx| b.file_changed_on_disk(cx));

    let result = project.update(cx, |p, cx| {
        p.save_file_buffers(
            vec![
                (first_buf.clone(), first.clone()),
                (second_buf.clone(), second.clone()),
            ],
            FileSaveConflictPolicy::Reject,
            cx,
        )
    });
    assert!(matches!(result, Err(BufferSaveError::Conflict(path)) if path == second));
    assert_eq!(fs::read_to_string(&first).unwrap(), "第一份原内容");
    assert_eq!(fs::read_to_string(&second).unwrap(), "第二份磁盘改动");
    assert_eq!(buffer_text(&first_buf, cx), "第一份原内容 本地编辑");
}
