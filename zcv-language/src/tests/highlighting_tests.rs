use std::collections::BTreeSet;

use crate::{
    highlight_cache::HighlightCache,
    test_support::{parsed_syntax, rust_buffer},
};

fn capture_names_for(path: &str, source: &str) -> BTreeSet<String> {
    let (buffer, syntax) = parsed_syntax(path, source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let names = syntax.capture_names();
    let spans = syntax.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    for pair in spans.windows(2) {
        assert!(
            pair[0].range.end <= pair[1].range.start,
            "{path} 的相邻高亮 span 不应重叠"
        );
    }
    spans
        .iter()
        .map(|span| names[span.capture as usize].to_string())
        .collect()
}

#[test]
fn latex_highlights_counter_and_length_arguments() {
    let source = r"\ctexset{section={number=\chinese{section},indent=0pt}}
\arabic{subsection}
\setcounter{secnumdepth}{3}
\setlength{\parindent}{2em}
正文中的 2em 与 a=b
\other{indent=0pt}
";
    let (buffer, syntax) = parsed_syntax("report.tex", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let names = syntax.capture_names();
    let spans = syntax.highlights(0..source.len(), &snapshot, &HighlightCache::new());
    let arguments: Vec<_> = spans
        .iter()
        .filter_map(|span| {
            let capture = names[span.capture as usize].as_ref();
            matches!(capture, "variable.parameter" | "number" | "property")
                .then(|| (capture, &source[span.range.clone()]))
        })
        .collect();

    assert_eq!(
        arguments,
        [
            ("property", "section"),
            ("property", "number"),
            ("variable.parameter", "section"),
            ("property", "indent"),
            ("number", "0pt"),
            ("variable.parameter", "subsection"),
            ("variable.parameter", "secnumdepth"),
            ("number", "3"),
            ("variable.parameter", r"\parindent"),
            ("number", "2em"),
        ]
    );
}

#[test]
fn latex_highlights_common_reference_and_declaration_arguments() {
    let source = r"\documentclass{ctexart}
\usepackage[margin=2cm]{geometry,hyperref}
\title{开题报告}
\newcommand{\mycmd}[1]{#1}
\newenvironment{sample}{}{}
\begin{document}
正文 \label{sec:main} \cref{sec:main,sec:other}。
\citep[见][第 2 页]{salvador2025led,stepniak2022volterra}。
\href{https://example.org}{链接}
\input{sections/intro}
\addbibresource{references.bib}
\begin{verbatim}
literal()
\end{verbatim}
\end{document}
";
    let (buffer, syntax) = parsed_syntax("report.tex", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let names = syntax.capture_names();
    let spans = syntax.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    let captures: Vec<_> = spans
        .iter()
        .map(|span| {
            (
                names[span.capture as usize].as_ref(),
                &source[span.range.clone()],
            )
        })
        .collect();

    let references: Vec<_> = captures
        .iter()
        .filter_map(|&(capture, text)| (capture == "text.reference").then_some(text))
        .collect();
    assert_eq!(
        references,
        [
            "sec:main",
            "sec:other",
            "salvador2025led",
            "stepniak2022volterra"
        ]
    );
    for expected in [
        ("function", r"\citep"),
        ("label", "sec:main"),
        ("text.title", "{开题报告}"),
        ("string", "ctexart"),
        ("string", "geometry"),
        ("string", "hyperref"),
        ("string", "sections/intro"),
        ("string", "references.bib"),
        ("property", "margin"),
        ("text.uri", "https://example.org"),
        ("markup.link.text", "{链接}"),
        ("function.definition", r"\mycmd"),
        ("type", "sample"),
    ] {
        assert!(captures.contains(&expected), "缺少高亮 {expected:?}");
    }
    assert!(
        captures
            .iter()
            .any(|&(capture, text)| { capture == "text.literal" && text.trim() == "literal()" })
    );
    let body = source.find("正文").unwrap();
    assert!(spans.iter().all(|span| !span.range.contains(&body)));
}

#[test]
fn latex_title_highlights_stop_at_the_title_argument() {
    let source = r"\section{选题依据}

\subsection{研究背景、目的和意义}

可见光通信（VLC）通过调制 LED 发射光强传递信息\citep{komine2004vlc}。
";
    let (buffer, syntax) = parsed_syntax("report.tex", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let names = syntax.capture_names();
    let spans = syntax.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    let headings: Vec<_> = spans
        .iter()
        .filter(|span| names[span.capture as usize].as_ref() == "text.title")
        .map(|span| &source[span.range.clone()])
        .collect();

    assert_eq!(headings, ["{选题依据}", "{研究背景、目的和意义}"]);
}

#[test]
fn jsonc_reference_parses_comments_before_and_inside_root() {
    let source = "// 配置参考\n{\n  // 用户可覆盖\n  \"theme\": \"system\"\n}\n";
    let (buffer, syntax) = parsed_syntax("settings.reference.jsonc", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    assert!(!syntax.root_tree().unwrap().root_node().has_error());
    let names = syntax.capture_names();
    assert!(
        syntax
            .highlights(
                0..snapshot.len_bytes().get(),
                &snapshot,
                &HighlightCache::new()
            )
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "comment")
    );
}

#[test]
fn double_capture_on_same_node_resolves_to_the_inner_span() {
    // 同一节点命中多个 pattern（function_item 与 identifier 都覆盖函数名）：
    // 归并扫描必须稳定产出内层 capture，且相邻 spans 不重叠。
    let source = "fn main() {}\n";
    let (buffer, syntax) = rust_buffer(source);
    let snapshot = buffer.snapshot();
    let syntax_snapshot = syntax.snapshot();
    let names = syntax_snapshot.capture_names();
    let spans = syntax_snapshot.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );

    let main = source.find("main").unwrap();
    let covering = spans
        .iter()
        .filter(|span| span.range.start <= main && main < span.range.end)
        .collect::<Vec<_>>();
    assert_eq!(covering.len(), 1, "函数名区间只应被一个 span 覆盖");
    assert_eq!(
        names[covering[0].capture as usize].as_ref(),
        "function.definition",
        "同节点双捕获应解析为函数名 capture"
    );
    // 相邻 spans 无重叠（含同偏移 End/Start 邻接）。
    for pair in spans.windows(2) {
        assert!(
            pair[0].range.end <= pair[1].range.start,
            "相邻高亮 spans 不应重叠"
        );
    }
}

#[test]
fn highlights_rust_captures_in_unicode_text() {
    let (buffer, syntax) = rust_buffer("fn 问候() { let 文本 = \"你好\"; }\n");
    let snapshot = buffer.snapshot();
    let syntax_snapshot = syntax.snapshot();
    let names = syntax_snapshot.capture_names();
    let spans = syntax_snapshot.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );

    assert!(
        spans
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "keyword")
    );
    assert!(
        spans
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "function.definition")
    );
    assert!(
        spans
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "string")
    );
    assert!(
        spans
            .iter()
            .all(|span| span.range.end <= snapshot.len_bytes().get())
    );
}

#[test]
fn markdown_heading_at_fixed_byte_boundary_keeps_utf8_highlights() {
    let source = format!("{}\n## 测试\n", "x".repeat(4091));
    let heading = source.find("测试").unwrap();
    assert_eq!(heading, 4095);
    let (buffer, syntax) = parsed_syntax("README.md", &source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let cache = HighlightCache::new();
    let item = syntax
        .outline(0..snapshot.len_bytes().get(), &snapshot, &cache)
        .into_iter()
        .find(|item| item.name == "测试")
        .expect("跨字节边界的标题应进入大纲");

    for _ in 0..2 {
        let spans = syntax.highlights(heading..heading + "测试".len(), &snapshot, &cache);
        assert!(!spans.is_empty());
        for span in spans {
            assert!(source.is_char_boundary(span.range.start), "{span:?}");
            assert!(source.is_char_boundary(span.range.end), "{span:?}");
        }
        for (range, _) in &item.highlight_ranges {
            assert!(item.text.is_char_boundary(range.start), "{range:?}");
            assert!(item.text.is_char_boundary(range.end), "{range:?}");
        }
    }
}

#[test]
fn highlights_span_adjacent_row_chunks() {
    let source = format!("{}## 甲\n## 乙\n", "x\n".repeat(49));
    let first = source.find('甲').unwrap();
    let second = source.find('乙').unwrap();
    let (buffer, syntax) = parsed_syntax("README.md", &source);
    let snapshot = buffer.snapshot();
    let spans = syntax.snapshot().highlights(
        first..second + '乙'.len_utf8(),
        &snapshot,
        &HighlightCache::new(),
    );

    for name in [first, second] {
        assert!(
            spans
                .iter()
                .any(|span| span.range.start <= name && name < span.range.end),
            "跨行块查询应保留两侧标题的高亮"
        );
    }
    for span in spans {
        assert!(source.is_char_boundary(span.range.start));
        assert!(source.is_char_boundary(span.range.end));
    }
}

#[test]
fn long_row_chunk_highlights_requested_rust_symbol() {
    let source = format!("// {}\nfn 测试() {{}}\n", "x".repeat(70 * 1024));
    let name = source.find("测试").unwrap();
    let (buffer, syntax) = rust_buffer(&source);
    let snapshot = buffer.snapshot();
    let spans =
        syntax
            .snapshot()
            .highlights(name..name + "测试".len(), &snapshot, &HighlightCache::new());

    assert!(spans.iter().any(|span| span.range.start == name));
    assert!(spans.iter().all(|span| {
        source.is_char_boundary(span.range.start) && source.is_char_boundary(span.range.end)
    }));
}

#[test]
fn project_queries_highlight_representative_language_constructs() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "main.rs",
            "fn main() { let enabled = true; let count = 3; }\n",
            &["keyword", "function.definition", "boolean", "number"],
        ),
        (
            "main.py",
            "@decorator\ndef greet(name: str) -> str:\n    return f\"Hi {name}\"\n",
            &[
                "keyword",
                "function.decorator",
                "function.definition",
                "type.builtin",
                "string",
            ],
        ),
        (
            "main.js",
            "const count = 3;\nconsole.log(count);\n",
            &["keyword.declaration", "number", "function.method"],
        ),
        (
            "view.jsx",
            "const view = <Button disabled={true}>Hi</Button>;\n",
            &["tag.component.jsx", "attribute.jsx", "boolean", "text.jsx"],
        ),
        (
            "main.ts",
            "interface User { name: string }\nconst user: User = { name: \"A\" };\n",
            &["type", "type.builtin", "property"],
        ),
        (
            "view.tsx",
            "const view = <Button disabled={true}>Hi</Button>;\n",
            &["tag.component.jsx", "attribute.jsx", "boolean"],
        ),
        (
            "main.c",
            "int main(void) { const int count = 3; return count; }\n",
            &["type", "function", "keyword", "number"],
        ),
        (
            "main.cpp",
            "class Greeter { public: const char *greet() { return \"hi\"; } };\n",
            &["keyword", "type", "function.definition", "string"],
        ),
        (
            "Program.cs",
            "public class Program { static int Main() { return 0; } }\n",
            &["keyword", "type", "function", "number"],
        ),
        (
            "main.go",
            "package main\nfunc greet(name string) string { return \"Hi \" + name }\n",
            &["keyword", "function", "type", "string"],
        ),
        (
            "app.rb",
            "class Greeter\n  def greet(name)\n    \"Hi #{name}\"\n  end\nend\n",
            &["keyword", "function.method", "variable.parameter", "string"],
        ),
        (
            "index.php",
            "<?php function greet(string $name): string { return \"Hi $name\"; }\n",
            &["keyword", "function", "type.builtin", "string"],
        ),
        (
            "main.swift",
            "struct Greeter { func greet(name: String) -> String { return \"Hi\" } }\n",
            &["keyword.type", "keyword.function", "type", "string"],
        ),
        (
            "Main.kt",
            "class Greeter { fun greet(name: String): String { return \"Hi $name\" } }\n",
            &["keyword", "function.definition", "type", "string"],
        ),
        (
            "init.lua",
            "local function greet(name) return \"Hi \" .. name end\n",
            &["keyword", "function", "parameter", "string"],
        ),
        (
            "main.zig",
            "const std = @import(\"std\"); pub fn main() void { std.debug.print(\"hi\", .{}); }\n",
            &["keyword", "function", "type.builtin", "string"],
        ),
        (
            "query.sql",
            "SELECT name FROM users WHERE active = TRUE AND count > 3;\n",
            &["keyword", "field", "boolean", "number"],
        ),
        (
            "data.json",
            "{\"enabled\": true, \"count\": 3}\n",
            &["property.json_key", "boolean", "number"],
        ),
        (
            "data.yaml",
            "enabled: true\ncount: 3\n",
            &["property", "boolean", "number"],
        ),
        (
            "Main.java",
            "@Deprecated public class Main { static final int MAX = 3; String greet(String name) { return \"Hi \" + name; } }\n",
            &[
                "attribute",
                "type",
                "type.builtin",
                "function.method",
                "number",
            ],
        ),
        (
            "script.sh",
            "#!/usr/bin/env bash\nfunction greet() { local name=\"$1\"; echo \"Hi $name\"; }\n",
            &["keyword.directive", "keyword", "function", "variable"],
        ),
        (
            "script.ps1",
            "# 查询进程\nfunction Get-BusyProcess { Get-Process | Where-Object { $_.CPU -gt 10 } }\n",
            &["comment", "keyword", "function", "variable", "number"],
        ),
        (
            "build.cmd",
            "@echo off\nREM 创建目录\nset \"OUT=dist\"\nif not exist \"%OUT%\" (\n  mkdir \"%OUT%\"\n)\n",
            &["comment", "keyword", "function", "variable", "string"],
        ),
        (
            "Cargo.toml",
            "[package]\nname = \"zcv\"\nenabled = true\ncount = 3\npublished = 2026-08-31\n",
            &[
                "type",
                "property",
                "string",
                "boolean",
                "number",
                "string.special",
            ],
        ),
        (
            "README.md",
            "# 标题\n\n**加粗** 和 *强调*，另见 [链接](https://example.com)。\n",
            &["text.title", "text.strong", "text.emphasis", "text.uri"],
        ),
        (
            "index.html",
            "<!doctype html><main class=\"card\">Hello &amp;</main>\n",
            &[
                "tag.doctype",
                "tag",
                "attribute",
                "string",
                "string.special",
            ],
        ),
        (
            "main.css",
            ".card:hover { color: #fff; margin: 1rem; --gap: 2px; }\n",
            &[
                "selector.class",
                "selector.pseudo",
                "property",
                "string.special",
                "number",
                "type.unit",
                "variable",
            ],
        ),
    ];

    for (path, source, expected) in cases {
        let captures = capture_names_for(path, source);
        for expected in *expected {
            assert!(
                captures.contains(*expected),
                "{path} 应产生 `{expected}`，实际为 {captures:?}"
            );
        }
        assert!(
            captures.iter().all(|name| !name.starts_with('_')),
            "{path} 不应把查询辅助 capture 暴露给渲染层"
        );
    }
}

#[test]
fn powershell_array_assignment_keeps_nested_literal_captures() {
    let captures = capture_names_for("script.ps1", "$values = @(1, \"a\")\n");
    for expected in ["array", "number", "string"] {
        assert!(
            captures.contains(expected),
            "PowerShell 数组赋值应产生 `{expected}`，实际为 {captures:?}"
        );
    }
}

#[test]
fn markdown_inline_layer_overrides_block_highlights() {
    let (buffer, syntax) = parsed_syntax("README.md", "普通 *强调* 和 **加粗**\n");
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    assert!(
        syntax
            .layers_for_range(&snapshot, &(0..snapshot.len_bytes().get()))
            .any(|layer| layer.language.name() == "Markdown Inline")
    );
    let names = syntax.capture_names();
    let spans = syntax.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    assert!(
        spans
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "text.emphasis")
    );
    assert!(
        spans
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "text.strong")
    );
}

#[test]
fn html_injects_css_and_javascript_layers() {
    let source = "<style>.item { color: red; }</style><script>let value = 1;</script>";
    let (buffer, syntax) = parsed_syntax("index.html", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    assert!(
        syntax
            .layers_for_range(&snapshot, &(0..snapshot.len_bytes().get()))
            .any(|layer| layer.language.name() == "CSS")
    );
    assert!(
        syntax
            .layers_for_range(&snapshot, &(0..snapshot.len_bytes().get()))
            .any(|layer| layer.language.name() == "JavaScript")
    );
    let names = syntax.capture_names();
    let spans = syntax.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    assert!(
        spans
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "property")
    );
    assert!(
        spans
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "keyword.declaration")
    );
}

#[test]
fn html_custom_components_have_component_highlights() {
    let (buffer, syntax) = parsed_syntax(
        "index.html",
        "<main><UserCard data-id=\"1\">你好</UserCard></main>\n",
    );
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let names = syntax.capture_names();
    let spans = syntax.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );

    let component_start = "<main><".len();
    assert!(
        spans.iter().any(|span| {
            names[span.capture as usize].as_ref() == "tag.component"
                && span.range.start <= component_start
                && component_start < span.range.end
        }),
        "大写开头的 HTML 标签应识别为组件"
    );
}

#[test]
fn baseline_languages_inject_registered_nested_languages() {
    for (path, source, expected) in [
        ("main.c", "#define VALUE (1 + 2)\n", "C"),
        (
            "main.cpp",
            "const char *query = R\"sql(SELECT name FROM users)sql\";\n",
            "SQL",
        ),
        (
            "index.php",
            "<?php\n$query = <<<SQL\nSELECT name FROM users;\nSQL;\n",
            "SQL",
        ),
        (
            "init.lua",
            "ffi.cdef[[int add(int left, int right);]]\n",
            "C",
        ),
    ] {
        let (buffer, syntax) = parsed_syntax(path, source);
        let snapshot = buffer.snapshot();
        assert!(
            syntax
                .snapshot()
                .layers_for_range(&snapshot, &(0..snapshot.len_bytes().get()))
                .any(|layer| layer.language.name() == expected),
            "{path} 应注入 {expected}"
        );
    }
}

#[test]
fn javascript_tagged_template_injects_css_highlights() {
    let source = "const styles = css`.item { color: red; }`;\n";
    let (buffer, syntax) = parsed_syntax("styles.js", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    assert!(
        syntax
            .layers_for_range(&snapshot, &(0..snapshot.len_bytes().get()))
            .any(|layer| layer.language.name() == "CSS")
    );
    let names = syntax.capture_names();
    let spans = syntax.highlights(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    assert!(
        spans
            .iter()
            .any(|span| names[span.capture as usize].as_ref() == "property")
    );
}

#[test]
fn bibtex_highlights_fields_and_recovers_from_an_incomplete_entry() {
    let fixture = include_str!("../../tests/fixtures/references.bib");
    for source in [fixture, fixture.trim_end_matches(['\n', ')'])] {
        let (buffer, syntax) = parsed_syntax("references.bib", source);
        let text = buffer.snapshot();
        let syntax = syntax.snapshot();
        let names = syntax.capture_names();
        let spans = syntax.highlights(0..source.len(), &text, &HighlightCache::new());
        for (fragment, capture) in [
            ("@article", "keyword"),
            ("zhang2026", "label"),
            ("journal", "property"),
            ("venue", "constant"),
            ("#", "operator"),
            ("增刊", "string"),
            ("Tree-sitter", "string"),
            ("2026,\n  doi", "number"),
            ("@book", "keyword"),
            ("li2025", "label"),
            ("示例出版社", "string"),
        ] {
            let offset = source.find(fragment).unwrap();
            assert!(
                spans.iter().any(|span| {
                    span.range.contains(&offset) && names[span.capture as usize].as_ref() == capture
                }),
                "{fragment} 应使用 {capture} 高亮"
            );
        }
        if source == fixture {
            assert!(!syntax.root_tree().unwrap().root_node().has_error());
        }
    }
}
