use std::fs;

use gpui::TestAppContext;
use zcv_settings::{AutosaveSetting, SettingsStore, UserSettings};
use zcv_text::LineEnding;

use super::{super::*, support::*};

fn set_autosave(autosave: AutosaveSetting, cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings {
        autosave,
        ..UserSettings::default()
    }));
}

#[gpui::test]
fn autosave_delay_restarts_after_edits_and_respects_hot_reload(cx: &mut TestAppContext) {
    let delay = Duration::from_millis(100);
    set_autosave(
        AutosaveSetting::AfterDelay {
            milliseconds: 100.try_into().unwrap(),
        },
        cx,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    fs::write(&path, "原文  \n").unwrap();
    let project = empty_project(cx);
    let buffer = open_buf(&project, &path, cx);

    prepend_text(&buffer, "甲", cx);
    cx.run_until_parked();
    cx.executor().advance_clock(delay / 2);
    prepend_text(&buffer, "乙 ", cx);
    cx.run_until_parked();
    cx.executor().advance_clock(delay / 2);
    assert_eq!(fs::read_to_string(&path).unwrap(), "原文  \n");
    cx.executor().advance_clock(delay / 2);
    assert_eq!(fs::read_to_string(&path).unwrap(), "乙 甲原文  \n");

    prepend_text(&buffer, "丙", cx);
    cx.run_until_parked();
    set_autosave(AutosaveSetting::Off, cx);
    cx.executor().advance_clock(delay);
    assert_eq!(fs::read_to_string(&path).unwrap(), "乙 甲原文  \n");
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));
}

#[gpui::test]
fn autosave_checks_disk_before_writing_even_without_a_watcher_event(cx: &mut TestAppContext) {
    set_autosave(AutosaveSetting::OnWindowChange, cx);
    let dir = tempfile::tempdir().unwrap();
    let project = empty_project(cx);
    let buffers: Vec<_> = ["changed.txt", "deleted.txt", "unchanged.txt", "crlf.txt"]
        .into_iter()
        .map(|name| {
            let path = dir.path().join(name);
            fs::write(&path, "原文\n").unwrap();
            let buf = open_buf(&project, &path, cx);
            prepend_text(&buf, "编辑", cx);
            buf
        })
        .collect();
    let changed = dir.path().join("changed.txt");
    let deleted = dir.path().join("deleted.txt");
    let crlf = dir.path().join("crlf.txt");
    fs::write(&changed, "外部修改").unwrap();
    fs::remove_file(&deleted).unwrap();
    fs::write(&crlf, "原文\r\n").unwrap();

    assert!(!project.update(cx, Project::autosave_open_buffers));
    assert_eq!(fs::read_to_string(changed).unwrap(), "外部修改");
    assert!(!deleted.exists());
    assert_eq!(fs::read_to_string(crlf).unwrap(), "原文\r\n");
    assert_eq!(
        fs::read_to_string(dir.path().join("unchanged.txt")).unwrap(),
        "编辑原文\n"
    );
    for buf in [&buffers[0], &buffers[1], &buffers[3]] {
        assert!(buf.read_with(cx, |b, _| b.has_disk_conflict()));
    }
    assert!(!buffers[2].read_with(cx, |b, _| b.is_dirty()));
}

#[gpui::test]
fn autosave_schedules_line_ending_only_changes_and_preserves_disk_format(cx: &mut TestAppContext) {
    set_autosave(
        AutosaveSetting::AfterDelay {
            milliseconds: 100.try_into().unwrap(),
        },
        cx,
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("format.txt");
    fs::write(&path, "正文\n").unwrap();
    let project = empty_project(cx);
    let buffer = open_buf(&project, &path, cx);

    for (ending, expected) in [(LineEnding::Crlf, "正文\r\n"), (LineEnding::Lf, "正文\n")] {
        buffer.update(cx, |b, cx| b.set_line_ending(ending, cx).unwrap());
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(100));
        assert_eq!(fs::read_to_string(&path).unwrap(), expected);
        assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));
    }
}
