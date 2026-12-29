use std::{fs, slice, sync::Arc};

use gpui::{Context, TestAppContext};

use zcv_buffer_diff::{BufferDiff, BufferDiffInput, PendingHunk};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{DiffExcerptRanges, DiffFile, MultiBuffer};
use zcv_text::{ByteOffset, Edit, TextRange, TransactionMetadata};

use super::{super::*, support::*};
use crate::test_support::test_project;

fn plain_diff_file(
    working: Entity<LanguageBuffer>,
    base_text: &str,
    path: PathBuf,
    cx: &mut Context<Editor>,
) -> DiffFile {
    let registry = working.read(cx).language_registry();
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                working,
                base_text: Some(Arc::from(base_text)),
                index_text: None,
                path: path.clone(),
                language_registry: registry,
                key: 0,
                operations: None,
            },
            cx,
        )
    });
    DiffFile {
        diff,
        display_path: path,
        excerpt_ranges: DiffExcerptRanges::FullFile,
    }
}

fn hunk_expanded_flags(buffer: &mut MultiBuffer, cx: &mut Context<MultiBuffer>) -> Vec<bool> {
    buffer
        .snapshot(cx)
        .resolved_diff_hunks()
        .into_iter()
        .map(|(_, resolved)| resolved.expanded)
        .collect()
}

#[gpui::test]
fn clearing_pending_hunk_restores_projection_without_rebuilding_files(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) = repository_with_files(&[("pending.txt", "原始内容\n".as_bytes())]);
    fs::write(root.join("pending.txt"), "修改内容\n").unwrap();

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    let (diff, source_id) = view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        assert_eq!(snapshot.diff_hunk_count(), 1);
        let source_id = snapshot.excerpts().next().unwrap().buffer_id();
        let diff = view
            .document
            .diff_for_buffer(source_id, cx)
            .unwrap()
            .diff
            .clone();
        (diff, source_id)
    });
    diff.update(cx, |diff, cx| {
        let hunk = diff.snapshot().hunks().next().unwrap().clone();
        let version = diff.working().read(cx).text_snapshot().version();
        diff.set_pending_hunks(vec![PendingHunk::suppress(&hunk, version)], cx);
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(
            view_snapshot(view, cx).diff_hunk_count(),
            0,
            "pending suppress 应立即移除 hunk"
        );
    });

    diff.update(cx, |diff, cx| diff.clear_pending_hunks(cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        assert_eq!(snapshot.diff_hunk_count(), 1);
        assert_eq!(snapshot.excerpts().next().unwrap().buffer_id(), source_id);
    });
}

/// Git hunk 多文件编辑器默认展开；用户折叠后刷新仍保持折叠，且映射保持一致。
#[gpui::test]
fn expanding_hunk_then_refreshing_hunks_keeps_mapping_consistent(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) =
        repository_with_files(&[("modified.txt", b"line0\nline1\nline2\nline3\nline4")]);
    let modified_path = root.join("modified.txt");
    fs::write(&modified_path, "line0\n改过\nline2\nline3\nline4").unwrap();

    let (project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    let modified_buffer_id = view.update(cx, |view, cx| {
        assert!(
            view.multi_buffer
                .update(cx, hunk_expanded_flags)
                .iter()
                .all(|&e| e)
        );
        let snapshot = view_snapshot(view, cx);
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert!(text.contains("line1") && text.contains("改过"));
        snapshot
            .excerpts()
            .find(|e| e.path() == modified_path)
            .unwrap()
            .buffer_id()
    });
    let editor = view.read_with(cx, |v, _| v.editor.clone());
    for folded in [true, false] {
        editor.update(cx, |e, cx| e.set_all_buffers_folded(folded, cx));
        assert_eq!(
            editor.read_with(cx, |e, cx| e.is_buffer_folded(modified_buffer_id, cx)),
            folded
        );
    }

    editor.update(cx, |e, cx| e.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert!(
            !view
                .multi_buffer
                .update(cx, hunk_expanded_flags)
                .iter()
                .any(|&e| e)
        );
        let text = String::from_utf8(view_snapshot(view, cx).text_bytes()).unwrap();
        assert!(!text.contains("line1") && text.contains("改过"));
    });

    refresh_paths(&project, slice::from_ref(&modified_path), cx);
    view.update(cx, |view, cx| {
        assert!(!view.multi_buffer.update(cx, display_hunks).is_empty());
        assert!(
            !view
                .multi_buffer
                .update(cx, hunk_expanded_flags)
                .iter()
                .any(|&e| e),
            "刷新不能覆盖用户的折叠状态"
        );
    });
}

/// 普通编辑器展开 hunk（含编辑导致行数变化）后触发 git 刷新，与 DiffView 共享仓库时统一投影不应 panic。
#[gpui::test]
fn plain_editor_expansion_and_edit_then_git_refresh_keeps_diff_view_consistent(
    cx: &mut TestAppContext,
) {
    init_settings(cx);
    let base = "line0\nline1\nline2\nline3\nline4\nline5\nline6\nline7\n";
    let modified = "line0\n改过\nline2\nline3\nline4\nline5\nline6\nline7\n";
    for edit_working in [false, true] {
        let (_directory, root) = repository_with_files(&[("modified.txt", base.as_bytes())]);
        let modified_path = root.join("modified.txt");
        fs::write(&modified_path, modified).unwrap();

        let project = test_project(root, cx);
        let working = project
            .update(cx, |p, cx| p.open_buffer(&modified_path, cx))
            .unwrap();
        let combined = cx.new(|cx| MultiBuffer::singleton(working.clone(), cx));
        let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
        editor.update(cx, |editor, cx| {
            editor.set_diff_files(
                vec![plain_diff_file(
                    working.clone(),
                    base,
                    modified_path.clone(),
                    cx,
                )],
                cx,
            );
            editor.toggle_diff_hunk_at(0, cx);
        });
        let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
        park(cx);

        if edit_working {
            working.update(cx, |working, cx| {
                working
                    .edit(
                        [Edit::delete(
                            TextRange::new(ByteOffset::new(6), ByteOffset::new(13)).unwrap(),
                        )],
                        TransactionMetadata::default(),
                        cx,
                    )
                    .unwrap();
            });
        }
        refresh_paths(&project, slice::from_ref(&modified_path), cx);
        view.update(cx, |view, cx| {
            assert!(!view.multi_buffer.update(cx, display_hunks).is_empty());
        });
    }
}
