//! DisplayMap 的硬 Tab 展开与 Tab 点坐标。
//!
//! Tab 层不保存逐行宽度或变换树。
//! 读取 chunk 时由当前行的 Tab 点即时展开，因而同一行中的后续 Tab 总是以其真实的前置显示列计算。

use std::{borrow::Cow, num::NonZeroUsize, ops::Range};

use unicode_segmentation::UnicodeSegmentation;
use zcv_multi_buffer::MultiBufferSnapshot;
use zcv_text::Line;

use super::{
    DisplayBias,
    display_width::char_width,
    edit::ProjectionEdit,
    fold_map::{
        FoldEdit, FoldPoint, FoldSnapshot, ProjectedLineIndex, ProjectedPoint, StreamProjectedKind,
    },
};

/// Tab 层的本层点。行表示投影行，列表示展开硬 Tab 后的显示列。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TabPoint {
    row: usize,
    column: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TabPointMapping {
    point: TabPoint,
    fold_byte_column: usize,
}

impl TabPointMapping {
    pub(crate) const fn point(self) -> TabPoint {
        self.point
    }

    pub(crate) const fn fold_byte_column(self) -> usize {
        self.fold_byte_column
    }
}

impl TabPoint {
    pub(crate) const fn new(row: usize, column: usize) -> Self {
        Self { row, column }
    }

    pub(crate) const fn zero() -> Self {
        Self::new(0, 0)
    }

    pub(crate) const fn row(self) -> usize {
        self.row
    }

    pub(crate) const fn column(self) -> usize {
        self.column
    }

    /// 把一段文本摘要（行增量与尾列）推进到下一个点。
    pub(super) const fn advance(self, summary: Self) -> Self {
        if summary.row == 0 {
            Self::new(self.row, self.column + summary.column)
        } else {
            Self::new(self.row + summary.row, summary.column)
        }
    }
}

/// Tab 层的本层编辑：旧区间属于旧 Tab 快照，新区间属于新 Tab 快照。
pub(super) type TabEdit = ProjectionEdit<TabPoint>;

#[derive(Debug, Clone)]
pub(crate) struct TabSnapshot {
    fold_snapshot: FoldSnapshot,
    version: u64,
}

impl TabSnapshot {
    pub(super) fn new(fold_snapshot: FoldSnapshot) -> Self {
        Self {
            fold_snapshot,
            version: 0,
        }
    }

    pub(crate) fn tab_width_at(&self, line: Line) -> NonZeroUsize {
        self.line_byte_range(line).map_or_else(
            || self.buffer_snapshot().language_settings().tab.tab_size,
            |range| {
                self.buffer_snapshot()
                    .language_settings_at(range.start)
                    .tab
                    .tab_size
            },
        )
    }

    pub(super) fn buffer_snapshot(&self) -> &MultiBufferSnapshot {
        self.fold_snapshot.buffer_snapshot()
    }

    pub(crate) fn fold_snapshot(&self) -> &FoldSnapshot {
        &self.fold_snapshot
    }

    pub(super) fn point_cursor(&self) -> TabPointCursor<'_> {
        TabPointCursor {
            snapshot: self,
            row: None,
            line_text: None,
            tab_width: None,
        }
    }

    /// 投影行总数由下层 Fold 快照定义，不由本层编辑的行差推导。
    pub(super) fn line_count(&self) -> usize {
        self.fold_snapshot.line_count()
    }

    pub(super) fn max_point(&self) -> TabPoint {
        self.fold_point_to_tab_point(self.fold_snapshot.max_point())
    }

    /// 一段 Tab 文本范围的相对终点摘要。它可作为 Wrap 变换树的输入维度。
    pub(super) fn summary_for_range(&self, range: Range<TabPoint>) -> TabPoint {
        debug_assert!(range.start <= range.end);
        if range.start.row == range.end.row {
            TabPoint::new(0, range.end.column - range.start.column)
        } else {
            TabPoint::new(range.end.row - range.start.row, range.end.column)
        }
    }

    /// 投影行 → 对应的 buffer 行来源。
    pub(super) fn projected_kind(&self, line: Line) -> Option<StreamProjectedKind> {
        self.fold_snapshot
            .projected_kind(ProjectedLineIndex::new(line.get()))
    }

    /// 投影行 → 行文本（经折叠投影；合并行是按段合成的文本）。
    pub(super) fn line_text(&self, line: Line) -> Option<Cow<'_, str>> {
        let fold = self.fold_snapshot();
        let projected = ProjectedLineIndex::new(line.get());
        if fold.is_fold_row(projected) {
            return fold.row_text(projected);
        }
        let stream_line = self.stream_line_for_projected(line)?;
        fold.buffer_snapshot().line_text(stream_line)
    }

    /// 投影行 → 字节范围（折叠合并行锚定至其首个源行）。
    pub(super) fn line_byte_range(
        &self,
        line: Line,
    ) -> Option<Range<zcv_multi_buffer::MultiBufferOffset>> {
        let fold = self.fold_snapshot();
        let projected = ProjectedLineIndex::new(line.get());
        if let Some(anchor_stream) = fold.fold_row_anchor_stream_line(projected) {
            let start = fold.buffer_snapshot().line_start_byte(anchor_stream).ok()?;
            return Some(start..start);
        }
        let stream_line = self.stream_line_for_projected(line)?;
        fold.buffer_snapshot().line_byte_range(stream_line)
    }

    /// 投影行 → 流行号（坐标换算用）。
    pub(super) fn stream_line_for_projected(&self, line: Line) -> Option<Line> {
        match self.projected_kind(line)? {
            StreamProjectedKind::Text(source) => Some(source),
        }
    }

    pub(super) const fn version(&self) -> u64 {
        self.version
    }

    fn tab_width_for_content(&self, line: Line, content: &str) -> usize {
        if content.as_bytes().contains(&b'\t') {
            self.tab_width_at(line).get()
        } else {
            1
        }
    }

    /// Fold 点转换成 Tab 点。Fold 列是输出字节列，Tab 列是展开后的显示列。
    pub(crate) fn fold_point_to_tab_point(&self, point: FoldPoint) -> TabPoint {
        let line = Line::new(point.row());
        let Some(text) = self.line_text(line) else {
            // 组合投影的尾部端点没有可读取的行内容，但仍是合法的层间区间端点。
            // 它没有可展开的 Tab，保留同值列即可。
            return TabPoint::new(point.row(), point.column());
        };
        let content = line_content(text.as_ref());
        let column = display_column_for_byte(
            content,
            0,
            point.column().min(content.len()),
            self.tab_width_for_content(line, content),
        );
        let tab_point = TabPoint::new(point.row(), column);
        debug_assert_eq!(
            self.tab_point_to_fold_point(tab_point, DisplayBias::Left)
                .row(),
            point.row(),
            "Tab/Fold 点转换不得跨投影行"
        );
        tab_point
    }

    /// Tab 点反向转换成 Fold 点。落在 Tab 展开空格中的点按显式 Bias 吸附。
    pub(crate) fn tab_point_to_fold_point(&self, point: TabPoint, bias: DisplayBias) -> FoldPoint {
        let line = Line::new(point.row());
        let Some(text) = self.line_text(line) else {
            return FoldPoint::new(point.row(), point.column());
        };
        let content = line_content(text.as_ref());
        FoldPoint::new(
            point.row(),
            byte_for_display_column_with_bias(
                content,
                0,
                point.column(),
                self.tab_width_for_content(line, content),
                bias,
            ),
        )
    }
}

/// 把 Fold 投影字符列转换为字节列与展开后的显示列；同一查询内只保留当前行文本与 Tab 宽度。
pub(crate) struct TabPointCursor<'a> {
    snapshot: &'a TabSnapshot,
    row: Option<usize>,
    line_text: Option<Cow<'a, str>>,
    tab_width: Option<usize>,
}

impl TabPointCursor<'_> {
    pub(super) fn reset(&mut self) {
        self.row = None;
        self.line_text = None;
        self.tab_width = None;
    }

    pub(super) fn map(&mut self, point: ProjectedPoint) -> TabPointMapping {
        let row = point.line().get();
        if point.column().get() == 0 {
            return TabPointMapping {
                point: TabPoint::new(row, 0),
                fold_byte_column: 0,
            };
        }
        if self.row != Some(row) {
            self.row = Some(row);
            self.line_text = self.snapshot.line_text(Line::new(row));
            self.tab_width = None;
        }
        let Some(text) = self.line_text.as_deref() else {
            return TabPointMapping {
                point: TabPoint::new(row, point.column().get()),
                fold_byte_column: point.column().get(),
            };
        };
        let content = line_content(text);
        let fold_byte_column = byte_after_chars(content, point.column().get());
        let tab_width = if content.as_bytes().contains(&b'\t') {
            *self
                .tab_width
                .get_or_insert_with(|| self.snapshot.tab_width_at(Line::new(row)).get())
        } else {
            1
        };
        TabPointMapping {
            point: TabPoint::new(
                row,
                display_column_for_byte(content, 0, fold_byte_column, tab_width),
            ),
            fold_byte_column,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct TabMap {
    snapshot: TabSnapshot,
}

impl TabMap {
    pub(super) fn new(fold_snapshot: FoldSnapshot) -> (Self, TabSnapshot) {
        let snapshot = TabSnapshot::new(fold_snapshot);
        (
            Self {
                snapshot: snapshot.clone(),
            },
            snapshot,
        )
    }

    pub(super) fn snapshot(&self) -> &TabSnapshot {
        &self.snapshot
    }

    pub(super) fn sync(
        &mut self,
        fold_snapshot: FoldSnapshot,
        fold_edits: &[FoldEdit],
    ) -> (TabSnapshot, Vec<TabEdit>) {
        let old_snapshot = self.snapshot.clone();
        let configuration_changed = old_snapshot.buffer_snapshot().tab_settings_version()
            != fold_snapshot.buffer_snapshot().tab_settings_version();
        let fold_changed = old_snapshot.fold_snapshot.version() != fold_snapshot.version();
        let mut next = TabSnapshot {
            fold_snapshot,
            version: old_snapshot.version + u64::from(configuration_changed || fold_changed),
        };

        let edits = if configuration_changed {
            vec![ProjectionEdit::new(
                TabPoint::zero()..old_snapshot.max_point(),
                TabPoint::zero()..next.max_point(),
            )]
        } else {
            tab_edits_from_fold_edits(&old_snapshot, &next, fold_edits)
        };

        if !configuration_changed && !fold_changed {
            next.version = old_snapshot.version;
        }
        self.snapshot = next;
        (self.snapshot.clone(), edits)
    }
}

/// Fold 层的精确字节编辑直接映射为 Tab 层的精确点编辑。
///
/// 不再把端点降为行区间，也不以各编辑行数差校验或补偿整个投影。
fn tab_edits_from_fold_edits(
    old_snapshot: &TabSnapshot,
    new_snapshot: &TabSnapshot,
    fold_edits: &[FoldEdit],
) -> Vec<TabEdit> {
    fold_edits
        .iter()
        .map(|edit| {
            ProjectionEdit::new(
                old_snapshot
                    .fold_point_to_tab_point(edit.old.start.to_point(old_snapshot.fold_snapshot()))
                    ..old_snapshot.fold_point_to_tab_point(
                        edit.old.end.to_point(old_snapshot.fold_snapshot()),
                    ),
                new_snapshot
                    .fold_point_to_tab_point(edit.new.start.to_point(new_snapshot.fold_snapshot()))
                    ..new_snapshot.fold_point_to_tab_point(
                        edit.new.end.to_point(new_snapshot.fold_snapshot()),
                    ),
            )
        })
        .collect()
}

pub(super) fn line_content(text: &str) -> &str {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text)
}

pub(super) fn byte_after_chars(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(byte, _)| byte)
}

pub(crate) fn advance_display_column(column: usize, grapheme: &str, tab_width: usize) -> usize {
    if grapheme == "\t" {
        return column + tab_width - column % tab_width;
    }
    let Some(first) = grapheme.chars().next() else {
        return column;
    };
    column + char_width(first)
}

/// 在给定文本内把字节边界映射到 display-column。
pub(crate) fn display_column_for_byte(
    text: &str,
    start_column: usize,
    target_byte: usize,
    tab_width: usize,
) -> usize {
    let mut display = start_column;
    let mut byte = 0;
    for grapheme in text.graphemes(true) {
        if target_byte <= byte {
            break;
        }
        let next_byte = byte + grapheme.len();
        if target_byte < next_byte {
            break;
        }
        display = advance_display_column(display, grapheme, tab_width);
        byte = next_byte;
    }
    display
}

/// 在给定文本内把 display-column 映射回字节位置。
pub(crate) fn byte_for_display_column(
    text: &str,
    start_column: usize,
    target_column: usize,
    tab_width: usize,
) -> usize {
    byte_for_display_column_with_bias(
        text,
        start_column,
        target_column,
        tab_width,
        DisplayBias::Left,
    )
}

fn byte_for_display_column_with_bias(
    text: &str,
    start_column: usize,
    target_column: usize,
    tab_width: usize,
    bias: DisplayBias,
) -> usize {
    if target_column <= start_column {
        return 0;
    }
    let mut display = start_column;
    let mut byte = 0;
    for grapheme in text.graphemes(true) {
        if target_column == display {
            return byte;
        }
        let next_display = advance_display_column(display, grapheme, tab_width);
        let next_byte = byte + grapheme.len();
        if target_column == next_display {
            return next_byte;
        }
        if target_column > display && target_column < next_display {
            return match bias {
                DisplayBias::Left => byte,
                DisplayBias::Right => next_byte,
            };
        }
        display = next_display;
        byte = next_byte;
    }
    text.len()
}
