use std::fs;

use gpui::TestAppContext;

use zcv_multi_buffer::{ExcerptDiffKind, MultiBufferOffset};
use zcv_text::{Buffer, BufferConfig, ByteOffset, TextRange};

use super::{super::*, support::*};

#[gpui::test]
fn project_diff_keeps_hunk_interest_while_its_multibuffer_is_empty(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) = repository_with_files(&[(
        "tracked.txt",
        "line0\nline1\nline2\n原内容\nline4\nline5\nline6\n".as_bytes(),
    )]);
    fs::write(
        root.join("tracked.txt"),
        "line0\nline1\nline2\n新内容\nline4\nline5\nline6\n",
    )
    .unwrap();

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    view.update(cx, |view, cx| {
        let multi_buffer = view.multi_buffer(cx).expect("项目差异应提供组合文档");
        let text = String::from_utf8(multi_buffer.update(cx, |b, cx| b.snapshot(cx).text_bytes()))
            .unwrap();
        assert_eq!(text, "line1\nline2\n原内容\n新内容\nline4\nline5");
        assert_eq!(multi_buffer.update(cx, display_hunks).len(), 1);
    });
}

/// 端到端：git 删除文件中间一行后，展开的旧侧行保持原始位置；折叠时只移除旧侧内容。
#[gpui::test]
fn deleted_middle_row_projects_to_its_original_position(cx: &mut TestAppContext) {
    init_settings(cx);
    let original: Vec<_> = (1..=20).map(|line| format!("line {line}")).collect();
    let (_directory, root) =
        repository_with_files(&[("readme.md", original.join("\n").as_bytes())]);
    let mut changed = original;
    changed.remove(16);
    fs::write(root.join("readme.md"), changed.join("\n")).unwrap();

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    let text = view_text(&view, cx);
    assert_eq!(
        text.lines().collect::<Vec<_>>(),
        ["line 15", "line 16", "line 17", "line 18", "line 19"],
        "展开后应只显示 hunk 与两行上下文，并将被删行放回原始位置"
    );

    view.update(cx, |view, cx| {
        let editor = view.editor.clone();
        editor.update(cx, |e, cx| e.toggle_diff_hunk_at(0, cx));
    });
    cx.run_until_parked();
    let collapsed = view_text(&view, cx);
    assert_eq!(
        collapsed.lines().collect::<Vec<_>>(),
        ["line 15", "line 16", "line 18", "line 19"],
        "折叠后旧侧行应消失：{collapsed:?}"
    );
    view.update(cx, |view, cx| {
        assert_eq!(view_snapshot(view, cx).resolved_diff_hunks().len(), 1);
    });
}

#[gpui::test]
fn git_status_drives_one_ordered_excerpt_per_changed_file(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) = repository_with_files(&[
        ("deleted.txt", "将被删除\n".as_bytes()),
        (
            "modified.txt",
            "line0\nline1\nline2\nline3\n修改前\nline5\nline6\nline7\n".as_bytes(),
        ),
    ]);
    fs::remove_file(root.join("deleted.txt")).unwrap();
    fs::write(
        root.join("modified.txt"),
        "line0\nline1\nline2\nline3\n修改后\nline5\nline6\nline7\n",
    )
    .unwrap();
    fs::write(root.join("untracked.txt"), "新增\n").unwrap();

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    let (paths, text) = view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        let paths: Vec<_> = snapshot
            .excerpt_boundaries_in_range(MultiBufferOffset::ZERO..=snapshot.len_bytes())
            .map(|b| {
                b.next()
                    .path()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        (paths, String::from_utf8(snapshot.text_bytes()).unwrap())
    });
    assert_eq!(paths, vec!["deleted.txt", "modified.txt", "untracked.txt"]);
    assert_eq!(
        text,
        "将被删除\n\nline2\nline3\n修改前\n修改后\nline5\nline6\n新增\n"
    );
}

/// 从删除输出区域打开文件时，换算到工作区文件中的真实行列。
#[gpui::test]
fn deleted_output_region_maps_to_working_tree_hunk_position(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) = repository_with_files(&[
        (
            "modified.txt",
            "line0\nline1\nline2\nline3\n修改前\nline5\nline6\nline7\n".as_bytes(),
        ),
        ("removed.txt", "将被删除\n".as_bytes()),
    ]);
    let modified_path = root.join("modified.txt");
    let working_str = "line0\nline1\nline2\nline3\n修改后\nline5\nline6\nline7\n";
    fs::write(&modified_path, working_str).unwrap();
    fs::remove_file(root.join("removed.txt")).unwrap();

    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root.clone(), cx);
    let working_text = Buffer::from_text(working_str.to_owned(), BufferConfig::default())
        .unwrap()
        .snapshot();
    let empty_text = Buffer::from_text(String::new(), BufferConfig::default())
        .unwrap()
        .snapshot();

    view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        let modified_region = snapshot
            .regions_for_path(&modified_path)
            .find(|r| r.diff_kind() == Some(ExcerptDiffKind::Deleted))
            .expect("修改行应有删除输出区域");
        let target = view
            .deleted_navigation_target(
                &ExcerptLocation {
                    path: modified_path.clone(),
                    source_range: modified_region.source_range(),
                },
                &working_text,
                cx,
            )
            .unwrap();
        assert_eq!(target, (modified_path.clone(), 4, 0));

        let inner_target = view
            .deleted_navigation_target(
                &ExcerptLocation {
                    path: modified_path.clone(),
                    source_range: TextRange::new(ByteOffset::new(27), ByteOffset::new(34)).unwrap(),
                },
                &working_text,
                cx,
            )
            .unwrap();
        assert_eq!((inner_target.1, inner_target.2), (4, 1));
        assert_eq!(
            modified_region.source_range(),
            TextRange::new(ByteOffset::new(24), ByteOffset::new(34)).unwrap()
        );

        let removed_region = snapshot
            .regions_for_path(&root.join("removed.txt"))
            .find(|r| r.diff_kind() == Some(ExcerptDiffKind::Deleted))
            .expect("删除文件应有删除输出区域");
        let removed_target = view
            .deleted_navigation_target(
                &ExcerptLocation {
                    path: removed_region.path().to_path_buf(),
                    source_range: removed_region.source_range(),
                },
                &empty_text,
                cx,
            )
            .unwrap();
        assert_eq!((removed_target.1, removed_target.2), (0, 0));
    });
}

#[gpui::test]
fn unchanged_members_refresh_keeps_ready_documents_and_projection(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) = notice_repository();
    let path = root.join("text.txt");
    fs::write(&path, "changed\n").unwrap();
    let (_project, view) = open_diff(ProjectDiffKind::Unstaged, root, cx);
    let (source, topology) = view.update(cx, |view, cx| {
        let source = view
            .file_buffers(cx)
            .into_iter()
            .find(|(_, f)| f == &path)
            .unwrap()
            .0;
        let topology = view_snapshot(view, cx).topology_version();
        view.refresh_files(cx);
        assert!(matches!(
            view.document.content(&path),
            Some(FileContent::Text(_))
        ));
        (source, topology)
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(
            view.file_buffers(cx)
                .into_iter()
                .find(|(_, f)| f == &path)
                .unwrap()
                .0,
            source
        );
        assert_eq!(view_snapshot(view, cx).topology_version(), topology);
    });
}
