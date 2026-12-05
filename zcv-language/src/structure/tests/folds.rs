//! 结构查询的跨语言行为测试。
//!
//! 测试通过公开的 `SyntaxSnapshot` 查询验证坐标、注入层、作用域和折叠边界，不依赖各模块的内部实现细节。

use zcv_text::{Affinity, ByteOffset, Edit, TransactionMetadata};

use crate::test_support::{parsed_syntax, rust_buffer};

fn resolve_folds(folds: Vec<crate::FoldRange>, snapshot: &zcv_text::Snapshot) -> Vec<ResolvedFold> {
    folds
        .into_iter()
        .map(|fold| ResolvedFold {
            range: fold
                .range
                .start
                .resolve_in(snapshot)
                .expect("折叠起点应可解析")
                .get()
                ..fold
                    .range
                    .end
                    .resolve_in(snapshot)
                    .expect("折叠终点应可解析")
                    .get(),
        })
        .collect()
}

/// 测试辅助：把折叠锚点按快照解析为字节范围，便于直接按文本切片断言。
struct ResolvedFold {
    range: std::ops::Range<usize>,
}

#[test]
fn baseline_languages_expose_brackets_indents_and_folds() {
    let cases = [
        ("main.c", "int main() {\n  return 0;\n}\n"),
        (
            "main.cpp",
            "class Greeter {\npublic:\n  void greet() {}\n};\n",
        ),
        (
            "Program.cs",
            "class Program {\n  static void Main() {}\n}\n",
        ),
        ("main.go", "package main\nfunc main() {\n  println(1)\n}\n"),
        (
            "app.rb",
            "class Greeter\n  def greet(name)\n    name\n  end\nend\n",
        ),
        (
            "index.php",
            "<?php\nfunction greet($name) {\n  return $name;\n}\n",
        ),
        (
            "main.swift",
            "struct Greeter {\n  func greet() {\n    print(1)\n  }\n}\n",
        ),
        (
            "Main.kt",
            "class Greeter {\n  fun greet() {\n    println(1)\n  }\n}\n",
        ),
        (
            "init.lua",
            "local function greet(name)\n  return name\nend\n",
        ),
        ("main.zig", "pub fn main() void {\n  const value = 1;\n}\n"),
        (
            "query.sql",
            "SELECT name\nFROM (\n  SELECT name FROM users\n) nested;\n",
        ),
    ];

    for (path, source) in cases {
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
fn existing_languages_with_new_fold_queries_produce_ranges() {
    let cases = [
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
    ];

    for (path, source) in cases {
        let (buffer, syntax) = parsed_syntax(path, source);
        let snapshot = buffer.snapshot();
        let folds = resolve_folds(
            syntax
                .snapshot()
                .fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
            &snapshot,
        );
        assert!(!folds.is_empty(), "{path} 应产生折叠范围");
    }
}

#[test]
fn markdown_section_folds_through_nested_fenced_code() {
    let source = "# 第一节\n\n正文。\n\n```rust\nlet value = 1;\n```\n\n标题后的正文。\n\n# 第二节\n\n不应属于第一节。\n";
    let (buffer, syntax) = parsed_syntax("README.md", source);
    let snapshot = buffer.snapshot();
    let folds = resolve_folds(
        syntax
            .snapshot()
            .fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
        &snapshot,
    );
    let first_section = folds
        .iter()
        .find(|fold| fold.range.start == source.find('\n').unwrap())
        .expect("第一节应产生折叠范围");

    assert!(source[first_section.range.clone()].contains("标题后的正文。"));
    assert!(!source[first_section.range.clone()].contains("# 第二节"));
}

#[test]
fn structural_fold_ignores_nested_multiline_delimiters() {
    let source = "def build(\n    first,\n    second,\n):\n    return first + second\n";
    let (buffer, syntax) = parsed_syntax("build.py", source);
    let snapshot = buffer.snapshot();
    let folds = resolve_folds(
        syntax
            .snapshot()
            .fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
        &snapshot,
    );

    assert!(
        folds
            .iter()
            .any(|fold| source[fold.range.clone()].contains("return first + second"))
    );
}

#[test]
fn macro_definition_declares_its_closing_boundary() {
    let source =
        "macro_rules! pair {\n    ($value:expr) => {\n        ($value, $value)\n    };\n}\n";
    let (buffer, syntax) = parsed_syntax("macros.rs", source);
    let snapshot = buffer.snapshot();
    let folds = resolve_folds(
        syntax
            .snapshot()
            .fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
        &snapshot,
    );
    let outer = folds
        .iter()
        .find(|fold| fold.range.start == source.find('\n').unwrap())
        .expect("宏定义应产生折叠范围");

    assert_eq!(outer.range.end, source.rfind('}').unwrap());
}

#[test]
fn rust_fold_ranges_cover_blocks_and_skip_single_lines() {
    let source = "struct Demo {\n    value: i32,\n}\n\nimpl Demo {\n    fn new() -> Self {\n        // 单行注释不产生折叠。\n        let value = 1;\n        // 连续注释折叠为一个组。\n        // 第二行注释。\n        Self { value }\n    }\n}\n\nfn main() {\n    let x = 1;\n}\n";
    let (buffer, syntax) = rust_buffer(source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let folds = resolve_folds(
        syntax.fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
        &snapshot,
    );
    let texts: Vec<&str> = folds
        .iter()
        .map(|fold| &source[fold.range.clone()])
        .collect();

    assert!(texts.contains(&"\n    value: i32,\n"));
    assert!(texts.contains(&"\n        // 单行注释不产生折叠。\n        let value = 1;\n        // 连续注释折叠为一个组。\n        // 第二行注释。\n        Self { value }\n    "));
    assert!(texts.contains(&"\n        // 第二行注释。"));
    let outer = folds
        .iter()
        .find(|fold| {
            &source[fold.range.clone()]
                == "\n    fn new() -> Self {\n        // 单行注释不产生折叠。\n        let value = 1;\n        // 连续注释折叠为一个组。\n        // 第二行注释。\n        Self { value }\n    }\n"
        })
        .unwrap();
    let inner = folds
        .iter()
        .find(|fold| {
            fold.range.start >= outer.range.start
                && fold.range.end <= outer.range.end
                && fold.range != outer.range
        })
        .expect("impl 块内应存在嵌套折叠范围");
    assert!(inner.range.start > outer.range.start && inner.range.end < outer.range.end);
}

#[test]
fn use_declarations_fold_independently_and_skip_single_lines() {
    let source = "use std::collections::BTreeMap;\nuse std::ops::{\n    Range,\n    Deref,\n};\nuse std::sync::Arc;\n\nuse zcv_text::{\n    Buffer,\n    Snapshot,\n};\n";
    let (buffer, syntax) = rust_buffer(source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let folds = resolve_folds(
        syntax.fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
        &snapshot,
    );
    let texts: Vec<&str> = folds
        .iter()
        .map(|fold| &source[fold.range.clone()])
        .collect();

    assert!(texts.contains(&"\n    Range,\n    Deref,\n"));
    assert!(texts.contains(&"\n    Buffer,\n    Snapshot,\n"));
    assert!(!texts.contains(&"use std::collections::BTreeMap;"));
}

#[test]
fn single_line_doc_comments_do_not_fold() {
    let source = "/// Editor 自身的领域事件。\n#[derive(Clone, Debug, PartialEq, Eq)]\npub enum EditorEvent {\n    /// 编辑器关联的文件路径发生变化。\n    PathChanged,\n}\n";
    let (buffer, syntax) = rust_buffer(source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let folds = resolve_folds(
        syntax.fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
        &snapshot,
    );
    let texts: Vec<&str> = folds
        .iter()
        .map(|fold| &source[fold.range.clone()])
        .collect();

    assert!(texts.contains(&"\n    /// 编辑器关联的文件路径发生变化。\n    PathChanged,\n"));
    assert!(!texts.iter().any(|text| text.starts_with("///")));
}

#[test]
fn multi_line_macro_invocation_folds_but_single_line_does_not() {
    let source = "fn main() {\n    let x = vec![\n        1,\n        2,\n    ];\n    println!(\"ok\");\n    actions!(\n        editor,\n        [\n            MoveLeft,\n            MoveRight,\n        ],\n    );\n    let y = format!(\"{}: {}\", 1, 2);\n}\n";
    let (buffer, syntax) = rust_buffer(source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let folds = resolve_folds(
        syntax.fold_ranges(0..snapshot.len_bytes().get(), &snapshot),
        &snapshot,
    );
    let texts: Vec<&str> = folds
        .iter()
        .map(|fold| &source[fold.range.clone()])
        .collect();

    assert!(texts.contains(&"\n        1,\n        2,\n    "));
    assert!(texts.contains(&"\n        editor,\n        [\n            MoveLeft,\n            MoveRight,\n        ],\n    "));
    assert!(!texts.contains(&"println!(\"ok\")"));
    assert!(!texts.contains(&"format!(\"{}: {}\", 1, 2)"));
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
        .find(|fold| fold.range.end.offset().get() == source.rfind('}').unwrap())
        .expect("main 函数体应产生终点在闭合括号前的折叠范围");

    assert_eq!(fold.range.start.affinity(), Affinity::After);
    assert_eq!(fold.range.end.affinity(), Affinity::Before);

    // 在折叠终点边界插入文本：inside 终点贴在插入内容之前，终点不上扩。
    let end_offset = fold.range.end.offset();
    buffer
        .edit(
            [Edit::insert(end_offset, "// 注释\n".to_string()).unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
    let new_snapshot = buffer.snapshot();
    assert_eq!(
        fold.range.end.resolve_in(&new_snapshot).unwrap(),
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
            assert_eq!(
                pairs
                    .iter()
                    .filter(|pair| pair.open.start == start)
                    .map(|pair| pair.close.start)
                    .collect::<Vec<_>>(),
                [close],
                "{group}"
            );
        }
    }

    let newline = source.find('\n').unwrap();
    let indent = syntax
        .suggested_newline_indent(ByteOffset::new(newline), &text)
        .unwrap();
    assert_eq!(indent.additional_levels, 1);

    let folds = resolve_folds(syntax.fold_ranges(0..source.len(), &text), &text);
    assert_eq!(folds.len(), 1);
    assert_eq!(folds[0].range.end, source.rfind('}').unwrap());
}
