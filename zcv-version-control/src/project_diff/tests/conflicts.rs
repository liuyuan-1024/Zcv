use std::{collections::HashMap, fs, path::Path};

use gpui::TestAppContext;

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::{super::*, support::*};
use crate::test_support::test_project;

#[gpui::test]
fn conflict_projection_shows_only_conflicts_with_context(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let conflict = "<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n";
    let mut content = (0..10)
        .map(|line| format!("line {line}\n"))
        .collect::<String>();
    content.push_str(conflict);
    content.extend((10..30).map(|line| format!("line {line}\n")));
    content.push_str(conflict);
    content.extend((30..40).map(|line| format!("line {line}\n")));
    let (_directory, root) = repository_with_files(&[("conflicted.rs", content.as_bytes())]);
    mark_conflicted(&root, &["conflicted.rs"]);
    let path = root.join("conflicted.rs");

    let project = test_project(root, cx);
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Conflict, project, cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        let source = view
            .document
            .file_buffers(cx)
            .into_iter()
            .find(|(_, source_path)| source_path == &path)
            .unwrap()
            .0;
        let text = source.read(cx).text_snapshot();
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let excerpts = snapshot.excerpts().collect::<Vec<_>>();
        let expected = [8..17, 33..42]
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
            .to_vec();
        assert_eq!(
            excerpts
                .iter()
                .map(|excerpt| excerpt.source_range())
                .collect::<Vec<_>>(),
            expected,
            "冲突视图应只组合冲突及前后两行"
        );
        assert!(
            excerpts
                .iter()
                .all(|excerpt| excerpt.display_path() == Path::new("conflicted.rs")),
            "单根冲突视图应显示根内相对路径，不应显示根名称"
        );
        assert_eq!(view.document.conflict_editor_hunks(cx).len(), 2);
    });

    let source = view.read_with(cx, |view, cx| {
        view.document
            .file_buffers(cx)
            .into_iter()
            .find(|(_, source_path)| source_path == &path)
            .unwrap()
            .0
    });
    source.update(cx, |source, cx| {
        let text = source.text_snapshot();
        let range = TextRange::new(ByteOffset::ZERO, text.len_bytes()).unwrap();
        source
            .edit(
                [Edit::replace(
                    range,
                    format!("before\n{conflict}between\n{conflict}after\n"),
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(snapshot.excerpts().count(), 1, "相邻上下文窗口应合并");
        assert_eq!(view.document.conflict_editor_hunks(cx).len(), 2);
    });
}

#[gpui::test]
fn conflict_projection_refresh_preserves_unchanged_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let conflict = "<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n";
    let (_directory, root) = repository_with_files(&[
        ("first.rs", conflict.as_bytes()),
        ("second.rs", conflict.as_bytes()),
        ("third.rs", conflict.as_bytes()),
    ]);
    mark_conflicted(&root, &["first.rs", "second.rs"]);
    let first = root.join("first.rs");
    let second = root.join("second.rs");
    let third = root.join("third.rs");
    fs::create_dir(root.join("sub")).expect("应创建路径归一化测试目录");
    let second_display = root.join("sub").join("..").join("second.rs");
    let project = test_project(root.clone(), cx);
    let store = project.read_with(cx, |project, _| project.git_store());
    let view = cx.new(|cx| DiffView::new(ProjectDiffKind::Conflict, project.clone(), cx));
    cx.run_until_parked();
    let (topology, source_ids) = cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let source_ids = view
            .multi_buffer
            .read(cx)
            .file_buffers(cx)
            .into_iter()
            .map(|(source, path)| (path, source.entity_id()))
            .collect::<HashMap<_, _>>();
        (snapshot.topology_version(), source_ids)
    });
    assert_eq!(source_ids.len(), 2);
    let alias = project.update(cx, |project, cx| {
        project.open_buffer(&second_display, cx).unwrap()
    });
    assert_eq!(
        alias.entity_id(),
        source_ids[&second],
        "路径别名必须复用正式装配的源文档"
    );

    view.update(cx, |view, cx| view.refresh_files(cx));
    let refreshed = cx.update_entity(&view, |view, cx| {
        view.multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx))
    });
    assert_eq!(refreshed.topology_version(), topology);

    run_in(&root, &["git", "add", "first.rs"]);
    mark_conflicted(&root, &["third.rs"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join(".git/index")], cx)
    });
    cx.run_until_parked();
    let (paths, remaining_ids, hunks, topology_after_paths) =
        cx.update_entity(&view, |view, cx| {
            let snapshot = view
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let paths = snapshot
                .excerpts()
                .map(|excerpt| excerpt.path().to_path_buf())
                .collect::<Vec<_>>();
            let ids = view
                .multi_buffer
                .read(cx)
                .file_buffers(cx)
                .into_iter()
                .map(|(source, path)| (path, source.entity_id()))
                .collect::<HashMap<_, _>>();
            (
                paths,
                ids,
                view.document.conflict_editor_hunks(cx),
                snapshot.topology_version(),
            )
        });
    assert_eq!(paths, vec![second.clone(), third.clone()]);
    assert_eq!(remaining_ids[&second], source_ids[&second]);
    assert!(!remaining_ids.contains_key(&first));
    assert_eq!(hunks.len(), 2);

    let second_source = cx.read_entity(&view, |view, cx| {
        view.multi_buffer
            .read(cx)
            .file_buffers(cx)
            .into_iter()
            .find(|(_, path)| path == &second)
            .expect("保留的冲突文件应仍在投影中")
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
    let (updated, hunks) = cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        (snapshot.clone(), view.document.conflict_editor_hunks(cx))
    });
    let second_buffer_id = cx.read_entity(&second_source, |source, _| source.buffer_id());
    assert!(updated.buffer_range(second_buffer_id).is_none());
    assert!(updated.topology_version() > topology_after_paths);
    assert_eq!(
        second_source.read_with(cx, |source, _| {
            let text = source.text_snapshot();
            text.slice_text(TextRange::new(ByteOffset::ZERO, text.len_bytes()).unwrap())
                .unwrap()
                .to_string()
        }),
        "resolved\n"
    );
    assert_eq!(hunks.len(), 1, "源文本解决冲突后仅保留其他文件的装饰");

    run_in(&root, &["git", "add", "second.rs", "third.rs"]);
    store.update(cx, |store, cx| {
        store.refresh_statuses_for_paths(&[root.join(".git/index")], cx)
    });
    cx.run_until_parked();
    cx.update_entity(&view, |view, cx| {
        let snapshot = view
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(snapshot.excerpts().count(), 0);
        assert!(view.document.conflict_editor_hunks(cx).is_empty());
    });
}
