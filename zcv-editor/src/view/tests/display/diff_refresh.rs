use std::{iter, path::PathBuf, rc::Rc, sync::Arc};

use gpui::{Modifiers, MouseButton, TestAppContext, point, px};

use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkKind, DiffHunkStaging, PendingHunk};
use zcv_language::LanguageRegistry;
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

#[gpui::test]
fn single_file_diff_uses_the_composite_projection_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "a\nworking\nc\n");
    let editor = cx.new(|cx| Editor::from_language_buffer(source.clone(), EditorMode::Full, cx));
    inject_file_diff(&editor, &source, Arc::from("a\nold\nc\n"), cx);

    assert_eq!(buffer_text(&source, cx), "a\nworking\nc\n");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor
                .display_snapshot(cx)
                .buffer_snapshot()
                .excerpts()
                .count(),
            1
        );
        assert_eq!(diff_hunks(editor, cx).len(), 1);
        assert_eq!(diff_hunk_old_ranges(editor, cx), &[None]);
        assert_eq!(diff_hunk_expanded(editor, cx), vec![false]);
    });

    editor.update(cx, |editor, cx| editor.clear_diffs(cx));
    assert_eq!(buffer_text(&source, cx), "a\nworking\nc\n");
    assert!(cx.read_entity(&editor, |editor, cx| diff_hunks(editor, cx).is_empty()));
}

#[gpui::test]
fn diff_decorations_are_cached_and_consumed_by_viewport(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "a\nworking\nc\n");
    let editor = cx.new(|cx| Editor::from_language_buffer(source.clone(), EditorMode::Full, cx));
    inject_file_diff(&editor, &source, Arc::from("a\nold\nc\n"), cx);

    let cached = editor.update(cx, |editor, cx| {
        editor.display_snapshot(cx).diff_decorations()
    });
    let reused = editor.update(cx, |editor, cx| {
        editor.display_snapshot(cx).diff_decorations()
    });
    assert!(
        std::sync::Arc::ptr_eq(&cached, &reused),
        "没有显示映射变化时，diff 装饰应复用同一快照"
    );

    assert!(
        cached
            .rendering_for_viewport(0..1)
            .scrollbar_rows
            .is_empty(),
        "视口外的 diff 行不应进入本帧消费数据"
    );
    assert_eq!(
        cached.rendering_for_viewport(1..2).scrollbar_rows.len(),
        1,
        "视口内的 diff 行应从派生快照切片得到"
    );
}

#[gpui::test]
fn index_only_diff_change_updates_editor_decorations(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "a\nc\n");
    source.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let base: Arc<str> = Arc::from("a\nold\nc\n");
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                operations: None,
                working: source,
                base_text: Some(base.clone()),
                index_text: Some(base.clone()),
                path: PathBuf::from("src/a.rs"),
                language_registry: Arc::new(LanguageRegistry::new()),
                key: 0,
            },
            cx,
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_diff_hunks_expanded_by_default(true, cx);
        combined.set_diff_files(
            vec![DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from("src/a.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));
    let staging = |editor: &Editor, cx: &App| {
        let display = editor.display_snapshot(cx);
        display
            .diff_decorations()
            .rendering_for_viewport(0..display.line_count())
            .strips[0]
            .2
    };
    let before = cx.read_entity(&editor, |editor, cx| editor.display_snapshot(cx));
    assert_eq!(cx.read_entity(&editor, staging), DiffHunkStaging::Unstaged);

    diff.update(cx, |diff, cx| {
        diff.set_revisions(Some(base), Some(Arc::from("a\nc\n")), cx)
    });
    cx.run_until_parked();
    let after = cx.read_entity(&editor, |editor, cx| editor.display_snapshot(cx));
    assert_eq!(
        after.buffer_snapshot().version(),
        before.buffer_snapshot().version()
    );
    assert!(after.version() > before.version());
    assert_eq!(
        cx.read_entity(&editor, staging),
        DiffHunkStaging::Staged,
        "仅 index 改变时，编辑器必须消费新的差异显示输入"
    );
}

#[gpui::test]
fn staging_one_hunk_preserves_the_remaining_hunk_decoration(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let original = (0..30)
        .map(|line| format!("line{line}\n"))
        .collect::<String>();
    let working = original
        .replace("line3\n", "first change\n")
        .replace("line25\n", "last change\n");
    let staged = original.replace("line3\n", "first change\n");
    let source = test_buffer(cx, &working);
    source.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let base: Arc<str> = Arc::from(original);
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                operations: None,
                working: source,
                base_text: Some(base.clone()),
                index_text: Some(base.clone()),
                path: PathBuf::from("src/a.rs"),
                language_registry: Arc::new(LanguageRegistry::new()),
                key: 0,
            },
            cx,
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_diff_files(
            vec![DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from("src/a.rs"),
                excerpt_ranges: DiffExcerptRanges::Windows(vec![0..8, 20..30]),
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));
    let remaining_strips = |editor: &Editor, cx: &App| {
        let display = editor.display_snapshot(cx);
        let viewport = display.line_count().saturating_sub(8)..display.line_count();
        display
            .diff_decorations_for_viewport(viewport.clone())
            .rendering_for_viewport(viewport)
            .strips
    };
    let assert_viewport_projection = |editor: &Editor, cx: &App| {
        let display = editor.display_snapshot(cx);
        let complete = display.diff_decorations();
        for start in 0..display.line_count() {
            for end in start + 1..=display.line_count() {
                let viewport = start..end;
                let expected = complete.rendering_for_viewport(viewport.clone()).strips;
                let actual = display
                    .diff_decorations_for_viewport(viewport.clone())
                    .rendering_for_viewport(viewport.clone())
                    .strips;
                assert_eq!(actual, expected, "显示视口 {viewport:?} 遗失差异色带");
            }
        }
    };
    assert_eq!(cx.read_entity(&editor, remaining_strips).len(), 1);
    cx.read_entity(&editor, assert_viewport_projection);

    let first_range = diff.update(cx, |diff, cx| {
        let working = diff.working().read(cx).text_snapshot();
        let first = diff
            .snapshot()
            .hunks()
            .next()
            .expect("应有首个变更块")
            .clone();
        diff.set_pending_hunks(vec![PendingHunk::suppress(&first, working.version())], cx);
        first.buffer_range
    });
    editor.update(cx, |editor, cx| {
        editor.update_diff_excerpt_ranges(
            PathBuf::from("src/a.rs").as_path(),
            DiffExcerptRanges::Windows(iter::once(20..30).collect()),
            Some(first_range),
            cx,
        );
    });
    assert_eq!(
        cx.read_entity(&editor, remaining_strips).len(),
        1,
        "暂存按钮乐观隐藏首块后，其余变更块仍应绘制 Git 色带"
    );
    cx.read_entity(&editor, assert_viewport_projection);

    diff.update(cx, |diff, cx| {
        diff.set_revisions(Some(Arc::from(staged.clone())), Some(Arc::from(staged)), cx);
    });
    cx.run_until_parked();
    let strips = cx.read_entity(&editor, remaining_strips);
    assert_eq!(strips.len(), 1, "index 更新后，其余变更块仍应绘制 Git 色带");
    assert_eq!(strips[0].2, DiffHunkStaging::Unstaged);
    cx.read_entity(&editor, assert_viewport_projection);
}

#[gpui::test]
fn staging_another_hunk_preserves_deleted_row_status(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for deleted_line in [14, 29] {
        let original = (0..30)
            .map(|line| format!("line{line}\n"))
            .collect::<String>();
        let first_staged = original.replace("line3\n", "first change\n");
        let working = first_staged.replace(&format!("line{deleted_line}\n"), "");
        let source = test_buffer(cx, &working);
        source.update(cx, |buffer, cx| {
            buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
        });
        let base: Arc<str> = Arc::from(original);
        let diff = cx.new(|cx| {
            BufferDiff::new(
                BufferDiffInput {
                    operations: None,
                    working: source,
                    base_text: Some(base.clone()),
                    index_text: Some(base),
                    path: PathBuf::from("src/a.rs"),
                    language_registry: Arc::new(LanguageRegistry::new()),
                    key: 0,
                },
                cx,
            )
        });
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |combined, cx| {
            combined.set_diff_hunks_expanded_by_default(true, cx);
            combined.set_diff_files(
                vec![DiffFile {
                    diff: diff.clone(),
                    display_path: PathBuf::from("src/a.rs"),
                    excerpt_ranges: DiffExcerptRanges::FullFile,
                }],
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read_entity(&diff, |diff, _| diff.snapshot().hunk_count()),
            2
        );
        assert_eq!(
            combined.update(cx, |combined, cx| {
                combined.snapshot(cx).resolved_diff_hunks().len()
            }),
            2
        );
        let editor = cx.new(move |cx| Editor::for_multi_buffer(combined, cx));
        let assert_deleted_row = |editor: &Editor, cx: &App| {
            let display = editor.display_snapshot(cx);
            let mut deleted_rows = 0;
            display
                .chunks(
                    DisplayRow::new(0)..DisplayRow::new(display.line_count()),
                    HighlightStyles::default(),
                    None,
                )
                .for_each_row(|event| {
                    if let DisplayRowEvent::Text { row, .. } = event
                        && row.excerpt.is_some_and(|excerpt| {
                            excerpt.diff_kind() == Some(zcv_multi_buffer::ExcerptDiffKind::Deleted)
                        })
                    {
                        if let Some(status) = row.diff_status {
                            deleted_rows += 1;
                            assert_eq!(status.kind, DiffHunkKind::Deleted);
                            assert!(status.expanded);
                        } else {
                            assert_eq!(
                                row.row.get() + 1,
                                display.line_count(),
                                "只有末尾换行产生的空行不携带删除状态"
                            );
                        }
                    }
                });
            assert!(deleted_rows > 0, "第 {deleted_line} 行的删除内容必须可见");
            deleted_rows
        };
        if deleted_line == 14 {
            let window = cx.add_window(|_, _| gpui::Empty);
            window
                .update(cx, |_, window, cx| {
                    let text_system = window.text_system().clone();
                    let font = window.text_style().font();
                    let font_size = window.text_style().font_size.to_pixels(window.rem_size());
                    editor.update(cx, |editor, cx| {
                        editor.display_map.update(cx, |map, cx| {
                            map.set_wrap_width(Some(px(30.)), font, font_size, &text_system, cx)
                        })
                    });
                })
                .expect("测试窗口应保持可用");
            cx.run_until_parked();
            assert!(
                cx.read_entity(&editor, assert_deleted_row) > 1,
                "中段删除行软换行后的所有显示片段都应携带差异状态"
            );
        } else {
            cx.read_entity(&editor, assert_deleted_row);
        }

        diff.update(cx, |diff, cx| {
            diff.set_revisions(
                Some(Arc::from(first_staged.clone())),
                Some(Arc::from(first_staged.clone())),
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(
            cx.read_entity(&diff, |diff, _| diff.snapshot().hunk_count()),
            1
        );
        assert_eq!(
            cx.read_entity(&diff, |diff, _| {
                diff.snapshot().hunks().next().unwrap().kind
            }),
            DiffHunkKind::Deleted
        );
        editor.update(cx, |editor, cx| {
            editor.multi_buffer.update(cx, |buffer, cx| {
                let snapshot = buffer.snapshot(cx);
                assert_eq!(snapshot.resolved_diff_hunks().len(), 1);
                assert!(
                    String::from_utf8_lossy(&snapshot.text_bytes())
                        .contains(&format!("line{deleted_line}")),
                    "旧侧删除内容必须保留在组合投影中"
                );
            })
        });
        cx.read_entity(&editor, assert_deleted_row);
    }
}

/// 回归：同一行内编辑即使不改变 hunk 行范围，控件也必须使用当前 diff 的源操作范围。
#[gpui::test]
fn geometry_preserving_diff_edit_updates_hunk_control_source(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "a\nb\nc\n");
    let editor = cx.new(|cx| Editor::from_language_buffer(source.clone(), EditorMode::Full, cx));
    inject_file_diff(&editor, &source, Arc::from("a\nB\nc\n"), cx);

    let before = editor.update(cx, |editor, cx| {
        editor
            .display_snapshot(cx)
            .buffer_snapshot()
            .resolved_diff_hunks()
    });
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::replace(
                    MultiBufferRange::new(MultiBufferOffset::new(2), MultiBufferOffset::new(3))
                        .expect("测试范围必须有效")
                        .into(),
                    "z",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    let (after, controls) = editor.update(cx, |editor, cx| {
        let display = editor.display_snapshot(cx);
        let after = display.buffer_snapshot().resolved_diff_hunks();
        let controls = display
            .diff_decorations()
            .visible_controls(&(0..display.line_count()));
        (after, controls)
    });
    assert_eq!(before.len(), 1);
    assert_eq!(after.len(), 1);
    assert_eq!(before[0].1.hunk, after[0].1.hunk);
    assert_ne!(before[0].1.source, after[0].1.source);
    assert_eq!(controls.len(), 1);
    assert_eq!(
        controls[0].2,
        HunkControlTarget::Diff(after[0].1.source.clone())
    );
}

#[gpui::test]
fn switching_single_file_diff_after_source_edit_keeps_text_consumer_aligned(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "a\nworking\nc\n");
    let editor = cx.new(|cx| Editor::from_language_buffer(source.clone(), EditorMode::Full, cx));
    inject_file_diff(&editor, &source, Arc::from("a\nold\nc\n"), cx);

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(MultiBufferOffset::ZERO.into(), "prefix\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    editor.update(cx, |editor, cx| editor.clear_diffs(cx));
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx).buffer_snapshot().clone();
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).expect("编辑器快照必须是 UTF-8"),
            "prefix\na\nworking\nc\n"
        );
        assert_eq!(editor.display_snapshot(cx).line_count(), 5);
    });
}

#[gpui::test]
fn diff_hunks_follow_buffer_edits_without_losing_highlight(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "line 0\nCHANGED\nline 2\n");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer.clone(), cx));
    let source = buffer.clone();

    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("line 0\nline 1\nline 2\n")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        assert_eq!(
            diff_hunks(editor, cx),
            &[DisplayHunk {
                range: 1..2,
                old_range: 1..2,
                kind: DiffHunkKind::Modified,
                staging: DiffHunkStaging::NoStaging,
            }],
            "注入后应立即可见"
        );

        // 在 hunk 前插入一行后版本推进，已有修改应跟随文本移动到新行而不是消失。
        editor.multi_buffer.update(cx, |buffer, cx| {
            buffer
                .edit(
                    vec![Edit::insert(MultiBufferOffset::ZERO.into(), "changed\n").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .expect("测试编辑应成功");
        });
    });
    // hunk 重算由 BufferDiff 自行完成并异步发出事件：等一轮 effect 后再断言。
    cx.run_until_parked();
    assert!(
        cx.read_entity(&editor, |editor, cx| diff_hunks(editor, cx).iter().any(
            |hunk| hunk
                == &DisplayHunk {
                    range: 2..3,
                    old_range: 1..2,
                    kind: DiffHunkKind::Modified,
                    staging: DiffHunkStaging::NoStaging,
                }
        )),
        "编辑后 Git 高亮应跟随文本位置"
    );
    // 后续 Git 刷新仍可用新的权威结果替换当前投影（base 为空 → 整份新增）。
    inject_editor_diff(&editor, &source, Vec::new(), None, cx);
    editor.update(cx, |editor, cx| {
        assert_eq!(diff_hunks(editor, cx).len(), 1, "重新注入后应恢复");
    });
}

#[gpui::test]
fn external_reparse_refreshes_added_diff_syntax_highlights(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = test_buffer(cx, "fn main() {\n    let value = 1;\n}\n");
    source.update(cx, |source, cx| {
        source.file_updated(test_file(PathBuf::from("src/main.rs")), cx);
    });
    let editor = cx.new(|cx| Editor::for_language_buffer(source.clone(), cx));
    inject_file_diff(
        &editor,
        &source,
        Arc::from("fn main() {\n    let value = 0;\n}\n"),
        cx,
    );
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));

    cx.update_entity(&source, |source, cx| {
        let old_line = "fn main() {\n    let value = 1;\n";
        source
            .edit(
                [Edit::replace(
                    MultiBufferRange::new(
                        MultiBufferOffset::new("fn main() {\n".len()),
                        MultiBufferOffset::new(old_line.len()),
                    )
                    .unwrap()
                    .into(),
                    "    // 外部编辑\n    let value = 1;\n",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .expect("外部源编辑应成功");
    });
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let hunk = &diff_hunks(editor, cx)[0];
        let buffer = snapshot.buffer_snapshot();
        let start = buffer
            .line_start_byte(Line::new(hunk.range.start))
            .expect("新增 hunk 起点应位于组合文档中")
            .get();
        let end = if hunk.range.end < buffer.line_count() {
            buffer
                .line_start_byte(Line::new(hunk.range.end))
                .expect("新增 hunk 终点应位于组合文档中")
                .get()
        } else {
            buffer.len_bytes().get()
        };
        let names = buffer.capture_names();
        assert!(
            buffer.highlights(start..end).iter().any(|span| {
                names
                    .get(span.capture as usize)
                    .is_some_and(|name| name.as_ref() == "comment")
            }),
            "外部重解析后，绿色 working excerpt 应保留新语法高亮"
        );
    });
}

/// 单文件编辑器与组合文档编辑器共用 diff projection 和 hunk 展开行为。
#[gpui::test]
fn single_file_diff_expansion_uses_composite_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    // 单文件编辑器也通过 MultiBuffer diff projection 注入 base 文本。
    let source = buffer.clone();
    inject_file_diff(&editor, &source, Arc::from("a\nold1\nold2\nb\nc"), cx);
    cx.refresh().expect("单文件 diff projection 应能刷新");
    let (window_bounds, line_height) =
        cx.update(|window, _| (window.bounds(), window.line_height()));
    // 点击同一条 gutter 色带，使用与组合文档完全相同的命中路径展开旧侧文本。
    cx.simulate_mouse_down(
        point(
            window_bounds.left() + px(1.),
            window_bounds.top() + line_height * 1.5,
        ),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nold1\nold2\nb\nc");
        assert_eq!(diff_hunk_expanded(editor, cx), vec![true]);
        assert_eq!(diff_hunk_old_ranges(editor, cx), &[Some(1..3)]);
    });

    // 展开态是编辑器投影状态；编辑工作区源后，hunk 仍应保持展开，
    // 而不是由外部重新注入 diff 把投影折叠回去。
    editor.update(cx, |editor, cx| {
        editor.multi_buffer.update(cx, |buffer, cx| {
            buffer
                .edit(
                    vec![Edit::insert(MultiBufferOffset::new(12).into(), "edited\n").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .expect("展开 hunk 后的源编辑应成功");
        });
    });
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert!(
            diff_hunk_expanded(editor, cx)
                .iter()
                .all(|&expanded| expanded)
        );
        assert!(editor.text(cx).contains("old1\nold2\nedited\n"));
    });

    // 再次点击恢复折叠态，工作区正文仍可继续编辑。
    cx.simulate_mouse_down(
        point(
            window_bounds.left() + px(1.),
            window_bounds.top() + line_height * 1.5,
        ),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nedited\nb\nc");
        assert_eq!(diff_hunk_expanded(editor, cx), vec![false]);
    });
}

/// 回归：diff 刷新移除已展开 hunk 时，旧侧只读 excerpt 也必须随权威 hunk 数据消失。
#[gpui::test]
fn refreshing_diff_hunks_removes_stale_expanded_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nold2\nb\nc")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        editor.toggle_diff_hunk_at(0, cx);
        assert_eq!(editor.text(cx), "a\nold1\nold2\nb\nc");
    });
    // 重新注入 base 为空：整份文本变为 Added，旧侧只读 excerpt 必须消失。
    inject_editor_diff(&editor, &source, Vec::new(), None, cx);
    editor.update(cx, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nb\nc");
        assert!(diff_hunk_old_ranges(editor, cx).iter().all(Option::is_none));
    });
}

/// 回归：diff 刷新后 hunk 边界变化（编辑导致 hunk 合并/移位）时，展开状态按旧侧行范围锚点迁移到新 hunk，不再因 old_range 精确匹配失败而丢失用户的显式展开。
#[gpui::test]
fn refreshing_diff_hunks_migrates_expansion_across_hunk_boundary_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nold2\nb\nc")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        editor.toggle_diff_hunk_at(0, cx);
        assert_eq!(editor.text(cx), "a\nold1\nold2\nb\nc");
    });

    // base 变化使旧侧范围扩大（1..3 → 1..4）：展开状态按工作区锚点迁移到新 hunk。
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nold2\nold3\nb\nc")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        assert!(
            diff_hunk_expanded(editor, cx)
                .iter()
                .all(|&expanded| expanded),
            "展开状态应按旧侧行范围锚点迁移到新 hunk"
        );
        assert_eq!(editor.text(cx), "a\nold1\nold2\nold3\nb\nc");
    });
}

/// 回归：diff 刷新只清理真正消失的 hunk 状态，仍存在的 hunk 展开状态按锚点保留。
#[gpui::test]
fn refreshing_diff_hunks_drops_state_of_disappeared_hunk_only(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc\nd\ne");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nold1\nb\nc\nold3\nd\ne")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        editor.toggle_diff_hunk_at(0, cx);
        editor.toggle_diff_hunk_at(1, cx);
        assert_eq!(editor.text(cx), "a\nold1\nb\nc\nold3\nd\ne");
    });

    // 第一个删除块对应的改动被还原：该 hunk 消失，仅清理其状态；第二个保留。
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\nb\nc\nold3\nd\ne")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        assert!(
            diff_hunk_expanded(editor, cx)
                .iter()
                .all(|&expanded| expanded)
        );
        assert_eq!(editor.text(cx), "a\nb\nc\nold3\nd\ne");
    });
}

/// 回归：默认展开模式（项目差异视图）下，用户显式折叠的 hunk 在刷新后按锚点迁移保留。
#[gpui::test]
fn refreshing_diff_hunks_preserves_collapsed_hunk_in_default_expanded_mode(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    editor.update(cx, |editor, cx| {
        editor.set_diff_hunks_expanded_by_default(true, cx)
    });
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..1,
            old_range: 1..3,
            kind: DiffHunkKind::Deleted,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("a\nold1\nold2\nc")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        editor.toggle_diff_hunk_at(0, cx);
        assert!(
            !diff_hunk_expanded(editor, cx)
                .iter()
                .any(|&expanded| expanded),
            "默认展开模式下显式折叠后不应再展开"
        );
    });

    // 边界变化后折叠状态迁移到新 hunk。
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..1,
            old_range: 1..4,
            kind: DiffHunkKind::Deleted,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("a\nold1\nold2\nc")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        assert!(
            !diff_hunk_expanded(editor, cx)
                .iter()
                .any(|&expanded| expanded),
            "折叠状态应按旧侧行范围锚点迁移到新 hunk"
        );
    });
}

/// 回归：base 版本变化（提交等）后宿主重置展开状态，新 hunk 按默认策略重新注入，
/// 已物化的旧侧 excerpt 同时撤销。
#[gpui::test]
fn reset_diff_hunk_expansion_state_restores_default_strategy(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let editor = cx.new(|cx| Editor::from_language_buffer(buffer.clone(), EditorMode::Full, cx));
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..1,
            old_range: 1..3,
            kind: DiffHunkKind::Deleted,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("a\nold1\nold2\nc")),
        cx,
    );
    editor.update(cx, |editor, cx| {
        editor.toggle_diff_hunk_at(0, cx);
        assert_eq!(editor.text(cx), "a\nold1\nold2\nb\nc");

        editor.reset_diff_hunk_expansion_state(cx);
        assert!(
            !diff_hunk_expanded(editor, cx)
                .iter()
                .any(|&expanded| expanded)
        );
        assert_eq!(
            editor.text(cx),
            "a\nb\nc",
            "重置后应撤销已物化的旧侧 excerpt"
        );
    });
}

/// 回归：diff 旧侧 excerpt 展开后又因暂存刷新而移除时，显示行 chunk 始终只携带行内容。
///
/// 行终止符属于组合文本的坐标事实；如果它穿透到 `DisplayRowEvent::Text`，单行
/// shaping 会触发 GPUI 的 `text argument should not contain newlines` 断言。
#[gpui::test]
fn diff_refresh_keeps_line_terminators_out_of_renderer_chunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\r\nnew\r\nc\r\n");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\r\nold\r\nc\r\n")),
        cx,
    );
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();

    // 暂存当前 hunk 后，未暂存视图的 index 基线与工作区一致，旧侧 excerpt 被移除。
    inject_editor_diff(
        &editor,
        &source,
        Vec::new(),
        Some(Arc::from("a\r\nnew\r\nc\r\n")),
        cx,
    );

    let rendered_rows = cx.read_entity(&editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx);
        let mut chunks = snapshot.chunks(
            DisplayRow::ZERO..DisplayRow::new(snapshot.line_count()),
            crate::display_map::HighlightStyles::default(),
            None,
        );
        let mut rows = Vec::new();
        chunks.for_each_row(|event| {
            if let crate::display_map::DisplayRowEvent::Text { chunks, .. } = event {
                rows.push(chunks.map(|chunk| chunk.text).collect::<String>());
            }
        });
        rows
    });
    assert_eq!(rendered_rows, ["a", "new", "c", ""]);
    assert!(rendered_rows.iter().all(|row| !row.contains(['\r', '\n'])));
    cx.refresh().expect("暂存刷新后的 diff 视图应能完成布局");
}

/// 回归：在只读的 Deleted 旧行上尝试编辑（被拒）后，光标移回工作区仍可正常编辑。
#[gpui::test]
fn editing_readonly_deleted_row_then_editing_working_text_still_works(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    let source = buffer.clone();
    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..1,
            old_range: 1..3,
            kind: DiffHunkKind::Deleted,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("a\nold1\nold2\nc")),
        cx,
    );
    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    cx.run_until_parked();

    // 光标在只读的 HEAD 旧行（组合 offset 2 = "old1"）上尝试替换：应被拒绝。
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(2..3, cx);
        editor.replace_text(None, "X", cx);
    });
    // 光标移回工作区（"b"）并编辑：必须仍然生效。
    editor.update(cx, |editor, cx| {
        editor.select_byte_range(12..13, cx);
        editor.replace_text(None, "B", cx);
    });
    assert_eq!(buffer_text(&buffer, cx), "a\nB\nc");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.text(cx), "a\nold1\nold2\nB\nc");
    });
}

#[gpui::test]
fn toggling_a_diff_hunk_emits_expansion_changed_once(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "a\nb\nc");
    buffer.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(PathBuf::from("src/a.rs")), cx)
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    let source = buffer.clone();
    cx.run_until_parked();

    let events = Rc::new(std::cell::Cell::new(0usize));
    let observed = Rc::clone(&events);
    let _subscription = cx.update(|_window, cx| {
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            if matches!(event, EditorEvent::DiffHunksExpandedChanged) {
                observed.set(observed.get() + 1);
            }
        })
    });

    inject_editor_diff(
        &editor,
        &source,
        vec![DisplayHunk {
            range: 1..1,
            old_range: 1..3,
            kind: DiffHunkKind::Deleted,
            staging: DiffHunkStaging::NoStaging,
        }],
        Some(Arc::from("a\nold1\nold2\nb\nc")),
        cx,
    );
    assert_eq!(events.get(), 0, "注入 diff 本身不应发布展开变化事件");

    editor.update(cx, |editor, cx| editor.toggle_diff_hunk_at(0, cx));
    assert_eq!(
        events.get(),
        1,
        "切换一个 hunk 展开应恰好发布一次展开变化事件"
    );
}

#[gpui::test]
fn display_map_expanding_up_keeps_reference_y_and_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = (0..100).map(|i| format!("line {i}\n")).collect::<String>();
    let source = test_buffer(cx, &text);
    let path = PathBuf::from("src/a.rs");
    source.update(cx, |buffer, cx| {
        buffer.file_updated(test_file(path.clone()), cx)
    });
    let combined = cx.new(MultiBuffer::empty);
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    inject_file_diff(&editor, &source, Arc::from(text), cx);
    editor.update(cx, |editor, cx| {
        let windows = |start| DiffExcerptRanges::Windows(iter::once(start..80).collect());
        editor.update_diff_excerpt_ranges(&path, windows(40), None, cx);
        editor.prepare_scroll_viewport(
            gpui::size(px(500.), px(180.)),
            px(500.),
            px(20.),
            px(0.),
            cx,
        );
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(12)), cx);
        let cursor = editor.cursor_anchor();
        assert!(editor.scroll_to(px(25.), cx));
        let snapshot = editor.render_snapshot(cx);
        let reference = snapshot.excerpts().next().unwrap().output_range().start();
        editor.expand_diff_context(&path, windows(20), Some(reference), cx);
        assert_eq!(editor.scroll_top(), px(425.));
        assert_eq!(editor.cursor_anchor(), cursor);
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(172)
        );
    });
}
