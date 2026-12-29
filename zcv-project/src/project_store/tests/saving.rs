use std::fs;

use gpui::{AppContext, TestAppContext};
use zcv_language::LanguageBuffer;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, LineEnding, TextEncoding};

use super::{super::*, support::*};
use crate::test_support::{test_git_repo, test_languages, test_project};

#[gpui::test]
fn write_buffer_to_path_updates_dirty_state_only_on_success(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let buffer = cx.new(|cx| {
        let buf = Buffer::from_text("旧内容".to_owned(), BufferConfig::default()).unwrap();
        LanguageBuffer::new(buf, None, test_languages(), cx)
    });
    append_text(&buffer, " + 新内容", cx);
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));

    // 写入不存在的父目录失败时保持脏态。
    let missing = dir.path().join("missing/file.txt");
    assert!(
        write_buffer_to_path(&buffer.read_with(cx, |b, _| b.text_snapshot()), &missing).is_err()
    );
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));

    // 写入成功并 did_save 后落盘且清除脏态。
    let path = dir.path().join("saved.txt");
    buffer.update(cx, |b, cx| {
        let snap = b.text_snapshot();
        write_buffer_to_path(&snap, &path).unwrap();
        b.did_save(&snap, cx);
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "旧内容 + 新内容");
    assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));
}

#[gpui::test]
fn saving_crlf_input_preserves_crlf_and_marks_that_version_clean(cx: &mut TestAppContext) {
    let (_dir, path, project, buffer) = setup_file("document.txt", "甲\r\n乙\r", cx);
    append_text(&buffer, "丙\r\n", cx);
    assert_eq!(buffer_text(&buffer, cx), "甲\n乙\n丙\n");

    save_buf(&project, &buffer, &path, FileSaveConflictPolicy::Reject, cx).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "甲\r\n乙\r\n丙\r\n");
    assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));
}

#[gpui::test]
fn save_formats_the_source_buffer_as_one_undo_step_before_writing(cx: &mut TestAppContext) {
    let (_dir, path, project, buffer) = setup_file("document.txt", "甲  \n乙\t \n \t\n", cx);
    let before = buffer.read_with(cx, |b, _| b.version());

    save_buf(&project, &buffer, &path, FileSaveConflictPolicy::Reject, cx).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "甲\n乙\n");
    buffer.read_with(cx, |b, _| {
        assert_ne!(b.version(), before);
        assert!(!b.is_dirty());
    });

    buffer.update(cx, |b, cx| b.undo(cx)).unwrap().unwrap();
    assert_eq!(buffer_text(&buffer, cx), "甲  \n乙\t \n \t\n");
    buffer.read_with(cx, |b, _| {
        assert!(b.is_dirty());
        assert!(!b.can_undo());
    });
}

#[gpui::test]
fn saving_empty_or_already_formatted_file_does_not_create_an_edit(cx: &mut TestAppContext) {
    init_settings(cx);
    let dir = tempfile::tempdir().unwrap();
    let project = test_project(dir.path().to_path_buf(), cx);
    for (name, contents) in [("empty.txt", ""), ("formatted.txt", "内容\n")] {
        let path = dir.path().join(name);
        fs::write(&path, contents).unwrap();
        let buffer = open_buf(&project, &path, cx);
        let before = buffer.read_with(cx, |b, _| b.version());

        save_buf(&project, &buffer, &path, FileSaveConflictPolicy::Reject, cx).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
        buffer.read_with(cx, |b, _| {
            assert_eq!(b.version(), before);
            assert!(!b.is_dirty());
            assert!(!b.can_undo());
        });
    }
}

#[gpui::test]
fn save_whitespace_settings_apply_independently_and_respect_language_overrides(
    cx: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    for (trim, final_nl, expected) in [(false, true, "a  \nb\n"), (true, false, "a\nb\n\n")] {
        cx.set_global(SettingsStore::new(UserSettings {
            remove_trailing_whitespace_on_save: trim,
            ensure_final_newline_on_save: final_nl,
            ..UserSettings::default()
        }));
        let path = dir.path().join(format!("doc_{trim}_{final_nl}.txt"));
        fs::write(&path, "a  \nb  \n\n").unwrap();
        let project = test_project(dir.path().to_path_buf(), cx);
        let buffer = open_buf(&project, &path, cx);
        save_buf(&project, &buffer, &path, FileSaveConflictPolicy::Reject, cx).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    }

    // 语言级覆盖不影响全局默认行为。
    let rust_path = dir.path().join("main.rs");
    let text_path = dir.path().join("notes.txt");
    fs::write(&rust_path, "fn main() {}  \n\n").unwrap();
    fs::write(&text_path, "notes  \n\n").unwrap();
    let mut settings = SettingsStore::new(UserSettings::default());
    settings
        .set_user_settings(
            r#"{"languages":{"Rust":{"remove_trailing_whitespace_on_save":false,"ensure_final_newline_on_save":false}}}"#,
        )
        .unwrap();
    cx.set_global(settings);
    let project = test_project(dir.path().to_path_buf(), cx);
    let rust = open_buf(&project, &rust_path, cx);
    let text = open_buf(&project, &text_path, cx);
    project
        .update(cx, |p, cx| {
            p.save_file_buffers(
                vec![(rust, rust_path.clone()), (text, text_path.clone())],
                FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(&rust_path).unwrap(),
        "fn main() {}  \n\n"
    );
    assert_eq!(fs::read_to_string(&text_path).unwrap(), "notes\n");
}

#[gpui::test]
fn failed_write_keeps_save_format_edit_dirty(cx: &mut TestAppContext) {
    let (dir, path, project, buffer) = setup_file("document.txt", "内容  ", cx);
    let missing_path = dir.path().join("missing/document.txt");
    assert!(
        save_buf(
            &project,
            &buffer,
            &missing_path,
            FileSaveConflictPolicy::Reject,
            cx
        )
        .is_err()
    );
    assert_eq!(buffer_text(&buffer, cx), "内容\n");
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));
    assert_eq!(fs::read_to_string(&path).unwrap(), "内容  ");
}

#[gpui::test]
fn saving_buffer_refreshes_git_status(cx: &mut TestAppContext) {
    init_settings(cx);
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    cx.run_until_parked();

    let file = root.join("tracked.txt");
    let buffer = open_buf(&project, &file, cx);
    append_text(&buffer, "新增行\n", cx);
    cx.run_until_parked();
    assert!(
        project
            .update(cx, |p, cx| git_status_for_path(p, &file, cx))
            .is_none()
    );

    save_buf(&project, &buffer, &file, FileSaveConflictPolicy::Reject, cx).unwrap();
    cx.run_until_parked();
    let entry = project
        .update(cx, |p, cx| git_status_for_path(p, &file, cx))
        .unwrap();
    assert!(entry.status.is_modified());
}

#[gpui::test]
fn save_events_preserve_undo_history(cx: &mut TestAppContext) {
    let (_dir, file, project, buffer) = setup_file("document.txt", "原内容", cx);
    append_text(&buffer, " + 修改", cx);

    save_buf(&project, &buffer, &file, FileSaveConflictPolicy::Reject, cx).unwrap();
    emit_fs_event(&project, &file, Some(PathEventKind::Changed), cx);

    assert!(buffer.read_with(cx, |b, _| b.can_undo()));
    buffer.update(cx, |b, cx| b.undo(cx)).unwrap().unwrap();
    assert_eq!(buffer_text(&buffer, cx), "原内容 + 修改");
    buffer.update(cx, |b, cx| b.undo(cx)).unwrap().unwrap();
    assert_eq!(buffer_text(&buffer, cx), "原内容");
    buffer.read_with(cx, |b, _| {
        assert!(b.is_dirty());
        assert!(b.can_redo());
    });

    // 延迟到达的保存事件不得反向覆盖撤销后的脏文档。
    emit_fs_event(&project, &file, Some(PathEventKind::Changed), cx);
    assert_eq!(buffer_text(&buffer, cx), "原内容");
    assert!(buffer.read_with(cx, |b, _| b.can_redo()));
}

#[gpui::test]
fn line_ending_switch_writes_crlf_and_lf_without_truncation(cx: &mut TestAppContext) {
    let (_dir, path, project, buffer) = setup_file("换行.txt", "甲\n乙\n", cx);
    let version = buffer.read_with(cx, |b, _| b.version());
    for (ending, expected) in [
        (LineEnding::Crlf, "甲\r\n乙\r\n"),
        (LineEnding::Lf, "甲\n乙\n"),
    ] {
        buffer.update(cx, |b, cx| b.set_line_ending(ending, cx).unwrap());
        assert!(buffer.read_with(cx, |b, _| b.is_dirty()));
        save_buf(&project, &buffer, &path, FileSaveConflictPolicy::Reject, cx).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        buffer.read_with(cx, |b, _| {
            assert_eq!(b.version(), version);
            assert!(!b.is_dirty());
        });
    }
}

#[gpui::test]
async fn encoding_save_and_reopen_roundtrip_and_rejects_dirty_reopen(cx: &mut TestAppContext) {
    let (_dir, path, project, buffer) = setup_file("编码.txt", "你好\n", cx);
    assert_eq!(
        buffer.read_with(cx, |b, _| b.encoding()),
        TextEncoding::Utf8
    );

    // 切换编码并校验脏文档拒绝直接按编码重开。
    buffer.update(cx, |b, cx| {
        b.set_encoding(TextEncoding::Gb18030, cx).unwrap()
    });
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));
    let dirty_reopen = project
        .update(cx, |p, cx| {
            p.reopen_buffer_with_encoding(buffer.clone(), TextEncoding::Utf8, cx)
        })
        .await;
    assert!(dirty_reopen.is_err());

    save_buf(&project, &buffer, &path, FileSaveConflictPolicy::Reject, cx).unwrap();
    let mut expected_gb18030 = Vec::new();
    TextEncoding::Gb18030
        .encode_into("你好\n", &mut expected_gb18030)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), expected_gb18030);
    assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));

    // 干净文档按 ISO-8859-1 再按 GB18030 重新解码。
    for (encoding, matches_original) in [
        (TextEncoding::Iso88591, false),
        (TextEncoding::Gb18030, true),
    ] {
        project
            .update(cx, |p, cx| {
                p.reopen_buffer_with_encoding(buffer.clone(), encoding, cx)
            })
            .await
            .unwrap();
        assert_eq!(buffer.read_with(cx, |b, _| b.encoding()), encoding);
        assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));
        assert_eq!(buffer_text(&buffer, cx) == "你好\n", matches_original);
    }
}
