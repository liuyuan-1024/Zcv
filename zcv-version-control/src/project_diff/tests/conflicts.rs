use std::{collections::HashMap, fs, path::Path};

use gpui::TestAppContext;

use zcv_text::{ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::{super::*, support::*};

const CONFLICT_BLOCK: &str = "<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n";

#[gpui::test]
fn conflict_projection_shows_only_conflicts_with_context(cx: &mut TestAppContext) {
    init_settings(cx);
    let mut content: String = (0..10).map(|i| format!("line {i}\n")).collect();
    content.push_str(CONFLICT_BLOCK);
    content.extend((10..30).map(|i| format!("line {i}\n")));
    content.push_str(CONFLICT_BLOCK);
    content.extend((30..40).map(|i| format!("line {i}\n")));
    let (_directory, root) = repository_with_files(&[("conflicted.rs", content.as_bytes())]);
    mark_conflicted(&root, &["conflicted.rs"]);
    let path = root.join("conflicted.rs");

    let (_project, view) = open_diff(ProjectDiffKind::Conflict, root, cx);
    let source = view.update(cx, |view, cx| {
        let source = view
            .document
            .file_buffers(cx)
            .into_iter()
            .find(|(_, p)| p == &path)
            .unwrap()
            .0;
        let text = source.read(cx).text_snapshot();
        let snapshot = view_snapshot(view, cx);
        let excerpts: Vec<_> = snapshot.excerpts().collect();
        let expected: Vec<_> = [8..17, 33..42]
            .map(|lines| {
                TextRange::new(
                    text.line_start_byte(Line::new(lines.start)).unwrap(),
                    text.line_start_byte(Line::new(lines.end))
                        .unwrap()
                        .checked_sub(1)
                        .unwrap(),
                )
                .unwrap()
            })
            .into();
        assert_eq!(
            excerpts
                .iter()
                .map(|e| e.source_range())
                .collect::<Vec<_>>(),
            expected
        );
        assert!(
            excerpts
                .iter()
                .all(|e| e.display_path() == Path::new("conflicted.rs"))
        );
        assert_eq!(view.document.conflict_editor_hunks(cx).len(), 2);
        source
    });

    source.update(cx, |source, cx| {
        let range = TextRange::new(ByteOffset::ZERO, source.text_snapshot().len_bytes()).unwrap();
        source
            .edit(
                [Edit::replace(
                    range,
                    format!("before\n{CONFLICT_BLOCK}between\n{CONFLICT_BLOCK}after\n"),
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        assert_eq!(
            view_snapshot(view, cx).excerpts().count(),
            1,
            "相邻上下文窗口应合并"
        );
        assert_eq!(view.document.conflict_editor_hunks(cx).len(), 2);
    });
}

#[gpui::test]
fn conflict_projection_refresh_preserves_unchanged_files(cx: &mut TestAppContext) {
    init_settings(cx);
    let (_directory, root) = repository_with_files(&[
        ("first.rs", CONFLICT_BLOCK.as_bytes()),
        ("second.rs", CONFLICT_BLOCK.as_bytes()),
        ("third.rs", CONFLICT_BLOCK.as_bytes()),
    ]);
    mark_conflicted(&root, &["first.rs", "second.rs"]);
    let (first, second, third) = (
        root.join("first.rs"),
        root.join("second.rs"),
        root.join("third.rs"),
    );
    fs::create_dir(root.join("sub")).unwrap();
    let second_display = root.join("sub").join("..").join("second.rs");
    let (project, view) = open_diff(ProjectDiffKind::Conflict, root.clone(), cx);

    let (topology, source_ids) = view.update(cx, |view, cx| {
        let ids: HashMap<_, _> = view
            .multi_buffer
            .read(cx)
            .file_buffers(cx)
            .into_iter()
            .map(|(s, p)| (p, s.entity_id()))
            .collect();
        (view_snapshot(view, cx).topology_version(), ids)
    });
    assert_eq!(source_ids.len(), 2);
    let alias = project.update(cx, |p, cx| p.open_buffer(&second_display, cx).unwrap());
    assert_eq!(
        alias.entity_id(),
        source_ids[&second],
        "路径别名必须复用正式装配的源文档"
    );

    view.update(cx, |view, cx| view.refresh_files(cx));
    assert_eq!(
        view.update(cx, |v, cx| view_snapshot(v, cx).topology_version()),
        topology
    );

    run_in(&root, &["git", "add", "first.rs"]);
    mark_conflicted(&root, &["third.rs"]);
    refresh_paths(&project, &[root.join(".git/index")], cx);
    let (paths, remaining_ids, hunks, topology_after_paths) = view.update(cx, |view, cx| {
        let snapshot = view_snapshot(view, cx);
        let paths: Vec<_> = snapshot
            .excerpts()
            .map(|e| e.path().to_path_buf())
            .collect();
        let ids: HashMap<_, _> = view
            .multi_buffer
            .read(cx)
            .file_buffers(cx)
            .into_iter()
            .map(|(s, p)| (p, s.entity_id()))
            .collect();
        (
            paths,
            ids,
            view.document.conflict_editor_hunks(cx),
            snapshot.topology_version(),
        )
    });
    assert_eq!(paths, vec![second.clone(), third]);
    assert_eq!(remaining_ids[&second], source_ids[&second]);
    assert!(!remaining_ids.contains_key(&first));
    assert_eq!(hunks.len(), 2);

    let second_source = view.read_with(cx, |v, cx| {
        v.multi_buffer
            .read(cx)
            .file_buffers(cx)
            .into_iter()
            .find(|(_, p)| p == &second)
            .unwrap()
            .0
    });
    second_source.update(cx, |source, cx| {
        let range = TextRange::new(ByteOffset::ZERO, source.text_snapshot().len_bytes()).unwrap();
        source
            .edit(
                [Edit::replace(range, "resolved\n")],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    let (updated, hunks) = view.update(cx, |v, cx| {
        (view_snapshot(v, cx), v.document.conflict_editor_hunks(cx))
    });
    let second_buffer_id = second_source.read_with(cx, |s, _| s.buffer_id());
    assert!(updated.buffer_range(second_buffer_id).is_none());
    assert!(updated.topology_version() > topology_after_paths);
    assert_eq!(
        second_source.read_with(cx, |s, _| {
            let t = s.text_snapshot();
            t.slice_text(TextRange::new(ByteOffset::ZERO, t.len_bytes()).unwrap())
                .unwrap()
                .to_string()
        }),
        "resolved\n"
    );
    assert_eq!(hunks.len(), 1, "源文本解决冲突后仅保留其他文件的装饰");

    run_in(&root, &["git", "add", "second.rs", "third.rs"]);
    refresh_paths(&project, &[root.join(".git/index")], cx);
    view.update(cx, |view, cx| {
        assert_eq!(view_snapshot(view, cx).excerpts().count(), 0);
        assert!(view.document.conflict_editor_hunks(cx).is_empty());
    });
}
