//! 组合文档坐标、摘要与 SumTree 维度／寻址实现。

use std::ops::{Add, AddAssign, Sub, SubAssign};

use sum_tree::{ContextLessSummary, Dimension, Item};

use super::*;

/// 组合文本的多维长度摘要，对应 MBTextSummary。
///
/// 字节、Unicode scalar、UTF-16 code unit 与逻辑行来自同一份文本；
/// 组合文档据此在 O(log n) 内完成 seek 与坐标换算。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MBTextSummary {
    /// UTF-8 字节数。
    pub len: usize,
    /// Unicode scalar 数。
    pub chars: usize,
    /// UTF-16 code unit 数。
    pub len_utf16: usize,
    /// 逻辑行数（换行符数）。
    pub lines: usize,
    /// 第一行的 Unicode scalar 数。
    pub first_line_chars: usize,
    /// 最后一行的字节列；摘要拼接时不与总长度混用。
    pub last_line_len: usize,
    /// 最后一行的 Unicode scalar 列。
    pub last_line_chars: usize,
    /// 最长行的相对行号；并列时取更早的行。
    pub longest_row: usize,
    /// 最长行的 Unicode scalar 数。
    pub longest_row_chars: usize,
}

impl MBTextSummary {
    pub(super) const fn newline() -> Self {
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
}

impl AddAssign for MBTextSummary {
    /// 并接两个摘要；语义与 zcv_text::TextSummary 的 join 完全一致。
    ///
    /// 拼接点两侧的行会合并成候选最长行；行宽维度不可通过减法得到，只能由两端摘要派生。
    fn add_assign(&mut self, other: Self) {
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

/// 输入（未删除拼接）坐标偏移，对应 `ExcerptOffset`。
///
/// 它度量基础 excerpts 拼接文本中的位置，与输出 `MultiBufferOffset` 是不同坐标空间；
/// 删除 hunk 只存在于输出，不能把两者当作同一个 `usize` 混用。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ExcerptOffset(pub(super) usize);

impl ExcerptOffset {
    pub(super) const fn new(value: usize) -> Self {
        Self(value)
    }

    pub(super) const fn get(self) -> usize {
        self.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ExcerptSummary {
    pub(super) text: MBTextSummary,
    pub(super) count: usize,
    pub(super) path_key: PathKey,
    pub(super) max_anchor: Option<(Option<EntityId>, Anchor)>,
}

impl ContextLessSummary for ExcerptSummary {
    fn zero() -> Self {
        Self::default()
    }

    fn add_summary(&mut self, summary: &Self) {
        self.text += summary.text;
        self.count += summary.count;
        self.path_key = summary.path_key.clone();
        self.max_anchor = summary.max_anchor;
    }
}

/// 输入窗口与输出文本独立分段的变换摘要。
/// 删除变换的输入摘要为空，内容变换的输入、输出摘要相同。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DiffTransformSummary {
    pub(super) input: MBTextSummary,
    pub(super) output: MBTextSummary,
    pub(super) count: usize,
}

impl ContextLessSummary for DiffTransformSummary {
    fn zero() -> Self {
        Self::default()
    }

    fn add_summary(&mut self, summary: &Self) {
        self.input += summary.input;
        self.output += summary.output;
        self.count += summary.count;
    }
}

impl Item for Excerpt {
    type Summary = ExcerptSummary;

    /// 输入摘要包含源内容和稳定的结构分隔换行；内容变换原样传递完整输入。
    fn summary(&self, _cx: ()) -> Self::Summary {
        ExcerptSummary {
            text: self.output_text_summary(),
            count: 1,
            path_key: self.path.clone(),
            max_anchor: Some((self.source_id, self.source_range.end)),
        }
    }
}

impl Item for DiffTransform {
    type Summary = DiffTransformSummary;

    fn summary(&self, _cx: ()) -> Self::Summary {
        // 用节点自身的内容摘要（内容长度 + 是否补合成换行）描述子树，不依赖其在文档中的绝对输出坐标；
        // 按路径 splice 时下游节点无需重算。
        self.transform_summary().clone()
    }
}

impl Dimension<'_, ExcerptSummary> for PathKey {
    fn zero(_: ()) -> Self {
        Self::min()
    }

    fn add_summary(&mut self, summary: &ExcerptSummary, _: ()) {
        *self = summary.path_key.clone();
    }
}

impl SeekTarget<'_, ExcerptSummary, ExcerptSummary> for PathKey {
    fn cmp(&self, cursor_location: &ExcerptSummary, _: ()) -> Ordering {
        Ord::cmp(self, &cursor_location.path_key)
    }
}

/// 组合文本的字节偏移。
///
/// 与源文档的 ByteOffset 是不同坐标空间：
/// 源偏移由各源快照解释，组合偏移由 MultiBufferSnapshot 解释，二者不得互相直接传递。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MultiBufferOffset(pub usize);

impl MultiBufferOffset {
    pub const ZERO: Self = Self(0);

    pub const fn new(value: usize) -> Self {
        Self(value)
    }

    pub const fn get(self) -> usize {
        self.0
    }

    pub fn checked_add(self, rhs: usize) -> Option<Self> {
        self.0.checked_add(rhs).map(Self)
    }

    pub fn checked_sub(self, rhs: usize) -> Option<Self> {
        self.0.checked_sub(rhs).map(Self)
    }

    pub fn saturating_add(self, rhs: usize) -> Self {
        Self(self.0.saturating_add(rhs))
    }

    pub fn saturating_sub(self, rhs: usize) -> Self {
        Self(self.0.saturating_sub(rhs))
    }
}

impl From<usize> for MultiBufferOffset {
    fn from(value: usize) -> Self {
        Self(value)
    }
}

impl From<ByteOffset> for MultiBufferOffset {
    fn from(value: ByteOffset) -> Self {
        Self(value.get())
    }
}

impl From<MultiBufferOffset> for ByteOffset {
    fn from(value: MultiBufferOffset) -> Self {
        ByteOffset::new(value.get())
    }
}

impl From<MultiBufferOffset> for usize {
    fn from(value: MultiBufferOffset) -> Self {
        value.get()
    }
}

impl Dimension<'_, DiffTransformSummary> for MultiBufferOffset {
    fn zero(_: ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &DiffTransformSummary, _: ()) {
        self.0 += summary.output.len;
    }
}

/// 组合文本中的半开字节区间。
///
/// 与源文档的 TextRange 是不同坐标空间；两者只能通过显式转换跨越协议边界。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MultiBufferRange {
    pub(super) start: MultiBufferOffset,
    pub(super) end: MultiBufferOffset,
}

impl MultiBufferRange {
    pub fn new(
        start: impl Into<MultiBufferOffset>,
        end: impl Into<MultiBufferOffset>,
    ) -> TextResult<Self> {
        let (start, end) = (start.into(), end.into());
        if start > end {
            return Err(CoordinateError::InvalidRange {
                start: ByteOffset::new(start.get()),
                end: ByteOffset::new(end.get()),
            }
            .into());
        }
        Ok(Self { start, end })
    }

    pub const fn start(self) -> MultiBufferOffset {
        self.start
    }

    pub const fn end(self) -> MultiBufferOffset {
        self.end
    }

    pub fn len(self) -> usize {
        self.end.get() - self.start.get()
    }

    pub fn is_empty(self) -> bool {
        self.start == self.end
    }

    pub fn contains(self, point: MultiBufferOffset) -> bool {
        self.start <= point && point < self.end
    }
}

impl From<MultiBufferRange> for TextRange {
    fn from(range: MultiBufferRange) -> Self {
        TextRange::new(
            ByteOffset::new(range.start().get()),
            ByteOffset::new(range.end().get()),
        )
        .expect("组合范围必须正序")
    }
}

impl From<TextRange> for MultiBufferRange {
    fn from(range: TextRange) -> Self {
        Self {
            start: MultiBufferOffset::new(range.start().get()),
            end: MultiBufferOffset::new(range.end().get()),
        }
    }
}

impl From<Range<MultiBufferOffset>> for MultiBufferRange {
    fn from(range: Range<MultiBufferOffset>) -> Self {
        Self {
            start: range.start,
            end: range.end,
        }
    }
}

/// 组合坐标的算术：与裸长度运算只在明确坐标维度内进行。
macro_rules! impl_offset_ops {
    ($name:ident) => {
        impl Add<usize> for $name {
            type Output = Self;
            fn add(self, rhs: usize) -> Self {
                Self(self.0 + rhs)
            }
        }
        impl Sub<usize> for $name {
            type Output = Self;
            fn sub(self, rhs: usize) -> Self {
                Self(self.0 - rhs)
            }
        }
        impl Sub for $name {
            type Output = usize;
            fn sub(self, rhs: Self) -> usize {
                self.0 - rhs.0
            }
        }
        impl AddAssign<usize> for $name {
            fn add_assign(&mut self, rhs: usize) {
                self.0 += rhs;
            }
        }
        impl SubAssign<usize> for $name {
            fn sub_assign(&mut self, rhs: usize) {
                self.0 -= rhs;
            }
        }
    };
}

impl_offset_ops!(MultiBufferOffset);
impl_offset_ops!(MultiBufferCharOffset);
impl_offset_ops!(MultiBufferOffsetUtf16);

/// 组合输出 Unicode scalar 偏移维度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct MultiBufferCharOffset(pub(super) usize);

impl Dimension<'_, DiffTransformSummary> for MultiBufferCharOffset {
    fn zero(_: ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &DiffTransformSummary, _: ()) {
        self.0 += summary.output.chars;
    }
}

/// 组合输出 UTF-16 code unit 偏移维度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct MultiBufferOffsetUtf16(pub(super) usize);

impl Dimension<'_, DiffTransformSummary> for MultiBufferOffsetUtf16 {
    fn zero(_: ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &DiffTransformSummary, _: ()) {
        self.0 += summary.output.len_utf16;
    }
}

/// 同时组合输入、输出的文本坐标；
/// 节点序号只用于变换遍历，逻辑身份来自 excerpt 游标。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct MappingPosition {
    pub(super) bytes: usize,
    pub(super) chars: usize,
    pub(super) utf16: usize,
    pub(super) lines: usize,
    pub(super) column_bytes: usize,
    pub(super) column_chars: usize,
    pub(super) index: usize,
    pub(super) input_item_index: usize,
    pub(super) input_offset: ExcerptOffset,
    pub(super) input_lines: usize,
    pub(super) input_text: MBTextSummary,
}

impl Dimension<'_, DiffTransformSummary> for MappingPosition {
    fn zero(_: ()) -> Self {
        Self::default()
    }

    fn add_summary(&mut self, summary: &DiffTransformSummary, _: ()) {
        self.bytes += summary.output.len;
        self.chars += summary.output.chars;
        self.utf16 += summary.output.len_utf16;
        if summary.output.lines > 0 {
            self.column_bytes = summary.output.last_line_len;
            self.column_chars = summary.output.last_line_chars;
        } else {
            self.column_bytes += summary.output.last_line_len;
            self.column_chars += summary.output.last_line_chars;
        }
        self.lines += summary.output.lines;
        self.index += summary.count;
        self.input_lines += summary.input.lines;
        self.input_text += summary.input;
        self.input_offset = ExcerptOffset::new(self.input_offset.get() + summary.input.len);
    }
}

impl SeekTarget<'_, DiffTransformSummary, MappingPosition> for MultiBufferOffset {
    fn cmp(&self, cursor_location: &MappingPosition, _: ()) -> Ordering {
        Ord::cmp(&self.0, &cursor_location.bytes)
    }
}

impl SeekTarget<'_, ExcerptSummary, ExcerptSummary> for Position {
    fn cmp(&self, at: &ExcerptSummary, _: ()) -> Ordering {
        Ord::cmp(
            &(self.line().get(), self.column().get()),
            &(at.text.lines, at.text.last_line_chars),
        )
    }
}
impl SeekTarget<'_, ExcerptSummary, ExcerptSummary> for MultiBufferCharOffset {
    fn cmp(&self, at: &ExcerptSummary, _: ()) -> Ordering {
        Ord::cmp(&self.0, &at.text.chars)
    }
}
impl SeekTarget<'_, ExcerptSummary, ExcerptSummary> for MultiBufferOffsetUtf16 {
    fn cmp(&self, at: &ExcerptSummary, _: ()) -> Ordering {
        Ord::cmp(&self.0, &at.text.len_utf16)
    }
}

impl SeekTarget<'_, DiffTransformSummary, MappingPosition> for Position {
    fn cmp(&self, at: &MappingPosition, _: ()) -> Ordering {
        Ord::cmp(
            &(self.line().get(), self.column().get()),
            &(at.lines, at.column_chars),
        )
    }
}

impl SeekTarget<'_, DiffTransformSummary, MappingPosition> for MultiBufferCharOffset {
    fn cmp(&self, cursor_location: &MappingPosition, _: ()) -> Ordering {
        Ord::cmp(&self.0, &cursor_location.chars)
    }
}

impl SeekTarget<'_, DiffTransformSummary, MappingPosition> for MultiBufferOffsetUtf16 {
    fn cmp(&self, cursor_location: &MappingPosition, _: ()) -> Ordering {
        Ord::cmp(&self.0, &cursor_location.utf16)
    }
}

impl SeekTarget<'_, DiffTransformSummary, MappingPosition> for ExcerptOffset {
    fn cmp(&self, cursor_location: &MappingPosition, _: ()) -> Ordering {
        Ord::cmp(&self.get(), &cursor_location.input_offset.get())
    }
}

pub(super) fn intern_path(
    path_keys: &mut Vec<PathKey>,
    path_key_indices: &mut HashMap<PathKey, PathKeyIndex>,
    path: &PathKey,
) -> PathKeyIndex {
    if let Some(index) = path_key_indices.get(path) {
        return *index;
    }
    let index = PathKeyIndex::new(path_keys.len() as u64);
    path_keys.push(path.clone());
    path_key_indices.insert(path.clone(), index);
    index
}

/// 比较源文本片段而非物理节点边界：hunk 装饰拆分内容节点不产生文本编辑。
pub(super) fn matching_projection_text(
    old: &OutputRegion,
    old_offset: usize,
    new: &OutputRegion,
    new_offset: usize,
) -> usize {
    if old.path != new.path || old.buffer_id != new.buffer_id {
        return 0;
    }
    let old_len = old.text_summary.len;
    let new_len = new.text_summary.len;
    let old_newline = old_offset == old_len;
    let new_newline = new_offset == new_len;
    if old_newline || new_newline {
        return usize::from(old_newline && new_newline && old.adds_newline && new.adds_newline);
    }
    if old.source_id != new.source_id
        || old.source_range.start.version() != new.source_range.start.version()
        || old.source_range.start().get() + old_offset
            != new.source_range.start().get() + new_offset
    {
        return 0;
    }
    (old_len - old_offset).min(new_len - new_offset)
}

/// 判断一次局部变换重算是否真的改变了组合文本，而不把 hunk 元数据变化当作编辑。
pub(super) fn projection_text_equal_in_ranges(
    old_cursor: &mut MultiBufferCursor<'_>,
    new_cursor: &mut MultiBufferCursor<'_>,
    old_range: MultiBufferRange,
    new_range: MultiBufferRange,
) -> bool {
    if old_range.len() != new_range.len() {
        return false;
    }
    old_cursor.seek(old_range.start().into(), Bias::Right);
    new_cursor.seek(new_range.start().into(), Bias::Right);
    let mut old_offset = old_range
        .start()
        .get()
        .saturating_sub(old_cursor.start().bytes);
    let mut new_offset = new_range
        .start()
        .get()
        .saturating_sub(new_cursor.start().bytes);
    let mut remaining = old_range.len();
    while remaining > 0 {
        let Some((old, _)) = old_cursor.item_counts() else {
            return false;
        };
        let Some((new, _)) = new_cursor.item_counts() else {
            return false;
        };
        if old_offset == old.text_summary.len + usize::from(old.adds_newline) {
            old_cursor.next();
            old_offset = 0;
            continue;
        }
        if new_offset == new.text_summary.len + usize::from(new.adds_newline) {
            new_cursor.next();
            new_offset = 0;
            continue;
        }
        let matched = matching_projection_text(&old, old_offset, &new, new_offset).min(remaining);
        if matched == 0 {
            return false;
        }
        remaining -= matched;
        old_offset += matched;
        new_offset += matched;
    }
    true
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TransformIndex(pub(super) usize);

impl SeekTarget<'_, DiffTransformSummary, MappingPosition> for TransformIndex {
    fn cmp(&self, cursor_location: &MappingPosition, _: ()) -> Ordering {
        Ord::cmp(&self.0, &cursor_location.index)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct ExcerptIndex(pub(super) usize);

impl SeekTarget<'_, ExcerptSummary, ExcerptSummary> for ExcerptIndex {
    fn cmp(&self, cursor_location: &ExcerptSummary, _: ()) -> Ordering {
        Ord::cmp(&self.0, &cursor_location.count)
    }
}
