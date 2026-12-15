use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{AppContext, TestAppContext};

use zcv_language::LanguageBuffer;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Edit, TransactionMetadata};

use super::{super::*, support::*};
use crate::test_support::{test_git_repo, test_languages, test_project};

fn test_file_path() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("系统时间应晚于 Unix Epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "project-save-test-{}-{nonce}.txt",
        std::process::id()
    ))
}

#[gpui::test]
fn saving_buffer_writes_current_version_and_marks_it_clean(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = test_file_path();
    let language_buffer = cx.new(|cx| {
        let buffer =
            Buffer::from_text("旧内容".to_owned(), BufferConfig::default()).expect("应创建 Buffer");
        LanguageBuffer::new(buffer, None, test_languages(), cx)
    });
    language_buffer.update(cx, |language_buffer, cx| {
        let len = language_buffer.len_bytes();
        language_buffer
            .edit(
                [Edit::insert(len, " + 新内容").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("测试编辑应成功");
    });
    assert!(language_buffer.read_with(cx, |language_buffer, _| language_buffer.is_dirty()));

    language_buffer.update(cx, |language_buffer, cx| {
        write_buffer_to_path(&language_buffer.text_snapshot(), &path).expect("保存应成功");
        language_buffer.did_save(&language_buffer.text_snapshot(), cx);
    });

    assert_eq!(
        fs::read_to_string(&path).expect("应读回文件"),
        "旧内容 + 新内容"
    );
    assert!(!language_buffer.read_with(cx, |language_buffer, _| language_buffer.is_dirty()));
    fs::remove_file(path).expect("测试文件应可删除");
}

#[gpui::test]
fn saving_crlf_input_preserves_crlf_and_marks_that_version_clean(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let path = directory.path().join("document.txt");
    fs::write(&path, "甲\r\n乙\r").expect("应创建文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .expect("应打开文件");
    buffer
        .update(cx, |buffer, cx| {
            buffer.edit(
                [Edit::insert(buffer.len_bytes(), "丙\r\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .expect("编辑应成功");

    let snapshot = buffer.read_with(cx, |buffer, _| buffer.text_snapshot());
    let expected = snapshot
        .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
        .expect("快照应可读取")
        .as_str()
        .to_owned();
    assert_eq!(expected, "甲\n乙\n丙\n");

    project
        .update(cx, |project, cx| {
            project.save_file_buffers(
                vec![(buffer.clone(), path.clone())],
                FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .expect("保存应成功");

    assert_eq!(
        fs::read_to_string(&path).expect("应读回文件"),
        expected.replace('\n', "\r\n")
    );
    buffer.read_with(cx, |buffer, _| {
        assert!(!buffer.is_dirty());
    });
}

#[gpui::test]
fn save_formats_the_source_buffer_as_one_undo_step_before_writing(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时目录");
    let path = directory.path().join("document.txt");
    fs::write(&path, "甲  \n乙\t \n \t\n").expect("应创建文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .expect("应打开文件");
    let before = buffer.read_with(cx, |buffer, _| buffer.version());

    project
        .update(cx, |project, cx| {
            project.save_file_buffers(
                vec![(buffer.clone(), path.clone())],
                FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .expect("保存应成功");

    assert_eq!(fs::read_to_string(&path).unwrap(), "甲\n乙\n");
    buffer.read_with(cx, |buffer, _| {
        let snapshot = buffer.text_snapshot();
        assert_ne!(snapshot.version(), before);
        assert!(!buffer.is_dirty());
    });
    buffer
        .update(cx, |buffer, cx| buffer.undo(cx))
        .expect("撤销应成功")
        .expect("保存整理应可撤销");
    buffer.read_with(cx, |buffer, _| {
        let snapshot = buffer.text_snapshot();
        assert_eq!(
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .unwrap()
                .as_str(),
            "甲  \n乙\t \n \t\n"
        );
        assert!(buffer.is_dirty());
        assert!(!buffer.can_undo());
    });
}

#[gpui::test]
fn saving_empty_or_already_formatted_file_does_not_create_an_edit(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let project = test_project(directory.path().to_path_buf(), cx);
    for (name, contents) in [("empty.txt", ""), ("formatted.txt", "内容\n")] {
        let path = directory.path().join(name);
        fs::write(&path, contents).unwrap();
        let buffer = project
            .update(cx, |project, cx| project.open_buffer(&path, cx))
            .unwrap();
        let before = buffer.read_with(cx, |buffer, _| buffer.version());

        project
            .update(cx, |project, cx| {
                project.save_file_buffers(
                    vec![(buffer.clone(), path.clone())],
                    FileSaveConflictPolicy::Reject,
                    cx,
                )
            })
            .unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
        buffer.read_with(cx, |buffer, _| {
            assert_eq!(buffer.version(), before);
            assert!(!buffer.is_dirty());
            assert!(!buffer.can_undo());
        });
    }
}

#[gpui::test]
fn save_whitespace_settings_apply_independently(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("document.txt");
    fs::write(&path, "a  \nb  \n\n").unwrap();
    cx.update(|cx| {
        let settings = UserSettings {
            remove_trailing_whitespace_on_save: false,
            ..UserSettings::default()
        };
        cx.set_global(SettingsStore::new(settings));
    });
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .unwrap();

    project
        .update(cx, |project, cx| {
            project.save_file_buffers(
                vec![(buffer.clone(), path.clone())],
                FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "a  \nb\n");
}

#[gpui::test]
fn disabling_final_newline_keeps_extra_blank_lines_after_trimming(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("document.txt");
    fs::write(&path, "a  \nb  \n\n").unwrap();
    cx.update(|cx| {
        let settings = UserSettings {
            ensure_final_newline_on_save: false,
            ..UserSettings::default()
        };
        cx.set_global(SettingsStore::new(settings));
    });
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .unwrap();

    project
        .update(cx, |project, cx| {
            project.save_file_buffers(
                vec![(buffer.clone(), path.clone())],
                FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb\n\n");
}

#[gpui::test]
fn save_uses_language_override_without_changing_global_defaults(cx: &mut TestAppContext) {
    let directory = tempfile::tempdir().unwrap();
    let rust_path = directory.path().join("main.rs");
    let text_path = directory.path().join("notes.txt");
    fs::write(&rust_path, "fn main() {}  \n\n").unwrap();
    fs::write(&text_path, "notes  \n\n").unwrap();
    cx.update(|cx| {
        let mut settings = SettingsStore::new(UserSettings::default());
        settings
            .set_user_settings(
                r#"{"languages":{"Rust":{"remove_trailing_whitespace_on_save":false,"ensure_final_newline_on_save":false}}}"#,
            )
            .unwrap();
        cx.set_global(settings);
    });
    let project = test_project(directory.path().to_path_buf(), cx);
    let rust = project
        .update(cx, |project, cx| project.open_buffer(&rust_path, cx))
        .unwrap();
    let text = project
        .update(cx, |project, cx| project.open_buffer(&text_path, cx))
        .unwrap();

    project
        .update(cx, |project, cx| {
            project.save_file_buffers(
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
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("document.txt");
    fs::write(&path, "内容  ").unwrap();
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .unwrap();
    let missing_path = directory.path().join("missing").join("document.txt");

    assert!(
        project
            .update(cx, |project, cx| {
                project.save_file_buffers(
                    vec![(buffer.clone(), missing_path)],
                    FileSaveConflictPolicy::Reject,
                    cx,
                )
            })
            .is_err()
    );
    buffer.read_with(cx, |buffer, _| {
        let snapshot = buffer.text_snapshot();
        assert_eq!(
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .unwrap()
                .as_str(),
            "内容\n"
        );
        assert!(buffer.is_dirty());
    });
    assert_eq!(fs::read_to_string(&path).unwrap(), "内容  ");
}

#[gpui::test]
fn failed_save_keeps_buffer_dirty(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = test_file_path().join("missing.txt");
    let language_buffer = cx.new(|cx| {
        let buffer =
            Buffer::from_text("内容".to_owned(), BufferConfig::default()).expect("应创建 Buffer");
        LanguageBuffer::new(buffer, None, test_languages(), cx)
    });
    language_buffer.update(cx, |language_buffer, cx| {
        language_buffer
            .edit(
                [Edit::insert(ByteOffset::ZERO, "未保存").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("测试编辑应成功");
    });

    assert!(
        write_buffer_to_path(
            &language_buffer.read_with(cx, |language_buffer, _| language_buffer.text_snapshot()),
            &path
        )
        .is_err()
    );
    assert!(language_buffer.read_with(cx, |language_buffer, _| language_buffer.is_dirty()));
}

#[gpui::test]
fn saving_buffer_refreshes_git_status(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (root, _temp) = test_git_repo();
    let project = test_project(root.clone(), cx);
    cx.run_until_parked();

    // 打开并修改 buffer（未保存），git 状态应仍为干净（status 反映磁盘）。
    let file = root.join("tracked.txt");
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开文件");
    buffer
        .update(cx, |language_buffer, cx| {
            let offset = language_buffer.len_bytes();
            language_buffer.edit(
                [Edit::insert(offset, "新增行\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .expect("编辑应成功");
    cx.run_until_parked();
    assert!(
        project
            .update(cx, |project, cx| git_status_for_path(project, &file, cx))
            .is_none()
    );

    // 保存后 git 状态应变为已修改。
    project
        .update(cx, |project, cx| {
            project.save_file_buffers(
                vec![(buffer.clone(), file.clone())],
                FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .expect("保存应成功");
    cx.run_until_parked();
    let entry = project
        .update(cx, |project, cx| git_status_for_path(project, &file, cx))
        .expect("保存后应有 git 状态");
    assert!(entry.status.is_modified());
}

#[gpui::test]
fn save_events_preserve_undo_history(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时项目目录");
    let file = directory.path().join("document.txt");
    fs::write(&file, "原内容").expect("应创建测试文件");
    let project = test_project(directory.path().to_path_buf(), cx);
    let language_buffer = project
        .update(cx, |project, cx| project.open_buffer(&file, cx))
        .expect("应打开测试文件");
    language_buffer
        .update(cx, |language_buffer, cx| {
            let offset = language_buffer.len_bytes();
            language_buffer.edit(
                [Edit::insert(offset, " + 修改").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
        })
        .expect("编辑应成功");

    project
        .update(cx, |project, cx| {
            project.save_file_buffers(
                vec![(language_buffer.clone(), file.clone())],
                FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .expect("保存应成功");
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![
                PathEvent::new(file.clone(), Some(PathEventKind::Changed))
                    .expect("测试事件路径应为绝对路径"),
            ],
            cx,
        );
    });

    language_buffer.read_with(cx, |language_buffer, _| assert!(language_buffer.can_undo()));
    language_buffer
        .update(cx, |language_buffer, cx| language_buffer.undo(cx))
        .expect("撤销应成功")
        .expect("保存整理应可撤销");
    language_buffer.read_with(cx, |language_buffer, _| {
        let snapshot = language_buffer.text_snapshot();
        assert_eq!(
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .expect("应读取完整文本")
                .as_str(),
            "原内容 + 修改"
        );
    });
    language_buffer
        .update(cx, |language_buffer, cx| language_buffer.undo(cx))
        .expect("撤销应成功")
        .expect("保存前的编辑应仍在历史中");
    language_buffer.read_with(cx, |language_buffer, _| {
        let snapshot = language_buffer.text_snapshot();
        assert_eq!(
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .expect("应读取完整文本")
                .as_str(),
            "原内容"
        );
        assert!(language_buffer.is_dirty());
        assert!(language_buffer.can_redo());
    });

    // 同一次保存可能产生重复或延迟事件；用户撤销后文档已变脏，事件不能反向覆盖。
    project.update(cx, |project, cx| {
        project.process_fs_events(
            vec![
                PathEvent::new(file.clone(), Some(PathEventKind::Changed))
                    .expect("测试事件路径应为绝对路径"),
            ],
            cx,
        );
    });
    language_buffer.read_with(cx, |language_buffer, _| {
        let snapshot = language_buffer.text_snapshot();
        assert_eq!(
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .expect("应读取完整文本")
                .as_str(),
            "原内容"
        );
        assert!(language_buffer.can_redo());
    });
}

#[gpui::test]
fn line_ending_switch_writes_crlf_and_lf_without_truncation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("换行.txt");
    fs::write(&path, "甲\n乙\n").unwrap();
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .unwrap();
    let version = buffer.read_with(cx, |source, _| source.version());
    for (ending, expected) in [
        (zcv_text::LineEnding::Crlf, "甲\r\n乙\r\n"),
        (zcv_text::LineEnding::Lf, "甲\n乙\n"),
    ] {
        buffer.update(cx, |source, cx| source.set_line_ending(ending, cx).unwrap());
        assert!(buffer.read_with(cx, |source, _| source.is_dirty()));
        project
            .update(cx, |project, cx| {
                project.save_file_buffers(
                    vec![(buffer.clone(), path.clone())],
                    FileSaveConflictPolicy::Reject,
                    cx,
                )
            })
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        buffer.read_with(cx, |source, _| {
            assert_eq!(source.version(), version);
            assert!(!source.is_dirty());
        });
    }
}

#[gpui::test]
async fn encoding_save_and_reopen_roundtrip_and_rejects_dirty_reopen(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("编码.txt");
    fs::write(&path, "你好\n").unwrap();
    let project = test_project(directory.path().to_path_buf(), cx);
    let buffer = project
        .update(cx, |project, cx| project.open_buffer(&path, cx))
        .unwrap();
    assert_eq!(
        buffer.read_with(cx, |source, _| source.encoding()),
        zcv_text::TextEncoding::Utf8
    );

    // 切换编码保存为 GB18030，磁盘字节按 GB18030 写入。
    buffer.update(cx, |source, cx| {
        source
            .set_encoding(zcv_text::TextEncoding::Gb18030, cx)
            .unwrap()
    });
    assert!(buffer.read_with(cx, |source, _| source.is_dirty()));
    // 脏文档不允许直接按编码重新打开。
    let dirty_reopen = project
        .update(cx, |project, cx| {
            project.reopen_buffer_with_encoding(buffer.clone(), zcv_text::TextEncoding::Utf8, cx)
        })
        .await;
    assert!(dirty_reopen.is_err());

    project
        .update(cx, |project, cx| {
            project.save_file_buffers(
                vec![(buffer.clone(), path.clone())],
                FileSaveConflictPolicy::Reject,
                cx,
            )
        })
        .unwrap();
    let raw = fs::read(&path).unwrap();
    let mut expected_gb18030 = Vec::new();
    zcv_text::TextEncoding::Gb18030
        .encode_into("你好\n", &mut expected_gb18030)
        .unwrap();
    assert_eq!(raw, expected_gb18030);
    assert!(!buffer.read_with(cx, |source, _| source.is_dirty()));

    // 干净文档按指定编码重新打开（如按 ISO-8859-1 再按 GB18030 重新解码）。
    project
        .update(cx, |project, cx| {
            project.reopen_buffer_with_encoding(
                buffer.clone(),
                zcv_text::TextEncoding::Iso88591,
                cx,
            )
        })
        .await
        .unwrap();
    let read_text = |source: &zcv_language::LanguageBuffer| {
        let snap = source.text_snapshot();
        snap.slice_text(zcv_text::TextRange::new(ByteOffset::ZERO, snap.len_bytes()).unwrap())
            .unwrap()
            .as_str()
            .to_owned()
    };
    buffer.read_with(cx, |source, _| {
        assert_eq!(source.encoding(), zcv_text::TextEncoding::Iso88591);
        assert!(!source.is_dirty());
        assert_ne!(read_text(source), "你好\n");
    });

    project
        .update(cx, |project, cx| {
            project.reopen_buffer_with_encoding(buffer.clone(), zcv_text::TextEncoding::Gb18030, cx)
        })
        .await
        .unwrap();
    buffer.read_with(cx, |source, _| {
        assert_eq!(source.encoding(), zcv_text::TextEncoding::Gb18030);
        assert!(!source.is_dirty());
        assert_eq!(read_text(source), "你好\n");
    });
}
