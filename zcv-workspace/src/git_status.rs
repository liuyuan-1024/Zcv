//! 工作区文件列表共用的 Git 状态色。
use gpui::{App, Rgba};
use zcv_git::{FileStatus, FileStatusTone};
use zcv_theme::color;

pub fn git_status_color(status: FileStatus, cx: &App) -> Option<Rgba> {
    let colors = color::current(cx);
    status.display_tone().map(|tone| match tone {
        FileStatusTone::Conflict => colors.status_conflict,
        FileStatusTone::Deleted => colors.version_control_deleted,
        FileStatusTone::Modified => colors.version_control_modified,
        FileStatusTone::Added => colors.version_control_added,
        FileStatusTone::Ignored => colors.text_placeholder,
    })
}
