use std::{fs, slice, sync::Arc};

use gpui::{Context, TestAppContext};

use zcv_buffer_diff::{BufferDiff, BufferDiffInput, PendingHunk};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{DiffExcerptRanges, DiffFile, MultiBuffer};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TextRange, TransactionMetadata};

use super::{super::*, support::*};
use crate::test_support::test_project;

/// 测试辅助：按工作区源与 base 全文预创建普通编辑器 diff 注入项。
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
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let path = root.join("pending.txt");
    fs::write(&path, "原始内容\n").unwrap();
    run_in(&root, &["git", "add", "pending.txt"]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(&path, "修改内容\n").unwrap();

    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project, cx));
    cx.run_until_parked();
    let (diff, source_id) = view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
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
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(
            snapshot.diff_hunk_count(),
            0,
            "pending suppress 应立即移除 hunk"
        );
    });

    diff.update(cx, |diff, cx| diff.clear_pending_hunks(cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(snapshot.diff_hunk_count(), 1);
        assert_eq!(snapshot.excerpts().next().unwrap().buffer_id(), source_id);
    });
}

/// Git hunk 多文件编辑器默认展开；用户折叠后刷新仍保持折叠，且映射保持一致。
#[gpui::test]
fn expanding_hunk_then_refreshing_hunks_keeps_mapping_consistent(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let modified_path = root.join("modified.txt");
    fs::write(&modified_path, "line0\nline1\nline2\nline3\nline4").expect("应创建文件");
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(&modified_path, "line0\n改过\nline2\nline3\nline4").expect("应修改文件");

    let project = test_project(root.clone(), cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    cx.run_until_parked();
    cx.run_until_parked();

    cx.update_entity(&view, |view, cx| {
        assert!(
            view.multi_buffer
                .update(cx, hunk_expanded_flags)
                .iter()
                .all(|&expanded| expanded),
            "Git hunk 多文件编辑器应默认展开修改块"
        );
        let text = String::from_utf8(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes()),
        )
        .expect("投影应为 UTF-8");
        assert!(text.contains("line1"), "默认展开时应包含旧侧文本");
        assert!(text.contains("改过"), "默认展开时应包含新侧文本");
    });

    let modified_buffer_id = cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        snapshot
            .excerpts()
            .find(|excerpt| excerpt.path() == modified_path)
            .expect("修改文件应有 excerpt")
            .buffer_id()
    });
    cx.read_entity(&view, |view, _| view.editor.clone())
        .update(cx, |editor, cx| editor.set_all_buffers_folded(true, cx));
    cx.read_entity(&view, |view, cx| {
        assert!(
            view.editor
                .read(cx)
                .is_buffer_folded(modified_buffer_id, cx),
            "折叠全部文件后应折叠文件块"
        );
    });
    cx.read_entity(&view, |view, _| view.editor.clone())
        .update(cx, |editor, cx| editor.set_all_buffers_folded(false, cx));
    cx.read_entity(&view, |view, cx| {
        assert!(
            !view
                .editor
                .read(cx)
                .is_buffer_folded(modified_buffer_id, cx),
            "展开全部文件后应展开文件块"
        );
    });

    // 用户折叠修改块。
    cx.update_entity(&view, |view, cx| {
        let editor = view.editor.clone();
        editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    });
    cx.run_until_parked();
    cx.update_entity(&view, |view, cx| {
        assert!(
            !view
                .multi_buffer
                .update(cx, hunk_expanded_flags)
                .iter()
                .any(|&expanded| expanded)
        );
        let text = String::from_utf8(
            view.multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes()),
        )
        .expect("投影应为 UTF-8");
        assert!(!text.contains("line1"), "折叠后旧侧文本应消失");
        assert!(text.contains("改过"), "折叠后新侧文本应保留");
    });

    // 触发 Git 状态刷新 → MultiBuffer 由 base/working 快照统一重建投影。
    project.update(cx, |project, cx| {
        let store = project.git_store();
        store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&modified_path), cx);
        });
    });
    cx.run_until_parked();
    cx.run_until_parked();
    cx.update_entity(&view, |view, cx| {
        assert!(
            !view.multi_buffer.update(cx, display_hunks).is_empty(),
            "刷新后仍应保留项目差异映射"
        );
        assert!(
            !view
                .multi_buffer
                .update(cx, hunk_expanded_flags)
                .iter()
                .any(|&expanded| expanded),
            "刷新不能覆盖用户的折叠状态"
        );
    });
}

/// 复现：普通编辑器展开 hunk（singleton → excerpts）后触发 git hunks 刷新，与 DiffView 共享仓库时不应让统一投影重建 panic。
#[gpui::test]
fn plain_editor_expansion_then_git_refresh_keeps_diff_view_consistent(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let modified_path = root.join("modified.txt");
    fs::write(&modified_path, "line0\nline1\nline2\nline3\nline4\n").expect("应创建文件");
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(&modified_path, "line0\n改过\nline2\nline3\nline4\n").expect("应修改文件");

    let project = test_project(root.clone(), cx);
    // 普通编辑器：独立 excerpts 组合文档（整文件 excerpt，共享 LanguageBuffer 只作工作区源），与 item_provider 打开路径一致；展开修改块。
    let working = project
        .update(cx, |project, cx| project.open_buffer(&modified_path, cx))
        .expect("工作区文件应能打开");
    // 统一经 singleton 构建独立组合文档（与 item_provider 同一路径）。
    let combined = cx.new(|cx| MultiBuffer::singleton(working.clone(), cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    editor.update(cx, |editor, cx| {
        editor.set_diff_files(
            vec![plain_diff_file(
                working.clone(),
                "line0\nline1\nline2\nline3\nline4\n",
                modified_path.clone(),
                cx,
            )],
            cx,
        );
        editor.toggle_diff_hunk_at(0, cx);
    });
    // DiffView：同一仓库。
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    cx.run_until_parked();
    cx.run_until_parked();

    // 触发 Git 状态刷新，两个视图各自重建。
    project.update(cx, |project, cx| {
        let store = project.git_store();
        store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&modified_path), cx);
        });
    });
    cx.run_until_parked();
    cx.run_until_parked();
    cx.update_entity(&view, |view, cx| {
        assert!(
            !view.multi_buffer.update(cx, display_hunks).is_empty(),
            "刷新后仍应保留项目差异映射"
        )
    });
}

/// 复现：普通编辑器展开 hunk 后编辑工作区（行数变化）再触发 git hunks 刷新，
/// DiffView 的片段映射不应 panic。
#[gpui::test]
fn expansion_edit_then_refresh_keeps_diff_view_consistent(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().expect("应创建临时仓库");
    let root = canonical_root(directory.path());
    run_in(&root, &["git", "init", "-q", "-b", "master"]);
    run_in(&root, &["git", "config", "user.email", "test@example.com"]);
    run_in(&root, &["git", "config", "user.name", "Test User"]);
    let modified_path = root.join("modified.txt");
    fs::write(
        &modified_path,
        "line0\nline1\nline2\nline3\nline4\nline5\nline6\nline7\n",
    )
    .expect("应创建文件");
    run_in(&root, &["git", "add", "."]);
    run_in(&root, &["git", "commit", "-q", "-m", "initial"]);
    fs::write(
        &modified_path,
        "line0\n改过\nline2\nline3\nline4\nline5\nline6\nline7\n",
    )
    .expect("应修改文件");

    let project = test_project(root.clone(), cx);
    // 普通编辑器：独立 excerpts（item_provider 路径）+ 展开修改块。
    let working = project
        .update(cx, |project, cx| project.open_buffer(&modified_path, cx))
        .expect("工作区文件应能打开");
    // 统一经 singleton 构建独立组合文档（与 item_provider 同一路径）。
    let combined = cx.new(|cx| MultiBuffer::singleton(working.clone(), cx));
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    editor.update(cx, |editor, cx| {
        editor.set_diff_files(
            vec![plain_diff_file(
                working.clone(),
                "line0\nline1\nline2\nline3\nline4\nline5\nline6\nline7\n",
                modified_path.clone(),
                cx,
            )],
            cx,
        );
        editor.toggle_diff_hunk_at(0, cx);
    });
    // DiffView：同一仓库。
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Unstaged, project.clone(), cx));
    cx.run_until_parked();
    cx.run_until_parked();

    // 编辑工作区（删除 "改过" 行 → 行数变化）。
    working.update(cx, |working, cx| {
        working
            .edit(
                vec![Edit::delete(
                    TextRange::new(ByteOffset::new(6), ByteOffset::new(13))
                        .expect("删除范围应有效"),
                )],
                TransactionMetadata::default(),
                cx,
            )
            .expect("工作区编辑应成功");
    });
    // 触发 Git 状态刷新。
    project.update(cx, |project, cx| {
        let store = project.git_store();
        store.update(cx, |store, cx| {
            store.refresh_statuses_for_paths(slice::from_ref(&modified_path), cx);
        });
    });
    cx.run_until_parked();
    cx.run_until_parked();
    cx.update_entity(&view, |view, cx| {
        assert!(
            !view.multi_buffer.update(cx, display_hunks).is_empty(),
            "刷新后仍应保留项目差异映射"
        )
    });
}
