//! 双栏（Split）差异显示投影层：在同一份 `DisplaySnapshot` 内原子对齐左栏基线与右栏工作区。
//!
//! 本层位于 `BlockSnapshot` 之上，仅在 `DiffLayout::Split` 激活时构建：
//! - 文件头（`BufferHeader`）、片段展开间隔条（`ExcerptStart`/`ExcerptBoundary`/`ExcerptEnd`）、
//!   默认页面（`FileBody`）与行内标注块（`Custom`）作为全宽跨栏行（`FullSpan`）独占一整行；
//! - 普通代码行作为左右对齐行（`Aligned`），左栏消费 `MultiBufferSnapshot` 同版本固化的
//!   `BufferDiff::base_source` 与旧侧词级差异，右栏直接引用 `BlockSnapshot` 中的工作区行；
//! - 同一份快照附带每个 hunk 的左右显示行范围配对（`SplitFlowConnector`），供 `EditorElement`
//!   在同一渲染帧中绘制连接左右 hunk 的贝塞尔流桥，零跨帧延迟。

use std::{collections::HashMap, ops::Range, sync::Arc};

use gpui::{Font, IndentAdjustment, LineFragment, Pixels, TextSystem};
use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging, diff_line_boundary};
use zcv_multi_buffer::{DiffRowStatus, MultiBufferSnapshot, SplitDiffFileBase};
use zcv_text::{BufferId, BufferVersion, ByteOffset};

use super::{
    DisplayBias, DisplayRow,
    block_map::{BlockSnapshot, DisplayBlockKind},
    wrap_map::WrapRowKind,
};

/// 编辑器差异布局模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiffLayout {
    /// 上下对照：单流显示，旧侧删除段按展开状态插入工作区文本上方。
    #[default]
    Unified,
    /// 左右对比：同一 `DisplaySnapshot` 内原子对齐左栏基线与右栏工作区，块元素跨栏显示。
    Split,
}

/// 左右对比模式下左栏（Base）单个显示行的数据描述。
///
/// 不复制整份基线文本，只在渲染可见行时按 `buffer_id` 与 `base_line`/`byte_range`
/// 从同版本 `MultiBufferSnapshot` 按需读取文本与 Tree-sitter 高亮。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SplitLeftCell {
    pub(crate) buffer_id: BufferId,
    /// 基线文件中的 0-based 逻辑行号。
    pub(crate) base_line: usize,
    /// 本显示行在基线逻辑行正文（不含 `\r\n`）内的半开字节切片范围。
    pub(crate) byte_range: Range<usize>,
    /// 软换行续行的视觉缩进空格数；首段为 0。
    pub(crate) wrap_indent: u32,
    /// 是否是该基线逻辑行的首个显示段（仅首段在左栏 gutter 显示行号）。
    pub(crate) is_first_wrap_row: bool,
    /// 差异行状态：`None` 表示未变更上下文行，`Some(...)` 表示左栏变更/删除行。
    pub(crate) diff_status: Option<DiffRowStatus>,
    /// 本显示行切片内相对 `byte_range.start` 的旧侧词级差异字节范围。
    pub(crate) word_diffs: Arc<[Range<usize>]>,
}

impl SplitLeftCell {
    /// 将本左栏单元对应的基线片段展开为带续行缩进与 Tab 展开的渲染字符串，并返回 `(rendered, raw_to_rendered, abs_byte_range)`，供渲染塑形与左栏复制共用。
    pub(crate) fn expand_rendered_line(
        &self,
        file_base: &SplitDiffFileBase<'_>,
    ) -> Option<(String, Vec<usize>, Range<usize>)> {
        let full_line = file_base.base_line_text(self.base_line)?;
        let seg_start = self.byte_range.start.min(full_line.len());
        let seg_end = self.byte_range.end.min(full_line.len()).max(seg_start);
        let raw_slice = &full_line[seg_start..seg_end];
        let tab_size = file_base.base_tab_size().max(1);
        let indent_bytes = self.wrap_indent as usize;

        let mut rendered = String::with_capacity(indent_bytes + raw_slice.len());
        rendered.extend(std::iter::repeat_n(' ', indent_bytes));
        let mut raw_to_rendered = vec![indent_bytes; raw_slice.len() + 1];
        let mut col = indent_bytes;
        for (byte_ix, ch) in raw_slice.char_indices() {
            let out_start = rendered.len();
            if ch == '\t' {
                let spaces = tab_size - (col % tab_size);
                rendered.extend(std::iter::repeat_n(' ', spaces));
                col += spaces;
            } else {
                rendered.push(ch);
                col += 1;
            }
            for offset in 0..ch.len_utf8() {
                if byte_ix + offset < raw_to_rendered.len() {
                    raw_to_rendered[byte_ix + offset] = out_start;
                }
            }
        }
        raw_to_rendered[raw_slice.len()] = rendered.len();

        let abs_line_start = file_base
            .base_line_byte_range(self.base_line)
            .map_or(0, |r| r.start);
        Some((
            rendered,
            raw_to_rendered,
            (abs_line_start + seg_start)..(abs_line_start + seg_end),
        ))
    }
}

/// 左右对比模式下右栏（Working）单个显示行的数据描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SplitRightCell {
    /// 对应底层 `BlockSnapshot` 中的显示行号（必为文本行）。
    pub(crate) block_row: usize,
}

/// 左右对比模式下单条显示行的拓扑分类。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SplitRow {
    /// 全宽跨栏行（文件头、片段展开分隔条、默认页面、行内标注块）。
    FullSpan {
        /// 对应底层 `BlockSnapshot` 中的精确行号（块内第 k 行对应 `block_start + k`）。
        block_row: usize,
        /// 该块在底层 `BlockSnapshot` 中的起始行号。
        block_start: usize,
        /// 该块总行数高度。
        block_height: usize,
    },
    /// 左右对齐代码行：较短一侧为 `None`（渲染为斜线空白槽位）。
    Aligned {
        left: Option<SplitLeftCell>,
        right: Option<SplitRightCell>,
    },
}

/// 同帧贝塞尔流桥连接器：记录一个 hunk 在 `SplitLayoutSnapshot` 中的左右显示行范围。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SplitFlowConnector {
    /// 左栏（Base）实际非空显示行范围（纯新增时为空范围 `row..row`）。
    pub(crate) left_rows: Range<usize>,
    /// 右栏（Working）实际非空显示行范围（纯删除时为空范围 `row..row`）。
    pub(crate) right_rows: Range<usize>,
    pub(crate) kind: DiffHunkKind,
    pub(crate) staging: DiffHunkStaging,
}

/// 软换行配置参数，用于左栏基线文本按与右栏一致的半宽折行。
pub(crate) struct SplitWrapConfig<'a> {
    pub(crate) wrap_width: Pixels,
    pub(crate) font: &'a Font,
    pub(crate) font_size: Pixels,
    pub(crate) text_system: &'a Arc<TextSystem>,
}

type LeftWrapKey = (BufferId, BufferVersion, usize);
type LeftWrapSegments = Arc<[(Range<usize>, u32)]>;

/// 左栏基线软换行跨快照缓存：按 `(buffer_id, base_version, base_line)` 复用长行折行断点。
///
/// 当右栏编辑、暂存或展开 excerpt 时，左栏基线版本不变，可直接 O(1) 命中缓存；
/// 宽度或字号变化时自动失效。
#[derive(Debug, Default)]
pub(crate) struct SplitLeftWrapCache {
    key: Option<(Pixels, Pixels)>,
    em_advance: f32,
    entries: HashMap<LeftWrapKey, LeftWrapSegments>,
}

impl SplitLeftWrapCache {
    fn prepare(&mut self, wrap: &SplitWrapConfig<'_>) -> f32 {
        let next_key = (wrap.wrap_width, wrap.font_size);
        if self.key != Some(next_key) {
            self.entries.clear();
            self.key = Some(next_key);
            let font_id = wrap.text_system.resolve_font(wrap.font);
            self.em_advance = wrap
                .text_system
                .em_advance(font_id, wrap.font_size)
                .map_or(f32::from(wrap.font_size) * 0.6, f32::from)
                .max(1.0);
        }
        self.em_advance
    }
}

/// 与 `BlockSnapshot` 同版本绑定的不可变双栏投影快照。
#[derive(Clone, Debug)]
pub(crate) struct SplitLayoutSnapshot {
    rows: Arc<[SplitRow]>,
    block_row_to_display_row: Arc<[usize]>,
    flow_connectors: Arc<[SplitFlowConnector]>,
}

impl SplitLayoutSnapshot {
    /// 基于当前 `BlockSnapshot` 原子构建双栏投影。
    pub(super) fn build(
        block_snapshot: &BlockSnapshot,
        wrap_config: Option<SplitWrapConfig<'_>>,
        wrap_cache: &mut SplitLeftWrapCache,
    ) -> Self {
        let block_line_count = block_snapshot.line_count();
        let buffer = block_snapshot.wrap_snapshot().buffer_snapshot();

        // 预先统计每个文件在当前投影中的最末工作区行边界，用于判定文尾纯删除 hunk 的归属。
        let mut last_excerpt_end_by_buffer = HashMap::<BufferId, usize>::new();
        for excerpt in buffer.excerpts() {
            let (lines, _) = buffer.excerpt_lines(&excerpt);
            last_excerpt_end_by_buffer
                .entry(excerpt.buffer_id())
                .and_modify(|end| *end = (*end).max(lines.end))
                .or_insert(lines.end);
        }

        let mut builder = SplitBuilder {
            buffer,
            last_excerpt_end_by_buffer: &last_excerpt_end_by_buffer,
            wrap_config: wrap_config.as_ref(),
            wrap_cache,
            rows: Vec::with_capacity(block_line_count.saturating_add(32)),
            block_row_to_display_row: vec![0usize; block_line_count],
            flow_connectors: Vec::new(),
        };

        let mut block_rows = block_snapshot.rows(DisplayRow::ZERO, block_line_count);
        let mut current_excerpt: Option<ExcerptAccumulator> = None;

        while let Some(row) = block_rows.next() {
            let block_row = row.index().get();
            if let Some(block) = row.block() {
                if block.kind == DisplayBlockKind::Custom
                    && let Some(acc) = current_excerpt.as_mut()
                {
                    // 行内标注块附着在当前 excerpt 最近一行之后，保留其相对位置。
                    acc.push_trailing_custom(block_row, row.height());
                    continue;
                }
                if let Some(acc) = current_excerpt.take() {
                    builder.emit_excerpt(acc);
                }
                let height = row.height();
                for offset in 0..height {
                    let b_row = block_row + offset;
                    if b_row < block_line_count {
                        builder.block_row_to_display_row[b_row] = builder.rows.len();
                    }
                    builder.rows.push(SplitRow::FullSpan {
                        block_row: b_row,
                        block_start: block_row,
                        block_height: height,
                    });
                }
                continue;
            }

            let Some(excerpt) = row.excerpt() else {
                // 空组合文档的占位第 0 行。
                if block_row < block_line_count {
                    builder.block_row_to_display_row[block_row] = builder.rows.len();
                }
                builder.rows.push(SplitRow::Aligned {
                    left: None,
                    right: Some(SplitRightCell { block_row }),
                });
                continue;
            };

            let (excerpt_lines, _) = buffer.excerpt_lines(excerpt);
            let buffer_id = excerpt.buffer_id();
            let same_buffer = current_excerpt
                .as_ref()
                .is_some_and(|acc| acc.buffer_id == buffer_id);
            if same_buffer {
                if let Some(acc) = current_excerpt.as_mut() {
                    acc.excerpt_lines.start = acc.excerpt_lines.start.min(excerpt_lines.start);
                    acc.excerpt_lines.end = acc.excerpt_lines.end.max(excerpt_lines.end);
                }
            } else {
                if let Some(acc) = current_excerpt.take() {
                    builder.emit_excerpt(acc);
                }
                current_excerpt = Some(ExcerptAccumulator::new(buffer_id, excerpt_lines));
            }

            let source_line = row
                .text_kind()
                .and_then(|kind| {
                    let WrapRowKind::Text { source, .. } = kind;
                    // `display_source_line` 返回 1-based 源行号，统一换算为与 `excerpt_lines` / `diff_line_boundary` 一致的 0-based 行号。
                    buffer
                        .display_source_line(*source)
                        .map(|line| line.saturating_sub(1))
                })
                .unwrap_or(0);
            if let Some(acc) = current_excerpt.as_mut() {
                acc.push_text_row(source_line, block_row);
            }
        }

        if let Some(acc) = current_excerpt.take() {
            builder.emit_excerpt(acc);
        }

        Self {
            rows: Arc::from(builder.rows),
            block_row_to_display_row: Arc::from(builder.block_row_to_display_row),
            flow_connectors: Arc::from(builder.flow_connectors),
        }
    }

    pub(crate) fn line_count(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn rows_in_range(&self, range: Range<usize>) -> &[SplitRow] {
        let start = range.start.min(self.rows.len());
        let end = range.end.min(self.rows.len()).max(start);
        &self.rows[start..end]
    }

    /// 提取左栏只读选区 `(start_row, start_byte)..(end_row, end_byte)` 对应的文本内容。
    pub(crate) fn extract_left_text(
        &self,
        buffer: &MultiBufferSnapshot,
        start: (usize, usize),
        end: (usize, usize),
    ) -> Option<String> {
        let (start_row, start_byte) = start;
        let (end_row, end_byte) = end;
        let mut out = String::new();
        let mut first_line = true;
        for (offset, row) in self
            .rows_in_range(start_row..(end_row + 1))
            .iter()
            .enumerate()
        {
            let display_row = start_row + offset;
            let SplitRow::Aligned {
                left: Some(cell), ..
            } = row
            else {
                continue;
            };
            let Some(file_base) = buffer.diff_base_for_buffer(cell.buffer_id) else {
                continue;
            };
            let Some((rendered, _, _)) = cell.expand_rendered_line(&file_base) else {
                continue;
            };
            let s = if display_row == start_row {
                start_byte.min(rendered.len())
            } else {
                0
            };
            let e = if display_row == end_row {
                end_byte.min(rendered.len())
            } else {
                rendered.len()
            };
            if !first_line && cell.is_first_wrap_row {
                out.push('\n');
            }
            first_line = false;
            if s < e {
                let s = rendered.floor_char_boundary(s);
                let e = rendered.ceil_char_boundary(e);
                out.push_str(&rendered[s..e]);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// 返回与可见显示行范围相交的所有贝塞尔流桥连接器。
    pub(crate) fn flow_connectors_in_range(
        &self,
        visible_rows: Range<usize>,
    ) -> impl Iterator<Item = &SplitFlowConnector> {
        self.flow_connectors.iter().filter(move |connector| {
            let min_start = connector.left_rows.start.min(connector.right_rows.start);
            let max_end = connector
                .left_rows
                .end
                .max(connector.right_rows.end)
                .max(min_start + 1);
            max_end > visible_rows.start && min_start < visible_rows.end
        })
    }

    /// 底层 `BlockRow` → `Split` 空间 `DisplayRow`（O(1)）。
    pub(crate) fn block_to_display_row(&self, block_row: DisplayRow) -> DisplayRow {
        let row = block_row.get();
        if let Some(&mapped) = self.block_row_to_display_row.get(row) {
            DisplayRow::new(mapped)
        } else {
            DisplayRow::new(self.rows.len())
        }
    }

    /// `Split` 空间 `DisplayRow` → 底层精确 `BlockRow`；若右侧为空槽位返回 `None`。
    pub(crate) fn display_to_exact_block_row(&self, display_row: DisplayRow) -> Option<DisplayRow> {
        match self.rows.get(display_row.get())? {
            SplitRow::FullSpan { block_row, .. } => Some(DisplayRow::new(*block_row)),
            SplitRow::Aligned {
                right: Some(cell), ..
            } => Some(DisplayRow::new(cell.block_row)),
            SplitRow::Aligned { right: None, .. } => None,
        }
    }

    /// `Split` 空间 `DisplayRow` → 底层 `BlockRow`；落在右侧空槽位时按 `bias` 吸附到最近的右栏行。
    pub(crate) fn display_to_block_row(
        &self,
        display_row: DisplayRow,
        bias: DisplayBias,
    ) -> DisplayRow {
        if self.rows.is_empty() {
            return DisplayRow::ZERO;
        }
        let clamped = display_row.get().min(self.rows.len().saturating_sub(1));
        if let Some(exact) = self.display_to_exact_block_row(DisplayRow::new(clamped)) {
            return exact;
        }
        match bias {
            DisplayBias::Left => {
                for row in (0..clamped).rev() {
                    if let Some(found) = self.display_to_exact_block_row(DisplayRow::new(row)) {
                        return found;
                    }
                }
                for row in (clamped + 1)..self.rows.len() {
                    if let Some(found) = self.display_to_exact_block_row(DisplayRow::new(row)) {
                        return found;
                    }
                }
            }
            DisplayBias::Right => {
                for row in (clamped + 1)..self.rows.len() {
                    if let Some(found) = self.display_to_exact_block_row(DisplayRow::new(row)) {
                        return found;
                    }
                }
                for row in (0..clamped).rev() {
                    if let Some(found) = self.display_to_exact_block_row(DisplayRow::new(row)) {
                        return found;
                    }
                }
            }
        }
        DisplayRow::ZERO
    }
}

struct ExcerptLineGroup {
    working_line: usize,
    right_block_rows: Vec<usize>,
    trailing_custom_blocks: Vec<(usize, usize)>,
}

struct ExcerptAccumulator {
    buffer_id: BufferId,
    excerpt_lines: Range<usize>,
    leading_custom_blocks: Vec<(usize, usize)>,
    lines: Vec<ExcerptLineGroup>,
}

impl ExcerptAccumulator {
    fn new(buffer_id: BufferId, excerpt_lines: Range<usize>) -> Self {
        Self {
            buffer_id,
            excerpt_lines,
            leading_custom_blocks: Vec::new(),
            lines: Vec::new(),
        }
    }

    fn push_text_row(&mut self, working_line: usize, block_row: usize) {
        if let Some(last) = self.lines.last_mut()
            && last.working_line == working_line
        {
            last.right_block_rows.push(block_row);
            return;
        }
        self.lines.push(ExcerptLineGroup {
            working_line,
            right_block_rows: vec![block_row],
            trailing_custom_blocks: Vec::new(),
        });
    }

    fn push_trailing_custom(&mut self, block_row: usize, height: usize) {
        if let Some(last) = self.lines.last_mut() {
            last.trailing_custom_blocks.push((block_row, height));
        } else {
            self.leading_custom_blocks.push((block_row, height));
        }
    }
}

struct ResolvedFileHunk {
    w_lines: Range<usize>,
    b_lines: Range<usize>,
    kind: DiffHunkKind,
    staging: DiffHunkStaging,
    base_byte_start: usize,
    base_word_diffs: Vec<Range<usize>>,
}

fn emit_custom_blocks(
    blocks: &[(usize, usize)],
    rows: &mut Vec<SplitRow>,
    block_row_to_display_row: &mut [usize],
) {
    for &(block_start, height) in blocks {
        for offset in 0..height {
            let b_row = block_start + offset;
            if b_row < block_row_to_display_row.len() {
                block_row_to_display_row[b_row] = rows.len();
            }
            rows.push(SplitRow::FullSpan {
                block_row: b_row,
                block_start,
                block_height: height,
            });
        }
    }
}

struct SplitBuilder<'a> {
    buffer: &'a MultiBufferSnapshot,
    last_excerpt_end_by_buffer: &'a HashMap<BufferId, usize>,
    wrap_config: Option<&'a SplitWrapConfig<'a>>,
    wrap_cache: &'a mut SplitLeftWrapCache,
    rows: Vec<SplitRow>,
    block_row_to_display_row: Vec<usize>,
    flow_connectors: Vec<SplitFlowConnector>,
}

impl SplitBuilder<'_> {
    fn emit_excerpt(&mut self, acc: ExcerptAccumulator) {
        let buffer = self.buffer;
        let last_excerpt_end_by_buffer = self.last_excerpt_end_by_buffer;
        let wrap_config = self.wrap_config;
        let wrap_cache = &mut *self.wrap_cache;
        let rows = &mut self.rows;
        let block_row_to_display_row = &mut self.block_row_to_display_row;
        let flow_connectors = &mut self.flow_connectors;
        emit_custom_blocks(&acc.leading_custom_blocks, rows, block_row_to_display_row);

        let Some(file_base) = buffer.diff_base_for_buffer(acc.buffer_id) else {
            for group in &acc.lines {
                for &b_row in &group.right_block_rows {
                    if b_row < block_row_to_display_row.len() {
                        block_row_to_display_row[b_row] = rows.len();
                    }
                    rows.push(SplitRow::Aligned {
                        left: None,
                        right: Some(SplitRightCell { block_row: b_row }),
                    });
                }
                emit_custom_blocks(
                    &group.trailing_custom_blocks,
                    rows,
                    block_row_to_display_row,
                );
            }
            return;
        };

        let working_text = file_base.working_text();
        let base_text = file_base.base_text();
        let hunks: Vec<ResolvedFileHunk> = file_base
            .hunks()
            .visible_hunks(working_text)
            .into_iter()
            .map(|hunk| {
                let w_start = hunk
                    .buffer_range
                    .start
                    .resolve_in(working_text)
                    .map_or(0, |offset| diff_line_boundary(working_text, offset));
                let w_end = hunk
                    .buffer_range
                    .end
                    .resolve_in(working_text)
                    .map_or(w_start, |offset| diff_line_boundary(working_text, offset))
                    .max(w_start);
                let b_lines = match base_text {
                    Some(base) => {
                        let b_start = diff_line_boundary(
                            base,
                            ByteOffset::new(hunk.diff_base_byte_range.start),
                        );
                        let b_end = diff_line_boundary(
                            base,
                            ByteOffset::new(hunk.diff_base_byte_range.end),
                        )
                        .max(b_start);
                        b_start..b_end
                    }
                    None => 0..0,
                };
                ResolvedFileHunk {
                    w_lines: w_start..w_end,
                    b_lines,
                    kind: hunk.kind,
                    staging: hunk.staging,
                    base_byte_start: hunk.diff_base_byte_range.start,
                    base_word_diffs: hunk.base_word_diffs.clone(),
                }
            })
            .collect();

        let excerpt_w_start = acc.excerpt_lines.start;
        let excerpt_w_end = acc.excerpt_lines.end;
        let is_last_excerpt = last_excerpt_end_by_buffer
            .get(&acc.buffer_id)
            .is_some_and(|&last_end| last_end == excerpt_w_end);

        // 计算 excerpt_w_start 对应的 base 起始行号：累加所有严格位于 excerpt_w_start 之前的 hunk 行差。
        let mut b_offset: isize = 0;
        for hunk in &hunks {
            if hunk.w_lines.end < excerpt_w_start
                || (hunk.w_lines.end == excerpt_w_start && !hunk.w_lines.is_empty())
            {
                b_offset += hunk.b_lines.len() as isize - hunk.w_lines.len() as isize;
            }
        }

        let mut line_index = 0usize;
        let mut w_cursor = excerpt_w_start;
        let mut b_cursor = (excerpt_w_start as isize + b_offset).max(0) as usize;

        let emit_context_until =
            |target_w: usize,
             w_cursor: &mut usize,
             b_cursor: &mut usize,
             line_index: &mut usize,
             wrap_cache: &mut SplitLeftWrapCache,
             rows: &mut Vec<SplitRow>,
             block_row_to_display_row: &mut [usize]| {
                while *line_index < acc.lines.len()
                    && acc.lines[*line_index].working_line < target_w
                {
                    let group = &acc.lines[*line_index];
                    let delta = group.working_line.saturating_sub(*w_cursor);
                    *w_cursor = group.working_line;
                    *b_cursor = b_cursor.saturating_add(delta);

                    let left_cells = if base_text.is_some() {
                        build_left_cells_for_line(
                            acc.buffer_id,
                            &file_base,
                            *b_cursor,
                            None,
                            None,
                            wrap_config,
                            wrap_cache,
                        )
                    } else {
                        Vec::new()
                    };
                    let right_rows = &group.right_block_rows;
                    let pair_len = left_cells.len().max(right_rows.len());
                    for i in 0..pair_len {
                        let left = left_cells.get(i).cloned();
                        let right = right_rows.get(i).copied().map(|block_row| {
                            if block_row < block_row_to_display_row.len() {
                                block_row_to_display_row[block_row] = rows.len();
                            }
                            SplitRightCell { block_row }
                        });
                        rows.push(SplitRow::Aligned { left, right });
                    }
                    emit_custom_blocks(
                        &group.trailing_custom_blocks,
                        rows,
                        block_row_to_display_row,
                    );

                    *w_cursor += 1;
                    *b_cursor += 1;
                    *line_index += 1;
                }
                if target_w > *w_cursor {
                    let skip = target_w - *w_cursor;
                    *w_cursor = target_w;
                    *b_cursor += skip;
                }
            };

        for hunk in &hunks {
            let belongs = if hunk.w_lines.is_empty() {
                // 纯删除 hunk：起点在 [excerpt_w_start, excerpt_w_end) 内，或位于末窗口尾部。
                (hunk.w_lines.start >= excerpt_w_start && hunk.w_lines.start < excerpt_w_end)
                    || (is_last_excerpt && hunk.w_lines.start == excerpt_w_end)
            } else {
                hunk.w_lines.start < excerpt_w_end && hunk.w_lines.end > excerpt_w_start
            };
            if !belongs {
                continue;
            }

            let clipped_w_start = hunk.w_lines.start.clamp(excerpt_w_start, excerpt_w_end);
            let clipped_w_end = hunk.w_lines.end.clamp(excerpt_w_start, excerpt_w_end);

            emit_context_until(
                clipped_w_start,
                &mut w_cursor,
                &mut b_cursor,
                &mut line_index,
                wrap_cache,
                rows,
                block_row_to_display_row,
            );

            // 收集该 hunk 右侧所有 working 显示行与附着标注块。
            let mut right_rows = Vec::new();
            let mut trailing_customs = Vec::new();
            while line_index < acc.lines.len() && acc.lines[line_index].working_line < clipped_w_end
            {
                let group = &acc.lines[line_index];
                right_rows.extend_from_slice(&group.right_block_rows);
                trailing_customs.extend_from_slice(&group.trailing_custom_blocks);
                line_index += 1;
            }

            // 收集该 hunk 左侧所有基线显示行（带删除底色与旧侧词级差异）。
            let mut left_cells = Vec::new();
            if base_text.is_some() {
                let left_status = Some(DiffRowStatus {
                    kind: DiffHunkKind::Deleted,
                    staging: hunk.staging,
                    expanded: true,
                });
                let word_diff_ctx = (!hunk.base_word_diffs.is_empty())
                    .then_some((hunk.base_byte_start, hunk.base_word_diffs.as_slice()));
                for b_line in hunk.b_lines.clone() {
                    left_cells.extend(build_left_cells_for_line(
                        acc.buffer_id,
                        &file_base,
                        b_line,
                        left_status,
                        word_diff_ctx,
                        wrap_config,
                        wrap_cache,
                    ));
                }
            }

            let left_len = left_cells.len();
            let right_len = right_rows.len();
            let pair_len = left_len.max(right_len);
            let hunk_start_row = rows.len();

            for i in 0..pair_len {
                let left = left_cells.get(i).cloned();
                let right = right_rows.get(i).copied().map(|block_row| {
                    if block_row < block_row_to_display_row.len() {
                        block_row_to_display_row[block_row] = rows.len();
                    }
                    SplitRightCell { block_row }
                });
                rows.push(SplitRow::Aligned { left, right });
            }

            if left_len > 0 || right_len > 0 {
                flow_connectors.push(SplitFlowConnector {
                    left_rows: hunk_start_row..(hunk_start_row + left_len),
                    right_rows: hunk_start_row..(hunk_start_row + right_len),
                    kind: hunk.kind,
                    staging: hunk.staging,
                });
            }

            emit_custom_blocks(&trailing_customs, rows, block_row_to_display_row);

            w_cursor = clipped_w_end;
            b_cursor = hunk.b_lines.end;
        }

        // 发射 excerpt 尾部剩余未变更上下文行。
        emit_context_until(
            excerpt_w_end,
            &mut w_cursor,
            &mut b_cursor,
            &mut line_index,
            wrap_cache,
            rows,
            block_row_to_display_row,
        );

        // 防御性兜底：若仍有剩余右栏行（例如空文件占位行），原样发射确保映射表完整。
        while line_index < acc.lines.len() {
            let group = &acc.lines[line_index];
            for &b_row in &group.right_block_rows {
                if b_row < block_row_to_display_row.len() {
                    block_row_to_display_row[b_row] = rows.len();
                }
                rows.push(SplitRow::Aligned {
                    left: None,
                    right: Some(SplitRightCell { block_row: b_row }),
                });
            }
            emit_custom_blocks(
                &group.trailing_custom_blocks,
                rows,
                block_row_to_display_row,
            );
            line_index += 1;
        }
    }
}

/// 为单个基线逻辑行构建 1 个或多个（软换行时）`SplitLeftCell`。
fn build_left_cells_for_line(
    buffer_id: BufferId,
    file_base: &SplitDiffFileBase<'_>,
    base_line: usize,
    diff_status: Option<DiffRowStatus>,
    word_diff_ctx: Option<(usize, &[Range<usize>])>,
    wrap_config: Option<&SplitWrapConfig<'_>>,
    wrap_cache: &mut SplitLeftWrapCache,
) -> Vec<SplitLeftCell> {
    let Some(line_byte_range) = file_base.base_line_byte_range(base_line) else {
        return Vec::new();
    };
    let line_len = line_byte_range.end.saturating_sub(line_byte_range.start);

    // 计算当前逻辑行内的旧侧词级差异字节范围（相对本行起点）。
    let line_word_diffs: Vec<Range<usize>> = if let Some((hunk_base_start, diffs)) = word_diff_ctx {
        diffs
            .iter()
            .filter_map(|rel| {
                let abs_start = hunk_base_start.saturating_add(rel.start);
                let abs_end = hunk_base_start.saturating_add(rel.end);
                let start = abs_start.max(line_byte_range.start);
                let end = abs_end.min(line_byte_range.end);
                (start < end)
                    .then(|| (start - line_byte_range.start)..(end - line_byte_range.start))
            })
            .collect()
    } else {
        Vec::new()
    };

    let slice_word_diffs = |seg: &Range<usize>| -> Arc<[Range<usize>]> {
        if line_word_diffs.is_empty() {
            return Arc::from([]);
        }
        let ranges: Vec<Range<usize>> = line_word_diffs
            .iter()
            .filter_map(|range| {
                let start = range.start.max(seg.start);
                let end = range.end.min(seg.end);
                (start < end).then(|| (start - seg.start)..(end - seg.start))
            })
            .collect();
        Arc::from(ranges)
    };

    let make_cell = |seg: Range<usize>, wrap_indent: u32, is_first_wrap_row: bool| {
        let word_diffs = slice_word_diffs(&seg);
        SplitLeftCell {
            buffer_id,
            base_line,
            byte_range: seg,
            wrap_indent,
            is_first_wrap_row,
            diff_status,
            word_diffs,
        }
    };

    let Some(wrap) = wrap_config.filter(|w| line_len > 0 && f32::from(w.wrap_width) > 0.0) else {
        return vec![make_cell(0..line_len, 0, true)];
    };

    let em_advance = wrap_cache.prepare(wrap);
    let base_version = file_base.base_text().map(|t| t.version());
    if let Some(version) = base_version
        && let Some(cached) = wrap_cache.entries.get(&(buffer_id, version, base_line))
    {
        return cached
            .iter()
            .enumerate()
            .map(|(ix, (seg, indent))| make_cell(seg.clone(), *indent, ix == 0))
            .collect();
    }

    let Some(line_text) = file_base.base_line_text(base_line) else {
        return Vec::new();
    };
    // 快速路径：无 Tab 且按单字节最大宽度上界估算仍严格小于换行宽度时，无需调用 LineWrapper。
    if !line_text.as_bytes().contains(&b'\t')
        && (line_len as f32) * em_advance < f32::from(wrap.wrap_width)
    {
        return vec![make_cell(0..line_len, 0, true)];
    }

    let tab_size = file_base.base_tab_size().max(1);
    let mut expanded = String::with_capacity(line_text.len());
    let mut expanded_to_raw = Vec::with_capacity(line_text.len() + 1);
    let mut raw_byte = 0usize;
    let mut col = 0usize;
    for ch in line_text.chars() {
        let ch_len = ch.len_utf8();
        if ch == '\t' {
            let spaces = tab_size - (col % tab_size);
            expanded.extend(std::iter::repeat_n(' ', spaces));
            expanded_to_raw.extend(std::iter::repeat_n(raw_byte, spaces));
            col += spaces;
        } else {
            expanded.push(ch);
            expanded_to_raw.extend(raw_byte..(raw_byte + ch_len));
            col += 1;
        }
        raw_byte += ch_len;
    }
    expanded_to_raw.push(line_len);

    let mut wrapper = wrap
        .text_system
        .line_wrapper(wrap.font.clone(), wrap.font_size);
    let boundaries: Vec<_> = wrapper
        .wrap_line(
            &[LineFragment::text(expanded.as_str())],
            wrap.wrap_width,
            IndentAdjustment::SameIndent,
        )
        .collect();
    let segments: Arc<[(Range<usize>, u32)]> = if boundaries.is_empty() {
        Arc::from([(0..line_len, 0u32)])
    } else {
        let mut segs = Vec::with_capacity(boundaries.len() + 1);
        let mut prev_raw = 0usize;
        let mut prev_indent = 0u32;
        for boundary in boundaries {
            let raw_ix = expanded_to_raw
                .get(boundary.ix)
                .copied()
                .unwrap_or(line_len)
                .clamp(prev_raw, line_len);
            segs.push((prev_raw..raw_ix, prev_indent));
            prev_raw = raw_ix;
            prev_indent = boundary.next_indent;
        }
        segs.push((prev_raw..line_len, prev_indent));
        Arc::from(segs)
    };

    if let Some(version) = base_version {
        wrap_cache
            .entries
            .insert((buffer_id, version, base_line), Arc::clone(&segments));
    }

    segments
        .iter()
        .enumerate()
        .map(|(ix, (seg, indent))| make_cell(seg.clone(), *indent, ix == 0))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Arc};

    use gpui::{AppContext as _, TestAppContext};
    use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkKind};
    use zcv_language::{LanguageBuffer, LanguageRegistry};
    use zcv_multi_buffer::{DiffExcerptRanges, DiffFile, MultiBuffer};
    use zcv_text::{Buffer, BufferConfig};

    use super::*;
    use crate::display_map::{DisplayMap, DisplayRow};

    fn make_diff_display_map(
        base_text: &str,
        working_text: &str,
        cx: &mut TestAppContext,
    ) -> gpui::Entity<DisplayMap> {
        cx.set_global(zcv_settings::SettingsStore::new(
            zcv_settings::UserSettings::default(),
        ));
        let registry = Arc::new(LanguageRegistry::default());
        let path = PathBuf::from("/workspace/sample.rs");
        let working_buffer = cx.new(|cx| {
            let buffer = Buffer::from_text(working_text.to_string(), BufferConfig::default())
                .expect("应创建工作区缓冲区");
            LanguageBuffer::new(buffer, None, Arc::clone(&registry), cx)
        });
        let diff = cx.new(|cx| {
            BufferDiff::new(
                BufferDiffInput {
                    working: working_buffer.clone(),
                    path: path.clone(),
                    base_text: Some(Arc::from(base_text)),
                    index_text: None,
                    language_registry: Arc::clone(&registry),
                    key: 0,
                    operations: None,
                },
                cx,
            )
        });
        cx.run_until_parked();

        let multi_buffer = cx.new(|cx| {
            let mut mb = MultiBuffer::empty_tree_ordered(cx);
            mb.set_diff_hunks_expanded_by_default(false, cx);
            mb.add_diff(
                DiffFile {
                    diff: diff.clone(),
                    display_path: path.clone(),
                    excerpt_ranges: DiffExcerptRanges::FullFile,
                },
                cx,
            );
            mb
        });
        cx.run_until_parked();

        let (subscription, initial_snapshot) =
            multi_buffer.update(cx, |mb, cx| mb.subscribe_and_snapshot(cx));
        let display_map = cx.new(|cx| {
            let mut map = DisplayMap::new(initial_snapshot, cx);
            map.set_multi_buffer(multi_buffer.clone(), subscription, cx);
            map.set_diff_layout(DiffLayout::Split, cx);
            map
        });
        cx.run_until_parked();
        display_map
    }

    #[gpui::test]
    fn split_layout_aligns_unequal_modified_hunk_and_emits_flow_connector(cx: &mut TestAppContext) {
        // Base: 1 行 old；Working: 3 行 new_a/new_b/new_c。
        let display_map =
            make_diff_display_map("ctx1\nold\nctx2\n", "ctx1\nnew_a\nnew_b\nnew_c\nctx2\n", cx);

        let snapshot = display_map.update(cx, |map, cx| map.snapshot(cx));
        let split = snapshot
            .split_layout()
            .expect("Split 模式必须生成 SplitLayoutSnapshot");

        // 文件头（2 行 FullSpan） + ctx1（1 行） + modified hunk（max(1, 3)=3 行） + ctx2（1 行）
        let rows = split.rows_in_range(0..split.line_count());
        let full_span_count = rows
            .iter()
            .filter(|row| matches!(row, SplitRow::FullSpan { .. }))
            .count();
        assert_eq!(full_span_count, 2, "多文件视图文件头应占 2 行全宽跨栏行");

        let connectors: Vec<_> = split
            .flow_connectors_in_range(0..split.line_count())
            .collect();
        assert_eq!(connectors.len(), 1);
        assert_eq!(connectors[0].kind, DiffHunkKind::Modified);
        assert_eq!(connectors[0].left_rows.len(), 1);
        assert_eq!(connectors[0].right_rows.len(), 3);
        assert_eq!(
            connectors[0].left_rows.start,
            connectors[0].right_rows.start
        );

        // 在 hunk 区域内：第 0 行左右皆有，第 1/2 行左空右有；且连接器覆盖的右栏行必须与 diff 变更行精确对齐。
        let hunk_start = connectors[0].left_rows.start;
        assert_eq!(
            hunk_start, 3,
            "2 行文件头 + 1 行 ctx1 后，hunk 应精确从第 3 行开始"
        );
        assert!(matches!(
            &rows[hunk_start],
            SplitRow::Aligned {
                left: Some(_),
                right: Some(_)
            }
        ));
        assert!(matches!(
            &rows[hunk_start + 1],
            SplitRow::Aligned {
                left: None,
                right: Some(_)
            }
        ));
        assert!(matches!(
            &rows[hunk_start + 2],
            SplitRow::Aligned {
                left: None,
                right: Some(_)
            }
        ));
        // 上下文行 ctx1（第 2 行）与 ctx2（第 6 行）必须均无差异状态。
        assert!(matches!(
            &rows[2],
            SplitRow::Aligned {
                left: Some(left),
                right: Some(_)
            } if left.diff_status.is_none()
        ));
        assert!(matches!(
            &rows[6],
            SplitRow::Aligned {
                left: Some(left),
                right: Some(_)
            } if left.diff_status.is_none()
        ));
    }

    #[gpui::test]
    fn split_layout_handles_pure_deleted_hunk_and_bias_snapping(cx: &mut TestAppContext) {
        // Base 删除中间 3 行；Working 仅保留上下文。
        let display_map =
            make_diff_display_map("top\ndel1\ndel2\ndel3\nbottom\n", "top\nbottom\n", cx);

        let snapshot = display_map.update(cx, |map, cx| map.snapshot(cx));
        let split = snapshot
            .split_layout()
            .expect("Split 模式必须生成 SplitLayoutSnapshot");

        let connectors: Vec<_> = split
            .flow_connectors_in_range(0..split.line_count())
            .collect();
        assert_eq!(connectors.len(), 1);
        assert_eq!(connectors[0].kind, DiffHunkKind::Deleted);
        assert_eq!(connectors[0].left_rows.len(), 3);
        assert!(connectors[0].right_rows.is_empty());

        let del_row = DisplayRow::new(connectors[0].left_rows.start);
        assert!(
            split.display_to_exact_block_row(del_row).is_none(),
            "纯删除块右侧应为空槽位"
        );
        let left_snap = split.display_to_block_row(del_row, DisplayBias::Left);
        let right_snap = split.display_to_block_row(del_row, DisplayBias::Right);
        assert!(
            left_snap < right_snap,
            "空槽位按 Left/Right Bias 应分别吸附到前后相邻的有效右栏行"
        );
    }
}
