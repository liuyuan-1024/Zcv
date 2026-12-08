//! 不可变 diff 快照、Hunk 模型与行级／词级 diff 计算。

use std::ops::Range;

use imara_diff::{Algorithm, Diff, InternedInput};
use sum_tree::{Item, SumTree};
use zcv_text::{
    Anchor, BufferVersion, ByteOffset, Line, Snapshot, TextRange,
    word_diff::{MAX_WORD_DIFF_BYTES, MAX_WORD_DIFF_LINES, word_diff_ranges},
};

/// hunk 变化类型（判定规则：旧侧空→Added、新侧空→Deleted）。
///
/// 由本层的行级 diff 计算产生，是编辑器、版本控制视图与 gutter 共用的稳定变化类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffHunkKind {
    /// 旧侧计数为 0（纯新增）。
    Added,
    /// 新旧两侧计数均非 0。
    Modified,
    /// 新侧计数为 0（纯删除）。
    Deleted,
}

/// 一个 hunk 在 working buffer 中的锚点定位。
///
/// hunk 的身份与定位都由 `buffer_range` 与 `diff_base_byte_range` 表达：
/// 前者随 buffer 编辑推进，后者是旧侧文本中的字节范围，直接用于生成确定的编辑。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    /// working buffer 中的半开源范围；两端均吸附到边界插入之前，Deleted 时为空范围。
    pub buffer_range: Range<Anchor>,
    /// base 文本中的字节范围。
    pub diff_base_byte_range: Range<usize>,
    pub kind: DiffHunkKind,
    /// 相对 index 参照的暂存语义；
    /// 由 snapshot 统一算好，显示层不再二次判定。
    pub staging: DiffHunkStaging,
    /// 新侧词级变化片段（working 锚点），按源顺序排列且互不重叠；无词级结果时为空。
    pub buffer_word_diffs: Vec<Range<Anchor>>,
    /// 旧侧词级变化片段（相对 `diff_base_byte_range.start` 的字节偏移），按源顺序排列且互不重叠。
    pub base_word_diffs: Vec<Range<usize>>,
}

/// 将行级 diff 的字节边界转换为文本行边界。
///
/// 终止换行后的 EOF 对应新增的空编辑器行，但不属于行级 diff 的内容范围；
/// 没有终止换行时，EOF 则是最后一行之后的半开范围端点。
pub fn diff_line_boundary(text: &Snapshot, offset: ByteOffset) -> usize {
    let line_count = text.line_count();
    if offset == text.len_bytes() {
        let last_line = Line::new(line_count.saturating_sub(1));
        if text.line_start_byte(last_line) == Ok(offset) {
            return last_line.get();
        }
        return line_count;
    }
    text.byte_to_line(offset)
        .map_or(line_count, |line| line.get())
}

/// pending 操作希望在 diff 结果中表达的效果。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PendingSense {
    /// 保留 hunk 并覆盖其相对 index 的状态，供完整差异投影显示进行中的暂存操作。
    SetStagingStatus { stage: bool },
    /// 还原工作区内容期间临时抑制将消失的 hunk。
    Suppress,
}

/// 尚未完成后台操作的 optimistic hunk。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHunk {
    pub buffer_range: Range<Anchor>,
    /// 发起操作时的 working buffer 版本；
    /// 仅当该范围内没有后续文本编辑时，pending 才作用于当前 hunk。
    pub buffer_version: BufferVersion,
    pub sense: PendingSense,
}

/// hunk 相对 index 参照的暂存语义；所有视图共用同一套（包括普通编辑器 gutter）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DiffHunkStaging {
    /// 主 hunk 与 index→working 完全一致：内容尚未进入 index。
    Unstaged,
    /// 与 index→working 部分重叠：只有一部分进入了 index。
    PartiallyStaged,
    /// index→working 无重叠：内容已在 index 中。
    Staged,
    /// 暂存操作正在写入 index；hunk 在权威修订更新前保持可见。
    StagingPending,
    /// 取消暂存操作正在写入 index；hunk 在权威修订更新前保持可见。
    UnstagingPending,
    /// 没有 index 参照（index 尚未加载或无暂存语境），不参与暂存渲染。
    NoStaging,
}

/// 给主 hunks 标上相对 index 参照的暂存语义。
///
/// index 参照为 None 时全部 NoStaging；否则逐个与 index→working hunks 比对。
pub(crate) fn classify_staging(hunks: &mut [DiffHunk], index_hunks: Option<&[DiffHunk]>) {
    match index_hunks {
        None => {
            for hunk in hunks {
                hunk.staging = DiffHunkStaging::NoStaging;
            }
        }
        Some(index_hunks) => {
            for hunk in hunks {
                hunk.staging = staging_against(hunk, index_hunks);
            }
        }
    }
}

/// 单个主 hunk 相对 index→working hunks 的暂存语义。
///
/// 范围完全一致即完全未暂存；有交集但不等即部分暂存；完全不相交即已暂存。
/// 先找完全一致的匹配，避免被更早出现的部分重叠 hunk 短路。
fn staging_against(hunk: &DiffHunk, index_hunks: &[DiffHunk]) -> DiffHunkStaging {
    let range = hunk.buffer_range.start.offset().get()..hunk.buffer_range.end.offset().get();
    let mut partial = false;
    for index_hunk in index_hunks {
        // 空 working 且空 base 的 index hunk 不表达任何改动，忽略。
        let index_buffer_empty =
            index_hunk.buffer_range.start.offset() == index_hunk.buffer_range.end.offset();
        if index_buffer_empty && index_hunk.diff_base_byte_range.is_empty() {
            continue;
        }
        let index_range = index_hunk.buffer_range.start.offset().get()
            ..index_hunk.buffer_range.end.offset().get();
        if index_range == range {
            return DiffHunkStaging::Unstaged;
        }
        let overlaps = if range.is_empty() || index_range.is_empty() {
            range.start == index_range.start
        } else {
            range.start < index_range.end && index_range.start < range.end
        };
        if overlaps {
            partial = true;
        }
    }
    if partial {
        DiffHunkStaging::PartiallyStaged
    } else {
        DiffHunkStaging::Staged
    }
}

impl PendingHunk {
    pub fn set_staging(hunk: &DiffHunk, buffer_version: BufferVersion, stage: bool) -> Self {
        Self {
            buffer_range: hunk.buffer_range.clone(),
            buffer_version,
            sense: PendingSense::SetStagingStatus { stage },
        }
    }

    pub fn suppress(hunk: &DiffHunk, buffer_version: BufferVersion) -> Self {
        Self {
            buffer_range: hunk.buffer_range.clone(),
            buffer_version,
            sense: PendingSense::Suppress,
        }
    }
}

/// 某个明确版本下的不可变 diff 结果。
///
/// 只表达 diff 本身：anchor hunk 与 pending 的 optimistic 结果；
/// 展开/折叠与显示坐标由显示层派生。
#[derive(Clone)]
pub struct BufferDiffSnapshot {
    pub(crate) hunks: SumTree<DiffHunk>,
    pub(crate) pending_hunks: Vec<PendingHunk>,
}

impl BufferDiffSnapshot {
    /// 原始 hunks（忽略 pending 抑制）；生成编辑与跨 diff 关联时使用。
    pub fn hunks(&self) -> impl Iterator<Item = &DiffHunk> {
        self.hunks.iter()
    }

    pub fn hunk_count(&self) -> usize {
        self.hunks.summary().count
    }

    /// 查询与当前 working 字节范围相交的 hunks。
    ///
    /// 锚点范围保存在树摘要中，查询时解析到同一份 working 快照；树只下探到相交分支。
    pub fn hunks_intersecting_working_range<'a>(
        &'a self,
        range: Range<ByteOffset>,
        working: &'a Snapshot,
    ) -> impl 'a + Iterator<Item = &'a DiffHunk> {
        self.hunks
            .filter::<_, DiffHunkSummary>(working, move |summary| {
                let Some(summary_range) = &summary.range else {
                    return false;
                };
                let Some(summary_start) = summary_range.start.resolve_in(working).ok() else {
                    return true;
                };
                let Some(summary_end) = summary_range.end.resolve_in(working).ok() else {
                    return true;
                };
                summary_start <= range.end && summary_end >= range.start
            })
    }

    /// 查询实际覆盖 working 字节范围的 hunks；相邻边界不算相交。
    ///
    /// 空范围表示一个具体位置，只匹配该位置上的空 hunk 或包含该位置的非空 hunk。
    pub fn hunks_overlapping_working_range<'a>(
        &'a self,
        range: Range<ByteOffset>,
        working: &'a Snapshot,
    ) -> impl 'a + Iterator<Item = &'a DiffHunk> {
        self.hunks_intersecting_working_range(range.clone(), working)
            .filter(move |hunk| {
                let (Ok(start), Ok(end)) = (
                    hunk.buffer_range.start.resolve_in(working),
                    hunk.buffer_range.end.resolve_in(working),
                ) else {
                    return false;
                };
                if range.is_empty() {
                    if start == end {
                        start == range.start
                    } else {
                        start <= range.start && range.start < end
                    }
                } else if start == end {
                    range.start <= start && start < range.end
                } else {
                    start < range.end && range.start < end
                }
            })
    }

    /// 精确匹配 working 快照中的 hunk 源范围。
    ///
    /// Git hunk 按钮传入完整 hunk 范围；闭区间相交查询会额外命中终点上的零长度删除 hunk。
    pub fn hunks_matching_working_range<'a>(
        &'a self,
        range: Range<ByteOffset>,
        working: &'a Snapshot,
    ) -> impl 'a + Iterator<Item = &'a DiffHunk> {
        self.hunks_intersecting_working_range(range.clone(), working)
            .filter(move |hunk| {
                hunk.buffer_range.start.resolve_in(working).ok() == Some(range.start)
                    && hunk.buffer_range.end.resolve_in(working).ok() == Some(range.end)
            })
    }

    /// 当前 working 快照中的可见 hunks；pending 的保留或抑制由其操作语义决定。
    pub fn visible_hunks(&self, working: &Snapshot) -> Vec<DiffHunk> {
        self.hunks
            .iter()
            .filter_map(|hunk| self.present_hunk(hunk, working))
            .collect()
    }

    /// 只查询与 working 范围相交的可见 hunks，供组合投影增量同步使用。
    pub fn visible_hunks_intersecting_working_range(
        &self,
        range: Range<ByteOffset>,
        working: &Snapshot,
    ) -> Vec<DiffHunk> {
        self.hunks_intersecting_working_range(range, working)
            .filter_map(|hunk| self.present_hunk(hunk, working))
            .collect()
    }

    pub fn pending_hunks(&self) -> &[PendingHunk] {
        &self.pending_hunks
    }

    fn present_hunk(&self, hunk: &DiffHunk, working: &Snapshot) -> Option<DiffHunk> {
        let mut shown = hunk.clone();
        if let Some(pending) = self
            .pending_hunks
            .iter()
            .find(|pending| pending.matches(hunk, working))
        {
            shown.staging = match pending.sense {
                PendingSense::SetStagingStatus { stage: true } => DiffHunkStaging::StagingPending,
                PendingSense::SetStagingStatus { stage: false } => {
                    DiffHunkStaging::UnstagingPending
                }
                PendingSense::Suppress => return None,
            };
        }
        Some(shown)
    }
}

impl PendingHunk {
    pub(crate) fn matches(&self, hunk: &DiffHunk, working: &Snapshot) -> bool {
        let (Ok(start), Ok(end), Ok(hunk_start), Ok(hunk_end)) = (
            self.buffer_range.start.resolve_in(working),
            self.buffer_range.end.resolve_in(working),
            hunk.buffer_range.start.resolve_in(working),
            hunk.buffer_range.end.resolve_in(working),
        ) else {
            return false;
        };
        if start != hunk_start || end != hunk_end {
            return false;
        }
        working
            .has_edits_since_in_range(self.buffer_version, self.buffer_range.clone())
            .is_ok_and(|edited| !edited)
    }
}

#[derive(Clone, Debug)]
/// SumTree 中 hunk 工作区锚点范围与数量的聚合摘要。
pub struct DiffHunkSummary {
    range: Option<Range<Anchor>>,
    count: usize,
}

impl sum_tree::Summary for DiffHunkSummary {
    type Context<'a> = &'a Snapshot;

    fn zero<'a>(_working: Self::Context<'a>) -> Self {
        Self {
            range: None,
            count: 0,
        }
    }

    fn add_summary<'a>(&mut self, other: &Self, _working: Self::Context<'a>) {
        self.count += other.count;
        match (&mut self.range, &other.range) {
            // Diff hunks 按 working 文档顺序生成，合并后保留首尾锚点即可表示子树覆盖范围。
            (Some(current), Some(other)) => current.end = other.end,
            (None, Some(other)) => self.range = Some(other.clone()),
            (_, None) => {}
        }
    }
}

impl Item for DiffHunk {
    type Summary = DiffHunkSummary;

    fn summary(&self, _working: &Snapshot) -> Self::Summary {
        DiffHunkSummary {
            range: Some(self.buffer_range.clone()),
            count: 1,
        }
    }
}

/// 计算 index 参照（index→working）的 hunks。
///
/// - 无 index 参照 → None；
/// - index 与 working 相同（已暂存视图）→ 空，主 hunk 全部 Staged；
/// - index 与 base 相同（未暂存视图）→ 复用主 hunks，避免重复计算；
/// - 其余（未提交视图）→ 按 (index, working) 计算。
pub(crate) fn index_reference_hunks(
    base_text: Option<&str>,
    index_text: Option<&str>,
    working_text: &str,
    working: &Snapshot,
    main_hunks: &[DiffHunk],
) -> Option<Vec<DiffHunk>> {
    let index = index_text?;
    if index == working_text {
        return Some(Vec::new());
    }
    if base_text == Some(index) {
        return Some(main_hunks.to_vec());
    }
    Some(compute_hunks(Some(index), working_text, working))
}

/// working 快照全文。
pub(crate) fn full_text(working: &Snapshot) -> String {
    working
        .slice_text(
            TextRange::new(ByteOffset::ZERO, working.len_bytes()).expect("全文范围必须有序"),
        )
        .expect("全文范围必须有效")
        .as_str()
        .to_owned()
}

/// 从明确的一对文本快照导出 anchor hunk；暂存语义由调用方随后标注。
///
///
/// 返回的 `buffer_range` 归属于 working，`diff_base_byte_range` 归属于 base_text；
/// 二者共同构成后台执行所需的确定编辑依据。暂存语义初值为 NoStaging，由调用方随后标注。
pub(crate) fn compute_hunks(
    base_text: Option<&str>,
    working_str: &str,
    working: &Snapshot,
) -> Vec<DiffHunk> {
    // base 不存在即整份工作区文本为新增（新建文件）。
    let Some(base_text) = base_text else {
        return vec![DiffHunk {
            buffer_range: working.anchor_before(ByteOffset::ZERO)
                ..working.anchor_before(working.len_bytes()),
            diff_base_byte_range: 0..0,
            kind: DiffHunkKind::Added,
            staging: DiffHunkStaging::NoStaging,
            buffer_word_diffs: Vec::new(),
            base_word_diffs: Vec::new(),
        }];
    };
    let input = InternedInput::new(base_text, working_str);
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_lines(&input);
    let old_offsets = line_offsets(base_text);
    diff.hunks()
        .map(|hunk| {
            let diff_base_byte_range =
                old_offsets[hunk.before.start as usize]..old_offsets[hunk.before.end as usize];
            let buffer_range =
                anchor_line_range(working, hunk.after.start as usize..hunk.after.end as usize);
            let kind = if diff_base_byte_range.is_empty() {
                DiffHunkKind::Added
            } else if hunk.after.is_empty() {
                DiffHunkKind::Deleted
            } else {
                DiffHunkKind::Modified
            };
            let base_line_count = hunk.before.end - hunk.before.start;
            let new_line_count = hunk.after.end - hunk.after.start;
            let working_byte_range = line_start_or_end(working, hunk.after.start as usize).get()
                ..line_start_or_end(working, hunk.after.end as usize).get();
            let (base_word_diffs, buffer_word_diffs) = if word_diff_comparable(
                kind,
                base_line_count,
                new_line_count,
                diff_base_byte_range.len(),
            ) && working_byte_range.len()
                <= MAX_WORD_DIFF_BYTES
            {
                word_diff_anchors(
                    &base_text[diff_base_byte_range.clone()],
                    &working_str[working_byte_range.clone()],
                    working_byte_range.start,
                    working,
                )
            } else {
                (Vec::new(), Vec::new())
            };
            DiffHunk {
                buffer_range,
                diff_base_byte_range,
                kind,
                staging: DiffHunkStaging::NoStaging,
                buffer_word_diffs,
                base_word_diffs,
            }
        })
        .collect()
}

/// 词级 diff 只对规模受限、行数相同的修改块有意义；其余退回整行级别。
fn word_diff_comparable(
    kind: DiffHunkKind,
    base_line_count: u32,
    new_line_count: u32,
    base_bytes: usize,
) -> bool {
    kind == DiffHunkKind::Modified
        && base_line_count == new_line_count
        && base_line_count > 0
        && base_line_count as usize <= MAX_WORD_DIFF_LINES
        && base_bytes <= MAX_WORD_DIFF_BYTES
}

/// 对一对可比文本片段做词级 diff，并把新侧范围换算为 working 锚点。
///
/// `working_offset` 是 working 片段在工作区全文中的起始字节，锚点由此定位。
fn word_diff_anchors(
    base_snippet: &str,
    working_snippet: &str,
    working_offset: usize,
    working: &Snapshot,
) -> (Vec<Range<usize>>, Vec<Range<Anchor>>) {
    let (base_word_diffs, buffer_word_diffs) = word_diff_ranges(base_snippet, working_snippet);
    let buffer_word_diffs = buffer_word_diffs
        .into_iter()
        .map(|range| {
            working.anchor_range_inside(
                TextRange::new(
                    ByteOffset::new(working_offset + range.start),
                    ByteOffset::new(working_offset + range.end),
                )
                .expect("词级范围必须正序"),
            )
        })
        .collect();
    (base_word_diffs, buffer_word_diffs)
}

/// 比较两组 hunk 的定位与类型是否等价（忽略锚点携带的版本）。
pub(crate) fn hunks_equivalent(a: &[DiffHunk], b: &[DiffHunk]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.buffer_range.start.offset() == b.buffer_range.start.offset()
                && a.buffer_range.end.offset() == b.buffer_range.end.offset()
                && a.diff_base_byte_range == b.diff_base_byte_range
                && a.kind == b.kind
                && a.staging == b.staging
                && a.base_word_diffs == b.base_word_diffs
                && a.buffer_word_diffs.len() == b.buffer_word_diffs.len()
                && a.buffer_word_diffs
                    .iter()
                    .zip(&b.buffer_word_diffs)
                    .all(|(a, b)| {
                        a.start.offset() == b.start.offset() && a.end.offset() == b.end.offset()
                    })
        })
}

/// 比较 hunk 的锚点身份、元数据与旧侧内容，找出需要替换输出变换的范围。
pub(crate) fn changed_hunk_range(
    old: &[DiffHunk],
    new: &[DiffHunk],
    working: &Snapshot,
    old_base: Option<&str>,
    new_base: Option<&str>,
    base_changed: bool,
) -> Option<Range<Anchor>> {
    let prefix = old
        .iter()
        .zip(new)
        .take_while(|(old, new)| {
            diff_hunks_equal_for_projection(old, new, old_base, new_base, base_changed)
        })
        .count();
    let mut suffix = 0;
    while prefix + suffix < old.len().min(new.len())
        && diff_hunks_equal_for_projection(
            &old[old.len() - suffix - 1],
            &new[new.len() - suffix - 1],
            old_base,
            new_base,
            base_changed,
        )
    {
        suffix += 1;
    }

    let old_end = old.len() - suffix;
    let new_end = new.len() - suffix;
    anchor_ranges_union(
        old[prefix..old_end]
            .iter()
            .chain(&new[prefix..new_end])
            .map(|hunk| hunk.buffer_range.clone()),
        working,
    )
}

fn diff_hunks_equal_for_projection(
    old: &DiffHunk,
    new: &DiffHunk,
    old_base: Option<&str>,
    new_base: Option<&str>,
    base_changed: bool,
) -> bool {
    let base_text_equal = !base_changed
        || match (old_base, new_base) {
            (Some(old_base), Some(new_base)) => {
                old_base[old.diff_base_byte_range.clone()]
                    == new_base[new.diff_base_byte_range.clone()]
            }
            (None, None) => true,
            _ => false,
        };
    old.buffer_range == new.buffer_range
        && old.diff_base_byte_range == new.diff_base_byte_range
        && base_text_equal
        && old.kind == new.kind
        && old.staging == new.staging
        && old.base_word_diffs == new.base_word_diffs
        && old.buffer_word_diffs == new.buffer_word_diffs
}

pub(crate) fn anchor_ranges_union(
    ranges: impl IntoIterator<Item = Range<Anchor>>,
    working: &Snapshot,
) -> Option<Range<Anchor>> {
    let mut bounds: Option<(ByteOffset, ByteOffset)> = None;
    for range in ranges {
        let start = range.start.resolve_in(working).ok()?;
        let end = range.end.resolve_in(working).ok()?;
        bounds = Some(match bounds {
            Some((current_start, current_end)) => (current_start.min(start), current_end.max(end)),
            None => (start, end),
        });
    }
    let (start, end) = bounds?;
    let range = TextRange::new(start, end).ok()?;
    Some(working.anchor_range_outside(range))
}

pub(crate) fn union_anchor_ranges(
    first: Option<Range<Anchor>>,
    second: Option<Range<Anchor>>,
    working: &Snapshot,
) -> Option<Range<Anchor>> {
    anchor_ranges_union(first.into_iter().chain(second), working)
}

/// 文本每一行起始字节偏移；末尾追加文本总长，便于把行范围右端映射为字节偏移。
fn line_offsets(text: &str) -> Vec<usize> {
    let mut offsets = vec![0];
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        offset += line.len();
        offsets.push(offset);
    }
    offsets
}

/// 行范围 → 半开锚点范围（行号右端等于 line_count 时取文本末尾）。
///
/// 起点是区块身份，边界插入后仍位于新文本之前；两端采用相同吸附方向，纯删除保持空范围。
fn anchor_line_range(text: &Snapshot, lines: Range<usize>) -> Range<Anchor> {
    let start = line_start_or_end(text, lines.start);
    let end = line_start_or_end(text, lines.end);
    text.anchor_before(start)..text.anchor_before(end)
}

fn line_start_or_end(text: &Snapshot, line: usize) -> ByteOffset {
    text.line_start_byte(Line::new(line))
        .unwrap_or(text.len_bytes())
}
