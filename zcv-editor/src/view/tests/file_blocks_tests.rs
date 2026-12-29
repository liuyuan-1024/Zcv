use super::super::tests::test_support::test_file;
use super::*;
use crate::{
    FileDisplay, FileDisplayContent, FileDisplayEntry,
    display_map::{DisplayBias, DisplayBlockKind},
    scroll::ScrollViewport,
};
use gpui::TestAppContext;
use zcv_multi_buffer::ExcerptRange;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit};
use zcv_workspace::{DefaultPage, Item, SerializedPaneItem};

fn plain_source(cx: &mut TestAppContext, path: &str, text: &str) -> Entity<LanguageBuffer> {
    cx.new(|cx| {
        LanguageBuffer::new(
            Buffer::from_text(text.into(), BufferConfig::default()).unwrap(),
            Some(test_file(PathBuf::from(path))),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    })
}

fn mixed_editor(
    cx: &mut TestAppContext,
) -> (Entity<Editor>, Entity<MultiBuffer>, Entity<LanguageBuffer>) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = plain_source(cx, "a.txt", "a\n");
    let c = plain_source(cx, "c.txt", "c\n");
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
        page: DefaultPage::message("非文本文件"),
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

fn update_test_viewport(editor: &mut Editor, cx: &mut Context<Editor>) {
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
}

fn multi_text(buffer: &Entity<MultiBuffer>, cx: &mut TestAppContext) -> String {
    buffer.update(cx, |buffer, cx| {
        String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap()
    })
}

fn two_file_display(a_content: FileDisplayContent) -> FileDisplay {
    FileDisplay::multiple(vec![
        FileDisplayEntry {
            path: "a.txt".into(),
            display_path: "a.txt".into(),
            content: a_content,
        },
        FileDisplayEntry {
            path: "c.txt".into(),
            display_path: "c.txt".into(),
            content: FileDisplayContent::Text,
        },
    ])
}

#[gpui::test]
fn file_blocks_ordering_navigation_scroll_and_read_only_editing(cx: &mut TestAppContext) {
    // 有序共享显示流，不额外创建文本 buffer。
    let (editor, buffer, source) = mixed_editor(cx);
    let before_c = buffer.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let start = snapshot
            .excerpts()
            .find(|e| e.path() == Path::new("c.txt"))
            .unwrap()
            .output_range()
            .start();
        snapshot.anchor_at(start, Affinity::Before)
    });
    editor.update(cx, |e, cx| {
        e.set_file_blocks(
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
    editor.read_with(cx, |e, cx| {
        assert_eq!(
            header_paths(e, cx),
            ["0.bin", "a.txt", "b1.bin", "b2.bin", "c.txt", "z.bin"].map(PathBuf::from)
        );
    });
    assert_eq!(buffer.update(cx, |b, cx| b.file_buffers(cx).len()), 2);
    assert_eq!(multi_text(&buffer, cx), "a\nc");

    editor.update(cx, |e, cx| {
        e.set_file_blocks(vec![properties("b2.bin", before_c)], cx)
    });
    cx.run_until_parked();
    editor.read_with(cx, |e, cx| {
        assert_eq!(
            header_paths(e, cx),
            ["a.txt", "b2.bin", "c.txt"].map(PathBuf::from)
        );
    });
    editor.update(cx, |e, cx| e.set_file_blocks(Vec::new(), cx));
    cx.run_until_parked();
    editor.read_with(cx, |e, cx| {
        assert_eq!(header_paths(e, cx), ["a.txt", "c.txt"].map(PathBuf::from));
    });

    // 前置文本变更时，文件块导航与滚动锚点保持附着。
    editor.update(cx, |e, cx| {
        e.set_file_blocks(vec![properties("z.bin", MultiBufferAnchor::Max)], cx);
        update_test_viewport(e, cx);
        assert!(e.navigate_to_file_block(Path::new("z.bin"), cx));
        e.apply_pending_autoscroll_vertical(cx);
        let id = e.active_file_block.unwrap();
        let header = e.display_snapshot(cx).row_for_file_block(id).unwrap();
        assert_eq!(e.scroll_manager.anchor().row(), header);
        let snapshot = e.display_snapshot(cx);
        e.scroll_manager
            .scroll_to(px(20.) * (header.get() + 3), &snapshot);
    });
    source.update(cx, |s, cx| {
        s.edit(
            [Edit::insert(ByteOffset::ZERO, "new\n").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    editor.update(cx, |e, cx| {
        update_test_viewport(e, cx);
        let header = e
            .display_snapshot(cx)
            .row_for_file_block(e.active_file_block.unwrap())
            .unwrap();
        assert_eq!(e.scroll_manager.anchor().row().get(), header.get() + 3);
        assert_eq!(e.active_file_block_path(cx), Some(PathBuf::from("z.bin")));
    });

    // 选中文件块阻止编辑前序文本；切回文本后恢复可编辑。
    let (editor, buffer, _) = mixed_editor(cx);
    editor.update(cx, |e, cx| {
        e.select_byte_range(0..0, cx);
        e.set_file_blocks(vec![properties("z.bin", MultiBufferAnchor::Max)], cx);
        assert!(e.navigate_to_file_block(Path::new("z.bin"), cx));
        assert!(e.is_read_only(cx));
        e.replace_text(None, "错误输入", cx);
        e.undo(cx);
        assert!(e.excerpt_location(cx).is_none());
        assert!(e.cursor_text(cx).is_empty());
    });
    assert_eq!(multi_text(&buffer, cx), "a\nc");
    editor.update(cx, |e, cx| {
        e.select_byte_range(0..0, cx);
        assert!(!e.is_read_only(cx));
        e.replace_text(None, "ok", cx);
    });
    assert!(multi_text(&buffer, cx).starts_with("oka"));

    // 纯非文本文件流拥有独立可导航行且无底层源文档。
    let empty_mb = cx.new(MultiBuffer::empty_tree_ordered);
    let file_only = cx.new(|cx| Editor::for_multi_buffer(empty_mb.clone(), cx));
    file_only.update(cx, |e, cx| {
        e.set_file_blocks(
            vec![
                properties("a.bin", MultiBufferAnchor::Min),
                properties("b.bin", MultiBufferAnchor::Min),
            ],
            cx,
        );
        update_test_viewport(e, cx);
        assert!(e.navigate_to_file_block(Path::new("b.bin"), cx));
        e.apply_pending_autoscroll_vertical(cx);
        assert_eq!(e.scroll_manager.anchor().row().get(), 7);
        assert_eq!(header_paths(e, cx), ["a.bin", "b.bin"].map(PathBuf::from));
    });
    empty_mb.update(cx, |b, cx| {
        assert!(b.file_buffers(cx).is_empty());
        assert_eq!(b.snapshot(cx).len_bytes().get(), 0);
    });
}

#[gpui::test]
fn default_page_single_and_multiple_display_contract_and_identity(cx: &mut TestAppContext) {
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
    editor.read_with(visual, |e, cx| {
        assert_eq!(e.file_path(cx), Some(path.clone()));
        assert!(<Editor as Item>::multi_buffer(e, cx).is_none());
        assert!(!e.can_save(cx));
        assert!(
            e.display_snapshot(cx).line_count() > 5,
            "单文件默认页面使用实际视口高度"
        );
    });

    editor.update(&mut *visual, |e, cx| {
        e.set_file_display(FileDisplay::multiple(vec![file]), cx)
    });
    visual.run_until_parked();
    visual.refresh().unwrap();
    assert!(
        visual.debug_bounds("unsupported-file-content").is_some(),
        "多文件复用同一个默认页面实现"
    );
    assert!(visual.debug_bounds("file-header-file.bin").is_some());
    editor.read_with(visual, |e, cx| {
        assert!(e.multi_buffer.read(cx).file_buffers(cx).is_empty())
    });

    // 单文件默认页面在重命名或选区变更后保持文件身份与只读契约。
    let old = directory.path().join("old.bin");
    let renamed = directory.path().join("renamed.bin");
    let single_entry = |p: &PathBuf| {
        FileDisplay::single(FileDisplayEntry {
            path: p.clone(),
            display_path: p.clone(),
            content: FileDisplayContent::DefaultPage(DefaultPage::unsupported_file(p.clone())),
        })
    };
    let mb = cx.new(MultiBuffer::empty_tree_ordered);
    let identity_editor = cx.new(|cx| {
        let mut e = Editor::for_multi_buffer(mb, cx);
        e.set_file_display(single_entry(&old), cx);
        e
    });
    identity_editor.update(cx, |e, cx| {
        e.set_file_display(single_entry(&renamed), cx);
        e.select_byte_range(0..0, cx);
        assert_eq!(e.file_path(cx), Some(renamed.clone()));
        assert_eq!(e.tab_content_text(cx), "renamed.bin");
        assert!(e.is_read_only(cx));
        assert!(<Editor as Item>::multi_buffer(e, cx).is_none());
        assert!(matches!(
            e.serialized_pane_item(cx),
            Some(SerializedPaneItem::File(p)) if p == renamed
        ));
    });
}

#[gpui::test]
fn file_block_folding_and_identity_transitions(cx: &mut TestAppContext) {
    // 折叠默认页只隐藏正文并在刷新后保持。
    let (editor, _, _) = mixed_editor(cx);
    editor.update(cx, |e, cx| {
        let files = vec![properties("0.bin", MultiBufferAnchor::Min)];
        e.set_file_blocks(files.clone(), cx);
        let before = e.display_snapshot(cx).line_count();
        e.toggle_file_fold(Path::new("0.bin"), cx);
        assert_eq!(e.display_snapshot(cx).line_count(), before - 5);
        assert!(header_paths(e, cx).contains(&PathBuf::from("0.bin")));
        e.set_file_blocks(files, cx);
        assert_eq!(e.display_snapshot(cx).line_count(), before - 5);
        e.toggle_file_fold(Path::new("0.bin"), cx);
        assert_eq!(e.display_snapshot(cx).line_count(), before);

        // 全部折叠同时覆盖默认页和文本文件。
        assert!(e.has_expanded_buffers(cx));
        e.toggle_all_buffers_folded(cx);
        assert!(!e.has_expanded_buffers(cx));
        assert!(e.is_file_folded(Path::new("0.bin"), cx));
        e.toggle_all_buffers_folded(cx);
        assert!(e.has_expanded_buffers(cx));
        assert!(!e.is_file_folded(Path::new("0.bin"), cx));
        for id in e.file_buffer_ids(cx) {
            assert!(!e.is_buffer_folded(id, cx));
        }
    });

    // 默认页切换为同名文本文件后折叠身份保留。
    let (editor, _, source) = mixed_editor(cx);
    editor.update(cx, |e, cx| {
        let path = Path::new("a.txt");
        e.set_file_blocks(vec![properties("a.txt", MultiBufferAnchor::Min)], cx);
        e.toggle_file_fold(path, cx);
        e.set_file_blocks(Vec::new(), cx);
        assert!(e.is_buffer_folded(source.read(cx).buffer_id(), cx));
        e.toggle_file_fold(path, cx);
        assert!(!e.is_buffer_folded(source.read(cx).buffer_id(), cx));
    });
}

#[gpui::test]
fn background_file_content_changes_preserve_selection_and_scroll_anchor(cx: &mut TestAppContext) {
    // 切换文件内容形态不丢失原选区锚点，也不触发自动滚动请求。
    let (editor, buffer, source) = mixed_editor(cx);
    editor.update(cx, |e, cx| {
        e.set_file_display(two_file_display(FileDisplayContent::Text), cx);
        e.select_byte_range(1..1, cx);
        update_test_viewport(e, cx);
        e.apply_pending_autoscroll_vertical(cx);
    });
    let before_cursor = editor.read_with(cx, |e, _| e.cursor_anchor());
    buffer.update(cx, |b, cx| {
        b.remove_excerpts_for_path(Path::new("a.txt"), cx)
    });
    editor.update(cx, |e, cx| {
        e.set_file_display(
            two_file_display(FileDisplayContent::DefaultPage(DefaultPage::message(
                "没有可见差异",
            ))),
            cx,
        );
        assert_eq!(e.active_file_block_path(cx), Some(PathBuf::from("a.txt")));
        assert_eq!(
            e.cursor_anchor(),
            before_cursor,
            "默认页面不能替换仍归原源文档的选择锚点"
        );
        assert!(
            !e.apply_pending_autoscroll_vertical(cx),
            "后台内容切换不能创建滚动请求"
        );
    });
    buffer.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
    });
    editor.update(cx, |e, cx| {
        e.set_file_display(two_file_display(FileDisplayContent::Text), cx);
        assert!(e.active_file_block_path(cx).is_none());
        assert_eq!(e.excerpt_location(cx).unwrap().path, Path::new("a.txt"));
        assert_eq!(e.cursor_anchor(), before_cursor);
        assert!(!e.apply_pending_autoscroll_vertical(cx));
    });

    // 后台内容变化不能把滚动锚点拉回已选中文件。
    let (editor, buffer, source) = mixed_editor(cx);
    let before_scroll = editor.update(cx, |e, cx| {
        e.set_file_display(two_file_display(FileDisplayContent::Text), cx);
        e.select_byte_range(0..0, cx);
        update_test_viewport(e, cx);
        let snapshot = e.display_snapshot(cx);
        let c = snapshot
            .buffer_snapshot()
            .excerpts()
            .find(|ex| ex.path() == Path::new("c.txt"))
            .unwrap();
        let row = snapshot
            .offset_to_display_point_with_bias(c.output_range().start(), DisplayBias::Right)
            .unwrap()
            .row();
        e.scroll_manager.scroll_to(px(20.) * row.get(), &snapshot);
        e.scroll_manager.scroll_anchor()
    });
    buffer.update(cx, |b, cx| {
        b.remove_excerpts_for_path(Path::new("a.txt"), cx)
    });
    editor.update(cx, |e, cx| {
        e.set_file_display(
            two_file_display(FileDisplayContent::DefaultPage(DefaultPage::message(
                "没有可见差异",
            ))),
            cx,
        );
        assert_eq!(e.active_file_block_path(cx), Some(PathBuf::from("a.txt")));
        assert_eq!(
            e.scroll_manager.scroll_anchor(),
            before_scroll,
            "选中文件内容变化不能改变另一个文件上的滚动锚点"
        );
        assert!(!e.apply_pending_autoscroll_vertical(cx));
    });
    buffer.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
    });
    editor.update(cx, |e, cx| {
        e.set_file_display(two_file_display(FileDisplayContent::Text), cx);
        assert_eq!(e.excerpt_location(cx).unwrap().path, Path::new("a.txt"));
        assert_eq!(e.scroll_manager.scroll_anchor(), before_scroll);
        assert!(!e.apply_pending_autoscroll_vertical(cx));
    });
}

#[gpui::test]
fn multiple_non_text_files_hide_empty_placeholder_row_across_fold_and_sync(
    cx: &mut TestAppContext,
) {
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
        let mut e = Editor::for_multi_buffer(buffer.clone(), cx);
        e.set_file_display(FileDisplay::multiple(vec![entry(&doc_a)]), cx);
        e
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

    editor.update(cx, |e, cx| {
        assert_no_text_rows(e, cx, 7);
        assert_eq!(e.active_file_block_path(cx), Some(doc_a.clone()));
        assert!(!e.shows_gutter(cx));
        assert!(e.is_read_only(cx));
        assert!(!e.has_active_text_target(cx));

        e.toggle_file_fold(&doc_a, cx);
        assert_no_text_rows(e, cx, 2);

        e.set_file_display(
            FileDisplay::multiple(vec![entry(&doc_a), entry(&doc_b)]),
            cx,
        );
        assert_no_text_rows(e, cx, 9);
        e.toggle_file_fold(&doc_b, cx);
        assert_no_text_rows(e, cx, 4);
    });

    // 增量切入真实文本再切回全非文本。
    let text_source = plain_source(cx, "c.txt", "hello");
    buffer.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(text_source, 0..1, cx)], cx);
    });
    editor.update(cx, |e, cx| {
        e.set_file_display(
            FileDisplay::multiple(vec![
                entry(&doc_a),
                FileDisplayEntry {
                    path: "c.txt".into(),
                    display_path: "c.txt".into(),
                    content: FileDisplayContent::Text,
                },
            ]),
            cx,
        );
        assert!(e.shows_gutter(cx));
        let snapshot = e.display_snapshot(cx);
        let mut rows = snapshot.rows(DisplayRow::ZERO, snapshot.line_count());
        let text_rows = std::iter::from_fn(|| rows.next())
            .filter(|r| r.block().is_none())
            .count();
        assert_eq!(text_rows, 1);
    });
    buffer.update(cx, |b, cx| {
        b.remove_excerpts_for_path(Path::new("c.txt"), cx)
    });
    editor.update(cx, |e, cx| {
        e.set_file_display(FileDisplay::multiple(vec![entry(&doc_a)]), cx);
        assert_no_text_rows(e, cx, 2);
        assert!(!e.shows_gutter(cx));
    });
}
