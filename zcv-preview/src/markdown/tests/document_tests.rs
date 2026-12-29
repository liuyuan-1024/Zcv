use pulldown_cmark::Alignment;

use super::{Block, BlockKind, Inline, InlineStyle, parse as parse_blocks};

fn strip_sources(blocks: &mut [Block]) {
    for block in blocks {
        block.source = 0..0;
        match &mut block.kind {
            BlockKind::Quote(children) => strip_sources(children),
            BlockKind::List { items, .. } => {
                for item in items {
                    strip_sources(item);
                }
            }
            _ => {}
        }
    }
}

fn parse(source: &str) -> Vec<Block> {
    let mut blocks = parse_blocks(source);
    strip_sources(&mut blocks);
    blocks
}

fn blk(kind: BlockKind) -> Block {
    Block { source: 0..0, kind }
}

fn plain(text: &str) -> Inline {
    Inline {
        text: text.into(),
        style: InlineStyle::default(),
    }
}

fn styled(text: &str, f: impl FnOnce(&mut InlineStyle)) -> Inline {
    let mut style = InlineStyle::default();
    f(&mut style);
    Inline {
        text: text.into(),
        style,
    }
}

fn link(text: &str, url: &str) -> Inline {
    styled(text, |s| s.link = Some(url.into()))
}

fn para(text: &str) -> Block {
    blk(BlockKind::Paragraph(vec![plain(text)]))
}

fn heading(level: u8, text: &str, slug: &str) -> Block {
    blk(BlockKind::Heading {
        level,
        content: vec![plain(text)],
        slug: slug.into(),
    })
}

fn code(language: Option<&str>, text: &str) -> Block {
    blk(BlockKind::Code {
        language: language.map(Into::into),
        text: text.into(),
        highlights: None,
    })
}

fn math_block(source: &str) -> Block {
    blk(BlockKind::Math {
        source: source.into(),
        display: true,
    })
}

#[test]
fn block_source_ranges_track_original_offsets() {
    // 多行 $$ 块会被压缩为单行占位，后续块必须仍映射回原始源码偏移。
    let source = "前置段落\n\n$$\na\n=\nb\n$$\n\n# 目标标题\n\n正文\n";
    let blocks = parse_blocks(source);
    let h = blocks
        .iter()
        .find(|b| matches!(b.kind, BlockKind::Heading { .. }))
        .expect("应解析出标题");
    assert_eq!(h.source.start, source.find("# 目标标题").unwrap());

    let m = blocks
        .iter()
        .find(|b| matches!(b.kind, BlockKind::Math { .. }))
        .expect("应解析出公式块");
    assert_eq!(m.source.start, source.find("$$").unwrap());

    let h2_src = "正文\n\n## 小节标题\n";
    let h2 = parse_blocks(h2_src)
        .into_iter()
        .find(|b| matches!(b.kind, BlockKind::Heading { .. }))
        .expect("应解析出标题");
    assert_eq!(h2.source.start, h2_src.find("## 小节标题").unwrap());
}

#[test]
fn parses_common_blocks_front_matter_and_mermaid() {
    assert_eq!(
        parse("# 标题\n\n正文 `code`\n\n- 一\n- 二\n\n> 引用\n\n```rust\nlet x = 1;\n```\n\n---\n"),
        vec![
            heading(1, "标题", "标题"),
            blk(BlockKind::Paragraph(vec![
                plain("正文 "),
                styled("code", |s| s.code = true),
            ])),
            blk(BlockKind::List {
                start: None,
                items: vec![vec![para("一")], vec![para("二")]],
            }),
            blk(BlockKind::Quote(vec![para("引用")])),
            code(Some("rust"), "let x = 1;\n"),
            blk(BlockKind::Rule),
        ]
    );

    assert_eq!(
        parse(
            "---\nname: zcv-performance-optimization\ndescription: 性能优化\n---\n\n# Zcv 性能优化\n"
        ),
        vec![heading(1, "Zcv 性能优化", "zcv-性能优化")]
    );

    assert_eq!(
        parse("```mermaid\ngraph TD;\nA --> B;\n```\n\n```rust\nfn main() {}\n```"),
        vec![
            blk(BlockKind::Mermaid {
                source: "graph TD;\nA --> B;\n".into(),
            }),
            code(Some("rust"), "fn main() {}\n"),
        ]
    );
}

#[test]
fn parses_inline_styles_links_images_and_tables() {
    assert_eq!(
        parse(
            "*强调* **加粗** ~~删除~~ [链接](https://zcv.dev) ![封面](cover.png)\n\n| 名称 | 值 |\n| :--- | ---: |\n| Zcv | 编辑器 |\n",
        ),
        vec![
            blk(BlockKind::Paragraph(vec![
                styled("强调", |s| s.emphasis = true),
                plain(" "),
                styled("加粗", |s| s.strong = true),
                plain(" "),
                styled("删除", |s| s.strikethrough = true),
                plain(" "),
                link("链接", "https://zcv.dev"),
                plain(" "),
                styled("图片：封面", |s| {
                    s.link = Some("cover.png".into());
                    s.image = true;
                }),
            ])),
            blk(BlockKind::Table {
                alignments: vec![Alignment::Left, Alignment::Right],
                header: vec![vec![plain("名称")], vec![plain("值")]],
                rows: vec![vec![vec![plain("Zcv")], vec![plain("编辑器")]]],
            }),
        ]
    );

    assert_eq!(
        parse("~~已废弃的描述~~ <https://zcv.dev>"),
        vec![blk(BlockKind::Paragraph(vec![
            styled("已废弃的描述", |s| s.strikethrough = true),
            plain(" "),
            link("https://zcv.dev", "https://zcv.dev"),
        ]))]
    );

    assert_eq!(
        parse(
            "[内联](https://zcv.dev/inline) [引用][reference] [快捷]\n\n![封面](assets/cover.png)\n\n[reference]: https://zcv.dev/reference\n[快捷]: https://zcv.dev/shortcut\n",
        ),
        vec![
            blk(BlockKind::Paragraph(vec![
                link("内联", "https://zcv.dev/inline"),
                plain(" "),
                link("引用", "https://zcv.dev/reference"),
                plain(" "),
                link("快捷", "https://zcv.dev/shortcut"),
            ])),
            blk(BlockKind::Image {
                source: "assets/cover.png".into(),
                alt: "封面".into(),
            }),
        ]
    );
}

#[test]
fn parses_line_breaks_task_lists_and_math() {
    let cases = [
        (
            "第一行\n第二行\n\n第三段",
            vec![para("第一行\n第二行"), para("第三段")],
        ),
        ("第一行  \n第二行", vec![para("第一行 第二行")]),
        (
            "- [ ] 未完成\n- [x] 已完成",
            vec![blk(BlockKind::List {
                start: None,
                items: vec![vec![para("[ ] 未完成")], vec![para("[✓] 已完成")]],
            })],
        ),
        (
            "内联 $x^2$。\n\n$$\\frac{1}{2}$$",
            vec![
                blk(BlockKind::Paragraph(vec![
                    plain("内联 "),
                    styled("x^2", |s| s.math = true),
                    plain("。"),
                ])),
                math_block("\\frac{1}{2}"),
            ],
        ),
        (
            "$$\na\n=\nb\n=\nc\n$$",
            vec![math_block("\na\n=\nb\n=\nc\n")],
        ),
        (
            "公式如下：\n$$\na^*=\\arg\\max_a I(a)\n$$\n其中 I(a) 为信息增益。",
            vec![
                para("公式如下："),
                math_block("\na^*=\\arg\\max_a I(a)\n"),
                para("其中 I(a) 为信息增益。"),
            ],
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(parse(source), expected, "source={source:?}");
    }
}

#[test]
fn preserves_nested_quotes_and_lists() {
    assert_eq!(
        parse(
            "> 一级引用\n>\n> > 二级引用\n\n- 外层无序项\n  - 嵌套无序项\n    - 更深一级\n\n1. 外层有序项\n   1. 嵌套有序项\n   2. 另一项\n",
        ),
        vec![
            blk(BlockKind::Quote(vec![
                para("一级引用"),
                blk(BlockKind::Quote(vec![para("二级引用")])),
            ])),
            blk(BlockKind::List {
                start: None,
                items: vec![vec![
                    para("外层无序项"),
                    blk(BlockKind::List {
                        start: None,
                        items: vec![vec![
                            para("嵌套无序项"),
                            blk(BlockKind::List {
                                start: None,
                                items: vec![vec![para("更深一级")]],
                            }),
                        ]],
                    }),
                ]],
            }),
            blk(BlockKind::List {
                start: Some(1),
                items: vec![vec![
                    para("外层有序项"),
                    blk(BlockKind::List {
                        start: Some(1),
                        items: vec![vec![para("嵌套有序项")], vec![para("另一项")]],
                    }),
                ]],
            }),
        ]
    );
}
