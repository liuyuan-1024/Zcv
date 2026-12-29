use super::super::*;
use gpui::{TextRun, font, red};

/// 行文本的 chunk 迭代器（128 字节对齐）。
pub(crate) struct TextChunks<'a> {
    text: &'a str,
    offset: usize,
}

impl<'a> TextChunks<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self { text, offset: 0 }
    }
}

impl<'a> Iterator for TextChunks<'a> {
    type Item = Chunk<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.offset >= self.text.len() {
            return None;
        }
        let mut end = (self.offset + CHUNK_SIZE).min(self.text.len());
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        let chunk = Chunk::from_text(&self.text[self.offset..end]);
        self.offset = end;
        Some(chunk)
    }
}

pub(super) struct RenderChunks<'a> {
    pub(super) chunks: Vec<Chunk<'a>>,
}

pub(super) fn render_line_chunks<'a>(
    text: &'a str,
    tab_width: usize,
    global_byte_start: usize,
    styles: HighlightStyles<'_>,
    fragment_range: Range<usize>,
) -> RenderChunks<'a> {
    let projected_len = text.len();
    let fragment_start = fragment_range.start.min(projected_len);
    let fragment_end = fragment_range.end.min(projected_len);
    let styled = StyledChunks::new(
        ChunkText::Borrowed(text),
        global_byte_start,
        0,
        styles,
        fragment_start..fragment_end,
    );
    let (prefix_chars, _) = prefix_metrics(ChunkText::Borrowed(text), fragment_start);
    let chunks = TabChunks::from_chunks(styled, tab_width, prefix_chars).collect();
    RenderChunks { chunks }
}

fn expand_tabs(text: &str, tab_width: usize, start_column: usize) -> Vec<Chunk<'_>> {
    TabChunks::from_chunks(TextChunks::new(text), tab_width, start_column).collect()
}

fn red_style() -> HighlightStyle {
    HighlightStyle {
        color: Some(red()),
        ..Default::default()
    }
}

#[test]
fn chunk_bitmaps_and_split_at() {
    // 字符起始字节：a(0) tab(1) 你(2) 😀(5)
    let chunk = Chunk::from_text("a\t你😀");
    assert_eq!(chunk.chars, 0b0000_0000_0010_0111);
    assert_eq!(chunk.tabs, 0b10);
    assert_eq!(chunk.chars_before_tab(1), 1);

    let (left, right) = Chunk::from_text("a你😀").split_at(1);
    assert_eq!((left.text, left.chars), ("a", 0b1));
    assert_eq!((right.text, right.chars), ("你😀", 0b1001));

    let full = "a".repeat(CHUNK_SIZE);
    let (left, right) = Chunk::from_text(&full).split_at(CHUNK_SIZE);
    assert_eq!((left.text, left.chars), (full.as_str(), u128::MAX));
    assert_eq!((right.text, right.chars), ("", 0));
}

#[test]
#[should_panic(expected = "chunk transforms must split at a UTF-8 character boundary")]
fn split_at_rejects_a_non_boundary_instead_of_repairing_it() {
    Chunk::from_text("a你😀").split_at(2);
}

#[test]
fn text_chunks_alignment_and_utf8_boundaries() {
    let clipped = format!("{}文", "a".repeat(MAX_RENDERED_LINE_LEN - 1));
    let first = TextChunks::new(&clipped)
        .next()
        .expect("文本应产生第一个 chunk");
    assert_eq!(first.text.len(), CHUNK_SIZE);
    assert!(first.text.is_char_boundary(first.text.len()));

    let ascii = "a".repeat(300);
    let chunks: Vec<_> = TextChunks::new(&ascii).collect();
    assert_eq!(
        chunks.iter().map(|c| c.text.len()).collect::<Vec<_>>(),
        vec![128, 128, 44]
    );
    for chunk in &chunks {
        let expected = if chunk.text.len() < 128 {
            (1u128 << chunk.text.len()) - 1
        } else {
            u128::MAX
        };
        assert_eq!(chunk.chars, expected, "len={}", chunk.text.len());
    }

    // 128 字节切分点落在多字节字符中间时向左修正。
    let boundary = format!("{}你{}", "a".repeat(127), "b".repeat(100));
    let chunks: Vec<_> = TextChunks::new(&boundary).collect();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].text.len(), 127);
    assert!(chunks[0].text.ends_with('a'));
    assert!(chunks[1].text.starts_with('你'));
}

type TabExpansionCase = (&'static str, usize, &'static [(&'static str, bool)]);

#[test]
fn tab_expanded_chunks() {
    let cases: &[TabExpansionCase] = &[
        ("a\tb", 0, &[("a", false), ("   ", true), ("b", false)]),
        ("\ta", 0, &[("    ", true), ("a", false)]),
        ("ab\tc", 0, &[("ab", false), ("  ", true), ("c", false)]),
        ("abcd\t", 0, &[("abcd", false), ("    ", true)]),
        ("\tx", 1, &[("   ", true), ("x", false)]),
        ("hello", 0, &[("hello", false)]),
    ];
    for &(text, start_col, expected) in cases {
        let actual: Vec<_> = expand_tabs(text, 4, start_col)
            .into_iter()
            .map(|c| (c.text, c.is_tab))
            .collect();
        assert_eq!(actual, expected, "text={text:?} start_col={start_col}");
    }
}

#[test]
fn chunk_pipeline_styles_tabs_and_clipping() {
    let styles = [red_style()];

    // 样式坐标落在多字节字符中间时不得变成文本切片偏移。
    let text = "abc机def";
    let line = render_line_chunks(
        text,
        4,
        0,
        HighlightStyles {
            backgrounds: &[],
            spans: &[HighlightSpan {
                range: 0..4,
                capture: 0,
            }],
            styles: &styles,
            marked: &[],
        },
        0..text.len(),
    );
    assert_eq!(line.chunks.iter().map(|c| c.text).collect::<String>(), text);

    // 样式切分发生在 tab 展开之前。
    let line = render_line_chunks(
        "ab\tc",
        4,
        0,
        HighlightStyles {
            backgrounds: &[],
            spans: &[HighlightSpan {
                range: 0..3,
                capture: 0,
            }],
            styles: &styles,
            marked: &[],
        },
        0..5,
    );
    let summary: Vec<_> = line
        .chunks
        .iter()
        .map(|c| (c.text, c.is_tab, c.style.is_some()))
        .collect();
    assert_eq!(
        summary,
        vec![("ab", false, true), ("  ", true, true), ("c", false, false)]
    );

    // 行外 span 端点 clip 到行内，不产生额外切分。
    let line = render_line_chunks(
        "abc",
        4,
        10,
        HighlightStyles {
            backgrounds: &[],
            spans: &[HighlightSpan {
                range: 0..100,
                capture: 0,
            }],
            styles: &styles,
            marked: &[],
        },
        0..3,
    );
    assert_eq!(line.chunks.len(), 1);
    assert_eq!(line.chunks[0].text, "abc");
    assert!(line.chunks[0].style.is_some());
}

#[test]
fn chunk_pipeline_marks_ranges_and_converts_to_runs() {
    let marked_range = |start, end| {
        [
            MultiBufferRange::new(MultiBufferOffset::new(start), MultiBufferOffset::new(end))
                .unwrap(),
        ]
    };
    let line = render_line_chunks(
        "abcdef",
        4,
        0,
        HighlightStyles {
            backgrounds: &[],
            spans: &[],
            styles: &[],
            marked: &marked_range(2, 4),
        },
        0..6,
    );
    assert_eq!(line.chunks.iter().find(|c| c.marked).unwrap().text, "cd");

    let text = "a中文b";
    let line = render_line_chunks(
        text,
        4,
        0,
        HighlightStyles {
            backgrounds: &[],
            spans: &[],
            styles: &[],
            marked: &marked_range(1, 7),
        },
        0..text.len(),
    );
    let base = TextRun {
        len: 0,
        font: font("Helvetica"),
        color: Default::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs: Vec<_> = line
        .chunks
        .iter()
        .map(|chunk| chunk_to_run(chunk, base.clone()))
        .collect();
    assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
    assert_eq!(
        runs.iter()
            .map(|r| r.underline.is_some())
            .collect::<Vec<_>>(),
        vec![false, true, false]
    );
}
