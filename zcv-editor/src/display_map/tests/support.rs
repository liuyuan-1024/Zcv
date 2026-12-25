//! 显示层测试共享的测试夹具与只读访问器。
//!
//! 显示热路径按显示行消费无行终止符 chunk；这里保留测试对投影行原文的断言入口与快照构造夹具。

use std::{borrow::Cow, ops::Range};

use gpui::{AppContext, Entity};
use zcv_multi_buffer::{
    DiffHunkSource, DisplayHunk, MultiBufferSnapshot, ResolvedDiffHunk, WordDiffs,
};
use zcv_text::{BufferId, Line};

pub(crate) use super::decorations::tests::hunk_rendering;
pub(crate) use super::wrap_map::WrapRowKind;

use super::{DisplayMap, DisplaySnapshot, ProjectedLineIndex};

impl DisplaySnapshot {
    /// 测试辅助：整份文档范围内的折叠入口行；生产路径只用按行/范围的点查询。
    pub(crate) fn fold_anchor_lines(&self) -> Vec<Line> {
        self.fold_snapshot()
            .fold_anchor_lines_in_range(Line::ZERO..Line::new(self.buffer_snapshot().line_count()))
    }
}

/// 由绝对坐标切片构造按段解析输入，供渲染单元测试调用。
pub(crate) fn resolved_hunks(
    hunks: &[DisplayHunk],
    expanded: &[bool],
    old_ranges: &[Option<Range<usize>>],
    word_diffs: &[WordDiffs],
) -> Vec<ResolvedDiffHunk> {
    hunks
        .iter()
        .enumerate()
        .map(|(index, hunk)| ResolvedDiffHunk {
            source: DiffHunkSource {
                buffer_id: BufferId::new(index as u64),
                range: None,
            },
            hunk: hunk.clone(),
            old_range: old_ranges.get(index).cloned().flatten(),
            expanded: expanded.get(index).copied().unwrap_or(false),
            word_diffs: word_diffs.get(index).cloned().unwrap_or_default(),
        })
        .collect()
}

pub(crate) fn new_display_map(
    cx: &mut impl AppContext,
    snapshot: impl Into<MultiBufferSnapshot>,
) -> Entity<DisplayMap> {
    cx.new(|cx| DisplayMap::new(snapshot, cx))
}

pub(crate) fn project_display_snapshot(
    cx: &mut impl AppContext,
    snapshot: impl Into<MultiBufferSnapshot>,
) -> DisplaySnapshot {
    let map = new_display_map(cx, snapshot);
    cx.update_entity(&map, |map, cx| map.snapshot(cx))
}

/// 单个投影行的完整文本（折叠合并行含占位符，保留尾部换行）。
pub(crate) fn projected_line_text(
    snapshot: &DisplaySnapshot,
    projected_line: usize,
) -> Option<Cow<'_, str>> {
    let row = ProjectedLineIndex::new(projected_line);
    let fold = snapshot.fold_snapshot();
    if fold.is_fold_row(row) {
        fold.row_text(row)
    } else {
        snapshot
            .wrap_snapshot()
            .tab_snapshot()
            .line_text(Line::new(projected_line))
    }
}

pub(crate) trait TextBlockSource {
    fn text_excerpt(&self) -> &zcv_multi_buffer::ExcerptSnapshot;
}
impl TextBlockSource for crate::display_map::DisplayBlockSource {
    fn text_excerpt(&self) -> &zcv_multi_buffer::ExcerptSnapshot {
        match self {
            Self::Text(excerpt) => excerpt,
            Self::File(_) => panic!("该测试只应出现文本文件块"),
            Self::Custom(_) => panic!("该测试只应出现文本文件块"),
        }
    }
}
