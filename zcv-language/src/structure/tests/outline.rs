//! 结构查询的跨语言行为测试。
//!
//! 测试通过公开的 `SyntaxSnapshot` 查询验证坐标、注入层、作用域和折叠边界，不依赖各模块的内部实现细节。

use crate::{HighlightCache, test_support::parsed_syntax};

#[test]
fn outline_preserves_nested_same_named_unicode_definitions() {
    let source = "mod 数据 {\n    struct Item {\n        value: i32,\n    }\n    fn build() {\n        let value = 1;\n    }\n}\nfn build() {}\n";
    let (buffer, syntax) = parsed_syntax("outline.rs", source);
    let snapshot = buffer.snapshot();
    let item_start = source.find("Item").unwrap();
    let items = syntax.snapshot().outline(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );

    let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
    assert!(names.contains(&"数据"));
    assert!(names.iter().filter(|name| **name == "build").count() == 2);
    assert!(items.iter().any(|item| {
        item.name == "Item"
            && item.depth > 0
            && item.name_range.start.offset().get() == item_start
            && item.name_range.end.offset().get() == item_start + "Item".len()
    }));
    assert!(
        items
            .iter()
            .all(|item| { item.name_range.start.version() == snapshot.version() })
    );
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
    let (buffer, syntax) = parsed_syntax("report.tex", source);
    let snapshot = buffer.snapshot();
    let items = syntax.snapshot().outline(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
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
                .any(|(range, capture)| range.start == 0 && capture.as_ref() == "text.title"),
            "{title} 应使用标题高亮"
        );
    }
    let formatted_title = &items[2];
    assert!(
        formatted_title
            .highlight_ranges
            .iter()
            .any(|(range, capture)| {
                capture.as_ref() == "function" && &formatted_title.text[range.clone()] == r"\textbf"
            })
    );
}

#[test]
fn outline_text_captures_relative_name_and_highlights() {
    let source = "pub struct DockData {\n    pub visible: bool,\n}\n";
    let (buffer, syntax) = parsed_syntax("outline.rs", source);
    let snapshot = buffer.snapshot();
    let item = syntax
        .snapshot()
        .outline(
            0..snapshot.len_bytes().get(),
            &snapshot,
            &HighlightCache::new(),
        )
        .into_iter()
        .find(|item| item.name == "DockData")
        .expect("结构体应出现在大纲中");

    assert!(item.text.contains("DockData"));
    assert!(
        item.name_ranges
            .iter()
            .any(|range| &item.text[range.clone()] == "DockData")
    );
    assert!(item.highlight_ranges.iter().all(|(range, _)| {
        item.text.is_char_boundary(range.start) && item.text.is_char_boundary(range.end)
    }));
    assert_eq!(
        &source[item.name_range.start.offset().get()..item.name_range.end.offset().get()],
        "DockData"
    );
}

#[test]
fn outline_covers_markdown_and_html_injection_layers_in_source_coordinates() {
    let markdown = "# 文档\n\n```rust\nfn 初始化() {}\n```\n\n## 子节\n";
    let (buffer, syntax) = parsed_syntax("README.md", markdown);
    let snapshot = buffer.snapshot();
    let items = syntax.snapshot().outline(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    assert!(
        items
            .iter()
            .any(|item| item.name == "文档" && item.language == "Markdown")
    );
    let function_start = markdown.find("初始化").unwrap();
    let function = items
        .iter()
        .find(|item| item.name == "初始化")
        .expect("围栏内 Rust 函数应出现在大纲中");
    assert_eq!(function.language, "Rust");
    assert_eq!(function.name_range.start.offset().get(), function_start);
    assert!(function.depth > 0);

    let html = "<main><section><h1>标题</h1></section></main>";
    let (buffer, syntax) = parsed_syntax("index.html", html);
    let snapshot = buffer.snapshot();
    let items = syntax.snapshot().outline(
        0..snapshot.len_bytes().get(),
        &snapshot,
        &HighlightCache::new(),
    );
    let section = items
        .iter()
        .find(|item| item.name == "section")
        .expect("HTML 元素应出现在大纲中");
    assert_eq!(
        &html[section.name_range.start.offset().get()..section.name_range.end.offset().get()],
        "section"
    );
    assert!(
        items
            .iter()
            .any(|item| item.name == "h1" && item.depth > section.depth)
    );
}

#[test]
fn outline_is_empty_without_declared_query() {
    let (buffer, syntax) = parsed_syntax("notes.txt", "标题\n");
    let snapshot = buffer.snapshot();
    assert!(
        syntax
            .snapshot()
            .outline(
                0..snapshot.len_bytes().get(),
                &snapshot,
                &HighlightCache::new()
            )
            .is_empty()
    );
}
