use std::fs;

use gpui::TestAppContext;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Edit, TextRange, TransactionMetadata};

use super::{super::*, support::*};
use crate::test_support::test_project;

fn wait_for_diff_ready(view: &Entity<DiffView>, cx: &mut TestAppContext) {
    for _ in 0..20 {
        cx.run_until_parked();
        let ready = view.read_with(cx, |view, cx| {
            let files = view.document.file_list().files.len();
            let calculated = view.document.calculated_paths(cx).len();
            files > 0 && calculated == files
        });
        if ready {
            break;
        }
    }
}

/// 构造包含单个文件、两个互相分离的变更块的仓库。
fn two_hunk_repository() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let mut base_lines = Vec::new();
    for i in 1..=20 {
        base_lines.push(format!("line {i}"));
    }
    let base_text = format!("{}\n", base_lines.join("\n"));

    let mut working_lines = base_lines;
    working_lines[1] = "line 2 modified".to_owned();
    working_lines[17] = "line 18 modified".to_owned();
    let working_text = format!("{}\n", working_lines.join("\n"));

    let (dir, root) = repository_with_files(&[("demo.rs", base_text.as_bytes())]);
    let file_path = root.join("demo.rs");
    fs::write(&file_path, working_text).expect("应写入包含两个变更块的工作区内容");
    (dir, root, file_path)
}

#[gpui::test]
fn hunk_and_file_review_states_aggregate_without_auto_folding(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository();
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);

    let sources: Vec<DiffHunkSource> = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2, "测试仓库应有两个独立变更块");
        hunks.into_iter().map(|(_, item)| item.source).collect()
    });

    // 标记第一个 hunk 为已审：总进度 1/2，文件级仍为 Unreviewed 且未折叠。
    view.update(cx, |view, cx| {
        view.toggle_hunk_reviewed(sources[0].clone(), cx);
        let summary = view.review.overall_summary(&view.document, cx);
        assert_eq!(summary.total_hunks, 2);
        assert_eq!(summary.reviewed_hunks, 1);
        assert_eq!(summary.stale_hunks, 0);
        assert_eq!(summary.file_state(), ReviewState::Unreviewed);
        assert_eq!(
            view.review.hunk_state(&sources[0], &view.document, cx),
            ReviewState::Reviewed
        );
        assert_eq!(
            view.review.hunk_state(&sources[1], &view.document, cx),
            ReviewState::Unreviewed
        );
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 标记第二个 hunk 后，文件级派生状态自动变为 Reviewed，仍不自动折叠。
    view.update(cx, |view, cx| {
        view.toggle_hunk_reviewed(sources[1].clone(), cx);
        let file_summary = view.review.file_summary(&file_path, &view.document, cx);
        assert_eq!(file_summary.reviewed_hunks, 2);
        assert_eq!(file_summary.file_state(), ReviewState::Reviewed);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 再次按文件级切换：取消全部已审，文件保持展开。
    view.update(cx, |view, cx| {
        view.toggle_file_reviewed(&file_path, cx);
        let file_summary = view.review.file_summary(&file_path, &view.document, cx);
        assert_eq!(file_summary.reviewed_hunks, 0);
        assert_eq!(file_summary.file_state(), ReviewState::Unreviewed);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 一键标记整个文件已审：全部 hunk 变为 Reviewed 且不自动折叠文件。
    view.update(cx, |view, cx| {
        view.toggle_file_reviewed(&file_path, cx);
        let file_summary = view.review.file_summary(&file_path, &view.document, cx);
        assert_eq!(file_summary.reviewed_hunks, 2);
        assert_eq!(file_summary.file_state(), ReviewState::Reviewed);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });
}

#[gpui::test]
fn editing_reviewed_hunk_marks_only_that_hunk_stale_and_recovers_on_revert(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository();
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);

    let working = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        let first_buffer_id = hunks[0].1.source.buffer_id;
        view.document
            .diff_for_buffer(first_buffer_id, cx)
            .unwrap()
            .diff
            .read(cx)
            .working()
            .clone()
    });

    // 一键标为已审，文件保持展开。
    view.update(cx, |view, cx| {
        view.toggle_file_reviewed(&file_path, cx);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 修改第一个 hunk 的内容；第二个 hunk 不受影响。
    working.update(cx, |buffer, cx| {
        let snapshot = buffer.text_snapshot();
        let line_slice = snapshot.slice_line(Line::new(1)).unwrap();
        let line_range = line_slice.range();
        let original = line_slice.as_str().to_owned();
        assert!(original.contains("line 2 modified"));
        let edit = Edit::replace(
            TextRange::new(line_range.start(), line_range.end()).unwrap(),
            "line 2 edited again\n",
        );
        buffer
            .edit([edit], TransactionMetadata::default(), cx)
            .expect("应成功修改第一个变更块");
    });
    wait_for_diff_ready(&view, cx);

    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        let first_state = view
            .review
            .hunk_state(&hunks[0].1.source, &view.document, cx);
        let second_state = view
            .review
            .hunk_state(&hunks[1].1.source, &view.document, cx);
        assert_eq!(
            first_state,
            ReviewState::Stale,
            "被修改的已审块必须转为待复审"
        );
        assert_eq!(
            second_state,
            ReviewState::Reviewed,
            "未修改的另一个已审块不得受影响"
        );
        let summary = view.review.overall_summary(&view.document, cx);
        assert_eq!(summary.total_hunks, 2);
        assert_eq!(summary.reviewed_hunks, 1);
        assert_eq!(summary.stale_hunks, 1);
        assert_eq!(summary.file_state(), ReviewState::Stale);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });

    // 将第一个 hunk 改回原已审内容：状态自动恢复为 Reviewed，文件保持展开。
    working.update(cx, |buffer, cx| {
        let snapshot = buffer.text_snapshot();
        let line_slice = snapshot.slice_line(Line::new(1)).unwrap();
        let line_range = line_slice.range();
        let edit = Edit::replace(
            TextRange::new(line_range.start(), line_range.end()).unwrap(),
            "line 2 modified\n",
        );
        buffer
            .edit([edit], TransactionMetadata::default(), cx)
            .expect("应成功将第一个变更块改回原已审内容");
    });
    wait_for_diff_ready(&view, cx);

    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        assert_eq!(
            view.review
                .hunk_state(&hunks[0].1.source, &view.document, cx),
            ReviewState::Reviewed,
            "内容改回原已审指纹后应自动恢复为已审"
        );
        let summary = view.review.overall_summary(&view.document, cx);
        assert_eq!(summary.total_hunks, 2);
        assert_eq!(summary.reviewed_hunks, 2);
        assert_eq!(summary.stale_hunks, 0);
        assert_eq!(summary.file_state(), ReviewState::Reviewed);
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
    });
}

#[gpui::test]
fn unreviewed_navigation_skips_reviewed_and_unfolds_target_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_dir, root, file_path) = two_hunk_repository();
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    wait_for_diff_ready(&view, cx);

    let (hunk_lines, sources) = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(hunks.len(), 2);
        let lines: Vec<usize> = hunks
            .iter()
            .map(|(_, item)| resolved_hunk_visual_lines(item).start)
            .collect();
        let sources: Vec<DiffHunkSource> = hunks.into_iter().map(|(_, item)| item.source).collect();
        (lines, sources)
    });

    // 标记第一个 hunk 为已审后，下一个未审应跳到第二个 hunk。
    view.update(cx, |view, cx| {
        view.toggle_hunk_reviewed(sources[0].clone(), cx);
        let jumped = view.navigate_hunk(true, true, cx);
        assert!(jumped, "仍有未审变更块时应能跳转");
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[1]));
    });

    // 折叠文件后，向上导航到未审 hunk 应自动展开文件。
    view.update(cx, |view, cx| {
        view.editor.update(cx, |editor, cx| {
            editor.set_file_folded(&file_path, true, cx)
        });
        assert!(view.editor.read(cx).is_file_folded(&file_path, cx));
        assert!(view.navigate_hunk(false, true, cx));
        assert!(!view.editor.read(cx).is_file_folded(&file_path, cx));
        assert_eq!(view.current_cursor_line(cx), Some(hunk_lines[1]));
    });

    // 全部标为已审后，下一个未审应返回 false；普通 NextHunk 仍可跳转。
    view.update(cx, |view, cx| {
        view.toggle_hunk_reviewed(sources[1].clone(), cx);
        assert!(!view.navigate_hunk(true, true, cx));
        assert!(view.navigate_hunk(true, false, cx));
    });
}

#[gpui::test]
fn diff_calculation_notifies_observers_for_review_controls(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use std::{cell::Cell, rc::Rc};

    let (_dir, root, _file_path) = two_hunk_repository();
    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    let notified = Rc::new(Cell::new(0usize));
    let notified_clone = notified.clone();
    let _subscription = cx.update(|cx| {
        cx.observe(&view, move |_, _| {
            notified_clone.set(notified_clone.get() + 1);
        })
    });

    wait_for_diff_ready(&view, cx);
    let summary = view.read_with(cx, |view, cx| {
        view.review.overall_summary(&view.document, cx)
    });
    assert_eq!(summary.total_hunks, 2);
    assert!(
        notified.get() > 0,
        "后台 diff 计算完成后必须通知观察者，以便工具栏刷新审查进度与按钮"
    );
}
