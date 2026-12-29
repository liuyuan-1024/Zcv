use std::{iter, path::PathBuf, rc::Rc, sync::Arc};

use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkKind, DiffHunkStaging, PendingHunk};
use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{
    DiffExcerptRanges, DiffFile, DisplayHunk, MultiBuffer, MultiBufferOffset, MultiBufferRange,
};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Edit, Line, TransactionMetadata};

use super::super::{
    test_support::{
        buffer_text, diff_hunk_expanded, diff_hunk_old_ranges, diff_hunks, inject_editor_diff,
        inject_file_diff, test_buffer, test_file,
    },
    *,
};
use crate::display_map::{DisplayRow, DisplayRowEvent, HighlightStyles};

fn init_settings(cx: &mut TestAppContext) {
    if !cx.update(|cx| cx.has_global::<SettingsStore>()) {
        cx.set_global(SettingsStore::new(UserSettings::default()));
    }
}

fn file_editor(
    cx: &mut TestAppContext,
    path: &str,
    text: &str,
) -> (Entity<LanguageBuffer>, Entity<Editor>) {
    init_settings(cx);
    let source = test_buffer(cx, text);
    source.update(cx, |b, cx| {
        b.file_updated(test_file(PathBuf::from(path)), cx)
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(source.clone(), EditorMode::Full, cx));
    (source, editor)
}

fn window_file_editor<'a>(
    cx: &'a mut TestAppContext,
    path: &str,
    text: &str,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    init_settings(cx);
    let source = test_buffer(cx, text);
    source.update(cx, |b, cx| {
        b.file_updated(test_file(PathBuf::from(path)), cx)
    });
    let (editor, vcx) = cx.add_window_view({
        let source = source.clone();
        move |_, cx| Editor::from_language_buffer(source, EditorMode::Full, cx)
    });
    (source, editor, vcx)
}

fn diff_multi_editor(
    cx: &mut TestAppContext,
    working: &str,
    base: Arc<str>,
    index: Option<Arc<str>>,
    ranges: DiffExcerptRanges,
    expanded_by_default: bool,
) -> (Entity<BufferDiff>, Entity<MultiBuffer>, Entity<Editor>) {
    init_settings(cx);
    let source = test_buffer(cx, working);
    source.update(cx, |b, cx| {
        b.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                operations: None,
                working: source,
                base_text: Some(base),
                index_text: index,
                path: PathBuf::from("src/a.rs"),
                language_registry: Arc::new(LanguageRegistry::new()),
                key: 0,
            },
            cx,
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |c, cx| {
        if expanded_by_default {
            c.set_diff_hunks_expanded_by_default(true, cx);
        }
        c.set_diff_files(
            vec![DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from("src/a.rs"),
                excerpt_ranges: ranges,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let editor = cx.new({
        let combined = combined.clone();
        move |cx| Editor::for_multi_buffer(combined, cx)
    });
    (diff, combined, editor)
}

#[gpui::test]
fn single_file_diff_projection_caching_and_source_edit_clear(cx: &mut TestAppContext) {
    let (source, editor) = file_editor(cx, "src/a.rs", "a\nworking\nc\n");
    inject_file_diff(&editor, &source, Arc::from("a\nold\nc\n"), cx);
    assert_eq!(buffer_text(&source, cx), "a\nworking\nc\n");
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(
            e.display_snapshot(cx).buffer_snapshot().excerpts().count(),
            1
        );
        assert_eq!(diff_hunks(e, cx).len(), 1);
        assert_eq!(diff_hunk_old_ranges(e, cx), &[None]);
        assert_eq!(diff_hunk_expanded(e, cx), vec![false]);
    });

    // 装饰快照复用与视口切片
    let cached = editor.update(cx, |e, cx| e.display_snapshot(cx).diff_decorations());
    let reused = editor.update(cx, |e, cx| e.display_snapshot(cx).diff_decorations());
    assert!(Arc::ptr_eq(&cached, &reused));
    assert!(
        cached
            .rendering_for_viewport(0..1)
            .scrollbar_rows
            .is_empty()
    );
    assert_eq!(cached.rendering_for_viewport(1..2).scrollbar_rows.len(), 1);

    // 源编辑后清除 diff 保持消费端文本与行数一致
    cx.update_entity(&source, |s, cx| {
        s.edit(
            [Edit::insert(MultiBufferOffset::ZERO.into(), "prefix\n").unwrap()],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    editor.update(cx, |e, cx| e.clear_diffs(cx));
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert!(diff_hunks(e, cx).is_empty());
        assert_eq!(
            String::from_utf8(e.display_snapshot(cx).buffer_snapshot().text_bytes()).unwrap(),
            "prefix\na\nworking\nc\n"
        );
        assert_eq!(e.display_snapshot(cx).line_count(), 5);
    });
}

#[gpui::test]
fn index_only_diff_change_updates_editor_decorations(cx: &mut TestAppContext) {
    let base: Arc<str> = Arc::from("a\nold\nc\n");
    let (diff, _, editor) = diff_multi_editor(
        cx,
        "a\nc\n",
        base.clone(),
        Some(base.clone()),
        DiffExcerptRanges::FullFile,
        true,
    );
    let staging = |e: &Editor, cx: &App| {
        let d = e.display_snapshot(cx);
        d.diff_decorations()
            .rendering_for_viewport(0..d.line_count())
            .strips[0]
            .2
    };
    let before = cx.read_entity(&editor, |e, cx| e.display_snapshot(cx));
    assert_eq!(cx.read_entity(&editor, staging), DiffHunkStaging::Unstaged);

    diff.update(cx, |d, cx| {
        d.set_revisions(Some(base), Some(Arc::from("a\nc\n")), cx)
    });
    cx.run_until_parked();
    let after = cx.read_entity(&editor, |e, cx| e.display_snapshot(cx));
    assert_eq!(
        after.buffer_snapshot().version(),
        before.buffer_snapshot().version()
    );
    assert!(after.version() > before.version());
    assert_eq!(cx.read_entity(&editor, staging), DiffHunkStaging::Staged);
}

#[gpui::test]
fn staging_one_hunk_preserves_the_remaining_hunk_decoration(cx: &mut TestAppContext) {
    let original: String = (0..30).map(|l| format!("line{l}\n")).collect();
    let working = original
        .replace("line3\n", "first change\n")
        .replace("line25\n", "last change\n");
    let staged = original.replace("line3\n", "first change\n");
    let base: Arc<str> = Arc::from(original);
    let (diff, _, editor) = diff_multi_editor(
        cx,
        &working,
        base.clone(),
        Some(base),
        DiffExcerptRanges::Windows(vec![0..8, 20..30]),
        false,
    );

    let remaining_strips = |e: &Editor, cx: &App| {
        let d = e.display_snapshot(cx);
        let vp = d.line_count().saturating_sub(8)..d.line_count();
        d.diff_decorations_for_viewport(vp.clone())
            .rendering_for_viewport(vp)
            .strips
    };
    let assert_viewport_projection = |e: &Editor, cx: &App| {
        let d = e.display_snapshot(cx);
        let complete = d.diff_decorations();
        for start in 0..d.line_count() {
            for end in start + 1..=d.line_count() {
                let vp = start..end;
                assert_eq!(
                    d.diff_decorations_for_viewport(vp.clone())
                        .rendering_for_viewport(vp.clone())
                        .strips,
                    complete.rendering_for_viewport(vp).strips
                );
            }
        }
    };
    assert_eq!(cx.read_entity(&editor, remaining_strips).len(), 1);
    cx.read_entity(&editor, assert_viewport_projection);

    let first_range = diff.update(cx, |d, cx| {
        let w = d.working().read(cx).text_snapshot();
        let first = d.snapshot().hunks().next().unwrap().clone();
        d.set_pending_hunks(vec![PendingHunk::suppress(&first, w.version())], cx);
        first.buffer_range
    });
    editor.update(cx, |e, cx| {
        e.update_diff_excerpt_ranges(
            PathBuf::from("src/a.rs").as_path(),
            DiffExcerptRanges::Windows(iter::once(20..30).collect()),
            Some(first_range),
            cx,
        );
    });
    assert_eq!(cx.read_entity(&editor, remaining_strips).len(), 1);
    cx.read_entity(&editor, assert_viewport_projection);

    diff.update(cx, |d, cx| {
        d.set_revisions(Some(Arc::from(staged.clone())), Some(Arc::from(staged)), cx)
    });
    cx.run_until_parked();
    let strips = cx.read_entity(&editor, remaining_strips);
    assert_eq!((strips.len(), strips[0].2), (1, DiffHunkStaging::Unstaged));
    cx.read_entity(&editor, assert_viewport_projection);
}

#[gpui::test]
fn staging_another_hunk_preserves_deleted_row_status(cx: &mut TestAppContext) {
    for deleted_line in [14, 29] {
        let original: String = (0..30).map(|l| format!("line{l}\n")).collect();
        let first_staged = original.replace("line3\n", "first change\n");
        let working = first_staged.replace(&format!("line{deleted_line}\n"), "");
        let base: Arc<str> = Arc::from(original);
        let (diff, combined, editor) = diff_multi_editor(
            cx,
            &working,
            base.clone(),
            Some(base),
            DiffExcerptRanges::FullFile,
            true,
        );
        assert_eq!(cx.read_entity(&diff, |d, _| d.snapshot().hunk_count()), 2);
        assert_eq!(
            combined.update(cx, |c, cx| c.snapshot(cx).resolved_diff_hunks().len()),
            2
        );

        let assert_deleted_row = |e: &Editor, cx: &App| {
            let d = e.display_snapshot(cx);
            let mut deleted_rows = 0;
            d.chunks(
                DisplayRow::new(0)..DisplayRow::new(d.line_count()),
                HighlightStyles::default(),
                None,
            )
            .for_each_row(|ev| {
                if let DisplayRowEvent::Text { row, .. } = ev
                    && row.excerpt.is_some_and(|ex| {
                        ex.diff_kind() == Some(zcv_multi_buffer::ExcerptDiffKind::Deleted)
                    })
                {
                    if let Some(status) = row.diff_status {
                        deleted_rows += 1;
                        assert_eq!(status.kind, DiffHunkKind::Deleted);
                        assert!(status.expanded);
                    } else {
                        assert_eq!(row.row.get() + 1, d.line_count());
                    }
                }
            });
            assert!(deleted_rows > 0);
            deleted_rows
        };
        if deleted_line == 14 {
            let window = cx.add_window(|_, _| gpui::Empty);
            window
                .update(cx, |_, w, cx| {
                    let ts = w.text_system().clone();
                    let f = w.text_style().font();
                    let fs = w.text_style().font_size.to_pixels(w.rem_size());
                    editor.update(cx, |e, cx| {
                        e.display_map
                            .update(cx, |m, cx| m.set_wrap_width(Some(px(30.)), f, fs, &ts, cx))
                    });
                })
                .unwrap();
            cx.run_until_parked();
            assert!(cx.read_entity(&editor, assert_deleted_row) > 1);
        } else {
            cx.read_entity(&editor, assert_deleted_row);
        }

        diff.update(cx, |d, cx| {
            d.set_revisions(
                Some(Arc::from(first_staged.clone())),
                Some(Arc::from(first_staged)),
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read_entity(&diff, |d, _| (
                d.snapshot().hunk_count(),
                d.snapshot().hunks().next().unwrap().kind
            )),
            (1, DiffHunkKind::Deleted)
        );
        editor.update(cx, |e, cx| {
            e.multi_buffer.update(cx, |b, cx| {
                let s = b.snapshot(cx);
                assert_eq!(s.resolved_diff_hunks().len(), 1);
                assert!(
                    String::from_utf8_lossy(&s.text_bytes())
                        .contains(&format!("line{deleted_line}"))
                );
            });
        });
        cx.read_entity(&editor, assert_deleted_row);
    }
}

#[gpui::test]
fn edits_update_hunk_controls_follow_buffer_edits_and_refresh_syntax(cx: &mut TestAppContext) {
    // 1. 不改变 hunk 几何的行内编辑仍更新控件源目标
    let (source, editor) = file_editor(cx, "src/a.rs", "a\nb\nc\n");
    inject_file_diff(&editor, &source, Arc::from("a\nB\nc\n"), cx);
    let before = editor.update(cx, |e, cx| {
        e.display_snapshot(cx)
            .buffer_snapshot()
            .resolved_diff_hunks()
    });
    cx.update_entity(&source, |s, cx| {
        s.edit(
            [Edit::replace(
                MultiBufferRange::new(MultiBufferOffset::new(2), MultiBufferOffset::new(3))
                    .unwrap()
                    .into(),
                "z",
            )],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    let (after, controls) = editor.update(cx, |e, cx| {
        let d = e.display_snapshot(cx);
        (
            d.buffer_snapshot().resolved_diff_hunks(),
            d.diff_decorations().visible_controls(&(0..d.line_count())),
        )
    });
    assert_eq!((before.len(), after.len(), controls.len()), (1, 1, 1));
    assert_eq!(before[0].1.hunk, after[0].1.hunk);
    assert_ne!(before[0].1.source, after[0].1.source);
    assert_eq!(
        controls[0].2,
        HunkControlTarget::Diff(after[0].1.source.clone())
    );

    // 2. 插入前导行后 hunk 跟随下移，重新注入后恢复
    let (source, editor) = file_editor(cx, "src/a.rs", "line 0\nCHANGED\nline 2\n");
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("line 0\nline 1\nline 2\n")),
        cx,
    );
    editor.update(cx, |e, cx| {
        assert_eq!(
            diff_hunks(e, cx),
            &[DisplayHunk {
                range: 1..2,
                old_range: 1..2,
                kind: DiffHunkKind::Modified,
                staging: DiffHunkStaging::NoStaging
            }]
        );
        e.multi_buffer.update(cx, |b, cx| {
            b.edit(
                vec![Edit::insert(MultiBufferOffset::ZERO.into(), "changed\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap()
        });
    });
    cx.run_until_parked();
    assert!(
        cx.read_entity(&editor, |e, cx| diff_hunks(e, cx).iter().any(|h| h
            == &DisplayHunk {
                range: 2..3,
                old_range: 1..2,
                kind: DiffHunkKind::Modified,
                staging: DiffHunkStaging::NoStaging
            }))
    );
    inject_editor_diff(&editor, &source, Vec::new(), None, cx);
    assert_eq!(editor.update(cx, |e, cx| diff_hunks(e, cx).len()), 1);

    // 3. 外部重解析后绿色 working excerpt 保留新语法高亮
    let (source, editor) = file_editor(cx, "src/main.rs", "fn main() {\n    let value = 1;\n}\n");
    inject_file_diff(
        &editor,
        &source,
        Arc::from("fn main() {\n    let value = 0;\n}\n"),
        cx,
    );
    editor.update(cx, |e, cx| e.toggle_diff_hunk_at(0, cx));
    cx.update_entity(&source, |s, cx| {
        s.edit(
            [Edit::replace(
                MultiBufferRange::new(
                    MultiBufferOffset::new("fn main() {\n".len()),
                    MultiBufferOffset::new("fn main() {\n    let value = 1;\n".len()),
                )
                .unwrap()
                .into(),
                "    // 外部编辑\n    let value = 1;\n",
            )],
            TransactionMetadata::default(),
            cx,
        )
        .unwrap();
    });
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let s = e.display_snapshot(cx);
        let h = &diff_hunks(e, cx)[0];
        let b = s.buffer_snapshot();
        let start = b.line_start_byte(Line::new(h.range.start)).unwrap().get();
        let end = if h.range.end < b.line_count() {
            b.line_start_byte(Line::new(h.range.end)).unwrap().get()
        } else {
            b.len_bytes().get()
        };
        let names = b.capture_names();
        assert!(b.highlights(start..end).iter().any(|sp| {
            names
                .get(sp.capture as usize)
                .is_some_and(|n| n.as_ref() == "comment")
        }));
    });
}

#[gpui::test]
fn diff_hunk_expansion_migration_reset_and_events(cx: &mut TestAppContext) {
    // 1. 刷新移除失效展开块 & 边界变化按锚点迁移展开态
    let (source, editor) = file_editor(cx, "src/a.rs", "a\nb\nc");
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nold2\nb\nc")),
        cx,
    );
    editor.update(cx, |e, cx| {
        e.toggle_diff_hunk_at(0, cx);
        assert_eq!(e.text(cx), "a\nold1\nold2\nb\nc");
    });
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nold2\nold3\nb\nc")),
        cx,
    );
    editor.update(cx, |e, cx| {
        assert!(diff_hunk_expanded(e, cx).iter().all(|&x| x));
        assert_eq!(e.text(cx), "a\nold1\nold2\nold3\nb\nc");
    });
    inject_editor_diff(&editor, &source, Vec::new(), None, cx);
    editor.update(cx, |e, cx| {
        assert_eq!(e.text(cx), "a\nb\nc");
        assert!(diff_hunk_old_ranges(e, cx).iter().all(Option::is_none));
    });

    // 2. 仅清理消失 hunk 状态，保留仍存在 hunk 展开态
    let (source, editor) = file_editor(cx, "src/a.rs", "a\nb\nc\nd\ne");
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nb\nc\nold3\nd\ne")),
        cx,
    );
    editor.update(cx, |e, cx| {
        e.toggle_diff_hunk_at(0, cx);
        e.toggle_diff_hunk_at(1, cx);
        assert_eq!(e.text(cx), "a\nold1\nb\nc\nold3\nd\ne");
    });
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nb\nc\nold3\nd\ne")),
        cx,
    );
    editor.update(cx, |e, cx| {
        assert!(diff_hunk_expanded(e, cx).iter().all(|&x| x));
        assert_eq!(e.text(cx), "a\nb\nc\nold3\nd\ne");
    });

    // 3. 默认展开模式下保留显式折叠迁移 & 重置展开状态恢复默认策略
    let (source, editor) = file_editor(cx, "src/a.rs", "a\nb\nc");
    editor.update(cx, |e, cx| e.set_diff_hunks_expanded_by_default(true, cx));
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nold2\nc")),
        cx,
    );
    editor.update(cx, |e, cx| {
        e.toggle_diff_hunk_at(0, cx);
        assert!(!diff_hunk_expanded(e, cx).iter().any(|&x| x));
    });
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nold2\nold3\nc")),
        cx,
    );
    editor.update(cx, |e, cx| {
        assert!(!diff_hunk_expanded(e, cx).iter().any(|&x| x))
    });

    let (source, editor) = file_editor(cx, "src/a.rs", "a\nb\nc");
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nold2\nc")),
        cx,
    );
    editor.update(cx, |e, cx| {
        e.toggle_diff_hunk_at(0, cx);
        assert_eq!(e.text(cx), "a\nold1\nold2\nb\nc");
        e.reset_diff_hunk_expansion_state(cx);
        assert!(!diff_hunk_expanded(e, cx).iter().any(|&x| x));
        assert_eq!(e.text(cx), "a\nb\nc");
    });
}

#[gpui::test]
fn single_file_gutter_toggle_readonly_old_row_crlf_chunks_and_events(cx: &mut TestAppContext) {
    // 1. 点击 gutter 展开/折叠 + 展开态编辑工作区源
    let (source, editor, cx) = window_file_editor(cx, "src/a.rs", "a\nb\nc");
    let events = Rc::new(std::cell::Cell::new(0usize));
    let obs = Rc::clone(&events);
    let _sub = cx.update(|_, cx| {
        cx.subscribe(&editor, move |_, ev: &EditorEvent, _| {
            if matches!(ev, EditorEvent::DiffHunksExpandedChanged) {
                obs.set(obs.get() + 1);
            }
        })
    });
    inject_file_diff(&editor, &source, Arc::from("a\nold1\nold2\nb\nc"), cx);
    assert_eq!(events.get(), 0);
    cx.refresh().unwrap();
    let (bounds, lh) = cx.update(|w, _| (w.bounds(), w.line_height()));
    let gutter_pt = point(bounds.left() + px(1.), bounds.top() + lh * 1.5);

    cx.simulate_mouse_down(gutter_pt, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(events.get(), 1);
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), "a\nold1\nold2\nb\nc");
        assert_eq!(diff_hunk_expanded(e, cx), vec![true]);
        assert_eq!(diff_hunk_old_ranges(e, cx), &[Some(1..3)]);
    });

    // 只读旧行编辑被拒后工作区仍可编辑，且保持展开态
    editor.update(cx, |e, cx| {
        e.select_byte_range(2..3, cx);
        e.replace_text(None, "X", cx);
        e.multi_buffer.update(cx, |b, cx| {
            b.edit(
                vec![Edit::insert(MultiBufferOffset::new(12).into(), "edited\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        });
    });
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert!(diff_hunk_expanded(e, cx).iter().all(|&x| x));
        assert!(e.text(cx).contains("old1\nold2\nedited\n"));
    });

    cx.simulate_mouse_down(gutter_pt, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.text(cx), "a\nedited\nb\nc");
        assert_eq!(diff_hunk_expanded(e, cx), vec![false]);
    });

    // 2. CRLF diff 刷新移除旧侧 excerpt 后，渲染 chunk 不含 \r/\n
    let (source, editor, cx) = window_file_editor(cx, "src/a.rs", "a\r\nnew\r\nc\r\n");
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\r\nold\r\nc\r\n")),
        cx,
    );
    editor.update(cx, |e, cx| e.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\r\nnew\r\nc\r\n")),
        cx,
    );
    let rows = cx.read_entity(&editor, |e, cx| {
        let s = e.display_snapshot(cx);
        let mut rows = Vec::new();
        s.chunks(
            DisplayRow::ZERO..DisplayRow::new(s.line_count()),
            HighlightStyles::default(),
            None,
        )
        .for_each_row(|ev| {
            if let DisplayRowEvent::Text { chunks, .. } = ev {
                rows.push(chunks.map(|c| c.text).collect::<String>());
            }
        });
        rows
    });
    assert_eq!(rows, ["a", "new", "c", ""]);
    assert!(rows.iter().all(|r| !r.contains(['\r', '\n'])));
    cx.refresh().unwrap();
}

#[gpui::test]
fn display_map_expanding_up_keeps_reference_y_and_selection(cx: &mut TestAppContext) {
    init_settings(cx);
    let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let source = test_buffer(cx, &text);
    let path = PathBuf::from("src/a.rs");
    source.update(cx, |b, cx| b.file_updated(test_file(path.clone()), cx));
    let combined = cx.new(MultiBuffer::empty);
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    inject_file_diff(&editor, &source, Arc::from(text), cx);
    editor.update(cx, |e, cx| {
        let windows = |start| DiffExcerptRanges::Windows(iter::once(start..80).collect());
        e.update_diff_excerpt_ranges(&path, windows(40), None, cx);
        e.prepare_scroll_viewport(
            gpui::size(px(500.), px(180.)),
            px(500.),
            px(20.),
            px(0.),
            cx,
        );
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(12)), cx);
        let cursor = e.cursor_anchor();
        assert!(e.scroll_to(px(25.), cx));
        let reference = e
            .text_snapshot(cx)
            .excerpts()
            .next()
            .unwrap()
            .output_range()
            .start();
        e.expand_diff_context(&path, windows(20), Some(reference), cx);
        assert_eq!(e.scroll_top(), px(425.));
        assert_eq!(e.cursor_anchor(), cursor);
        assert_eq!(
            e.selections(cx).primary().head(),
            MultiBufferOffset::new(172)
        );
    });
}
