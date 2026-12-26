//! 多文件 Editor 的块级显示投影。
//!
//! 本层位于 WrapMap 之上：文本换行坐标保持不变，文件标题和同文件片段分隔线作为不属于文本的虚拟显示块插入。
//! 这样搜索、diff、诊断等宿主只负责提供 excerpts，滚动、命中测试、选区和通用文件标题都由 Editor 复用同一条管线。

use crate::ExcerptGap;
use crate::custom_blocks::{BlockPlacement, CustomBlock, CustomBlockId};
use crate::file_blocks::{FileBlock, FileBlockId};

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use sum_tree::{Bias, ContextLessSummary, Dimension, Dimensions, Item, SumTree};
use zcv_multi_buffer::{
    DiffRowStatus, ExcerptSnapshot, MultiBufferAnchor, MultiBufferCoordinateCursor,
    MultiBufferOffset, MultiBufferRange,
};
use zcv_text::{Affinity, CoordinateError, Line, MovementDirection};

use super::{
    DisplayBias, DisplayColumn, DisplayPoint, DisplayRange, DisplayRow, WrapPoint, WrapRow,
    error::DisplayMapResult,
    fold_map::ProjectedLineIndex,
    wrap_map::{WrapEdit, WrapRowKind, WrapRows, WrapSnapshot},
};

pub(crate) use zcv_theme::typography::FILE_HEADER_LINES as FILE_HEADER_HEIGHT;
pub(super) const EXCERPT_BOUNDARY_HEIGHT: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DisplayBlockKind {
    BufferHeader,
    ExcerptStart,
    ExcerptBoundary,
    ExcerptEnd,
    FileBody,
    Custom,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DisplayBlock {
    pub(crate) kind: DisplayBlockKind,
    pub(crate) source: DisplayBlockSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DisplayBlockSource {
    Text(ExcerptSnapshot),
    File(Arc<FileBlock>),
    Custom(Arc<CustomBlock>),
}

impl DisplayBlock {
    // 未触及的变换可跨编辑复用，行号必须由当前快照解析。
    pub(crate) fn excerpt_gap(
        &self,
        snapshot: &zcv_multi_buffer::MultiBufferSnapshot,
    ) -> Option<ExcerptGap> {
        let DisplayBlockSource::Text(excerpt) = &self.source else {
            return None;
        };
        let (lines, total) = snapshot.excerpt_lines(excerpt);
        let (start, end) = match self.kind {
            DisplayBlockKind::ExcerptStart => (0, lines.start),
            DisplayBlockKind::ExcerptBoundary => {
                let at = excerpt.output_range().start();
                let boundary = snapshot.excerpt_boundaries_in_range(at..=at).next()?;
                (
                    snapshot.excerpt_lines(boundary.previous()?).0.end,
                    lines.start,
                )
            }
            DisplayBlockKind::ExcerptEnd => (lines.end, total),
            _ => return None,
        };
        (start < end).then_some(ExcerptGap { start, end, total })
    }
}

impl DisplayBlockSource {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Text(excerpt) => excerpt.file_path(),
            Self::File(file) => &file.properties.path,
            Self::Custom(block) => block.file_path.as_deref().unwrap_or_else(|| Path::new("")),
        }
    }

    pub(crate) fn display_path(&self) -> &Path {
        match self {
            Self::Text(excerpt) => excerpt.display_path(),
            Self::File(file) => &file.properties.display_path,
            Self::Custom(block) => block.file_path.as_deref().unwrap_or_else(|| Path::new("")),
        }
    }
}

/// 由当前滚动位置派生的悬浮文件标题。
///
/// `source_row` 标识它对应的真实边界块；结构只是一帧投影，不保存当前文件状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StickyBufferHeader {
    pub(crate) source_row: DisplayRow,
    pub(crate) source: DisplayBlockSource,
}

/// 块投影中的一个虚拟块。
///
/// 显示行由所在变换在输出行空间的位置决定；片段身份使用源 Anchor。
/// 当前片段元数据在消费时从对应快照解析，不把整份 excerpt 表复制进块投影。
#[derive(Clone, Debug, PartialEq, Eq)]
struct PlacedBlock {
    height: usize,
    kind: DisplayBlockKind,
    anchor: MultiBufferAnchor,
    file: Option<Arc<FileBlock>>,
    custom: Option<Arc<CustomBlock>>,
    folded: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TransformKind {
    Text,
    Block(Arc<PlacedBlock>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Transform {
    kind: TransformKind,
    input_rows: usize,
    output_rows: usize,
}

impl Item for Transform {
    type Summary = TransformSummary;

    fn summary(&self, (): ()) -> Self::Summary {
        TransformSummary {
            input_rows: self.input_rows,
            output_rows: self.output_rows,
            expanded_headers: usize::from(
                matches!(&self.kind, TransformKind::Block(block) if block.kind == DisplayBlockKind::BufferHeader && !block.folded),
            ),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TransformSummary {
    input_rows: usize,
    output_rows: usize,
    expanded_headers: usize,
}

impl ContextLessSummary for TransformSummary {
    fn zero() -> Self {
        Self::default()
    }

    fn add_summary(&mut self, summary: &Self) {
        self.input_rows += summary.input_rows;
        self.output_rows += summary.output_rows;
        self.expanded_headers += summary.expanded_headers;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct InputRows(usize);

impl<'a> Dimension<'a, TransformSummary> for InputRows {
    fn zero((): ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &'a TransformSummary, (): ()) {
        self.0 += summary.input_rows;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct OutputRows(usize);

impl<'a> Dimension<'a, TransformSummary> for OutputRows {
    fn zero((): ()) -> Self {
        Self(0)
    }

    fn add_summary(&mut self, summary: &'a TransformSummary, (): ()) {
        self.0 += summary.output_rows;
    }
}

type InputToOutput = Dimensions<InputRows, OutputRows>;
type OutputToInput = Dimensions<OutputRows, InputRows>;

/// 当前受影响范围内的块规格，不作为跨快照状态保存。
struct BlockSpec {
    wrap_row: usize,
    hidden_end: usize,
    placement: Arc<PlacedBlock>,
}

type CustomRowMap = HashMap<CustomBlockId, (DisplayRow, usize, bool)>;

#[derive(Debug, Clone)]
pub(super) struct BlockSnapshot {
    wrap_snapshot: WrapSnapshot,
    transforms: SumTree<Transform>,
    folded_files: Arc<HashSet<PathBuf>>,
    geometry_epoch: u64,
    file_blocks: Arc<[FileBlock]>,
    file_rows: Arc<HashMap<FileBlockId, DisplayRow>>,
    custom_blocks: Arc<[CustomBlock]>,
    custom_rows: Arc<CustomRowMap>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BlockRow {
    index: DisplayRow,
    height: usize,
    kind: BlockRowKind,
    excerpt: Option<ExcerptSnapshot>,
    diff_status: Option<DiffRowStatus>,
}

impl BlockRow {
    pub(crate) fn index(&self) -> DisplayRow {
        self.index
    }

    pub(crate) fn height(&self) -> usize {
        self.height
    }

    pub(crate) fn diff_status(&self) -> Option<DiffRowStatus> {
        self.diff_status
    }

    pub(crate) fn text_kind(&self) -> Option<&WrapRowKind> {
        match &self.kind {
            BlockRowKind::Text(kind) => Some(kind),
            BlockRowKind::Block(_) => None,
        }
    }

    pub(crate) fn block(&self) -> Option<&DisplayBlock> {
        match &self.kind {
            BlockRowKind::Text(_) => None,
            BlockRowKind::Block(block) => Some(block),
        }
    }

    pub(crate) fn excerpt(&self) -> Option<&ExcerptSnapshot> {
        self.excerpt.as_ref()
    }
}

#[derive(Debug, Clone, PartialEq)]
enum BlockRowKind {
    Text(WrapRowKind),
    Block(DisplayBlock),
}

/// Block/Wrap 连续显示流的游标。
///
/// 它是布局和命中测试共同使用的显示快照入口：Block 层只负责插入虚拟块，
/// 文本行交给同一个 `WrapRows` 游标连续消费。虚拟块不再迫使调用方重新查询整段行映射。
pub(crate) struct BlockRows<'a> {
    snapshot: &'a BlockSnapshot,
    block_cursor: sum_tree::Cursor<'a, 'static, Transform, OutputToInput>,
    wrap_rows: WrapRows<'a>,
    row: usize,
    end: usize,
}

impl<'a> BlockRows<'a> {
    pub(super) fn new(
        snapshot: &'a BlockSnapshot,
        start_row: DisplayRow,
        line_count: usize,
    ) -> Self {
        let start = start_row.get().min(snapshot.line_count());
        let end = start.saturating_add(line_count).min(snapshot.line_count());
        let mut block_cursor = snapshot.transforms.cursor::<OutputToInput>(());
        block_cursor.seek(&OutputRows(start), Bias::Right);
        let wrap_start = block_cursor
            .item()
            .map(|transform| {
                let transform_start = *block_cursor.start();
                match &transform.kind {
                    TransformKind::Text => {
                        transform_start.1.0 + start.saturating_sub(transform_start.0.0)
                    }
                    TransformKind::Block(_) => transform_start.1.0,
                }
            })
            .unwrap_or(snapshot.wrap_snapshot.line_count());
        let wrap_rows = snapshot
            .wrap_snapshot
            .rows(wrap_start, snapshot.wrap_snapshot.line_count());
        let mut this = Self {
            snapshot,
            block_cursor,
            wrap_rows,
            row: start,
            end,
        };
        this.seek_wrap_to_current_transform();
        this
    }

    fn seek_wrap_to_current_transform(&mut self) {
        if self.block_cursor.item().is_some() {
            let wrap_row = self.current_wrap_row();
            if let Some(wrap_row) = wrap_row {
                self.wrap_rows.seek_forward(wrap_row);
            }
        }
    }

    fn current_wrap_row(&self) -> Option<usize> {
        let transform = self.block_cursor.item()?;
        let start = *self.block_cursor.start();
        Some(match &transform.kind {
            TransformKind::Text => start.1.0 + self.row.saturating_sub(start.0.0),
            TransformKind::Block(_) => start.1.0,
        })
    }

    pub(crate) fn next(&mut self) -> Option<BlockRow> {
        if self.row >= self.end {
            return None;
        }
        let transform = self.block_cursor.item()?;
        let transform_start = *self.block_cursor.start();
        match &transform.kind {
            TransformKind::Block(placement) => {
                let height = placement.height;
                let kind = placement.kind;
                let source = self.snapshot.source_for_placement(placement)?;
                let display_row = transform_start.0.0;
                self.row = (display_row + height).min(self.end);
                self.block_cursor.next();
                self.seek_wrap_to_current_transform();
                Some(BlockRow {
                    index: DisplayRow::new(display_row),
                    height,
                    kind: BlockRowKind::Block(DisplayBlock { kind, source }),
                    excerpt: None,
                    diff_status: None,
                })
            }
            TransformKind::Text => {
                let wrap_row = transform_start.1.0 + self.row - transform_start.0.0;
                self.wrap_rows.seek_forward(wrap_row);
                let wrap = self.wrap_rows.next()?;
                let excerpt = self.wrap_rows.current_excerpt();
                let diff_status = self.wrap_rows.current_diff_row_status();
                let row = BlockRow {
                    index: DisplayRow::new(self.row),
                    height: 1,
                    kind: BlockRowKind::Text(wrap),
                    excerpt,
                    diff_status,
                };
                self.row += 1;
                if self.row >= transform_start.0.0 + transform.output_rows {
                    self.block_cursor.next();
                    self.seek_wrap_to_current_transform();
                }
                Some(row)
            }
        }
    }

    pub(crate) fn source_line_ranges(mut self) -> Vec<Range<Line>> {
        let mut lines = BTreeSet::new();
        while let Some(row) = self.next() {
            let BlockRowKind::Text(WrapRowKind::Text {
                source,
                projected_line,
                ..
            }) = row.kind
            else {
                continue;
            };
            if let Some(segments) = self
                .snapshot
                .wrap_snapshot
                .tab_snapshot()
                .fold_snapshot()
                .fold_row_segments(ProjectedLineIndex::new(projected_line))
            {
                for segment in segments.iter() {
                    if let super::fold_map::FoldRowSegmentKind::Text { stream_line, .. } =
                        segment.kind
                    {
                        lines.insert(stream_line);
                    }
                }
            } else {
                lines.insert(source);
            }
        }
        let mut ranges = Vec::new();
        let mut lines = lines.into_iter().peekable();
        while let Some(start) = lines.next() {
            let mut end = start;
            while lines.peek().is_some_and(|line| line.get() == end.get() + 1) {
                end = lines.next().expect("连续源行的下一个元素必须存在");
            }
            ranges.push(start..Line::new(end.get() + 1));
        }
        ranges
    }
}

enum RowMapping<'a> {
    Text(WrapRow),
    Block(&'a PlacedBlock),
}

/// 块在换行投影中吞掉的行区间终点。
///
/// 整文件折叠块延续到下一个块（或投影末尾），普通块不隐藏任何换行行。
fn wrap_span(snapshot: &WrapSnapshot, range: MultiBufferRange) -> Range<usize> {
    let start = snapshot
        .offset_to_wrap_point(range.start(), DisplayBias::Right)
        .expect("窗口起点必须属于换行快照")
        .row()
        .get();
    let end = if range.end() == snapshot.buffer_snapshot().len_bytes() {
        snapshot.line_count()
    } else {
        snapshot
            .offset_to_wrap_point(range.end(), DisplayBias::Right)
            .expect("窗口终点必须属于换行快照")
            .row()
            .get()
    };
    start..end
}

// 文件尾间隙与下一文件标题共用输入行，必须在同一次 patch 中重算。
fn with_following_boundary(snapshot: &WrapSnapshot, range: MultiBufferRange) -> Range<usize> {
    let rows = wrap_span(snapshot, range);
    rows.start..(rows.end + 1).min(snapshot.line_count())
}

/// 只读取变化范围内的逻辑边界；未变化的块描述保留在变换树中。
fn compute_specs_in_range(
    snapshot: &WrapSnapshot,
    folded_files: &HashSet<PathBuf>,
    rows: Range<usize>,
) -> Vec<BlockSpec> {
    let buffer = snapshot.buffer_snapshot();
    let (start, _) = snapshot
        .resolve_wrap_point(
            WrapPoint::new(WrapRow::new(rows.start), DisplayColumn::ZERO),
            DisplayBias::Left,
        )
        .expect("块 patch 起点必须属于换行快照");
    let end = if rows.end == snapshot.line_count() {
        buffer.len_bytes()
    } else {
        snapshot
            .resolve_wrap_point(
                WrapPoint::new(WrapRow::new(rows.end), DisplayColumn::ZERO),
                DisplayBias::Left,
            )
            .expect("块 patch 终点必须属于换行快照")
            .0
    };
    let mut specs = Vec::new();
    let mut positions = MultiBufferCoordinateCursor::new(buffer);
    let mut fold_points = snapshot.tab_snapshot().fold_snapshot().point_cursor();
    let mut tab_points = snapshot.tab_snapshot().point_cursor();
    let mut wrap_points = snapshot.point_cursor();
    let mut anchors = MultiBufferCoordinateCursor::new(buffer);
    let append_bottom = |excerpt: &ExcerptSnapshot, row, specs: &mut Vec<BlockSpec>| {
        if !folded_files.contains(excerpt.file_path()) {
            let (lines, total) = buffer.excerpt_lines(excerpt);
            if lines.end < total {
                append_gap(
                    specs,
                    row,
                    buffer.anchor_at(excerpt.output_range().start(), Affinity::Before),
                    DisplayBlockKind::ExcerptEnd,
                );
            }
        }
    };
    for boundary in buffer.excerpt_boundaries_in_range(start..=end) {
        let excerpt = boundary.next();
        let position = positions
            .byte_to_position(excerpt.output_range().start())
            .expect("逻辑边界必须属于组合快照");
        let folded = fold_points
            .map(position, DisplayBias::Left)
            .expect("逻辑边界必须属于折叠快照");
        let row = wrap_points
            .map(tab_points.map(folded), DisplayBias::Right)
            .expect("逻辑边界必须属于换行快照")
            .row()
            .get();
        if row < rows.start || row >= rows.end {
            continue;
        }
        if boundary.starts_new_buffer()
            && let Some(previous) = boundary.previous()
        {
            append_bottom(previous, row, &mut specs);
        }
        let folded = folded_files.contains(excerpt.file_path());
        let anchor = anchors.anchor_at(excerpt.output_range().start(), Affinity::Before);
        if boundary.starts_new_buffer() {
            let hidden_end = if folded {
                wrap_span(
                    snapshot,
                    buffer
                        .buffer_range(excerpt.buffer_id())
                        .expect("边界必须属于当前文件索引"),
                )
                .end
            } else {
                row
            };
            specs.push(BlockSpec {
                wrap_row: row,
                hidden_end,
                placement: Arc::new(PlacedBlock {
                    anchor,
                    file: None,
                    custom: None,
                    folded,
                    height: FILE_HEADER_HEIGHT,
                    kind: DisplayBlockKind::BufferHeader,
                }),
            });
        }
        if !folded {
            let (lines, _) = buffer.excerpt_lines(excerpt);
            let start = boundary
                .previous()
                .filter(|_| !boundary.starts_new_buffer())
                .map_or(0, |prev| buffer.excerpt_lines(prev).0.end);
            if start < lines.start {
                let kind = if boundary.starts_new_buffer() {
                    DisplayBlockKind::ExcerptStart
                } else {
                    DisplayBlockKind::ExcerptBoundary
                };
                append_gap(&mut specs, row, anchor, kind);
            }
        }
    }
    if rows.end == snapshot.line_count()
        && !buffer.is_singleton()
        && let Some(last) = buffer.last_excerpt()
    {
        append_bottom(&last, rows.end, &mut specs);
    }
    specs
}

fn append_gap(
    specs: &mut Vec<BlockSpec>,
    row: usize,
    anchor: MultiBufferAnchor,
    kind: DisplayBlockKind,
) {
    specs.push(BlockSpec {
        wrap_row: row,
        hidden_end: row,
        placement: Arc::new(PlacedBlock {
            anchor,
            file: None,
            custom: None,
            folded: false,
            height: EXCERPT_BOUNDARY_HEIGHT,
            kind,
        }),
    });
}

fn push_text_rows(transforms: &mut SumTree<Transform>, rows: usize) {
    if rows == 0 {
        return;
    }
    if transforms
        .last()
        .is_some_and(|last| last.kind == TransformKind::Text)
    {
        transforms.update_last(
            |last| {
                last.input_rows += rows;
                last.output_rows += rows;
            },
            (),
        );
    } else {
        transforms.push(
            Transform {
                kind: TransformKind::Text,
                input_rows: rows,
                output_rows: rows,
            },
            (),
        );
    }
}

fn append_transforms(transforms: &mut SumTree<Transform>, mut suffix: SumTree<Transform>) {
    if transforms
        .last()
        .is_some_and(|last| last.kind == TransformKind::Text)
        && let Some(first) = suffix
            .first()
            .filter(|first| first.kind == TransformKind::Text)
    {
        let rows = first.input_rows;
        let mut cursor = suffix.cursor::<InputRows>(());
        cursor.next();
        cursor.next();
        let remaining = cursor.suffix();
        drop(cursor);
        suffix = remaining;
        push_text_rows(transforms, rows);
    }
    transforms.append(suffix, ());
}

fn custom_block_wrap_row(snapshot: &WrapSnapshot, block: &CustomBlock) -> usize {
    if block.anchor == MultiBufferAnchor::Max {
        return snapshot.line_count();
    }
    let buffer = snapshot.buffer_snapshot();
    let offset = buffer
        .anchor_offset(&block.anchor)
        .expect("自定义块锚点必须可解析");
    let line = buffer
        .byte_to_line(offset)
        .expect("自定义块锚点必须位于有效行");
    match block.placement {
        #[cfg(test)]
        BlockPlacement::Above => {
            let line_start = buffer
                .line_start_byte(line)
                .expect("自定义块所在行必须有效");
            snapshot
                .offset_to_wrap_point(line_start, DisplayBias::Right)
                .expect("自定义块边界必须可投影")
                .row()
                .get()
        }
        BlockPlacement::Below => {
            let next_line = Line::new(line.get() + 1);
            match buffer.line_start_byte(next_line) {
                Ok(next_start) => snapshot
                    .offset_to_wrap_point(next_start, DisplayBias::Right)
                    .expect("自定义块边界必须可投影")
                    .row()
                    .get(),
                Err(_) => snapshot.line_count(),
            }
        }
    }
}

fn materialize_range(
    snapshot: &WrapSnapshot,
    folded: &HashSet<PathBuf>,
    rows: Range<usize>,
    files: &[FileBlock],
    custom_blocks: &[CustomBlock],
) -> SumTree<Transform> {
    let mut transforms = SumTree::new(());
    let mut row = rows.start;
    let mut specs = compute_specs_in_range(snapshot, folded, rows.clone());
    for file in files {
        let offset = snapshot
            .buffer_snapshot()
            .anchor_offset(&file.properties.anchor)
            .expect("文件块锚点必须可解析");
        let row = if file.properties.anchor == MultiBufferAnchor::Max {
            snapshot.line_count()
        } else {
            snapshot
                .offset_to_wrap_point(offset, DisplayBias::Right)
                .expect("文件块边界必须可投影")
                .row()
                .get()
        };
        if row < rows.start
            || row > rows.end
            || (row == rows.end && rows.end != snapshot.line_count())
        {
            continue;
        }
        let sections = if file.properties.header && folded.contains(&file.properties.path) {
            vec![(DisplayBlockKind::BufferHeader, FILE_HEADER_HEIGHT)]
        } else if file.properties.header {
            vec![
                (DisplayBlockKind::BufferHeader, FILE_HEADER_HEIGHT),
                (DisplayBlockKind::FileBody, file.properties.body_rows),
            ]
        } else {
            vec![(DisplayBlockKind::FileBody, file.properties.body_rows)]
        };
        for (kind, height) in sections {
            if height == 0 {
                continue;
            }
            specs.push(BlockSpec {
                wrap_row: row,
                hidden_end: row,
                placement: Arc::new(PlacedBlock {
                    height,
                    kind,
                    anchor: file.properties.anchor,
                    file: Some(Arc::new(file.clone())),
                    custom: None,
                    folded: folded.contains(&file.properties.path),
                }),
            });
        }
    }
    for custom in custom_blocks {
        if custom.height == 0 {
            continue;
        }
        if custom
            .file_path
            .as_ref()
            .is_some_and(|path| folded.contains(path))
        {
            continue;
        }
        let wrap_row = custom_block_wrap_row(snapshot, custom);
        if wrap_row < rows.start
            || wrap_row > rows.end
            || (wrap_row == rows.end && rows.end != snapshot.line_count())
        {
            continue;
        }
        specs.push(BlockSpec {
            wrap_row,
            hidden_end: wrap_row,
            placement: Arc::new(PlacedBlock {
                height: custom.height,
                kind: DisplayBlockKind::Custom,
                anchor: custom.anchor,
                file: None,
                custom: Some(Arc::new(custom.clone())),
                folded: false,
            }),
        });
    }
    specs.sort_by_key(|spec| {
        let (group, priority, id) = match &spec.placement.custom {
            Some(custom) => match custom.placement {
                BlockPlacement::Below => (0, custom.priority, custom.id.0),
                #[cfg(test)]
                BlockPlacement::Above => (3, custom.priority, custom.id.0),
            },
            None => match spec.placement.kind {
                DisplayBlockKind::ExcerptEnd => (1, 0, 0),
                _ if spec.placement.file.is_some() => (1, 0, 0),
                _ => (2, 0, 0),
            },
        };
        (spec.wrap_row, group, priority, id)
    });
    // 组合文档没有任何真实文本片段且完全由文件块承载时，底层空 MultiBuffer 的占位行不属于任何文本，由末尾文件块吸收，不投影为空文本行。
    if !files.is_empty()
        && snapshot.buffer_snapshot().excerpts().next().is_none()
        && rows.end == snapshot.line_count()
        && let Some(last) = specs.last_mut()
    {
        last.hidden_end = snapshot.line_count();
    }
    for spec in specs {
        assert!(
            spec.wrap_row >= row && spec.hidden_end <= rows.end,
            "块 patch 必须完整覆盖替换块"
        );
        push_text_rows(&mut transforms, spec.wrap_row - row);
        let height = spec.placement.height;
        transforms.push(
            Transform {
                kind: TransformKind::Block(spec.placement),
                input_rows: spec.hidden_end - spec.wrap_row,
                output_rows: height,
            },
            (),
        );
        row = spec.hidden_end;
    }
    push_text_rows(&mut transforms, rows.end - row);
    transforms
}

fn geometry_in_range(
    tree: &SumTree<Transform>,
    rows: Range<usize>,
) -> Vec<(Option<DisplayBlockKind>, usize, usize)> {
    let mut cursor = tree.cursor::<InputRows>(());
    cursor.seek(&InputRows(rows.start), Bias::Left);
    let mut geometry = Vec::new();
    while let Some(transform) = cursor.item() {
        let start = cursor.start().0;
        let end = cursor.end().0;
        if start >= rows.end {
            break;
        }
        match &transform.kind {
            TransformKind::Text => {
                let count = end.min(rows.end).saturating_sub(start.max(rows.start));
                if count > 0 {
                    geometry.push((None, count, count));
                }
            }
            TransformKind::Block(block) if start >= rows.start => geometry.push((
                Some(block.kind),
                transform.input_rows,
                transform.output_rows,
            )),
            TransformKind::Block(_) => {}
        }
        cursor.next();
    }
    geometry
}

fn file_rows(transforms: &SumTree<Transform>) -> Arc<HashMap<FileBlockId, DisplayRow>> {
    let mut result = HashMap::new();
    let mut cursor = transforms.cursor::<OutputRows>(());
    cursor.next();
    while let Some(transform) = cursor.item() {
        if let TransformKind::Block(block) = &transform.kind
            && let Some(file) = &block.file
            && (block.kind == DisplayBlockKind::BufferHeader || !file.properties.header)
        {
            result.insert(file.id, DisplayRow::new(cursor.start().0));
        }
        cursor.next();
    }
    Arc::new(result)
}

/// 把块自身的零文本变化换算到 WrapEdit 的配对输入空间，不能独立拼接两个锚点的邻域。
fn map_patch_rows(rows: Range<usize>, edits: &[WrapEdit], reverse: bool) -> Range<usize> {
    let map = |row: usize, end: bool| {
        let mut delta = 0isize;
        for edit in edits {
            let (from, to) = if reverse {
                (&edit.new, &edit.old)
            } else {
                (&edit.old, &edit.new)
            };
            let start = from.start.get();
            let finish = from.end.get();
            if row < start {
                break;
            }
            if row <= finish {
                if row == start && !end {
                    return to.start.get();
                }
                if row == finish {
                    return to.end.get();
                }
                return if end { to.end.get() } else { to.start.get() };
            }
            delta = to.end.get() as isize - finish as isize;
        }
        row.checked_add_signed(delta)
            .expect("WrapEdit 的配对行范围必须有效")
    };
    map(rows.start, false)..map(rows.end, true)
}

fn custom_rows(transforms: &SumTree<Transform>) -> Arc<CustomRowMap> {
    let mut result = HashMap::new();
    let mut cursor = transforms.cursor::<OutputRows>(());
    cursor.next();
    while let Some(transform) = cursor.item() {
        if let TransformKind::Block(block) = &transform.kind
            && let Some(custom) = &block.custom
        {
            result.insert(
                custom.id,
                (
                    DisplayRow::new(cursor.start().0),
                    custom.height,
                    custom.measured,
                ),
            );
        }
        cursor.next();
    }
    Arc::new(result)
}

fn custom_block_patch(snapshot: &WrapSnapshot, block: &CustomBlock) -> Range<usize> {
    let row = custom_block_wrap_row(snapshot, block);
    row.min(snapshot.line_count().saturating_sub(1))..(row + 1).min(snapshot.line_count())
}

fn file_block_patch(snapshot: &WrapSnapshot, file: &FileBlock) -> Range<usize> {
    let offset = snapshot
        .buffer_snapshot()
        .anchor_offset(&file.properties.anchor)
        .expect("文件块锚点必须可解析");
    let row = snapshot
        .offset_to_wrap_point(offset, DisplayBias::Right)
        .expect("文件块锚点必须可投影")
        .row()
        .get();
    row.min(snapshot.line_count().saturating_sub(1))..(row + 1).min(snapshot.line_count())
}

impl BlockSnapshot {
    pub(super) fn wrap_snapshot(&self) -> &WrapSnapshot {
        &self.wrap_snapshot
    }

    /// 源到显示行的几何代际；换行断点或逻辑窗口映射变化都必须推进。
    pub(super) fn geometry_epoch(&self) -> u64 {
        self.geometry_epoch
    }

    pub(crate) fn rows(&self, start_row: DisplayRow, line_count: usize) -> BlockRows<'_> {
        BlockRows::new(self, start_row, line_count)
    }

    pub(super) fn point_cursor(&self) -> BlockPointCursor<'_> {
        BlockPointCursor {
            snapshot: self,
            cursor: self.transforms.cursor::<InputToOutput>(()),
        }
    }

    pub(super) fn new(
        wrap_snapshot: WrapSnapshot,
        folded_files: &Arc<HashSet<PathBuf>>,
        file_blocks: &Arc<[FileBlock]>,
        custom_blocks: &Arc<[CustomBlock]>,
    ) -> Self {
        let transforms = materialize_range(
            &wrap_snapshot,
            folded_files,
            0..wrap_snapshot.line_count(),
            file_blocks,
            custom_blocks,
        );
        let file_rows = file_rows(&transforms);
        let custom_rows = custom_rows(&transforms);
        let snapshot = Self {
            wrap_snapshot,
            transforms,
            folded_files: folded_files.clone(),
            geometry_epoch: 0,
            file_blocks: file_blocks.clone(),
            file_rows,
            custom_blocks: custom_blocks.clone(),
            custom_rows,
        };
        snapshot.check_invariants();
        snapshot
    }

    pub(super) fn folded_files_match(&self, folded: &Arc<HashSet<PathBuf>>) -> bool {
        Arc::ptr_eq(&self.folded_files, folded)
    }

    pub(super) fn has_expanded_buffers(&self) -> bool {
        self.transforms.summary().expanded_headers > 0
    }

    fn source_for_placement(&self, placement: &PlacedBlock) -> Option<DisplayBlockSource> {
        if let Some(custom) = &placement.custom {
            return Some(DisplayBlockSource::Custom(custom.clone()));
        }
        if let Some(file) = &placement.file {
            return Some(DisplayBlockSource::File(file.clone()));
        }
        self.excerpt_for_placement(placement)
            .map(DisplayBlockSource::Text)
    }

    pub(super) fn file_blocks_match(&self, files: &Arc<[FileBlock]>) -> bool {
        Arc::ptr_eq(&self.file_blocks, files)
    }

    pub(super) fn custom_blocks_match(&self, blocks: &Arc<[CustomBlock]>) -> bool {
        Arc::ptr_eq(&self.custom_blocks, blocks)
    }

    pub(super) fn custom_block_info(&self, id: CustomBlockId) -> Option<(DisplayRow, usize, bool)> {
        self.custom_rows.get(&id).copied()
    }

    pub(super) fn row_for_file_block(&self, id: FileBlockId) -> Option<DisplayRow> {
        self.file_rows.get(&id).copied()
    }

    pub(super) fn file_block_at_row(
        &self,
        row: DisplayRow,
    ) -> Option<(FileBlockId, DisplayRow, MultiBufferAnchor)> {
        let (start, _, transform) =
            self.transforms
                .find::<OutputToInput, _>((), &OutputRows(row.get()), Bias::Right);
        let TransformKind::Block(block) = &transform?.kind else {
            return None;
        };
        if block.kind == DisplayBlockKind::Custom {
            return None;
        }
        let file = block.file.as_ref()?;
        let header = if block.kind == DisplayBlockKind::FileBody && file.properties.header {
            start.0.0.saturating_sub(FILE_HEADER_HEIGHT)
        } else {
            start.0.0
        };
        Some((file.id, DisplayRow::new(header), block.anchor))
    }

    fn excerpt_for_placement(&self, placement: &PlacedBlock) -> Option<ExcerptSnapshot> {
        let buffer = self.wrap_snapshot.buffer_snapshot();
        let offset = buffer
            .anchor_offset(&placement.anchor)
            .expect("块 Anchor 必须在当前快照上有效");
        buffer.logical_excerpt_at_output_offset(offset)
    }

    /// WrapEdit 与逻辑边界／策略变化合并成同一份块 patch；沿旧树拼接未变化的部分。
    pub(super) fn sync(
        &self,
        wrap_snapshot: WrapSnapshot,
        folded_files: &Arc<HashSet<PathBuf>>,
        wrap_edits: &[WrapEdit],
        file_blocks: &Arc<[FileBlock]>,
        custom_blocks: &Arc<[CustomBlock]>,
    ) -> Self {
        let mut edits = wrap_edits.to_vec();
        let files_changed = !Arc::ptr_eq(&self.file_blocks, file_blocks);
        if files_changed {
            let old_files = self
                .file_blocks
                .iter()
                .map(|file| (file.id, file))
                .collect::<HashMap<_, _>>();
            let new_files = file_blocks
                .iter()
                .map(|file| (file.id, file))
                .collect::<HashMap<_, _>>();
            let relative_order_changed = self
                .file_blocks
                .iter()
                .filter(|file| new_files.contains_key(&file.id))
                .map(|file| file.id)
                .ne(file_blocks
                    .iter()
                    .filter(|file| old_files.contains_key(&file.id))
                    .map(|file| file.id));
            let ids = old_files
                .keys()
                .chain(new_files.keys())
                .copied()
                .collect::<HashSet<_>>();
            for id in ids {
                let old = old_files.get(&id);
                let new = new_files.get(&id);
                if old == new && !relative_order_changed {
                    continue;
                }
                if let Some(old_file) = old {
                    let rows = file_block_patch(&self.wrap_snapshot, old_file);
                    let new_rows = map_patch_rows(rows.clone(), wrap_edits, false);
                    edits.push(WrapEdit::from_indices(rows, new_rows));
                }
                if let Some(new_file) = new {
                    let rows = file_block_patch(&wrap_snapshot, new_file);
                    let old_rows = map_patch_rows(rows.clone(), wrap_edits, true);
                    edits.push(WrapEdit::from_indices(old_rows, rows));
                }
            }
        }
        let custom_changed = !Arc::ptr_eq(&self.custom_blocks, custom_blocks);
        let mut custom_geometry_changed = false;
        if custom_changed {
            let old_custom = self
                .custom_blocks
                .iter()
                .map(|block| (block.id, block))
                .collect::<HashMap<_, _>>();
            let new_custom = custom_blocks
                .iter()
                .map(|block| (block.id, block))
                .collect::<HashMap<_, _>>();
            let ids = old_custom
                .keys()
                .chain(new_custom.keys())
                .copied()
                .collect::<HashSet<_>>();
            for id in ids {
                let old = old_custom.get(&id).copied();
                let new = new_custom.get(&id).copied();
                if let (Some(old_block), Some(new_block)) = (old, new)
                    && old_block.geometry_eq(new_block)
                {
                    continue;
                }
                custom_geometry_changed = true;
                if let Some(old_block) = old {
                    let rows = custom_block_patch(&self.wrap_snapshot, old_block);
                    let new_rows = map_patch_rows(rows.clone(), wrap_edits, false);
                    edits.push(WrapEdit::from_indices(rows, new_rows));
                }
                if let Some(new_block) = new {
                    let rows = custom_block_patch(&wrap_snapshot, new_block);
                    let old_rows = map_patch_rows(rows.clone(), wrap_edits, true);
                    edits.push(WrapEdit::from_indices(old_rows, rows));
                }
            }
        }
        let boundary_change = wrap_snapshot
            .buffer_snapshot()
            .excerpt_boundary_change(self.wrap_snapshot.buffer_snapshot());
        let mut geometry_changed = files_changed
            || custom_geometry_changed
            || !wrap_edits.is_empty()
            || boundary_change.is_some();
        if let Some((old, new)) = boundary_change {
            edits.push(WrapEdit::from_indices(
                with_following_boundary(&self.wrap_snapshot, old),
                with_following_boundary(&wrap_snapshot, new),
            ));
        }
        if !Arc::ptr_eq(&self.folded_files, folded_files) {
            for id in self.folded_files.symmetric_difference(folded_files) {
                for file in self
                    .file_blocks
                    .iter()
                    .chain(file_blocks.iter())
                    .filter(|file| &file.properties.path == id)
                {
                    let old = file_block_patch(&self.wrap_snapshot, file);
                    let new = file_block_patch(&wrap_snapshot, file);
                    edits.push(WrapEdit::from_indices(old, new));
                }
                for block in self
                    .custom_blocks
                    .iter()
                    .chain(custom_blocks.iter())
                    .filter(|block| block.file_path.as_ref() == Some(id))
                {
                    let old = custom_block_patch(&self.wrap_snapshot, block);
                    let new = custom_block_patch(&wrap_snapshot, block);
                    edits.push(WrapEdit::from_indices(old, new));
                }

                if let (Some(old), Some(new)) = (
                    self.wrap_snapshot
                        .buffer_snapshot()
                        .excerpts()
                        .find(|excerpt| excerpt.file_path() == id)
                        .and_then(|excerpt| {
                            self.wrap_snapshot
                                .buffer_snapshot()
                                .buffer_range(excerpt.buffer_id())
                        }),
                    wrap_snapshot
                        .buffer_snapshot()
                        .excerpts()
                        .find(|excerpt| excerpt.file_path() == id)
                        .and_then(|excerpt| {
                            wrap_snapshot
                                .buffer_snapshot()
                                .buffer_range(excerpt.buffer_id())
                        }),
                ) {
                    edits.push(WrapEdit::from_indices(
                        with_following_boundary(&self.wrap_snapshot, old),
                        with_following_boundary(&wrap_snapshot, new),
                    ));
                }
            }
        }
        edits.sort_by_key(|edit| edit.old.start);
        let mut merged: Vec<WrapEdit> = Vec::new();
        for edit in edits {
            if let Some(last) = merged.last_mut()
                && edit.old.start <= last.old.end
            {
                last.old.end = last.old.end.max(edit.old.end);
                last.new.end = last.new.end.max(edit.new.end);
                last.new.start = last.new.start.min(edit.new.start);
            } else {
                merged.push(edit);
            }
        }
        if merged.is_empty() {
            let custom_rows = if custom_changed {
                let mut rows = (*self.custom_rows).clone();
                for block in custom_blocks.iter() {
                    if let Some((row, _, _)) = rows.get(&block.id).copied() {
                        rows.insert(block.id, (row, block.height, block.measured));
                    }
                }
                Arc::new(rows)
            } else {
                self.custom_rows.clone()
            };
            let snapshot = Self {
                wrap_snapshot,
                transforms: self.transforms.clone(),
                folded_files: folded_files.clone(),
                geometry_epoch: self.geometry_epoch,
                file_blocks: file_blocks.clone(),
                file_rows: self.file_rows.clone(),
                custom_blocks: custom_blocks.clone(),
                custom_rows,
            };
            snapshot.check_invariants();
            return snapshot;
        }
        let mut transforms = SumTree::new(());
        let mut cursor = self.transforms.cursor::<InputRows>(());
        let mut edits = merged.into_iter().peekable();
        while let Some(edit) = edits.next() {
            let mut old_start = edit.old.start.get();
            let mut new_start = edit.new.start.get();
            append_transforms(
                &mut transforms,
                cursor.slice(&InputRows(old_start), Bias::Left),
            );
            if cursor.item().is_some_and(|transform| {
                transform.kind == TransformKind::Text && cursor.end().0 == old_start
            }) {
                push_text_rows(
                    &mut transforms,
                    cursor.item().expect("文本变换必须存在").input_rows,
                );
                cursor.next();
            }
            if let Some(transform) = cursor.item() {
                let prefix = old_start - cursor.start().0;
                if transform.kind == TransformKind::Text {
                    push_text_rows(&mut transforms, prefix);
                } else if prefix > 0 {
                    old_start -= prefix;
                    new_start -= prefix;
                }
            }
            let mut old_end = edit.old.end.get();
            let mut new_end = edit.new.end.get();
            loop {
                cursor.seek(&InputRows(old_end), Bias::Left);
                if cursor.item().is_some() {
                    cursor.next();
                }
                // patch 扩展到文末时，末尾零输入块必须一起替换，不能同时留在 suffix 中。
                if cursor.start().0 == self.wrap_snapshot.line_count() {
                    while cursor
                        .item()
                        .is_some_and(|transform| transform.input_rows == 0)
                    {
                        cursor.next();
                    }
                }
                if let Some(next) = edits.peek()
                    && next.old.start.get() <= cursor.start().0
                {
                    let next = edits.next().expect("后续 patch 必须存在");
                    // 扩展范围内的后续编辑也会改变行数；
                    // 先采用最后一段编辑的配对终点，再扩展相同的未变化尾部，不能沿用此前推算的新终点。
                    old_end = next.old.end.get();
                    new_end = next.new.end.get();
                    continue;
                }
                let extra = cursor.start().0 - old_end;
                old_end += extra;
                new_end += extra;
                break;
            }
            let rebuilt = materialize_range(
                &wrap_snapshot,
                folded_files,
                new_start..new_end,
                file_blocks,
                custom_blocks,
            );
            geometry_changed |= geometry_in_range(&self.transforms, old_start..old_end)
                != geometry_in_range(&rebuilt, 0..new_end - new_start);
            append_transforms(&mut transforms, rebuilt);
        }
        append_transforms(&mut transforms, cursor.suffix());
        let file_rows = if geometry_changed {
            file_rows(&transforms)
        } else {
            self.file_rows.clone()
        };
        let custom_rows = if geometry_changed || custom_changed {
            custom_rows(&transforms)
        } else {
            self.custom_rows.clone()
        };
        let snapshot = Self {
            wrap_snapshot,
            transforms,
            folded_files: folded_files.clone(),
            geometry_epoch: self.geometry_epoch + u64::from(geometry_changed),
            file_blocks: file_blocks.clone(),
            file_rows,
            custom_blocks: custom_blocks.clone(),
            custom_rows,
        };
        snapshot.check_invariants();
        snapshot
    }

    pub(super) fn line_count(&self) -> usize {
        self.transforms.summary().output_rows
    }

    /// 块层的输入必须完整且仅一次地覆盖它所消费的换行投影。
    ///
    /// 这是 DisplayMap 层间快照一致性的边界检查；
    /// 不在坐标查询时才暴露漂移。
    fn check_invariants(&self) {
        debug_assert_eq!(
            self.transforms.summary().input_rows,
            self.wrap_snapshot.line_count(),
            "块投影变换的输入行必须精确覆盖换行投影"
        );
    }

    /// 返回视口顶部所在 excerpt 的文件标题。
    ///
    /// 同一文件的后续 excerpt 只有分隔块，但它同样会更新标题所代表的 excerpt，使“打开文件”等操作仍以当前可见片段为目标。
    ///
    /// 与 `BlockSnapshot::sticky_header_excerpt` 相同：以视口顶行为 key 在块变换树上 seek，再回退到最近的块边界，
    /// 成本是 O(log 变换数 + 相邻块数)，不随组合文档规模增长。
    /// 下一个文件标题属于当前帧的可见布局，由渲染层从可见块派生，本查询不向前扫描。
    pub(super) fn sticky_buffer_header(&self, top_row: DisplayRow) -> Option<StickyBufferHeader> {
        let mut cursor = self.transforms.cursor::<OutputToInput>(());
        cursor.seek(&OutputRows(top_row.get()), Bias::Right);
        if cursor.item().is_none() {
            // 视口顶行落在投影末尾之后：从最后一个变换回退。
            cursor.prev();
        }
        loop {
            let transform = cursor.item()?;
            let start_row = cursor.start().0.0;
            if start_row <= top_row.get()
                && let TransformKind::Block(placement) = &transform.kind
                && !matches!(
                    placement.kind,
                    DisplayBlockKind::ExcerptStart
                        | DisplayBlockKind::ExcerptEnd
                        | DisplayBlockKind::Custom
                )
            {
                if placement
                    .file
                    .as_ref()
                    .is_some_and(|file| !file.properties.header)
                {
                    return None;
                }
                return Some(StickyBufferHeader {
                    source_row: DisplayRow::new(if placement.kind == DisplayBlockKind::FileBody {
                        start_row.saturating_sub(FILE_HEADER_HEIGHT)
                    } else {
                        start_row
                    }),
                    source: self.source_for_placement(placement)?,
                });
            }
            if start_row == 0 {
                return None;
            }
            cursor.prev();
        }
    }

    fn wrap_row_to_display_row(&self, wrap_row: usize) -> usize {
        assert!(
            wrap_row < self.transforms.summary().input_rows,
            "换行行 {wrap_row} 超出块投影输入范围 {}",
            self.transforms.summary().input_rows
        );
        let (start, _, transform) =
            self.transforms
                .find::<InputToOutput, _>((), &InputRows(wrap_row), Bias::Right);
        match transform.map(|transform| &transform.kind) {
            Some(TransformKind::Text) => start.1.0 + wrap_row - start.0.0,
            Some(TransformKind::Block(_)) => start.1.0,
            None => unreachable!("块投影变换必须精确覆盖换行投影的每一行"),
        }
    }

    pub(super) fn projected_wrap_row_to_display_row(&self, wrap_row: usize) -> DisplayRow {
        DisplayRow::new(self.wrap_row_to_display_row(wrap_row))
    }

    fn display_row_mapping(&self, display_row: usize) -> RowMapping<'_> {
        let (start, _, transform) =
            self.transforms
                .find::<OutputToInput, _>((), &OutputRows(display_row), Bias::Right);
        match transform.map(|transform| &transform.kind) {
            Some(TransformKind::Text) => RowMapping::Text(WrapRow::new(
                start.1.0 + display_row.saturating_sub(start.0.0),
            )),
            Some(TransformKind::Block(placement)) => RowMapping::Block(placement),
            None => unreachable!("显示行必须落在块投影变换区间内"),
        }
    }

    fn is_text_row(&self, display_row: usize) -> bool {
        display_row < self.line_count()
            && matches!(self.display_row_mapping(display_row), RowMapping::Text(_))
    }

    /// 沿垂直方向跳过文件标题、excerpt 边界和自定义块等虚拟行，定位目标文本行。
    pub(super) fn step_text_row(
        &self,
        from: DisplayRow,
        direction: MovementDirection,
        step: usize,
    ) -> Option<DisplayRow> {
        let count = self.line_count();
        let (range_start, range_end) = match direction {
            MovementDirection::Previous => (0, from.get().min(count)),
            MovementDirection::Next => (from.get().saturating_add(1), count),
        };
        if range_start >= range_end {
            return None;
        }
        if step <= 1 {
            let found = match direction {
                MovementDirection::Previous => (range_start..range_end)
                    .rev()
                    .find(|&row| self.is_text_row(row)),
                MovementDirection::Next => {
                    (range_start..range_end).find(|&row| self.is_text_row(row))
                }
            };
            return found.map(DisplayRow::new);
        }
        let candidate = match direction {
            MovementDirection::Previous => from.get().saturating_sub(step),
            MovementDirection::Next => from.get().saturating_add(step).min(count - 1),
        };
        if self.is_text_row(candidate) {
            return Some(DisplayRow::new(candidate));
        }
        let found = match direction {
            MovementDirection::Previous => (range_start..candidate)
                .rev()
                .find(|&row| self.is_text_row(row))
                .or_else(|| (candidate + 1..range_end).find(|&row| self.is_text_row(row))),
            MovementDirection::Next => (candidate + 1..range_end)
                .find(|&row| self.is_text_row(row))
                .or_else(|| {
                    (range_start..candidate)
                        .rev()
                        .find(|&row| self.is_text_row(row))
                }),
        };
        found.map(DisplayRow::new)
    }

    pub(super) fn offset_to_display_point(
        &self,
        offset: MultiBufferOffset,
        bias: DisplayBias,
    ) -> DisplayMapResult<DisplayPoint> {
        let point = self.wrap_snapshot.offset_to_wrap_point(offset, bias)?;
        Ok(DisplayPoint::new(
            DisplayRow::new(self.wrap_row_to_display_row(point.row().get())),
            point.column(),
        ))
    }

    pub(super) fn resolve_display_point(
        &self,
        point: DisplayPoint,
        fold_bias: DisplayBias,
    ) -> DisplayMapResult<(MultiBufferOffset, DisplayBias)> {
        if point.row().get() >= self.line_count() {
            return Err(CoordinateError::LineOutOfBounds(Line::new(point.row().get())).into());
        }
        match self.display_row_mapping(point.row().get()) {
            RowMapping::Text(row) => self
                .wrap_snapshot
                .resolve_wrap_point(WrapPoint::new(row, point.column()), fold_bias),
            RowMapping::Block(placement) if placement.file.is_some() => Ok((
                self.wrap_snapshot
                    .buffer_snapshot()
                    .anchor_offset(&placement.anchor)
                    .expect("文件块锚点必须可解析"),
                DisplayBias::Right,
            )),
            RowMapping::Block(placement) => self
                .excerpt_for_placement(placement)
                .map(|excerpt| {
                    let offset = if placement.kind == DisplayBlockKind::ExcerptEnd {
                        excerpt.output_range().end()
                    } else {
                        excerpt.output_range().start()
                    };
                    (offset, DisplayBias::Right)
                })
                .ok_or_else(|| {
                    CoordinateError::LineOutOfBounds(Line::new(point.row().get())).into()
                }),
        }
    }

    pub(super) fn beginning_of_row(
        &self,
        point: DisplayPoint,
    ) -> DisplayMapResult<(MultiBufferOffset, DisplayBias)> {
        if point.row().get() >= self.line_count() {
            return Err(CoordinateError::LineOutOfBounds(Line::new(point.row().get())).into());
        }
        match self.display_row_mapping(point.row().get()) {
            RowMapping::Text(row) => self.wrap_snapshot.beginning_of_row(row),
            RowMapping::Block(_) => self.resolve_display_point(point, DisplayBias::Left),
        }
    }

    pub(super) fn end_of_row(
        &self,
        point: DisplayPoint,
    ) -> DisplayMapResult<(MultiBufferOffset, DisplayBias)> {
        if point.row().get() >= self.line_count() {
            return Err(CoordinateError::LineOutOfBounds(Line::new(point.row().get())).into());
        }
        match self.display_row_mapping(point.row().get()) {
            RowMapping::Text(row) => self.wrap_snapshot.end_of_row(row),
            RowMapping::Block(_) => self.resolve_display_point(point, DisplayBias::Left),
        }
    }

    pub(super) fn project_text_range(
        &self,
        range: MultiBufferRange,
    ) -> DisplayMapResult<Vec<DisplayRange>> {
        Ok(self
            .wrap_snapshot
            .project_text_range(range)?
            .into_iter()
            .map(|range| {
                let start = range.start();
                let end = range.end();
                DisplayRange::new(
                    DisplayPoint::new(
                        DisplayRow::new(self.wrap_row_to_display_row(start.row().get())),
                        DisplayColumn::new(start.column().get()),
                    ),
                    DisplayPoint::new(
                        DisplayRow::new(self.wrap_row_to_display_row(end.row().get())),
                        DisplayColumn::new(end.column().get()),
                    ),
                )
            })
            .collect())
    }

    pub(super) fn line_to_display_row(&self, offset: MultiBufferOffset) -> Option<DisplayRow> {
        self.offset_to_display_point(offset, DisplayBias::Right)
            .ok()
            .map(DisplayPoint::row)
    }
}

/// 按 Wrap 点顺序映射显示点，复用块插入变换树位置。
pub(crate) struct BlockPointCursor<'a> {
    snapshot: &'a BlockSnapshot,
    cursor: sum_tree::Cursor<'a, 'static, Transform, InputToOutput>,
}

impl BlockPointCursor<'_> {
    pub(super) fn reset(&mut self) {
        self.cursor.reset();
    }

    pub(super) fn map(&mut self, point: WrapPoint) -> DisplayPoint {
        let input_row = point.row().get();
        if self.cursor.did_seek() && input_row >= self.cursor.start().0.0 {
            self.cursor.seek_forward(&InputRows(input_row), Bias::Right);
        } else {
            self.cursor.seek(&InputRows(input_row), Bias::Right);
        }

        let Some(transform) = self.cursor.item() else {
            return DisplayPoint::new(DisplayRow::new(self.snapshot.line_count()), point.column());
        };
        let (output_row, column) = match transform.kind {
            TransformKind::Text => (
                self.cursor.start().1.0 + input_row - self.cursor.start().0.0,
                point.column(),
            ),
            TransformKind::Block(_) => (self.cursor.start().1.0, DisplayColumn::ZERO),
        };
        DisplayPoint::new(DisplayRow::new(output_row), column)
    }
}

#[cfg(test)]
#[path = "tests/block_map_tests.rs"]
mod tests;
