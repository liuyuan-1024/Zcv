use std::{path::Path, sync::Arc};

use zcv_language::{
    LanguageRegistry, SnippetHighlightCancellation, highlight_snippet_with_cancellation,
};

const FIXTURES: &[(&str, &str)] = &[
    ("rust.rs", "Rust"),
    ("main.c", "C"),
    ("main.cpp", "C++"),
    ("main.go", "Go"),
    ("main.py", "Python"),
    ("main.js", "JavaScript"),
    ("view.jsx", "JSX"),
    ("main.ts", "TypeScript"),
    ("view.tsx", "TSX"),
    ("Main.java", "Java"),
    ("script.sh", "Shell"),
    ("script.ps1", "PowerShell"),
    ("build.cmd", "Batch"),
    ("init.lua", "Lua"),
    ("query.sql", "SQL"),
    ("sample.toml", "TOML"),
    ("data.json", "JSON"),
    ("data.yaml", "YAML"),
    ("paper.tex", "LaTeX"),
    ("references.bib", "BibTeX"),
    ("markdown.md", "Markdown"),
    ("index.html", "HTML"),
    ("main.css", "CSS"),
];

/// 端到端覆盖文件识别与公开的代码片段高亮入口。
#[test]
fn local_language_files_are_recognized_and_highlighted() {
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let registry = Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ));
    let cancellation = SnippetHighlightCancellation::default();
    for (file, expected_language) in FIXTURES {
        let path = Path::new(file);
        let source = std::fs::read_to_string(fixture_dir.join(file))
            .unwrap_or_else(|e| panic!("读取 {file} 失败：{e}"));
        let language = registry
            .language_for_file(path, source.lines().next())
            .unwrap_or_else(|| panic!("{file} 应识别语言"));
        assert_eq!(language.name(), *expected_language, "{file} 语言识别错误");

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .expect("高亮样例文件应有扩展名");
        let highlights =
            highlight_snippet_with_cancellation(&registry, ext, &source, &cancellation)
                .unwrap_or_else(|| panic!("{file} 应产生高亮"));
        assert!(!highlights.spans.is_empty(), "{file} 应产生高亮跨度");
    }
}
