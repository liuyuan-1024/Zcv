use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext as _, TestAppContext};

use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::{super::*, support::*};

#[gpui::test]
fn breadcrumb_symbols_use_the_cursor_excerpt_and_project_navigation_targets(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "fn 第一() { let x = 1; }\n", cx);
    let second = singleton(
        "src/second.rs",
        "// 前置\nfn 第二() { let y = 2; }\n// 后置\n",
        cx,
    );
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 1..2, cx),
            ],
            cx,
        );
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let output = String::from_utf8(snapshot.text_bytes()).unwrap();
        for (body, name) in [("let x", "第一"), ("let y", "第二")] {
            let cursor = snapshot.anchor_at(output.find(body).unwrap(), zcv_text::Affinity::After);
            let symbols = snapshot.symbols_containing(cursor);
            assert_eq!(symbols.len(), 1);
            assert_eq!(symbols[0].name, name);
            assert_eq!(
                snapshot
                    .anchor_offset(&symbols[0].name_range.start)
                    .unwrap()
                    .get(),
                output.find(name).unwrap()
            );
        }
    });
}

#[gpui::test]
fn input_scope_maps_each_excerpt_and_rejects_read_only_region(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let rust = singleton("a.rs", "let a = 1;\n", cx);
    let script = singleton("b.js", "const b = 2;\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(rust.clone(), 0..1, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(script.clone(), 0..1, cx)], cx);
    });
    cx.run_until_parked();
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    let output = String::from_utf8(snapshot.text_bytes()).unwrap();
    let first = snapshot
        .input_scope_at(MultiBufferOffset::new(output.find("let").unwrap()))
        .unwrap();
    let second = snapshot
        .input_scope_at(MultiBufferOffset::new(output.find("const").unwrap()))
        .unwrap();
    assert_eq!(first.language_name(), "Rust");
    assert_eq!(second.language_name(), "JavaScript");
    let first_start = MultiBufferOffset::new(output.find("let").unwrap());
    let second_start = MultiBufferOffset::new(output.find("const").unwrap());
    assert_eq!(
        snapshot
            .input_scope_at_range_start(
                MultiBufferRange::new(first_start, first_start + 3).unwrap()
            )
            .unwrap()
            .language_name(),
        "Rust"
    );
    assert!(
        snapshot
            .input_scope_at_range_start(MultiBufferRange::new(first_start, second_start).unwrap())
            .is_none()
    );

    combined.update(cx, |buffer, cx| {
        let mut excerpt = ExcerptRange::line_range(script, 0..1, cx);
        excerpt.editable = false;
        buffer.set_excerpts_for_path(vec![excerpt], cx);
    });
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert!(
        snapshot
            .input_scope_at(MultiBufferOffset::new(output.find("let").unwrap()))
            .is_some()
    );
    assert!(
        snapshot
            .input_scope_at(MultiBufferOffset::new(output.find("const").unwrap()))
            .is_none()
    );
    assert!(
        snapshot
            .input_scope_at_range_start(
                MultiBufferRange::new(second_start, second_start + 5).unwrap()
            )
            .is_none()
    );
}

#[gpui::test]
fn indent_guides_follow_nested_indentation_and_blank_lines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/indent.rs",
        "root\n    outer\n\n        inner\n    outer\nend",
        cx,
    );
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let mut guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(6), false);
    guides.sort_by_key(|guide| (guide.depth, guide.start_row));
    assert_eq!(
        guides
            .iter()
            .map(|guide| (guide.start_row.get(), guide.end_row.get(), guide.depth))
            .collect::<Vec<_>>(),
        vec![(1, 4, 0), (2, 3, 1)]
    );
    assert!(guides.iter().all(|guide| guide.tab_size == 4));
}

#[gpui::test]
fn indent_guides_use_the_language_default_tab_size(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // JavaScript 语言规格默认 tab_size = 2；用 2 空格缩进应产生逐级参考线。
    let source = singleton(
        "src/a.js",
        "function f() {
  if (x) {
    return;
  }
}
",
        cx,
    );
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));

    assert_eq!(
        snapshot.language_settings().tab.tab_size(),
        2,
        "未识别用户覆盖时应使用语言规格默认缩进宽度"
    );

    let mut guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(5), false);
    guides.sort_by_key(|guide| (guide.depth, guide.start_row));
    assert!(guides.iter().all(|guide| guide.tab_size == 2));
    assert_eq!(
        guides.iter().map(|guide| guide.depth).collect::<Vec<_>>(),
        vec![0, 1],
        "2 空格缩进的每级都必须成为一级参考线"
    );
}

#[gpui::test]
fn enclosing_indent_selects_the_opening_and_blank_line_block(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/indent.rs",
        "root\n    outer\n\n        inner\n    tail\nend",
        cx,
    );
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(6), false);

    let active_depths = |cursor_row: usize| {
        let (range, indent) = snapshot
            .enclosing_indent(Line::new(cursor_row))
            .expect("缩进块应有外层边界");
        guides
            .iter()
            .filter(|guide| {
                guide.indent_level() == indent.len(guide.tab_size)
                    && range.start <= guide.end_row
                    && guide.start_row <= range.end
            })
            .map(|guide| guide.depth)
            .collect::<Vec<_>>()
    };
    assert_eq!(active_depths(0), vec![0]);
    assert_eq!(active_depths(1), vec![0]);
    assert_eq!(active_depths(2), vec![1]);
    assert_eq!(active_depths(3), vec![1]);
    assert_eq!(active_depths(4), vec![0]);
    assert!(snapshot.enclosing_indent(Line::new(5)).is_none());
}

#[gpui::test]
fn indent_guides_treat_a_tab_as_one_tab_size_of_spaces(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/tabs.rs", "root\n\twith_tab\n    with_spaces\nend", cx);
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(4), false);
    assert_eq!(guides.len(), 1);
    assert_eq!(guides[0].tab_size, 4);
    assert_eq!(guides[0].depth, 0);
    assert_eq!(
        (guides[0].start_row, guides[0].end_row),
        (Line::new(1), Line::new(2))
    );
}

#[gpui::test]
fn indent_guides_end_when_the_next_excerpt_dedents(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "root\n    a\n", cx);
    let second = singleton("src/b.rs", "root\n    b\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..2, cx),
                ExcerptRange::line_range(second.clone(), 0..2, cx),
            ],
            cx,
        );
    });
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let guides =
        snapshot.indent_guides_in_range(Line::ZERO..Line::new(snapshot.line_count()), false);
    assert_eq!(guides.len(), 2);
    assert_ne!(guides[0].buffer_id, guides[1].buffer_id);
    assert!(guides[0].end_row < guides[1].start_row);
}

#[gpui::test]
fn outline_projects_source_ranges_into_an_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "// 前置\nfn 数据() {}\n// 后置\n", cx);
    cx.run_until_parked();
    let (function_range, source_name_start) = cx.read_entity(&source, |source, _| {
        let snapshot = source.snapshot();
        let item = snapshot
            .syntax
            .outline(
                0..snapshot.text.len_bytes().get(),
                &snapshot.text,
                &snapshot.highlight_cache,
            )
            .into_iter()
            .find(|item| item.name == "数据")
            .expect("Rust 函数应出现在源大纲中");
        (
            item.range.start.offset().get()..item.range.end.offset().get(),
            item.name_range.start.offset().get(),
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(
                    ByteOffset::new(function_range.start),
                    ByteOffset::new(function_range.end),
                )
                .unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let function = snapshot
            .outline_entries()
            .into_iter()
            .map(|entry| entry.item)
            .find(|item| item.name == "数据")
            .expect("excerpt 内函数应保留在组合大纲中");
        assert_eq!(
            snapshot.anchor_offset(&function.range.start).unwrap().get(),
            0
        );
        assert_eq!(
            snapshot
                .anchor_offset(&function.name_range.start)
                .unwrap()
                .get(),
            source_name_start - function_range.start
        );
    });
}

#[gpui::test]
fn outline_entries_carry_display_paths_for_multiple_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton(
        "src/a.rs",
        "fn 甲() {}
",
        cx,
    );
    let second = singleton(
        "src/b.rs",
        "fn 乙() {}
",
        cx,
    );
    cx.run_until_parked();
    let first_len = cx.read_entity(&first, |source, _| source.text_snapshot().len_bytes());
    let second_len = cx.read_entity(&second, |source, _| source.text_snapshot().len_bytes());
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first,
                    TextRange::new(ByteOffset::ZERO, first_len).expect("整文件范围必须有效"),
                    Vec::new(),
                ),
                ExcerptRange::new(
                    second,
                    TextRange::new(ByteOffset::ZERO, second_len).expect("整文件范围必须有效"),
                    Vec::new(),
                ),
            ],
            cx,
        );
    });

    let entries = cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx).outline_entries()
    });
    let mut paths: Vec<String> = entries
        .iter()
        .map(|entry| entry.display_path.display().to_string())
        .collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths, vec!["src/a.rs", "src/b.rs"]);
    let path_of = |name: &str| {
        entries
            .iter()
            .find(|entry| entry.item.name == name)
            .map(|entry| entry.display_path.display().to_string())
    };
    assert_eq!(path_of("甲").as_deref(), Some("src/a.rs"));
    assert_eq!(path_of("乙").as_deref(), Some("src/b.rs"));
}

#[gpui::test]
fn syntax_nodes_project_source_ranges_into_an_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "// 前置\nfn 数据() {}\n// 后置\n", cx);
    cx.run_until_parked();
    let source_name_start = "// 前置\nfn ".len();
    let function_range = cx.read_entity(&source, |source, _| {
        let snapshot = source.snapshot();
        snapshot
            .syntax
            .node_ancestors(source_name_start..source_name_start, &snapshot.text)
            .into_iter()
            .find(|node| node.kind == "function_item")
            .expect("Rust 函数应出现在语法祖先链")
            .range
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(
                    ByteOffset::new(function_range.start),
                    ByteOffset::new(function_range.end),
                )
                .unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });

    // 生产结构化选择路径：组合坐标中的选区扩展必须穿过 excerpt 映射命中 source 语法节点，再映射回组合范围。
    let name_start = source_name_start - function_range.start;
    let identifier = cx
        .update_entity(&combined, |buffer, cx| {
            buffer
                .snapshot(cx)
                .expand_selection_range(name_start..name_start)
        })
        .expect("excerpt 内函数名应保留在组合语法节点中");
    assert_eq!(identifier, name_start..name_start + "数据".len());
}

#[gpui::test]
fn source_reparse_does_not_reload_composite_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "fn main() {\n    println!(\"ok\");\n}\n", cx);
    let source_len = cx.read_entity(&source, |source, _| source.text_snapshot().len_bytes());
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |combined, cx| {
        combined.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(ByteOffset::ZERO, source_len).unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });
    let before = cx.update_entity(&combined, |combined, cx| combined.snapshot(cx).version());

    cx.run_until_parked();

    let after = cx.update_entity(&combined, |combined, cx| combined.snapshot(cx).version());
    assert_eq!(after, before, "语法解析完成不应重载组合投影文本");
}

#[gpui::test]
fn undo_keeps_rust_highlighting_in_diff_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/window_controls.rs",
        "fn main() { let value = 1; }\n",
        cx,
    );
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("fn main() { let value = 0; }\n")),
                index_text: None,
                path: PathBuf::from("src/window_controls.rs"),
                display_path: PathBuf::from("src/window_controls.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.start_transaction(cx).expect("应开始 hunk 编辑事务");
        buffer
            .edit(
                vec![Edit::insert(ByteOffset::new(3), "async ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("hunk 编辑应成功");
        buffer.end_transaction(cx);
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer.undo(cx).expect("撤销应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert!(
            !snapshot
                .highlights(0..snapshot.len_bytes().get())
                .is_empty(),
            "撤销后 Git hunk 投影仍应保留 Rust 高亮"
        );
    });
}

#[gpui::test]
fn save_after_diff_hunk_edit_keeps_rust_highlighting(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/window_controls.rs",
        "fn main() { let value = 1; }\n",
        cx,
    );
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("fn main() { let value = 0; }\n")),
                index_text: None,
                path: PathBuf::from("src/window_controls.rs"),
                display_path: PathBuf::from("src/window_controls.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer
            .edit(
                vec![Edit::insert(ByteOffset::new(3), "async ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("hunk 编辑应成功");
    });
    cx.update_entity(&source, |source, cx| {
        source.did_save(&source.text_snapshot(), cx);
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert!(
            !snapshot
                .highlights(0..snapshot.len_bytes().get())
                .is_empty()
        );
    });
}

#[gpui::test]
fn scope_crosses_excerpt_edges_inside_nested_definition(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "impl A {\n fn f() {\n  run();\n }\n}\n", cx);
    cx.run_until_parked();
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(source, 2..3, cx)], cx);
        let snapshot = buffer.snapshot(cx);
        let excerpt = snapshot.excerpts().next().unwrap();
        assert_eq!(snapshot.scope_across_line(&excerpt, 2), Some(1..4));
        assert_eq!(snapshot.scope_across_line(&excerpt, 3), Some(1..4));
        assert_eq!(snapshot.scope_across_line(&excerpt, 0), None);
    });
}
