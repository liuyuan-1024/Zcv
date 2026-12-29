use std::fs;

use gpui::TestAppContext;

use super::{super::*, support::*};
use crate::test_support::{run_git, test_git_repo, test_project};

#[gpui::test]
fn restore_does_not_discard_edits_made_after_the_choice(cx: &mut TestAppContext) {
    let (_dir, file, project, buffer) = setup_file("open.txt", "磁盘旧内容", cx);
    append_text(&buffer, " 本地编辑", cx);
    fs::write(&file, "磁盘新内容").unwrap();
    buffer.update(cx, |b, cx| b.file_changed_on_disk(cx));

    let task = project.update(cx, |p, cx| {
        p.reload_conflicted_file_buffers(vec![(buffer.clone(), file.clone())], cx)
    });
    append_text(&buffer, " 后续编辑", cx);

    assert!(cx.foreground_executor().block_test(task).is_err());
    assert_eq!(buffer_text(&buffer, cx), "磁盘旧内容 本地编辑 后续编辑");
    assert!(buffer.read_with(cx, |b, _| b.has_disk_conflict()));
}

#[gpui::test]
fn discard_unstaged_files_updates_same_document_and_keeps_post_confirm_edits(
    cx: &mut TestAppContext,
) {
    init_settings(cx);
    let (root, _temp) = test_git_repo();
    let file = root.join("tracked.txt");
    fs::write(&file, "暂存基准\n").unwrap();
    run_git(&root, &["add", "tracked.txt"]);
    fs::write(&file, "磁盘修改\n").unwrap();
    let project = test_project(root, cx);
    cx.run_until_parked();

    let buffer = open_buf(&project, &file, cx);
    append_text(&buffer, "未保存", cx);
    let canonical = AbsolutePathBuf::canonicalize(&file).unwrap();
    let task = project.update(cx, |p, cx| {
        p.discard_unstaged_files(vec![canonical.clone()], cx)
    });
    cx.foreground_executor().block_test(task).unwrap();

    assert_eq!(open_buf(&project, &file, cx), buffer);
    assert!(!buffer.read_with(cx, |b, _| b.is_dirty()));
    assert_eq!(fs::read_to_string(&file).unwrap(), "暂存基准\n");
    assert_eq!(buffer_text(&buffer, cx), "暂存基准\n");

    // 确认后产生的新编辑必须保留并返回错误。
    let task = project.update(cx, |p, cx| p.discard_unstaged_files(vec![canonical], cx));
    append_text(&buffer, "后续新编辑", cx);
    let error = cx.foreground_executor().block_test(task).unwrap_err();
    assert!(format!("{error:#}").contains("新编辑已保留"));
    assert!(buffer.read_with(cx, |b, _| b.is_dirty()));
}
