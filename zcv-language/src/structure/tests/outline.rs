use zcv_text::Snapshot;

use crate::{HighlightCache, OutlineItem, test_support::parsed_syntax};

fn outline_for(path: &str, source: &str) -> (Snapshot, Vec<OutlineItem>) {
    let (buffer, syntax) = parsed_syntax(path, source);
    let snapshot = buffer.snapshot();
    let items = syntax.snapshot().outline(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    (snapshot, items)
}

#[test]
fn outline_preserves_nested_unicode_and_relative_highlights() {
    let source = "mod 数据 {\n    struct Item {\n        value: i32,\n    }\n    fn build() {\n        let value = 1;\n    }\n}\nfn build() {}\n";
    let (snapshot, items) = outline_for("outline.rs", source);
    let item_start = source.find("Item").unwrap();

    let names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    assert!(names.contains(&"数据"));
    assert_eq!(names.iter().filter(|n| **n == "build").count(), 2);
    assert!(items.iter().any(|item| {
        item.name == "Item"
            && item.depth > 0
            && item.name_range.start.offset().get() == item_start
            && item.name_range.end.offset().get() == item_start + "Item".len()
    }));
    assert!(
        items
            .iter()
            .all(|i| i.name_range.start.version() == snapshot.version())
    );

    let struct_src = "pub struct DockData {\n    pub visible: bool,\n}\n";
    let (_, items) = outline_for("outline.rs", struct_src);
    let item = items
        .into_iter()
        .find(|i| i.name == "DockData")
        .expect("结构体应出现在大纲中");
    assert!(item.text.contains("DockData"));
    assert!(
        item.name_ranges
            .iter()
            .any(|r| &item.text[r.clone()] == "DockData")
    );
    assert!(item.highlight_ranges.iter().all(|(r, _)| {
        item.text.is_char_boundary(r.start) && item.text.is_char_boundary(r.end)
    }));
    assert_eq!(
        &struct_src[item.name_range.start.offset().get()..item.name_range.end.offset().get()],
        "DockData"
    );

    assert!(outline_for("notes.txt", "标题\n").1.is_empty());
}

#[test]
fn latex_outline_preserves_section_hierarchy_and_title_locations() {
    let source = r"
\begin{document}
% \section{注释}
\part{上篇}
\chapter{第一章}
\section[短标题]{一、\textbf{选题依据}}
\subsection*{研究背景、目的和意义}
\subsubsection{研究背景}
\paragraph{背景说明}
\subparagraph{补充说明}
正文
\section*{参考文献}
\end{document}
";
    let (snapshot, items) = outline_for("report.tex", source);
    let expected = [
        ("{上篇}", 0),
        ("{第一章}", 1),
        (r"{一、\textbf{选题依据}}", 2),
        ("{研究背景、目的和意义}", 3),
        ("{研究背景}", 4),
        ("{背景说明}", 5),
        ("{补充说明}", 6),
        ("{参考文献}", 2),
    ];

    assert_eq!(items.len(), expected.len());
    for (item, (title, depth)) in items.iter().zip(expected) {
        assert_eq!(item.text, title);
        assert_eq!(item.depth, depth, "{title}");
        let start = item.name_range.start.resolve_in(&snapshot).unwrap().get();
        let end = item.name_range.end.resolve_in(&snapshot).unwrap().get();
        assert_eq!(start, source.find(title).unwrap());
        assert_eq!(&source[start..end], title);
        assert!(
            item.highlight_ranges
                .iter()
                .any(|(r, c)| r.start == 0 && c.as_ref() == "text.title"),
            "{title} 应使用标题高亮"
        );
    }
    let formatted = &items[2];
    assert!(
        formatted
            .highlight_ranges
            .iter()
            .any(|(r, c)| c.as_ref() == "function" && &formatted.text[r.clone()] == r"\textbf")
    );
}

#[test]
fn outline_covers_markdown_and_html_injection_layers_in_source_coordinates() {
    let markdown = "# 文档\n\n```rust\nfn 初始化() {}\n```\n\n## 子节\n";
    let (_, items) = outline_for("README.md", markdown);
    assert!(
        items
            .iter()
            .any(|i| i.name == "文档" && i.language == "Markdown")
    );
    let function = items
        .iter()
        .find(|i| i.name == "初始化")
        .expect("围栏内 Rust 函数应出现在大纲中");
    assert_eq!(function.language, "Rust");
    assert_eq!(
        function.name_range.start.offset().get(),
        markdown.find("初始化").unwrap()
    );
    assert!(function.depth > 0);

    let html = "<main><section><h1>标题</h1></section></main>";
    let (_, items) = outline_for("index.html", html);
    let section = items
        .iter()
        .find(|i| i.name == "section")
        .expect("HTML 元素应出现在大纲中");
    assert_eq!(
        &html[section.name_range.start.offset().get()..section.name_range.end.offset().get()],
        "section"
    );
    assert!(
        items
            .iter()
            .any(|i| i.name == "h1" && i.depth > section.depth)
    );
}
