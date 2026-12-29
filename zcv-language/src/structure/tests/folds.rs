use std::ops::Range;

use zcv_text::{Affinity, ByteOffset, Edit, Snapshot, TransactionMetadata};

use crate::test_support::{parsed_syntax, rust_buffer};

fn resolve_folds(folds: Vec<crate::FoldRange>, snapshot: &Snapshot) -> Vec<Range<usize>> {
    folds
        .into_iter()
        .map(|fold| {
            fold.range
                .start
                .resolve_in(snapshot)
                .expect("折叠起点应可解析")
                .get()
                ..fold
                    .range
                    .end
                    .resolve_in(snapshot)
                    .expect("折叠终点应可解析")
                    .get()
        })
        .collect()
}

fn fold_ranges_for(path: &str, source: &str) -> Vec<Range<usize>> {
    let (buffer, syntax) = parsed_syntax(path, source);
    let snapshot = buffer.snapshot();
    resolve_folds(
        syntax
            .snapshot()
            .fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
        &snapshot,
    )
}

#[test]
fn baseline_languages_expose_brackets_indents_and_folds() {
    for (path, source) in [
        ("main.c", "int main() {\n  return 0;\n}\n"),
        (
            "main.cpp",
            "class Greeter {\npublic:\n  void greet() {}\n};\n",
        ),
        ("main.go", "package main\nfunc main() {\n  println(1)\n}\n"),
        (
            "init.lua",
            "local function greet(name)\n  return name\nend\n",
        ),
        (
            "query.sql",
            "SELECT name\nFROM (\n  SELECT name FROM users\n) nested;\n",
        ),
    ] {
        let (buffer, syntax) = parsed_syntax(path, source);
        let snapshot = buffer.snapshot();
        let syntax = syntax.snapshot();
        let full = 0..snapshot.len_bytes().get();
        assert!(
            !syntax.bracket_pairs(full.clone(), &snapshot).is_empty(),
            "{path} 应产生括号配对"
        );
        assert!(
            !syntax.indent_ranges(full.clone(), &snapshot).is_empty(),
            "{path} 应产生缩进范围"
        );
        assert!(
            !resolve_folds(syntax.fold_ranges(full, &snapshot), &snapshot).is_empty(),
            "{path} 应产生折叠范围"
        );
    }
}

#[test]
fn languages_with_fold_queries_produce_ranges() {
    for (path, source) in [
        ("main.py", "def greet():\n    return 1\n"),
        ("main.js", "function greet() {\n  return 1;\n}\n"),
        ("Main.java", "class Main {\n  static void main() {}\n}\n"),
        ("script.sh", "function greet() {\n  echo hi\n}\n"),
        ("Cargo.toml", "[package]\nname = \"zcv\"\nversion = \"1\"\n"),
        ("data.json", "{\n  \"name\": \"zcv\"\n}\n"),
        ("data.yaml", "root:\n  child:\n    value: 1\n"),
        ("README.md", "# 标题\n\n第一段。\n\n第二段。\n"),
        ("index.html", "<main>\n  <p>text</p>\n</main>\n"),
        ("style.css", ".card {\n  color: red;\n}\n"),
    ] {
        assert!(
            !fold_ranges_for(path, source).is_empty(),
            "{path} 应产生折叠范围"
        );
    }
}

#[test]
fn language_specific_fold_boundaries() {
    // Markdown 节折叠穿越围栏代码块，并在下一节之前结束。
    let md = "# 第一节\n\n正文。\n\n```rust\nlet value = 1;\n```\n\n标题后的正文。\n\n# 第二节\n\n不应属于第一节。\n";
    let md_folds = fold_ranges_for("README.md", md);
    let first = md_folds
        .iter()
        .find(|r| r.start == md.find('\n').unwrap())
        .expect("第一节应可折叠");
    assert!(md[first.clone()].contains("标题后的正文。"));
    assert!(!md[first.clone()].contains("# 第二节"));

    // Python 多行参数列表不截断函数体折叠。
    let py = "def build(\n    first,\n    second,\n):\n    return first + second\n";
    assert!(
        fold_ranges_for("build.py", py)
            .iter()
            .any(|r| py[r.clone()].contains("return first + second"))
    );

    // Rust macro_rules! 声明外层闭合边界。
    let mac = "macro_rules! pair {\n    ($value:expr) => {\n        ($value, $value)\n    };\n}\n";
    let mac_folds = fold_ranges_for("macros.rs", mac);
    let outer = mac_folds
        .iter()
        .find(|r| r.start == mac.find('\n').unwrap())
        .expect("宏定义应可折叠");
    assert_eq!(outer.end, mac.rfind('}').unwrap());
}

#[test]
fn rust_fold_ranges_cover_multiline_constructs_and_skip_single_lines() {
    let blocks = "struct Demo {\n    value: i32,\n}\n\nimpl Demo {\n    fn new() -> Self {\n        // 单行注释不产生折叠。\n        let value = 1;\n        // 连续注释折叠为一个组。\n        // 第二行注释。\n        Self { value }\n    }\n}\n\nfn main() {\n    let x = 1;\n}\n";
    let folds = fold_ranges_for("main.rs", blocks);
    let texts: Vec<&str> = folds.iter().map(|r| &blocks[r.clone()]).collect();
    assert!(texts.contains(&"\n    value: i32,\n"));
    assert!(texts.contains(&"\n        // 单行注释不产生折叠。\n        let value = 1;\n        // 连续注释折叠为一个组。\n        // 第二行注释。\n        Self { value }\n    "));
    assert!(texts.contains(&"\n        // 第二行注释。"));
    let outer = folds
        .iter()
        .find(|r| &blocks[(*r).clone()] == "\n    fn new() -> Self {\n        // 单行注释不产生折叠。\n        let value = 1;\n        // 连续注释折叠为一个组。\n        // 第二行注释。\n        Self { value }\n    }\n")
        .unwrap();
    let inner = folds
        .iter()
        .find(|r| r.start >= outer.start && r.end <= outer.end && *r != outer)
        .expect("impl 块内应存在嵌套折叠范围");
    assert!(inner.start > outer.start && inner.end < outer.end);

    let imports = "use std::collections::BTreeMap;\nuse std::ops::{\n    Range,\n    Deref,\n};\nuse std::sync::Arc;\n\nuse zcv_text::{\n    Buffer,\n    Snapshot,\n};\n";
    let import_texts: Vec<&str> = fold_ranges_for("main.rs", imports)
        .iter()
        .map(|r| &imports[r.clone()])
        .collect();
    assert!(import_texts.contains(&"\n    Range,\n    Deref,\n"));
    assert!(import_texts.contains(&"\n    Buffer,\n    Snapshot,\n"));
    assert!(!import_texts.contains(&"use std::collections::BTreeMap;"));

    let docs = "/// Editor 自身的领域事件。\n#[derive(Clone, Debug, PartialEq, Eq)]\npub enum EditorEvent {\n    /// 编辑器关联的文件路径发生变化。\n    PathChanged,\n}\n";
    let doc_texts: Vec<&str> = fold_ranges_for("main.rs", docs)
        .iter()
        .map(|r| &docs[r.clone()])
        .collect();
    assert!(doc_texts.contains(&"\n    /// 编辑器关联的文件路径发生变化。\n    PathChanged,\n"));
    assert!(!doc_texts.iter().any(|t| t.starts_with("///")));

    let macros = "fn main() {\n    let x = vec![\n        1,\n        2,\n    ];\n    println!(\"ok\");\n    actions!(\n        editor,\n        [\n            MoveLeft,\n            MoveRight,\n        ],\n    );\n    let y = format!(\"{}: {}\", 1, 2);\n}\n";
    let macro_texts: Vec<&str> = fold_ranges_for("main.rs", macros)
        .iter()
        .map(|r| &macros[r.clone()])
        .collect();
    assert!(macro_texts.contains(&"\n        1,\n        2,\n    "));
    assert!(macro_texts.contains(&"\n        editor,\n        [\n            MoveLeft,\n            MoveRight,\n        ],\n    "));
    assert!(!macro_texts.contains(&"println!(\"ok\")"));
    assert!(!macro_texts.contains(&"format!(\"{}: {}\", 1, 2)"));
}

#[test]
fn fold_end_uses_inside_affinity_and_does_not_expand_on_boundary_insert() {
    let source = "fn main() {\n    let value = 1;\n}\n";
    let (mut buffer, syntax) = rust_buffer(source);
    let snapshot = buffer.snapshot();
    let folds = syntax
        .snapshot()
        .fold_ranges(0..snapshot.len_bytes().get(), &snapshot);
    let fold = folds
        .iter()
        .find(|f| f.range.end.offset().get() == source.rfind('}').unwrap())
        .expect("main 函数体应产生终点在闭合括号前的折叠范围");

    assert_eq!(fold.range.start.affinity(), Affinity::After);
    assert_eq!(fold.range.end.affinity(), Affinity::Before);

    let end_offset = fold.range.end.offset();
    buffer
        .edit(
            [Edit::insert(end_offset, "// 注释\n".to_string()).unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
    assert_eq!(
        fold.range.end.resolve_in(&buffer.snapshot()).unwrap(),
        end_offset,
        "折叠终点在边界插入后不得后移"
    );
}

#[test]
fn bibtex_pairs_nested_fields_at_the_cursor_and_folds_entries() {
    let source = "@article{key,\n  title = {甲 {乙 {丙} {丁}} 戊},\n  note = \"{己}\"\n}\n";
    let (buffer, syntax) = parsed_syntax("references.bib", source);
    let text = buffer.snapshot();
    let syntax = syntax.snapshot();

    for group in [
        "{甲 {乙 {丙} {丁}} 戊}",
        "{乙 {丙} {丁}}",
        "{丙}",
        "{丁}",
        "{己}",
        "\"{己}\"",
    ] {
        let start = source.find(group).unwrap();
        let close = start + group.len() - 1;
        for offset in [start, close] {
            let pairs = syntax.bracket_pairs(offset..offset + 1, &text);
            let closes: Vec<_> = pairs
                .iter()
                .filter(|p| p.open.start == start)
                .map(|p| p.close.start)
                .collect();
            assert_eq!(closes, [close], "{group}");
        }
    }

    let newline = source.find('\n').unwrap();
    assert_eq!(
        syntax
            .suggested_newline_indent(ByteOffset::new(newline), &text)
            .unwrap()
            .additional_levels,
        1
    );

    let folds = resolve_folds(syntax.fold_ranges(0..source.len(), &text), &text);
    assert_eq!(folds.len(), 1);
    assert_eq!(folds[0].end, source.rfind('}').unwrap());
}
