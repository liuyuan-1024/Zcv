use std::ops::Range;

use gpui::{AppContext as _, TestAppContext};

use zcv_text::{ByteOffset, Edit, Line, TransactionMetadata};

use super::{super::*, support::*};

trait SnapshotExpandSelection {
    fn expand_selection_range(&self, range: Range<usize>) -> Option<Range<usize>>;
}

fn project_range(
    range: Range<usize>,
    source_range: zcv_text::TextRange,
    output_range: MultiBufferRange,
) -> Option<Range<usize>> {
    let source_start = source_range.start().get();
    (source_start <= range.start && range.end <= source_range.end().get()).then(|| {
        let output_start = output_range.start().get();
        (output_start + range.start - source_start)..(output_start + range.end - source_start)
    })
}

impl SnapshotExpandSelection for MultiBufferSnapshot {
    fn expand_selection_range(&self, range: Range<usize>) -> Option<Range<usize>> {
        let (mapping, source, source_range) = self.source_range(range.clone())?;
        let ancestor = source
            .syntax
            .expand_selection_range(source_range, &source.text)?;
        project_range(ancestor, mapping.source_range.range(), mapping.output_range)
    }
}

#[gpui::test]
fn breadcrumb_symbols_use_the_cursor_excerpt_and_project_navigation_targets(
    cx: &mut TestAppContext,
) {
    init_settings(cx);
    let first = singleton("src/first.rs", "fn 第一() { let x = 1; }\n", cx);
    let second = singleton(
        "src/second.rs",
        "// 前置\nfn 第二() { let y = 2; }\n// 后置\n",
        cx,
    );
    let combined = composite_lines(&[(first, 0..1), (second, 1..2)], cx);
    cx.run_until_parked();
    let snapshot = snapshot_of(&combined, cx);
    let output = String::from_utf8(snapshot.text_bytes()).unwrap();
    for (body, name) in [("let x", "第一"), ("let y", "第二")] {
        let cursor = snapshot.anchor_at(output.find(body).unwrap(), Affinity::After);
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
}

#[gpui::test]
fn input_scope_maps_each_excerpt_and_rejects_read_only_region(cx: &mut TestAppContext) {
    init_settings(cx);
    let rust = singleton("a.rs", "let a = 1;\n", cx);
    let script = singleton("b.js", "const b = 2;\n", cx);
    let combined = composite_lines(&[(rust, 0..1), (script.clone(), 0..1)], cx);
    cx.run_until_parked();

    let snapshot = snapshot_of(&combined, cx);
    let output = String::from_utf8(snapshot.text_bytes()).unwrap();
    let first_start = MultiBufferOffset::new(output.find("let").unwrap());
    let second_start = MultiBufferOffset::new(output.find("const").unwrap());
    assert_eq!(
        snapshot
            .input_scope_at(first_start)
            .unwrap()
            .language_name(),
        "Rust"
    );
    assert_eq!(
        snapshot
            .input_scope_at(second_start)
            .unwrap()
            .language_name(),
        "JavaScript"
    );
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
    let snapshot = snapshot_of(&combined, cx);
    assert!(snapshot.input_scope_at(first_start).is_some());
    assert!(snapshot.input_scope_at(second_start).is_none());
    assert!(
        snapshot
            .input_scope_at_range_start(
                MultiBufferRange::new(second_start, second_start + 5).unwrap()
            )
            .is_none()
    );
}

#[gpui::test]
fn indent_guides_and_enclosing_indent(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 嵌套缩进、空行与外层缩进块（enclosing_indent）。
    let source = singleton(
        "src/indent.rs",
        "root\n    outer\n\n        inner\n    outer\nend",
        cx,
    );
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = snapshot_of(&buffer, cx);
    let mut guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(6), false);
    guides.sort_by_key(|g| (g.depth, g.start_row));
    assert_eq!(
        guides
            .iter()
            .map(|g| (g.start_row.get(), g.end_row.get(), g.depth))
            .collect::<Vec<_>>(),
        vec![(1, 4, 0), (2, 3, 1)]
    );
    assert!(guides.iter().all(|g| g.tab_size == 4));

    let active_depths = |row: usize| {
        let (range, indent) = snapshot.enclosing_indent(Line::new(row)).unwrap();
        guides
            .iter()
            .filter(|g| {
                g.indent_level() == indent.len(g.tab_size)
                    && range.start <= g.end_row
                    && g.start_row <= range.end
            })
            .map(|g| g.depth)
            .collect::<Vec<_>>()
    };
    assert_eq!(active_depths(0), vec![0]);
    assert_eq!(active_depths(1), vec![0]);
    assert_eq!(active_depths(2), vec![1]);
    assert_eq!(active_depths(3), vec![1]);
    assert_eq!(active_depths(4), vec![0]);
    assert!(snapshot.enclosing_indent(Line::new(5)).is_none());

    // 2. JavaScript 语言默认 tab_size = 2。
    let js = singleton(
        "src/a.js",
        "function f() {\n  if (x) {\n    return;\n  }\n}\n",
        cx,
    );
    let js_buf = cx.new(|cx| MultiBuffer::singleton(js, cx));
    let snapshot = snapshot_of(&js_buf, cx);
    assert_eq!(snapshot.language_settings().tab.tab_size(), 2);
    let mut guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(5), false);
    guides.sort_by_key(|g| (g.depth, g.start_row));
    assert!(guides.iter().all(|g| g.tab_size == 2));
    assert_eq!(
        guides.iter().map(|g| g.depth).collect::<Vec<_>>(),
        vec![0, 1]
    );

    // 3. Tab 按 tab_size 等价空格数处理。
    let tabs = singleton("src/tabs.rs", "root\n\twith_tab\n    with_spaces\nend", cx);
    let tab_buf = cx.new(|cx| MultiBuffer::singleton(tabs, cx));
    let guides = snapshot_of(&tab_buf, cx).indent_guides_in_range(Line::ZERO..Line::new(4), false);
    assert_eq!(guides.len(), 1);
    assert_eq!((guides[0].tab_size, guides[0].depth), (4, 0));
    assert_eq!(
        (guides[0].start_row, guides[0].end_row),
        (Line::new(1), Line::new(2))
    );

    // 4. 跨 excerpt 回退缩进时正确终止前一片段参考线。
    let first = singleton("src/a.rs", "root\n    a\n", cx);
    let second = singleton("src/b.rs", "root\n    b\n", cx);
    let combined = composite_lines(&[(first, 0..2), (second, 0..2)], cx);
    let snapshot = snapshot_of(&combined, cx);
    let guides =
        snapshot.indent_guides_in_range(Line::ZERO..Line::new(snapshot.line_count()), false);
    assert_eq!(guides.len(), 2);
    assert_ne!(guides[0].buffer_id, guides[1].buffer_id);
    assert!(guides[0].end_row < guides[1].start_row);
}

#[gpui::test]
fn outline_and_syntax_nodes_project_into_excerpts(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 单片段大纲与语法选区扩展投影到 excerpt 组合坐标。
    let source = singleton("src/main.rs", "// 前置\nfn 数据() {}\n// 后置\n", cx);
    cx.run_until_parked();
    let source_name_start = "// 前置\nfn ".len();
    let (fn_range, outline_name_start) = source.read_with(cx, |source, _| {
        let s = source.snapshot();
        let item = s
            .syntax
            .outline(0..s.text.len_bytes().get(), &s.text, &s.highlight_cache)
            .into_iter()
            .find(|item| item.name == "数据")
            .expect("Rust 函数应出现在源大纲中");
        let node_range = s
            .syntax
            .node_ancestors(source_name_start..source_name_start, &s.text)
            .into_iter()
            .find(|node| node.kind == "function_item")
            .expect("Rust 函数应出现在语法祖先链")
            .range;
        assert_eq!(
            item.range.start.offset().get()..item.range.end.offset().get(),
            node_range
        );
        (node_range, item.name_range.start.offset().get())
    });
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        b.set_excerpts(vec![byte_excerpt(source, fn_range.clone())], cx);
    });
    let snapshot = snapshot_of(&combined, cx);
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
        outline_name_start - fn_range.start
    );
    let name_start = source_name_start - fn_range.start;
    assert_eq!(
        snapshot.expand_selection_range(name_start..name_start),
        Some(name_start..name_start + "数据".len())
    );

    // 2. 多文件大纲条目携带各自的 display_path。
    let first = singleton("src/a.rs", "fn 甲() {}\n", cx);
    let second = singleton("src/b.rs", "fn 乙() {}\n", cx);
    cx.run_until_parked();
    let first_len = first.read_with(cx, |s, _| s.text_snapshot().len_bytes().get());
    let second_len = second.read_with(cx, |s, _| s.text_snapshot().len_bytes().get());
    let multi = cx.new(MultiBuffer::empty);
    multi.update(cx, |b, cx| {
        b.set_excerpts(
            vec![
                byte_excerpt(first, 0..first_len),
                byte_excerpt(second, 0..second_len),
            ],
            cx,
        );
    });
    let entries = snapshot_of(&multi, cx).outline_entries();
    let mut paths: Vec<String> = entries
        .iter()
        .map(|e| e.display_path.display().to_string())
        .collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths, vec!["src/a.rs", "src/b.rs"]);
    let path_of = |name: &str| {
        entries
            .iter()
            .find(|e| e.item.name == name)
            .map(|e| e.display_path.display().to_string())
    };
    assert_eq!(path_of("甲").as_deref(), Some("src/a.rs"));
    assert_eq!(path_of("乙").as_deref(), Some("src/b.rs"));
}

#[gpui::test]
fn source_reparse_and_scope_across_excerpt_edges(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 语法解析完成不应重载组合投影文本版本。
    let source = singleton("src/main.rs", "fn main() {\n    println!(\"ok\");\n}\n", cx);
    let len = source.read_with(cx, |s, _| s.text_snapshot().len_bytes().get());
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        b.set_excerpts(vec![byte_excerpt(source, 0..len)], cx);
    });
    let before = snapshot_of(&combined, cx).version();
    cx.run_until_parked();
    assert_eq!(snapshot_of(&combined, cx).version(), before);

    // 2. 嵌套定义内跨 excerpt 边缘的 scope 查询。
    let nested = singleton("src/main.rs", "impl A {\n fn f() {\n  run();\n }\n}\n", cx);
    cx.run_until_parked();
    let combined = composite_lines(&[(nested, 2..3)], cx);
    let snapshot = snapshot_of(&combined, cx);
    let excerpt = snapshot.excerpts().next().unwrap();
    assert_eq!(snapshot.scope_across_line(&excerpt, 2), Some(1..4));
    assert_eq!(snapshot.scope_across_line(&excerpt, 3), Some(1..4));
    assert_eq!(snapshot.scope_across_line(&excerpt, 0), None);
}

#[gpui::test]
fn undo_and_save_keep_rust_highlighting_in_diff_projection(cx: &mut TestAppContext) {
    init_settings(cx);
    for do_undo in [true, false] {
        let source = singleton(
            "src/window_controls.rs",
            "fn main() { let value = 1; }\n",
            cx,
        );
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |buffer, cx| {
            buffer.inject_diffs(
                Some(vec![test_diff(
                    source.clone(),
                    "src/window_controls.rs",
                    "fn main() { let value = 0; }\n",
                )]),
                cx,
            );
        });
        cx.run_until_parked();
        combined.update(cx, |buffer, cx| {
            if do_undo {
                buffer.start_transaction(cx).unwrap();
            }
            buffer
                .edit(
                    vec![Edit::insert(ByteOffset::new(3), "async ").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
            if do_undo {
                buffer.end_transaction(cx);
                buffer.undo(cx).unwrap();
            }
        });
        if !do_undo {
            source.update(cx, |s, cx| s.did_save(&s.text_snapshot(), cx));
        }
        cx.run_until_parked();
        let snapshot = snapshot_of(&combined, cx);
        assert!(
            !snapshot
                .highlights(0..snapshot.len_bytes().get())
                .is_empty(),
            "do_undo={do_undo} 后 diff 投影仍应保留 Rust 高亮"
        );
    }
}
