use std::fs;

use gpui::{AppContext, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

use super::super::*;
use crate::test_support::{test_git_repo, test_project};

#[gpui::test]
fn restore_does_not_discard_edits_made_after_the_choice(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("open.txt");
    fs::write(&file, "磁盘旧内容").unwrap();
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .unwrap();
    buffer
        .update(cx, |buffer, cx| {
            buffer.edit(
                [Edit::insert(buffer.len_bytes(), " 本地编辑").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .unwrap();
    fs::write(&file, "磁盘新内容").unwrap();
    buffer.update(cx, |buffer, cx| buffer.file_changed_on_disk(cx));
    let task = project.update(cx, |project, cx| {
        project.reload_conflicted_file_buffers(vec![(buffer.clone(), file.clone())], cx)
    });
    buffer
        .update(cx, |buffer, cx| {
            buffer.edit(
                [Edit::insert(buffer.len_bytes(), " 后续编辑").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .unwrap();

    assert!(cx.foreground_executor().block_test(task).is_err());
    let snapshot = cx.read_entity(&buffer, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str(),
        "磁盘旧内容 本地编辑 后续编辑"
    );
    assert!(cx.read_entity(&buffer, |buffer, _| buffer.has_disk_conflict()));
}

#[gpui::test]
fn discard_unstaged_files_updates_the_same_dirty_document(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    fs::write(root.join("tracked.txt"), "暂存基准\n").unwrap();
    crate::test_support::run_git(&root, &["add", "tracked.txt"]);
    fs::write(root.join("tracked.txt"), "磁盘修改\n").unwrap();
    let project = test_project(root.clone(), cx);
    cx.run_until_parked();
    let file = root.join("tracked.txt");
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .unwrap();
    buffer
        .update(cx, |buffer, cx| {
            buffer.edit(
                [Edit::insert(buffer.len_bytes(), "未保存").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .unwrap();
    let path = AbsolutePathBuf::canonicalize(&file).unwrap();
    let task = project.update(cx, |project, cx| {
        project.discard_unstaged_files(vec![path], cx)
    });
    cx.foreground_executor().block_test(task).unwrap();
    let reopened = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .unwrap();
    assert_eq!(buffer, reopened);
    assert!(!buffer.read_with(cx, |buffer, _| buffer.is_dirty()));
    assert_eq!(fs::read_to_string(file).unwrap(), "暂存基准\n");
    let text = buffer.read_with(cx, |buffer, _| {
        let snapshot = buffer.text_snapshot();
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str()
            .to_string()
    });
    assert_eq!(text, "暂存基准\n");
}

#[gpui::test]
fn discard_unstaged_files_keeps_edits_made_after_confirmation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    cx.run_until_parked();
    let file = root.join("tracked.txt");
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .unwrap();
    let task = project.update(cx, |project, cx| {
        project.discard_unstaged_files(vec![AbsolutePathBuf::canonicalize(&file).unwrap()], cx)
    });
    buffer
        .update(cx, |buffer, cx| {
            buffer.edit(
                [Edit::insert(buffer.len_bytes(), "后续新编辑").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .unwrap();
    let error = cx.foreground_executor().block_test(task).unwrap_err();
    assert!(format!("{error:#}").contains("新编辑已保留"));
    assert!(buffer.read_with(cx, |buffer, _| buffer.is_dirty()));
}
