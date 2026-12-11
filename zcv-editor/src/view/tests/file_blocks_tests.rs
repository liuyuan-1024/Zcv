use super::super::tests::test_support::test_file;
use super::*;
use crate::{display_map::DisplayBlockKind, scroll::ScrollViewport};
use gpui::TestAppContext;
use zcv_multi_buffer::ExcerptRange;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::ByteOffset;

fn mixed_editor(
    cx: &mut TestAppContext,
) -> (Entity<Editor>, Entity<MultiBuffer>, Entity<LanguageBuffer>) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = |path: &str, text: &str, cx: &mut TestAppContext| {
        cx.new(|cx| {
            LanguageBuffer::new(
                Buffer::from_text(text.into(), BufferConfig::default()).unwrap(),
                Some(test_file(PathBuf::from(path))),
                Arc::new(LanguageRegistry::new()),
                cx,
            )
        })
    };
    let a = source("a.txt", "a\n", cx);
    let c = source("c.txt", "c\n", cx);
    let buffer = cx.new(MultiBuffer::empty_tree_ordered);
    buffer.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(a.clone(), 0..1, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(c, 0..1, cx)], cx);
    });
    let editor = cx.new(|cx| Editor::for_multi_buffer(buffer.clone(), cx));
    (editor, buffer, a)
}

fn properties(path: &str, anchor: MultiBufferAnchor) -> FileBlockProperties {
    FileBlockProperties {
        path: path.into(),
        display_path: path.into(),
        anchor,
        body_rows: 5,
        header: true,
        page: zcv_workspace::DefaultPage::message("非文本文件"),
    }
}

fn header_paths(editor: &Editor, cx: &App) -> Vec<PathBuf> {
    let snapshot = editor.display_snapshot(cx);
    let mut rows = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
    let mut paths = Vec::new();
    while let Some(row) = rows.next() {
        if let Some(block) = row.block()
            && block.kind == DisplayBlockKind::BufferHeader
        {
            paths.push(block.source.display_path().into());
        }
    }
    paths
}

#[gpui::test]
fn file_blocks_share_ordered_display_stream_without_creating_text_buffers(cx: &mut TestAppContext) {
    let (editor, buffer, _) = mixed_editor(cx);
    let before_c = buffer.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let start = snapshot
            .excerpts()
            .find(|excerpt| excerpt.path() == Path::new("c.txt"))
            .unwrap()
            .output_range()
            .start();
        snapshot.anchor_at(start, Affinity::Before)
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_blocks(
            vec![
                properties("0.bin", MultiBufferAnchor::Min),
                properties("b1.bin", before_c),
                properties("b2.bin", before_c),
                properties("z.bin", MultiBufferAnchor::Max),
            ],
            cx,
        )
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            header_paths(editor, cx),
            ["0.bin", "a.txt", "b1.bin", "b2.bin", "c.txt", "z.bin"].map(PathBuf::from)
        )
    });
    buffer.update(cx, |buffer, cx| {
        assert_eq!(buffer.file_buffers(cx).len(), 2);
        assert_eq!(
            String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap(),
            "a\n\nc\n"
        );
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_blocks(vec![properties("b2.bin", before_c)], cx)
    });
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            header_paths(editor, cx),
            ["a.txt", "b2.bin", "c.txt"].map(PathBuf::from)
        )
    });
    editor.update(cx, |editor, cx| editor.set_file_blocks(Vec::new(), cx));
    cx.run_until_parked();
    editor.read_with(cx, |editor, cx| {
        assert_eq!(
            header_paths(editor, cx),
            ["a.txt", "c.txt"].map(PathBuf::from)
        )
    });
}

#[gpui::test]
fn file_block_navigation_and_scroll_remain_attached_when_text_before_it_changes(
    cx: &mut TestAppContext,
) {
    let (editor, _, source) = mixed_editor(cx);
    editor.update(cx, |editor, cx| {
        editor.set_file_blocks(vec![properties("z.bin", MultiBufferAnchor::Max)], cx);
        let snapshot = editor.display_snapshot(cx);
        editor.scroll_manager.update_viewport(
            ScrollViewport::new(
                snapshot.line_count(),
                px(400.),
                px(20.),
                px(400.),
                px(20.),
                Pixels::ZERO,
            ),
            &snapshot,
        );
        assert!(editor.navigate_to_file_block(Path::new("z.bin"), cx));
        editor.apply_pending_autoscroll_vertical(cx);
        let id = editor.active_file_block.unwrap();
        let header = editor.display_snapshot(cx).row_for_file_block(id).unwrap();
        assert_eq!(editor.scroll_manager.anchor().row(), header);
        let snapshot = editor.display_snapshot(cx);
        editor
            .scroll_manager
            .scroll_to(px(20.) * (header.get() + 3), &snapshot);
    });
    source.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "new\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    editor.update(cx, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        editor.scroll_manager.update_viewport(
            ScrollViewport::new(
                snapshot.line_count(),
                px(400.),
                px(20.),
                px(400.),
                px(20.),
                Pixels::ZERO,
            ),
            &snapshot,
        );
        let header = snapshot
            .row_for_file_block(editor.active_file_block.unwrap())
            .unwrap();
        assert_eq!(editor.scroll_manager.anchor().row().get(), header.get() + 3);
        assert_eq!(
            editor.active_file_block_path(cx),
            Some(PathBuf::from("z.bin"))
        );
    });
}

#[gpui::test]
fn file_block_selection_prevents_editing_previous_text_and_text_navigation_restores_input(
    cx: &mut TestAppContext,
) {
    let (editor, buffer, _) = mixed_editor(cx);
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(0..0, cx);
        editor.set_file_blocks(vec![properties("z.bin", MultiBufferAnchor::Max)], cx);
        assert!(editor.navigate_to_file_block(Path::new("z.bin"), cx));
        assert!(editor.is_read_only(cx));
        editor.replace_text(None, "错误输入", cx);
        editor.undo(cx);
        assert!(editor.excerpt_location(cx).is_none());
        assert!(editor.cursor_text(cx).is_empty());
    });
    buffer.update(cx, |buffer, cx| {
        assert_eq!(
            String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap(),
            "a\n\nc\n"
        )
    });
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(0..0, cx);
        assert!(!editor.is_read_only(cx));
        editor.replace_text(None, "ok", cx);
    });
    buffer.update(cx, |buffer, cx| {
        assert!(
            String::from_utf8(buffer.snapshot(cx).text_bytes())
                .unwrap()
                .starts_with("oka")
        )
    });
}

#[gpui::test]
fn file_only_display_has_distinct_navigable_rows_without_source_documents(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = cx.new(MultiBuffer::empty_tree_ordered);
    let editor = cx.new(|cx| Editor::for_multi_buffer(buffer.clone(), cx));
    editor.update(cx, |editor, cx| {
        editor.set_file_blocks(
            vec![
                properties("a.bin", MultiBufferAnchor::Min),
                properties("b.bin", MultiBufferAnchor::Min),
            ],
            cx,
        );
        let snapshot = editor.display_snapshot(cx);
        editor.scroll_manager.update_viewport(
            ScrollViewport::new(
                snapshot.line_count(),
                px(400.),
                px(20.),
                px(400.),
                px(20.),
                Pixels::ZERO,
            ),
            &snapshot,
        );
        assert!(editor.navigate_to_file_block(Path::new("b.bin"), cx));
        editor.apply_pending_autoscroll_vertical(cx);
        assert_eq!(editor.scroll_manager.anchor().row().get(), 7);
        assert_eq!(
            header_paths(editor, cx),
            ["a.bin", "b.bin"].map(PathBuf::from)
        );
    });
    buffer.update(cx, |buffer, cx| {
        assert!(buffer.file_buffers(cx).is_empty());
        assert_eq!(buffer.snapshot(cx).len_bytes().get(), 0);
    });
}

#[gpui::test]
fn single_and_multiple_files_use_one_display_contract_and_default_page(cx: &mut TestAppContext) {
    use crate::{FileDisplay, FileDisplayContent, FileDisplayEntry};
    use zcv_workspace::{DefaultPage, Item};
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("file.bin");
    std::fs::write(&path, b"binary\0").unwrap();
    let buffer = cx.new(MultiBuffer::empty_tree_ordered);
    let file = FileDisplayEntry {
        path: path.clone(),
        display_path: PathBuf::from("file.bin"),
        content: FileDisplayContent::DefaultPage(DefaultPage::unsupported_file(path.clone())),
    };
    let first = file.clone();
    let (editor, visual) = cx.add_window_view(move |_, cx| {
        let mut editor = Editor::for_multi_buffer(buffer.clone(), cx);
        editor.set_file_display(FileDisplay::single(first), cx);
        editor
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(visual.debug_bounds("unsupported-file-content").is_some());
    assert!(
        visual.debug_bounds("file-header").is_none(),
        "单文件使用同一正文并省略集合文件头"
    );
    editor.read_with(visual, |editor, cx| {
        assert_eq!(editor.file_path(cx), Some(path.clone()));
        assert!(<Editor as Item>::multi_buffer(editor, cx).is_none());
        assert!(!editor.can_save(cx));
        assert!(
            editor.display_snapshot(cx).line_count() > 5,
            "单文件默认页面使用实际视口高度"
        );
    });
    editor.update(&mut *visual, |editor, cx| {
        editor.set_file_display(FileDisplay::multiple(vec![file]), cx)
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(
        visual.debug_bounds("unsupported-file-content").is_some(),
        "多文件复用同一个默认页面实现"
    );
    assert!(visual.debug_bounds("file-header-file.bin").is_some());
    editor.read_with(visual, |editor, cx| {
        assert!(editor.multi_buffer.read(cx).file_buffers(cx).is_empty())
    });
}

#[gpui::test]
fn single_default_page_keeps_file_identity_when_display_or_selection_changes(
    cx: &mut TestAppContext,
) {
    use crate::{FileDisplay, FileDisplayContent, FileDisplayEntry};
    use zcv_workspace::{DefaultPage, Item, SerializedPaneItem};
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let directory = tempfile::tempdir().unwrap();
    let old = directory.path().join("old.bin");
    let renamed = directory.path().join("renamed.bin");
    let buffer = cx.new(MultiBuffer::empty_tree_ordered);
    let editor = cx.new(|cx| {
        let mut editor = Editor::for_multi_buffer(buffer, cx);
        editor.set_file_display(
            FileDisplay::single(FileDisplayEntry {
                path: old.clone(),
                display_path: old.clone(),
                content: FileDisplayContent::DefaultPage(DefaultPage::unsupported_file(
                    old.clone(),
                )),
            }),
            cx,
        );
        editor
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_display(FileDisplay::single(FileDisplayEntry {
            path: renamed.clone(), display_path: renamed.clone(),
            content: FileDisplayContent::DefaultPage(DefaultPage::unsupported_file(renamed.clone())),
        }), cx);
        editor.select_byte_range(0..0, cx);
        assert_eq!(editor.file_path(cx), Some(renamed.clone()));
        assert_eq!(editor.tab_content_text(cx), "renamed.bin");
        assert!(editor.is_read_only(cx));
        assert!(<Editor as Item>::multi_buffer(editor, cx).is_none());
        assert!(matches!(editor.serialized_pane_item(cx), Some(SerializedPaneItem::File(path)) if path == renamed));
    });
}

#[gpui::test]
fn default_file_fold_hides_only_its_body_and_survives_refresh(cx: &mut TestAppContext) {
    let (editor, _, _) = mixed_editor(cx);
    editor.update(cx, |editor, cx| {
        let files = vec![properties("0.bin", MultiBufferAnchor::Min)];
        editor.set_file_blocks(files.clone(), cx);
        let before = editor.display_snapshot(cx).line_count();
        editor.toggle_file_fold(Path::new("0.bin"), cx);
        assert_eq!(editor.display_snapshot(cx).line_count(), before - 5);
        assert!(header_paths(editor, cx).contains(&PathBuf::from("0.bin")));
        editor.set_file_blocks(files, cx);
        assert_eq!(editor.display_snapshot(cx).line_count(), before - 5);
        editor.toggle_file_fold(Path::new("0.bin"), cx);
        assert_eq!(editor.display_snapshot(cx).line_count(), before);
    });
}

#[gpui::test]
fn fold_all_includes_default_pages_and_text_files(cx: &mut TestAppContext) {
    let (editor, _, _) = mixed_editor(cx);
    editor.update(cx, |editor, cx| {
        editor.set_file_blocks(vec![properties("0.bin", MultiBufferAnchor::Min)], cx);
        assert!(editor.has_expanded_buffers(cx));
        editor.toggle_all_buffers_folded(cx);
        assert!(!editor.has_expanded_buffers(cx));
        assert!(editor.is_file_folded(Path::new("0.bin"), cx));
        editor.toggle_all_buffers_folded(cx);
        assert!(editor.has_expanded_buffers(cx));
        assert!(!editor.is_file_folded(Path::new("0.bin"), cx));
        for id in editor.file_buffer_ids(cx) {
            assert!(!editor.is_buffer_folded(id, cx));
        }
    });
}

#[gpui::test]
fn file_fold_identity_survives_default_page_replaced_by_text(cx: &mut TestAppContext) {
    let (editor, _, source) = mixed_editor(cx);
    editor.update(cx, |editor, cx| {
        let path = Path::new("a.txt");
        editor.set_file_blocks(vec![properties("a.txt", MultiBufferAnchor::Min)], cx);
        editor.toggle_file_fold(path, cx);
        editor.set_file_blocks(Vec::new(), cx);
        assert!(editor.is_buffer_folded(source.read(cx).buffer_id(), cx));
        editor.toggle_file_fold(path, cx);
        assert!(!editor.is_buffer_folded(source.read(cx).buffer_id(), cx));
    });
}

#[gpui::test]
fn changing_file_content_kind_preserves_selection_and_does_not_request_navigation(
    cx: &mut TestAppContext,
) {
    use crate::{FileDisplay, FileDisplayContent, FileDisplayEntry};
    let (editor, buffer, source) = mixed_editor(cx);
    let display = |content| {
        FileDisplay::multiple(vec![
            FileDisplayEntry {
                path: "a.txt".into(),
                display_path: "a.txt".into(),
                content,
            },
            FileDisplayEntry {
                path: "c.txt".into(),
                display_path: "c.txt".into(),
                content: FileDisplayContent::Text,
            },
        ])
    };
    editor.update(cx, |editor, cx| {
        editor.set_file_display(display(FileDisplayContent::Text), cx);
        editor.select_byte_range(1..1, cx);
        let snapshot = editor.display_snapshot(cx);
        editor.scroll_manager.update_viewport(
            ScrollViewport::new(
                snapshot.line_count(),
                px(400.),
                px(20.),
                px(400.),
                px(20.),
                Pixels::ZERO,
            ),
            &snapshot,
        );
        editor.apply_pending_autoscroll_vertical(cx);
    });
    let before = editor.read_with(cx, |editor, _| editor.cursor_anchor());
    buffer.update(cx, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("a.txt"), cx);
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_display(
            display(FileDisplayContent::DefaultPage(
                zcv_workspace::DefaultPage::message("没有可见差异"),
            )),
            cx,
        );
        assert_eq!(
            editor.active_file_block_path(cx),
            Some(PathBuf::from("a.txt"))
        );
        assert_eq!(
            editor.cursor_anchor(),
            before,
            "默认页面不能替换仍归原源文档的选择锚点"
        );
        assert!(
            !editor.apply_pending_autoscroll_vertical(cx),
            "后台内容切换不能创建滚动请求"
        );
    });
    buffer.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_display(display(FileDisplayContent::Text), cx);
        assert!(editor.active_file_block_path(cx).is_none());
        assert_eq!(
            editor.excerpt_location(cx).unwrap().path,
            Path::new("a.txt")
        );
        assert_eq!(editor.cursor_anchor(), before);
        assert!(!editor.apply_pending_autoscroll_vertical(cx));
    });
}

#[gpui::test]
fn background_content_changes_do_not_scroll_back_to_the_selected_file(cx: &mut TestAppContext) {
    use crate::{FileDisplay, FileDisplayContent, FileDisplayEntry};
    let (editor, buffer, source) = mixed_editor(cx);
    let display = |content| {
        FileDisplay::multiple(vec![
            FileDisplayEntry {
                path: "a.txt".into(),
                display_path: "a.txt".into(),
                content,
            },
            FileDisplayEntry {
                path: "c.txt".into(),
                display_path: "c.txt".into(),
                content: FileDisplayContent::Text,
            },
        ])
    };
    let before = editor.update(cx, |editor, cx| {
        editor.set_file_display(display(FileDisplayContent::Text), cx);
        editor.select_byte_range(0..0, cx);
        let snapshot = editor.display_snapshot(cx);
        editor.scroll_manager.update_viewport(
            ScrollViewport::new(
                snapshot.line_count(),
                px(400.),
                px(20.),
                px(400.),
                px(20.),
                Pixels::ZERO,
            ),
            &snapshot,
        );
        let text = snapshot.buffer_snapshot();
        let c = text
            .excerpts()
            .find(|excerpt| excerpt.path() == Path::new("c.txt"))
            .unwrap();
        let row = snapshot
            .offset_to_display_point_with_bias(
                c.output_range().start(),
                crate::display_map::DisplayBias::Right,
            )
            .unwrap()
            .row();
        editor
            .scroll_manager
            .scroll_to(px(20.) * row.get(), &snapshot);
        editor.scroll_manager.scroll_anchor()
    });
    buffer.update(cx, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("a.txt"), cx);
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_display(
            display(FileDisplayContent::DefaultPage(
                zcv_workspace::DefaultPage::message("没有可见差异"),
            )),
            cx,
        );
        assert_eq!(
            editor.active_file_block_path(cx),
            Some(PathBuf::from("a.txt"))
        );
        assert_eq!(
            editor.scroll_manager.scroll_anchor(),
            before,
            "选中文件内容变化不能改变另一个文件上的滚动锚点"
        );
        assert!(!editor.apply_pending_autoscroll_vertical(cx));
    });
    buffer.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_display(display(FileDisplayContent::Text), cx);
        assert_eq!(
            editor.excerpt_location(cx).unwrap().path,
            Path::new("a.txt")
        );
        assert_eq!(editor.scroll_manager.scroll_anchor(), before);
        assert!(!editor.apply_pending_autoscroll_vertical(cx));
    });
}

#[gpui::test]
fn multiple_non_text_files_hide_empty_placeholder_row_across_fold_and_sync(
    cx: &mut TestAppContext,
) {
    use crate::{FileDisplay, FileDisplayContent, FileDisplayEntry};
    use zcv_text::Line;
    use zcv_workspace::DefaultPage;

    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = cx.new(MultiBuffer::empty_tree_ordered);
    let doc_a = PathBuf::from("a.docx");
    let doc_b = PathBuf::from("b.bin");
    let entry = |path: &PathBuf| FileDisplayEntry {
        path: path.clone(),
        display_path: path.clone(),
        content: FileDisplayContent::DefaultPage(DefaultPage::unsupported_file(path.clone())),
    };
    let editor = cx.new(|cx| {
        let mut editor = Editor::for_multi_buffer(buffer.clone(), cx);
        editor.set_file_display(FileDisplay::multiple(vec![entry(&doc_a)]), cx);
        editor
    });

    let assert_no_text_rows = |editor: &Editor, cx: &App, expected_rows: usize| {
        let snapshot = editor.display_snapshot(cx);
        assert_eq!(snapshot.line_count(), expected_rows);
        let mut rows = snapshot.rows(DisplayRow::ZERO, expected_rows);
        let mut seen = 0;
        while let Some(row) = rows.next() {
            assert!(
                row.block().is_some(),
                "全非文本视图不应投影出底层空 MultiBuffer 的占位文本行"
            );
            seen += row.height();
        }
        assert_eq!(seen, expected_rows);
    };

    editor.update(cx, |editor, cx| {
        assert_no_text_rows(editor, cx, 7);
        assert_eq!(editor.active_file_block_path(cx), Some(doc_a.clone()));
        assert!(!editor.shows_gutter(cx));
        assert!(editor.is_read_only(cx));
        assert!(!editor.cursor_visible_with_focus(true, cx));
        assert!(
            editor
                .active_lines_in_range(Some(&(Line::new(0)..Line::new(1))), cx)
                .is_empty()
        );

        // 折叠唯一非文本文件后也不得露出底层空行。
        editor.toggle_file_fold(&doc_a, cx);
        assert_no_text_rows(editor, cx, 2);

        // 多个非文本文件混合展开/折叠状态同样不投影空文本行。
        editor.set_file_display(
            FileDisplay::multiple(vec![entry(&doc_a), entry(&doc_b)]),
            cx,
        );
        assert_no_text_rows(editor, cx, 2 + 7);
        editor.toggle_file_fold(&doc_b, cx);
        assert_no_text_rows(editor, cx, 2 + 2);
    });

    // 增量切入真实文本再切回全非文本：文本行与占位行边界都必须保持精确。
    let text_source = cx.new(|cx| {
        LanguageBuffer::new(
            Buffer::from_text("hello".into(), BufferConfig::default()).unwrap(),
            Some(test_file(PathBuf::from("c.txt"))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    buffer.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(text_source, 0..1, cx)], cx);
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_display(
            FileDisplay::multiple(vec![
                entry(&doc_a),
                FileDisplayEntry {
                    path: PathBuf::from("c.txt"),
                    display_path: PathBuf::from("c.txt"),
                    content: FileDisplayContent::Text,
                },
            ]),
            cx,
        );
        assert!(editor.shows_gutter(cx));
        let snapshot = editor.display_snapshot(cx);
        let mut rows = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
        let mut text_rows = 0;
        while let Some(row) = rows.next() {
            if row.block().is_none() {
                text_rows += 1;
            }
        }
        assert_eq!(text_rows, 1);
    });

    buffer.update(cx, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("c.txt"), cx);
    });
    editor.update(cx, |editor, cx| {
        editor.set_file_display(FileDisplay::multiple(vec![entry(&doc_a)]), cx);
        assert_no_text_rows(editor, cx, 2);
        assert!(!editor.shows_gutter(cx));
    });
}
