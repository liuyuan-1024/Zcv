use std::collections::BTreeSet;

use crate::{
    HighlightSpan, SyntaxSnapshot,
    highlight_cache::HighlightCache,
    test_support::{parsed_syntax, rust_buffer},
};
use zcv_text::Snapshot;

fn highlights_for(path: &str, source: &str) -> (Snapshot, SyntaxSnapshot, Vec<HighlightSpan>) {
    let (buffer, syntax) = parsed_syntax(path, source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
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
    (snapshot, syntax, spans)
}

fn named_spans<'a>(
    source: &'a str,
    names: &'a [std::sync::Arc<str>],
    spans: &[HighlightSpan],
) -> Vec<(&'a str, &'a str)> {
    spans
        .iter()
        .map(|span| {
            (
                names[span.capture as usize].as_ref(),
                &source[span.range.clone()],
            )
        })
        .collect()
}

fn capture_names_for(path: &str, source: &str) -> BTreeSet<String> {
    let (_, syntax, spans) = highlights_for(path, source);
    let names = syntax.capture_names();
    spans
        .iter()
        .map(|span| names[span.capture as usize].to_string())
        .collect()
}

fn assert_char_boundaries(source: &str, spans: &[HighlightSpan]) {
    for span in spans {
        assert!(source.is_char_boundary(span.range.start), "{span:?}");
        assert!(source.is_char_boundary(span.range.end), "{span:?}");
    }
}

#[test]
fn latex_highlights_arguments_references_and_titles() {
    let args_src = r"\ctexset{section={number=\chinese{section},indent=0pt}}
\arabic{subsection}
\setcounter{secnumdepth}{3}
\setlength{\parindent}{2em}
正文中的 2em 与 a=b
\other{indent=0pt}
";
    let (_, syntax, spans) = highlights_for("report.tex", args_src);
    let names = syntax.capture_names();
    let arguments: Vec<_> = named_spans(args_src, &names, &spans)
        .into_iter()
        .filter(|(c, _)| matches!(*c, "variable.parameter" | "number" | "property"))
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

    let refs_src = r"\documentclass{ctexart}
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
    let (_, syntax, spans) = highlights_for("report.tex", refs_src);
    let names = syntax.capture_names();
    let captures = named_spans(refs_src, &names, &spans);
    let references: Vec<_> = captures
        .iter()
        .filter_map(|&(c, t)| (c == "text.reference").then_some(t))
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
            .any(|&(c, t)| c == "text.literal" && t.trim() == "literal()")
    );
    let body = refs_src.find("正文").unwrap();
    assert!(spans.iter().all(|span| !span.range.contains(&body)));

    let title_src = r"\section{选题依据}

\subsection{研究背景、目的和意义}

可见光通信（VLC）通过调制 LED 发射光强传递信息\citep{komine2004vlc}。
";
    let (_, syntax, spans) = highlights_for("report.tex", title_src);
    let names = syntax.capture_names();
    let headings: Vec<_> = named_spans(title_src, &names, &spans)
        .into_iter()
        .filter_map(|(c, t)| (c == "text.title").then_some(t))
        .collect();
    assert_eq!(headings, ["{选题依据}", "{研究背景、目的和意义}"]);
}

#[test]
fn jsonc_and_single_node_capture_rules() {
    let jsonc = "// 配置参考\n{\n  // 用户可覆盖\n  \"theme\": \"system\"\n}\n";
    let (_, syntax, spans) = highlights_for("settings.reference.jsonc", jsonc);
    assert!(!syntax.root_tree().unwrap().root_node().has_error());
    let names = syntax.capture_names();
    assert!(
        named_spans(jsonc, &names, &spans)
            .iter()
            .any(|(c, _)| *c == "comment")
    );

    // 同一节点命中多个 pattern（function_item 与 identifier 都覆盖函数名）：归并扫描须产出内层 capture。
    let rust = "fn main() {}\n";
    let (_, syntax, spans) = highlights_for("main.rs", rust);
    let main = rust.find("main").unwrap();
    let covering: Vec<_> = spans.iter().filter(|s| s.range.contains(&main)).collect();
    assert_eq!(covering.len(), 1, "函数名区间只应被一个 span 覆盖");
    assert_eq!(
        syntax.capture_names()[covering[0].capture as usize].as_ref(),
        "function.definition"
    );

    let unicode = "fn 问候() { let 文本 = \"你好\"; }\n";
    let (snapshot, syntax, spans) = highlights_for("main.rs", unicode);
    let names = syntax.capture_names();
    let captures = named_spans(unicode, &names, &spans);
    for expected in ["keyword", "function.definition", "string"] {
        assert!(captures.iter().any(|(c, _)| *c == expected));
    }
    assert!(
        spans
            .iter()
            .all(|span| span.range.end <= snapshot.len_bytes().get())
    );

    let html = "<main><UserCard data-id=\"1\">你好</UserCard></main>\n";
    let (_, syntax, spans) = highlights_for("index.html", html);
    let component_start = "<main><".len();
    assert!(
        spans.iter().any(|span| {
            syntax.capture_names()[span.capture as usize].as_ref() == "tag.component"
                && span.range.contains(&component_start)
        }),
        "大写开头的 HTML 标签应识别为组件"
    );
}

#[test]
fn highlights_preserve_utf8_boundaries_across_chunks() {
    // 跨固定字节边界（4095）的 Markdown 标题高亮与大纲范围。
    let boundary_src = format!("{}\n## 测试\n", "x".repeat(4091));
    let heading = boundary_src.find("测试").unwrap();
    assert_eq!(heading, 4095);
    let (buffer, syntax) = parsed_syntax("README.md", &boundary_src);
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
        assert_char_boundaries(&boundary_src, &spans);
        for (range, _) in &item.highlight_ranges {
            assert!(item.text.is_char_boundary(range.start), "{range:?}");
            assert!(item.text.is_char_boundary(range.end), "{range:?}");
        }
    }

    // 跨相邻行块查询保留两侧标题高亮。
    let row_chunk_src = format!("{}## 甲\n## 乙\n", "x\n".repeat(49));
    let first = row_chunk_src.find('甲').unwrap();
    let second = row_chunk_src.find('乙').unwrap();
    let (buffer, syntax) = parsed_syntax("README.md", &row_chunk_src);
    let snapshot = buffer.snapshot();
    let spans = syntax.snapshot().highlights(
        first..second + '乙'.len_utf8(),
        &snapshot,
        &HighlightCache::new(),
    );
    for name in [first, second] {
        assert!(
            spans.iter().any(|s| s.range.contains(&name)),
            "跨行块查询应保留两侧标题的高亮"
        );
    }
    assert_char_boundaries(&row_chunk_src, &spans);

    // 超长单行后的 Rust 符号高亮。
    let long_src = format!("// {}\nfn 测试() {{}}\n", "x".repeat(70 * 1024));
    let name = long_src.find("测试").unwrap();
    let (buffer, syntax) = rust_buffer(&long_src);
    let snapshot = buffer.snapshot();
    let spans =
        syntax
            .snapshot()
            .highlights(name..name + "测试".len(), &snapshot, &HighlightCache::new());
    assert!(spans.iter().any(|span| span.range.start == name));
    assert_char_boundaries(&long_src, &spans);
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
            "main.go",
            "package main\nfunc greet(name string) string { return \"Hi \" + name }\n",
            &["keyword", "function", "type", "string"],
        ),
        (
            "init.lua",
            "local function greet(name) return \"Hi \" .. name end\n",
            &["keyword", "function", "parameter", "string"],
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
            "script.ps1",
            "$values = @(1, \"a\")\n",
            &["array", "number", "string"],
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
fn nested_language_injections_produce_layers_and_captures() {
    let cases: &[(&str, &str, &[&str], &[&str])] = &[
        (
            "README.md",
            "普通 *强调* 和 **加粗**\n",
            &["Markdown Inline"],
            &["text.emphasis", "text.strong"],
        ),
        (
            "index.html",
            "<style>.item { color: red; }</style><script>let value = 1;</script>",
            &["CSS", "JavaScript"],
            &["property", "keyword.declaration"],
        ),
        (
            "styles.js",
            "const styles = css`.item { color: red; }`;\n",
            &["CSS"],
            &["property"],
        ),
        ("main.c", "#define VALUE (1 + 2)\n", &["C"], &[]),
        (
            "main.cpp",
            "const char *query = R\"sql(SELECT name FROM users)sql\";\n",
            &["SQL"],
            &[],
        ),
        (
            "init.lua",
            "ffi.cdef[[int add(int left, int right);]]\n",
            &["C"],
            &[],
        ),
    ];

    for (path, source, expected_layers, expected_captures) in cases {
        let (snapshot, syntax, spans) = highlights_for(path, source);
        let full = 0..snapshot.len_bytes().get();
        for layer in *expected_layers {
            assert!(
                syntax
                    .layers_for_range(&snapshot, &full)
                    .any(|l| l.language.name() == *layer),
                "{path} 应注入 {layer}"
            );
        }
        let names = syntax.capture_names();
        for capture in *expected_captures {
            assert!(
                spans
                    .iter()
                    .any(|s| names[s.capture as usize].as_ref() == *capture),
                "{path} 注入层应产生 `{capture}`"
            );
        }
    }
}

#[test]
fn bibtex_highlights_fields_and_recovers_from_an_incomplete_entry() {
    let fixture = include_str!("../../tests/fixtures/references.bib");
    for source in [fixture, fixture.trim_end_matches(['\n', ')'])] {
        let (_, syntax, spans) = highlights_for("references.bib", source);
        let names = syntax.capture_names();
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
