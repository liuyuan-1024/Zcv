//! 基于单棵 `SumTree<Chunk>` 的本地文本存储后端（Rope）。
//!
//! 文本内容与多维坐标摘要（字节、Unicode scalar、UTF-16 code unit、行数、最长行）统一维护在同一棵持久化 `SumTree<Chunk>` 中：
//! 一次编辑只改一棵树，快照克隆为 O(1) 结构共享，区间摘要与坐标换算均为 O(log n)。

use std::{
    borrow::Cow,
    fmt,
    ops::{Add, AddAssign},
};

use sum_tree::{Bias, ContextLessSummary, Cursor, Dimension, Dimensions, Item, SumTree};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

use super::TextRead;
use crate::{
    errors::{CoordinateError, EditError, TextResult},
    transaction::EditList,
    types::{ByteOffset, CharOffset, Line, LogicalColumn, Position, TextRange, Utf16Offset},
};

/// 单个叶子 Chunk 的目标下限与上限字节数（64..=128 字节）。
const CHUNK_BASE: usize = 64;
const MAX_CHUNK_BYTES: usize = CHUNK_BASE * 2;

/// 一段文本的多维长度摘要，对齐 `text::TextSummary` 的 `longest_row` 维度。
///
/// 字节、Unicode scalar、UTF-16 code unit 与换行数来自同一份文本；
/// `first_line_chars` / `last_line_chars` 只描述行宽，`longest_row` 是相对本摘要起点的行号，并列时取更早的行。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextSummary {
    /// UTF-8 字节数。
    pub len: usize,
    /// Unicode scalar 数。
    pub chars: usize,
    /// UTF-16 code unit 数。
    pub len_utf16: usize,
    /// 换行符数量。
    pub lines: usize,
    /// 第一行的 Unicode scalar 数。
    pub first_line_chars: usize,
    /// 末行的 UTF-8 字节数，末尾为换行符时为 0。
    pub last_line_len: usize,
    /// 最后一个换行符之后的 Unicode scalar 数；文本以换行结尾时为 0。
    pub last_line_chars: usize,
    /// 最长行的相对行号。
    pub longest_row: usize,
    /// 最长行的 Unicode scalar 数。
    pub longest_row_chars: usize,
}

impl From<&str> for TextSummary {
    /// 测量一段 UTF-8 文本的多维摘要。
    fn from(text: &str) -> Self {
        let mut summary = Self {
            len: text.len(),
            ..Self::default()
        };
        for character in text.chars() {
            summary.chars += 1;
            summary.len_utf16 += character.len_utf16();
            if character == '\n' {
                summary.lines += 1;
                summary.last_line_len = 0;
                summary.last_line_chars = 0;
            } else {
                summary.last_line_len += character.len_utf8();
                summary.last_line_chars += 1;
            }
            if summary.lines == 0 {
                summary.first_line_chars = summary.last_line_chars;
            }
            if summary.last_line_chars > summary.longest_row_chars {
                summary.longest_row = summary.lines;
                summary.longest_row_chars = summary.last_line_chars;
            }
        }
        summary
    }
}

impl TextSummary {
    /// 单个 LF 的摘要。
    pub const fn newline() -> Self {
        Self {
            len: 1,
            chars: 1,
            len_utf16: 1,
            lines: 1,
            first_line_chars: 0,
            last_line_len: 0,
            last_line_chars: 0,
            longest_row: 0,
            longest_row_chars: 0,
        }
    }

    /// 把 `other` 并接到本摘要之后。
    ///
    /// 拼接点上的两行会合并成候选最长行；
    /// `other` 不含换行时它的全部字符都落在本摘要的最后一行，否则本摘要的最后一行被 `other` 的最后一行取代。
    fn join(&mut self, other: &Self) {
        let joined_chars = self.last_line_chars + other.first_line_chars;
        if joined_chars > self.longest_row_chars {
            self.longest_row = self.lines;
            self.longest_row_chars = joined_chars;
        }
        if other.longest_row_chars > self.longest_row_chars {
            self.longest_row = self.lines + other.longest_row;
            self.longest_row_chars = other.longest_row_chars;
        }

        if self.lines == 0 {
            self.first_line_chars += other.first_line_chars;
        }
        if other.lines == 0 {
            self.last_line_len += other.last_line_len;
            self.last_line_chars += other.last_line_chars;
        } else {
            self.last_line_len = other.last_line_len;
            self.last_line_chars = other.last_line_chars;
        }

        self.len += other.len;
        self.chars += other.chars;
        self.len_utf16 += other.len_utf16;
        self.lines += other.lines;
    }
}

impl AddAssign<&TextSummary> for TextSummary {
    fn add_assign(&mut self, other: &TextSummary) {
        self.join(other);
    }
}

impl AddAssign<TextSummary> for TextSummary {
    fn add_assign(&mut self, other: TextSummary) {
        self.join(&other);
    }
}

impl Add<TextSummary> for TextSummary {
    type Output = Self;

    fn add(mut self, other: TextSummary) -> Self {
        self.join(&other);
        self
    }
}

impl ContextLessSummary for TextSummary {
    fn zero() -> Self {
        Self::default()
    }

    fn add_summary(&mut self, other: &Self) {
        self.join(other);
    }
}

/// 叶子文本块：内联存储至多 `MAX_CHUNK_BYTES` 字节的合法 UTF-8 切片（零额外堆分配）。
#[derive(Clone)]
struct Chunk {
    bytes: [u8; MAX_CHUNK_BYTES],
    len: u8,
    summary: TextSummary,
}

impl Chunk {
    fn new(text: &str) -> Self {
        debug_assert!(!text.is_empty());
        debug_assert!(text.len() <= MAX_CHUNK_BYTES);
        let mut bytes = [0u8; MAX_CHUNK_BYTES];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        Self {
            bytes,
            len: text.len() as u8,
            summary: TextSummary::from(text),
        }
    }

    #[inline]
    fn as_str(&self) -> &str {
        // 构造入口保证 bytes[..len] 始终是合法 UTF-8。
        std::str::from_utf8(&self.bytes[..self.len as usize]).expect("Chunk 必须保持合法 UTF-8")
    }

    #[inline]
    fn len(&self) -> usize {
        self.len as usize
    }
}

impl fmt::Debug for Chunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Chunk").field(&self.as_str()).finish()
    }
}

impl Item for Chunk {
    type Summary = TextSummary;

    fn summary(&self, (): ()) -> Self::Summary {
        self.summary
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Bytes(usize);

impl<'a> Dimension<'a, TextSummary> for Bytes {
    fn zero((): ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &'a TextSummary, (): ()) {
        self.0 += summary.len;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Chars(usize);

impl<'a> Dimension<'a, TextSummary> for Chars {
    fn zero((): ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &'a TextSummary, (): ()) {
        self.0 += summary.chars;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Utf16(usize);

impl<'a> Dimension<'a, TextSummary> for Utf16 {
    fn zero((): ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &'a TextSummary, (): ()) {
        self.0 += summary.len_utf16;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Lines(usize);

impl<'a> Dimension<'a, TextSummary> for Lines {
    fn zero((): ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &'a TextSummary, (): ()) {
        self.0 += summary.lines;
    }
}

/// 在不超过 `MAX_CHUNK_BYTES` 的前提下寻找合法 UTF-8 切分点。
///
/// 文本长度不超过 `2 * MAX_CHUNK_BYTES` 时按中点均分，避免切出过短尾块；
/// 区间内存在换行时优先在最后一个换行后断开，否则退回 UTF-8 字符边界。
fn split_chunk_prefix(text: &str) -> (&str, &str) {
    if text.len() <= MAX_CHUNK_BYTES {
        return (text, "");
    }
    let max_split = if text.len() <= MAX_CHUNK_BYTES * 2 {
        text.len() / 2
    } else {
        MAX_CHUNK_BYTES
    };
    let split = text.as_bytes()[CHUNK_BASE..max_split]
        .iter()
        .rposition(|&b| b == b'\n')
        .map(|rel| CHUNK_BASE + rel + 1)
        .unwrap_or_else(|| text.floor_char_boundary(max_split));
    text.split_at(split)
}

/// 向正在构建的 `SumTree<Chunk>` 追加文本，自动拆分超长文本并与尾块合并过短块。
fn push_str(tree: &mut SumTree<Chunk>, mut text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = tree.last()
        && last.len() < CHUNK_BASE
    {
        let prefix_budget = MAX_CHUNK_BYTES - last.len();
        let mut take = text.len().min(prefix_budget);
        while take > 0 && !text.is_char_boundary(take) {
            take -= 1;
        }
        if take > 0 {
            let prefix = &text[..take];
            tree.update_last(
                |last_chunk| {
                    let mut combined = String::with_capacity(last_chunk.len() + prefix.len());
                    combined.push_str(last_chunk.as_str());
                    combined.push_str(prefix);
                    *last_chunk = Chunk::new(&combined);
                },
                (),
            );
            text = &text[take..];
        }
    }
    // 通过 SumTree::extend 批量填充叶节点，避免逐块 push 反复分配单元素临时树并沿右脊柱重建节点。
    tree.extend(
        std::iter::from_fn(|| {
            if text.is_empty() {
                return None;
            }
            let (head, tail) = split_chunk_prefix(text);
            text = tail;
            Some(Chunk::new(head))
        }),
        (),
    );
}

/// 合并拼接点上两个过短的相邻块，避免频繁编辑产生大量碎片叶子。
fn append_tree(target: &mut SumTree<Chunk>, suffix: SumTree<Chunk>) {
    if suffix.is_empty() {
        return;
    }
    if let (Some(last), Some(first)) = (target.last(), suffix.first())
        && last.len() + first.len() <= MAX_CHUNK_BYTES
    {
        let mut cursor = suffix.cursor::<Bytes>(());
        cursor.next();
        if let Some(first_chunk) = cursor.item() {
            let first_str = first_chunk.as_str();
            target.update_last(
                |last_chunk| {
                    let mut merged = String::with_capacity(last_chunk.len() + first_str.len());
                    merged.push_str(last_chunk.as_str());
                    merged.push_str(first_str);
                    *last_chunk = Chunk::new(&merged);
                },
                (),
            );
            cursor.next();
            let rest = cursor.suffix();
            target.append(rest, ());
            return;
        }
    }
    target.append(suffix, ());
}

/// 默认高性能文本存储后端（基于单棵 `SumTree<Chunk>`）。
#[derive(Debug, Clone)]
pub(crate) struct RopeStorage {
    text: RopeSnapshot,
}

impl RopeStorage {
    /// 调用方已在 Buffer 构造入口规范化为 LF；后续写入只接受 EditList。
    pub(crate) fn new(text: String) -> Self {
        let mut chunks = SumTree::new(());
        push_str(&mut chunks, &text);
        Self {
            text: RopeSnapshot { chunks },
        }
    }

    pub(crate) fn read(&self) -> &RopeSnapshot {
        &self.text
    }

    /// 创建 O(1) 持久化不可变快照。
    pub(crate) fn snapshot(&self) -> RopeSnapshot {
        self.text.clone()
    }

    /// 把有序且不重叠的编辑列表原子应用到当前存储。
    ///
    /// 先完成全部可失败的字节边界预检，再单遍正向拼接新树；未受影响的子树 O(log n) 共享。
    pub(crate) fn apply_edit_list(&mut self, edits: &EditList) -> TextResult<()> {
        for edit in edits.as_slice() {
            self.text.validate_byte_range(edit.range())?;
        }
        if edits.is_empty() {
            return Ok(());
        }

        let old_chunks = &self.text.chunks;
        let mut new_chunks = SumTree::new(());
        let mut cursor = old_chunks.cursor::<Bytes>(());
        let mut old_pos = 0usize;

        for edit in edits.as_slice() {
            let start = edit.range().start().get();
            let end = edit.range().end().get();

            // 1. 保留 old_pos..start 的旧文本（中间整块直接子树切片共享）
            if start > old_pos {
                self.copy_range_into(&mut cursor, old_pos, start, &mut new_chunks);
            }

            // 2. 插入替换文本
            push_str(&mut new_chunks, edit.replacement());

            // 3. 跳过被替换区间 start..end
            old_pos = end;
        }

        let total = old_chunks.summary().len;
        if old_pos < total {
            self.copy_range_into(&mut cursor, old_pos, total, &mut new_chunks);
        }

        drop(cursor);
        self.text = RopeSnapshot { chunks: new_chunks };
        Ok(())
    }

    /// 将旧树 `[from, to)` 区间追加到 `target`；首尾不完整块切片复制，中间完整子树直接共享。
    fn copy_range_into(
        &self,
        cursor: &mut Cursor<'_, 'static, Chunk, Bytes>,
        from: usize,
        to: usize,
        target: &mut SumTree<Chunk>,
    ) {
        if from >= to {
            return;
        }
        cursor.seek(&Bytes(from), Bias::Right);
        let Some(first_chunk) = cursor.item() else {
            return;
        };
        let chunk_start = cursor.start().0;
        let local_start = from - chunk_start;
        let chunk_end = chunk_start + first_chunk.len();

        if to <= chunk_end {
            push_str(target, &first_chunk.as_str()[local_start..to - chunk_start]);
            return;
        }

        if local_start > 0 {
            push_str(target, &first_chunk.as_str()[local_start..]);
            cursor.next();
        }

        // 中间完整子树直接 O(log n) 共享切片，停在包含 `to` 的块起点（或精确等于 `to`）。
        let middle = cursor.slice(&Bytes(to), Bias::Left);
        append_tree(target, middle);

        // 若 `to` 落在当前块内部，补齐头部残片。
        if let Some(tail_chunk) = cursor.item() {
            let tail_start = cursor.start().0;
            if to > tail_start {
                push_str(target, &tail_chunk.as_str()[..to - tail_start]);
            }
        }
    }
}

/// 基于 `SumTree<Chunk>` 的 O(1) 不可变文本快照。
#[derive(Debug, Clone)]
pub struct RopeSnapshot {
    chunks: SumTree<Chunk>,
}

impl RopeSnapshot {
    fn summary(&self) -> TextSummary {
        *self.chunks.summary()
    }

    fn is_utf8_char_boundary(&self, byte_offset: usize) -> bool {
        let len = self.summary().len;
        if byte_offset == 0 || byte_offset == len {
            return true;
        }
        if byte_offset > len {
            return false;
        }
        let mut cursor = self.chunks.cursor::<Bytes>(());
        cursor.seek(&Bytes(byte_offset), Bias::Right);
        let Some(chunk) = cursor.item() else {
            return false;
        };
        chunk
            .as_str()
            .is_char_boundary(byte_offset - cursor.start().0)
    }

    fn validate_byte_offset(&self, offset: ByteOffset) -> TextResult<()> {
        let byte_offset = offset.get();
        if byte_offset > self.summary().len {
            return Err(CoordinateError::OutOfBounds(offset).into());
        }
        if !self.is_utf8_char_boundary(byte_offset) {
            return Err(CoordinateError::InvalidByteBoundary(offset).into());
        }
        Ok(())
    }

    fn validate_byte_range(&self, range: TextRange) -> TextResult<()> {
        if range.end().get() > self.summary().len {
            return Err(EditError::RangeOutOfBounds { range }.into());
        }
        if !self.is_utf8_char_boundary(range.start().get()) {
            return Err(CoordinateError::InvalidByteBoundary(range.start()).into());
        }
        if !self.is_utf8_char_boundary(range.end().get()) {
            return Err(CoordinateError::InvalidByteBoundary(range.end()).into());
        }
        Ok(())
    }

    /// 内部无校验查找包含 `byte_offset`（`< len_bytes`）的 chunk 与其起始字节。
    fn raw_chunk_at_byte(&self, byte_offset: usize) -> (&str, usize) {
        let len = self.summary().len;
        if len == 0 || byte_offset >= len {
            return ("", len);
        }
        let mut cursor = self.chunks.cursor::<Bytes>(());
        cursor.seek(&Bytes(byte_offset), Bias::Right);
        match cursor.item() {
            Some(chunk) => (chunk.as_str(), cursor.start().0),
            None => ("", len),
        }
    }

    /// 返回包含给定 byte offset 的 chunk 与该 chunk 在全文里的起点。
    pub(crate) fn chunk_at_byte(&self, offset: ByteOffset) -> TextResult<(&str, ByteOffset)> {
        self.validate_byte_offset(offset)?;
        let (chunk, start) = self.raw_chunk_at_byte(offset.get());
        Ok((chunk, ByteOffset::new(start)))
    }

    /// O(log n) 聚合快照字节区间覆盖文本的多维摘要（只扫描首尾残块，中间子树直接读摘要）。
    pub(crate) fn text_summary_for_range(&self, range: TextRange) -> TextResult<TextSummary> {
        self.validate_byte_range(range)?;
        let start = range.start().get();
        let end = range.end().get();
        if start == end {
            return Ok(TextSummary::default());
        }
        let mut cursor = self.chunks.cursor::<Bytes>(());
        cursor.seek(&Bytes(start), Bias::Right);
        let Some(first_chunk) = cursor.item() else {
            return Ok(TextSummary::default());
        };
        let first_start = cursor.start().0;
        let first_end = first_start + first_chunk.len();
        if end <= first_end {
            return Ok(TextSummary::from(
                &first_chunk.as_str()[start - first_start..end - first_start],
            ));
        }

        let mut summary = TextSummary::from(&first_chunk.as_str()[start - first_start..]);
        cursor.next();
        if cursor.start().0 < end {
            let middle = cursor.summary::<Bytes, TextSummary>(&Bytes(end), Bias::Left);
            summary += middle;
        }
        if let Some(last_chunk) = cursor.item() {
            let last_start = cursor.start().0;
            if end > last_start {
                summary += TextSummary::from(&last_chunk.as_str()[..end - last_start]);
            }
        }
        Ok(summary)
    }

    /// 指定行（已校验 `< line_count`）的起始 `(byte_offset, char_offset)`。
    fn line_start_offsets(&self, line: usize) -> (usize, usize) {
        if line == 0 {
            return (0, 0);
        }
        let mut cursor = self
            .chunks
            .cursor::<Dimensions<Lines, Dimensions<Bytes, Chars>>>(());
        cursor.seek(&Lines(line - 1), Bias::Right);
        let Some(chunk) = cursor.item() else {
            let s = self.summary();
            return (s.len, s.chars);
        };
        let mut lines_seen = cursor.start().0.0;
        let base_bytes = cursor.start().1.0.0;
        let base_chars = cursor.start().1.1.0;
        let mut local_chars = 0usize;
        for (byte_idx, ch) in chunk.as_str().char_indices() {
            local_chars += 1;
            if ch == '\n' {
                lines_seen += 1;
                if lines_seen == line {
                    return (base_bytes + byte_idx + 1, base_chars + local_chars);
                }
            }
        }
        let s = self.summary();
        (s.len, s.chars)
    }

    /// 内部定位：已知合法 `byte_offset`，返回 `(line, char_offset)`。
    fn byte_to_line_and_char(&self, byte_offset: usize) -> (usize, usize) {
        let s = self.summary();
        if byte_offset == s.len {
            return (s.lines, s.chars);
        }
        let mut cursor = self
            .chunks
            .cursor::<Dimensions<Bytes, Dimensions<Chars, Lines>>>(());
        cursor.seek(&Bytes(byte_offset), Bias::Right);
        let Some(chunk) = cursor.item() else {
            return (s.lines, s.chars);
        };
        let local = byte_offset - cursor.start().0.0;
        let prefix = &chunk.as_str()[..local];
        let mut chars = cursor.start().1.0.0;
        let mut lines = cursor.start().1.1.0;
        for ch in prefix.chars() {
            chars += 1;
            if ch == '\n' {
                lines += 1;
            }
        }
        (lines, chars)
    }

    /// 内部定位：已知合法 `char_offset <= len_chars`，返回 `(byte_offset, line)`。
    fn char_to_byte_and_line(&self, char_offset: usize) -> (usize, usize) {
        let s = self.summary();
        if char_offset == s.chars {
            return (s.len, s.lines);
        }
        let mut cursor = self
            .chunks
            .cursor::<Dimensions<Chars, Dimensions<Bytes, Lines>>>(());
        cursor.seek(&Chars(char_offset), Bias::Right);
        let Some(chunk) = cursor.item() else {
            return (s.len, s.lines);
        };
        let target_local_chars = char_offset - cursor.start().0.0;
        let base_bytes = cursor.start().1.0.0;
        let mut lines = cursor.start().1.1.0;
        for (seen, (byte_idx, ch)) in chunk.as_str().char_indices().enumerate() {
            if seen == target_local_chars {
                return (base_bytes + byte_idx, lines);
            }
            if ch == '\n' {
                lines += 1;
            }
        }
        (base_bytes + chunk.len(), lines)
    }

    fn line_content_end_char(&self, line_start: usize, next_line_start: usize) -> usize {
        if next_line_start <= line_start {
            return next_line_start;
        }
        if self.char_at(CharOffset::new(next_line_start - 1)) == Some('\n') {
            next_line_start - 1
        } else {
            next_line_start
        }
    }
}

/// 零拷贝字节区间 chunk 迭代器。
struct RopeChunks<'a> {
    cursor: Cursor<'a, 'static, Chunk, Bytes>,
    range_start: usize,
    range_end: usize,
}

impl<'a> Iterator for RopeChunks<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if self.range_start >= self.range_end {
            return None;
        }
        let chunk = self.cursor.item()?;
        let chunk_start = self.cursor.start().0;
        let chunk_end = chunk_start + chunk.len();
        if chunk_start >= self.range_end {
            return None;
        }
        let slice_start = self.range_start.saturating_sub(chunk_start);
        let slice_end = self.range_end.min(chunk_end) - chunk_start;
        self.range_start = self.range_end.min(chunk_end);
        self.cursor.next();
        Some(&chunk.as_str()[slice_start..slice_end])
    }
}

impl TextRead for RopeSnapshot {
    fn slice_text(&self, range: TextRange) -> TextResult<Cow<'_, str>> {
        self.validate_byte_range(range)?;
        let start = range.start().get();
        let end = range.end().get();
        if start == end {
            return Ok(Cow::Borrowed(""));
        }
        let (first_chunk, chunk_start) = self.raw_chunk_at_byte(start);
        let local_start = start - chunk_start;
        if end <= chunk_start + first_chunk.len() {
            return Ok(Cow::Borrowed(&first_chunk[local_start..end - chunk_start]));
        }
        let mut out = String::with_capacity(end - start);
        for chunk in self.chunks(range)? {
            out.push_str(chunk);
        }
        Ok(Cow::Owned(out))
    }

    fn chunks(&self, range: TextRange) -> TextResult<impl Iterator<Item = &str> + '_> {
        self.validate_byte_range(range)?;
        let start = range.start().get();
        let end = range.end().get();
        let mut cursor = self.chunks.cursor::<Bytes>(());
        if start < end {
            cursor.seek(&Bytes(start), Bias::Right);
        }
        Ok(RopeChunks {
            cursor,
            range_start: start,
            range_end: end,
        })
    }

    fn len_bytes(&self) -> ByteOffset {
        ByteOffset::new(self.summary().len)
    }

    fn len_chars(&self) -> CharOffset {
        CharOffset::new(self.summary().chars)
    }

    fn line_count(&self) -> usize {
        self.summary().lines + 1
    }

    fn line_start(&self, line: Line) -> TextResult<ByteOffset> {
        if line.get() >= self.line_count() {
            return Err(CoordinateError::LineOutOfBounds(line).into());
        }
        Ok(ByteOffset::new(self.line_start_offsets(line.get()).0))
    }

    fn byte_to_position(&self, offset: ByteOffset) -> TextResult<Position> {
        self.validate_byte_offset(offset)?;
        let (line_idx, char_offset) = self.byte_to_line_and_char(offset.get());
        let (_, line_char_start) = self.line_start_offsets(line_idx);
        Ok(Position::new(
            Line::new(line_idx),
            LogicalColumn::new(char_offset - line_char_start),
        ))
    }

    fn byte_to_line(&self, offset: ByteOffset) -> TextResult<Line> {
        self.validate_byte_offset(offset)?;
        let (line_idx, _) = self.byte_to_line_and_char(offset.get());
        Ok(Line::new(line_idx))
    }

    fn position_to_byte(&self, position: Position) -> TextResult<ByteOffset> {
        let char_offset = self.position_to_char(position)?;
        self.char_to_byte(char_offset)
    }

    fn char_to_position(&self, offset: CharOffset) -> TextResult<Position> {
        let char_offset = offset.get();
        if char_offset > self.summary().chars {
            return Err(CoordinateError::CharOutOfBounds(offset).into());
        }
        let (_, line_idx) = self.char_to_byte_and_line(char_offset);
        let (_, line_char_start) = self.line_start_offsets(line_idx);
        Ok(Position::new(
            Line::new(line_idx),
            LogicalColumn::new(char_offset - line_char_start),
        ))
    }

    fn position_to_char(&self, position: Position) -> TextResult<CharOffset> {
        let line = position.line();
        let column = position.column().get();
        let line_count = self.line_count();
        if line.get() >= line_count {
            return Err(CoordinateError::LineOutOfBounds(line).into());
        }
        let (_, line_start) = self.line_start_offsets(line.get());
        let next_line_start = if line.get() + 1 < line_count {
            self.line_start_offsets(line.get() + 1).1
        } else {
            self.summary().chars
        };
        let line_content_end = self.line_content_end_char(line_start, next_line_start);
        if column <= line_content_end - line_start {
            return Ok(CharOffset::new(line_start + column));
        }
        Err(CoordinateError::CharOutOfBounds(CharOffset::new(line_content_end)).into())
    }

    fn char_at(&self, offset: CharOffset) -> Option<char> {
        let char_offset = offset.get();
        if char_offset >= self.summary().chars {
            return None;
        }
        let mut cursor = self.chunks.cursor::<Chars>(());
        cursor.seek(&Chars(char_offset), Bias::Right);
        let chunk = cursor.item()?;
        chunk.as_str().chars().nth(char_offset - cursor.start().0)
    }

    fn char_at_byte(&self, offset: ByteOffset) -> Option<char> {
        let byte_offset = offset.get();
        if byte_offset >= self.summary().len {
            return None;
        }
        let (chunk, chunk_start) = self.raw_chunk_at_byte(byte_offset);
        let local = byte_offset - chunk_start;
        if !chunk.is_char_boundary(local) {
            return None;
        }
        chunk[local..].chars().next()
    }

    fn byte_to_char(&self, offset: ByteOffset) -> TextResult<CharOffset> {
        self.validate_byte_offset(offset)?;
        let (_, char_offset) = self.byte_to_line_and_char(offset.get());
        Ok(CharOffset::new(char_offset))
    }

    fn char_to_byte(&self, offset: CharOffset) -> TextResult<ByteOffset> {
        let char_offset = offset.get();
        if char_offset > self.summary().chars {
            return Err(CoordinateError::CharOutOfBounds(offset).into());
        }
        let (byte_offset, _) = self.char_to_byte_and_line(char_offset);
        Ok(ByteOffset::new(byte_offset))
    }

    fn byte_to_utf16_cu(&self, offset: ByteOffset) -> TextResult<Utf16Offset> {
        self.validate_byte_offset(offset)?;
        let byte_offset = offset.get();
        let s = self.summary();
        if byte_offset == s.len {
            return Ok(Utf16Offset::new(s.len_utf16));
        }
        let mut cursor = self.chunks.cursor::<Dimensions<Bytes, Utf16>>(());
        cursor.seek(&Bytes(byte_offset), Bias::Right);
        let Some(chunk) = cursor.item() else {
            return Ok(Utf16Offset::new(s.len_utf16));
        };
        let local = byte_offset - cursor.start().0.0;
        let mut utf16 = cursor.start().1.0;
        for ch in chunk.as_str()[..local].chars() {
            utf16 += ch.len_utf16();
        }
        Ok(Utf16Offset::new(utf16))
    }

    fn utf16_cu_to_byte(&self, offset: Utf16Offset) -> TextResult<ByteOffset> {
        let target = offset.get();
        let s = self.summary();
        if target > s.len_utf16 {
            return Err(CoordinateError::Utf16OffsetOutOfBounds(offset).into());
        }
        if target == s.len_utf16 {
            return Ok(ByteOffset::new(s.len));
        }
        let mut cursor = self.chunks.cursor::<Dimensions<Utf16, Bytes>>(());
        cursor.seek(&Utf16(target), Bias::Right);
        let Some(chunk) = cursor.item() else {
            return Ok(ByteOffset::new(s.len));
        };
        let mut utf16 = cursor.start().0.0;
        let base_bytes = cursor.start().1.0;
        for (byte_idx, ch) in chunk.as_str().char_indices() {
            if utf16 == target {
                return Ok(ByteOffset::new(base_bytes + byte_idx));
            }
            utf16 += ch.len_utf16();
            if utf16 > target {
                return Err(CoordinateError::InvalidUtf16Boundary(offset).into());
            }
        }
        if utf16 == target {
            Ok(ByteOffset::new(base_bytes + chunk.len()))
        } else {
            Err(CoordinateError::InvalidUtf16Boundary(offset).into())
        }
    }

    fn is_grapheme_boundary(&self, offset: ByteOffset) -> TextResult<bool> {
        self.validate_byte_offset(offset)?;
        let byte_offset = offset.get();
        let len = self.summary().len;
        let mut cursor = GraphemeCursor::new(byte_offset, len, true);
        let (mut chunk, mut chunk_start) = if byte_offset < len {
            self.raw_chunk_at_byte(byte_offset)
        } else if byte_offset == 0 {
            ("", 0)
        } else {
            self.raw_chunk_at_byte(byte_offset.saturating_sub(1))
        };

        loop {
            match cursor.is_boundary(chunk, chunk_start) {
                Ok(result) => return Ok(result),
                Err(GraphemeIncomplete::PreContext(context_offset)) => {
                    let (context_chunk, context_start) =
                        self.raw_chunk_at_byte(context_offset.saturating_sub(1));
                    cursor.provide_context(context_chunk, context_start);
                }
                Err(GraphemeIncomplete::PrevChunk) => {
                    if chunk_start == 0 {
                        return Ok(true);
                    }
                    let (prev_chunk, prev_start) = self.raw_chunk_at_byte(chunk_start - 1);
                    chunk = prev_chunk;
                    chunk_start = prev_start;
                }
                Err(GraphemeIncomplete::NextChunk) => {
                    let next_start = chunk_start + chunk.len();
                    if next_start >= len {
                        return Ok(true);
                    }
                    let (next_chunk, next_chunk_start) = self.raw_chunk_at_byte(next_start);
                    chunk = next_chunk;
                    chunk_start = next_chunk_start;
                }
                Err(GraphemeIncomplete::InvalidOffset) => {
                    return Err(CoordinateError::InvalidGraphemeBoundary(offset).into());
                }
            }
        }
    }

    fn previous_grapheme_boundary(&self, offset: ByteOffset) -> TextResult<ByteOffset> {
        self.validate_byte_offset(offset)?;
        let byte_offset = offset.get();
        let len = self.summary().len;
        let mut cursor = GraphemeCursor::new(byte_offset, len, true);
        let (mut chunk, mut chunk_start) = if byte_offset < len {
            self.raw_chunk_at_byte(byte_offset)
        } else if byte_offset == 0 {
            ("", 0)
        } else {
            self.raw_chunk_at_byte(byte_offset.saturating_sub(1))
        };

        loop {
            match cursor.prev_boundary(chunk, chunk_start) {
                Ok(Some(boundary)) => return Ok(ByteOffset::new(boundary)),
                Ok(None) => return Ok(ByteOffset::ZERO),
                Err(GraphemeIncomplete::PreContext(context_offset)) => {
                    let (context_chunk, context_start) =
                        self.raw_chunk_at_byte(context_offset.saturating_sub(1));
                    cursor.provide_context(context_chunk, context_start);
                }
                Err(GraphemeIncomplete::PrevChunk) => {
                    if chunk_start == 0 {
                        return Ok(ByteOffset::ZERO);
                    }
                    let (prev_chunk, prev_start) = self.raw_chunk_at_byte(chunk_start - 1);
                    chunk = prev_chunk;
                    chunk_start = prev_start;
                }
                Err(GraphemeIncomplete::NextChunk) => {
                    let next_start = chunk_start + chunk.len();
                    if next_start >= len {
                        return Ok(ByteOffset::new(len));
                    }
                    let (next_chunk, next_chunk_start) = self.raw_chunk_at_byte(next_start);
                    chunk = next_chunk;
                    chunk_start = next_chunk_start;
                }
                Err(GraphemeIncomplete::InvalidOffset) => {
                    return Err(CoordinateError::InvalidGraphemeBoundary(offset).into());
                }
            }
        }
    }

    fn next_grapheme_boundary(&self, offset: ByteOffset) -> TextResult<ByteOffset> {
        self.validate_byte_offset(offset)?;
        let byte_offset = offset.get();
        let len = self.summary().len;
        let mut cursor = GraphemeCursor::new(byte_offset, len, true);
        let (mut chunk, mut chunk_start) = if byte_offset < len {
            self.raw_chunk_at_byte(byte_offset)
        } else if byte_offset == 0 {
            ("", 0)
        } else {
            self.raw_chunk_at_byte(byte_offset.saturating_sub(1))
        };

        loop {
            match cursor.next_boundary(chunk, chunk_start) {
                Ok(Some(boundary)) => return Ok(ByteOffset::new(boundary)),
                Ok(None) => return Ok(ByteOffset::new(len)),
                Err(GraphemeIncomplete::PreContext(context_offset)) => {
                    let (context_chunk, context_start) =
                        self.raw_chunk_at_byte(context_offset.saturating_sub(1));
                    cursor.provide_context(context_chunk, context_start);
                }
                Err(GraphemeIncomplete::PrevChunk) => {
                    if chunk_start == 0 {
                        return Ok(ByteOffset::ZERO);
                    }
                    let (prev_chunk, prev_start) = self.raw_chunk_at_byte(chunk_start - 1);
                    chunk = prev_chunk;
                    chunk_start = prev_start;
                }
                Err(GraphemeIncomplete::NextChunk) => {
                    let next_start = chunk_start + chunk.len();
                    if next_start >= len {
                        return Ok(ByteOffset::new(len));
                    }
                    let (next_chunk, next_chunk_start) = self.raw_chunk_at_byte(next_start);
                    chunk = next_chunk;
                    chunk_start = next_chunk_start;
                }
                Err(GraphemeIncomplete::InvalidOffset) => {
                    return Err(CoordinateError::InvalidGraphemeBoundary(offset).into());
                }
            }
        }
    }
}
