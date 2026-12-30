//! Editor gutter 的尺寸与逐帧布局数据。
//!
//! Gutter 与正文共享垂直 DisplayRow 投影，但拥有独立的水平区域，不随正文横向滚动。

use std::{ops::Range, sync::Arc};

use gpui::{Bounds, Pixels, Point, ShapedLine, px};
use zcv_text::Line;

use crate::display_map::DisplayRow;

/// 至少预留四位行号，避免小文件增行时 gutter 频繁抖动。
pub(super) const MIN_LINE_NUMBER_DIGITS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GutterSlotKind {
    Annotation,
    FoldCrease,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct GutterDimensions {
    /// 折叠指示列宽（crease 绘制在行号右侧；gutter 左侧留给 git 状态竖条）。
    pub(super) crease_width: Pixels,
    pub(super) left_padding: Pixels,
    pub(super) right_padding: Pixels,
    pub(super) width: Pixels,
    pub(super) margin: Pixels,
}

impl GutterDimensions {
    pub(super) fn line_numbers_only(
        line_count: usize,
        digit_advance: Pixels,
        font_descent: Pixels,
    ) -> Self {
        let digit_count = decimal_digit_count(line_count.max(1)).max(MIN_LINE_NUMBER_DIGITS);
        let crease_width = digit_advance;
        let left_padding = digit_advance;
        let right_padding = digit_advance;
        Self {
            crease_width,
            left_padding,
            right_padding,
            width: left_padding + digit_advance * digit_count + right_padding + crease_width,
            // GPUI 不同后端对 descent 的符号约定不同，这里取其视觉距离。
            margin: font_descent.abs(),
        }
    }

    pub(super) fn full_width(self) -> Pixels {
        self.width + self.margin
    }

    pub(super) fn with_annotation_slot(mut self, enabled: bool) -> Self {
        if enabled {
            self.width += px(ANNOTATION_SLOT);
        }
        self
    }
}

pub(super) struct GutterLineNumber {
    pub(super) x: Pixels,
    pub(super) shaped: Arc<ShapedLine>,
}

/// 与正文共享垂直 `DisplayRow` 投影；每条可见源文本视觉行（含软换行续行）对应一条等高记录。
pub(super) struct GutterRow {
    pub(super) display_row: DisplayRow,
    pub(super) logical_line: Line,
    pub(super) y: Pixels,
    /// 仅逻辑行首视觉行（`fragment_index == 0`）存在行号；软换行续行为 `None`。
    pub(super) line_number: Option<GutterLineNumber>,
    /// 折叠指示（仅首视觉行存在）：`None` 不可折叠，`Some(true)` 已折叠，`Some(false)` 可折叠。
    pub(super) crease: Option<bool>,
}

pub(super) struct GutterLayout {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) line_height: Pixels,
    pub(super) rows: Vec<GutterRow>,
    /// 折叠指示列宽（crease 箭头绘制与点击 hitbox 使用）。
    pub(super) crease_width: Pixels,
}

const ANNOTATION_SLOT: f32 = 16.;
const ANNOTATION_SLOT_LEFT: f32 = 6.;

impl GutterLayout {
    pub(super) fn slot_x_range(&self, kind: GutterSlotKind) -> Range<Pixels> {
        match kind {
            GutterSlotKind::Annotation => {
                let left = self.bounds.left() + px(ANNOTATION_SLOT_LEFT);
                left..left + px(ANNOTATION_SLOT)
            }
            GutterSlotKind::FoldCrease => {
                (self.bounds.right() - self.crease_width)..self.bounds.right()
            }
        }
    }

    pub(super) fn row_at(&self, position: Point<Pixels>) -> Option<&GutterRow> {
        if !self.bounds.contains(&position) {
            return None;
        }
        self.rows
            .iter()
            .find(|r| position.y >= r.y && position.y < r.y + self.line_height)
    }

    pub(super) fn annotation_slot(&self, position: Point<Pixels>) -> Option<Line> {
        let range = self.slot_x_range(GutterSlotKind::Annotation);
        if position.x < range.start || position.x >= range.end {
            return None;
        }
        self.row_at(position).map(|r| r.logical_line)
    }

    /// 将 gutter 中的像素位置映射到最近的可见逻辑行。
    pub(super) fn logical_line_for_position(&self, position: Point<Pixels>) -> Option<Line> {
        if !self.bounds.contains(&position) {
            return None;
        }
        let first = self.rows.first()?;
        let last = self.rows.last()?;
        if position.y <= first.y {
            return Some(first.logical_line);
        }
        if position.y >= last.y + self.line_height {
            return Some(last.logical_line);
        }
        self.rows
            .iter()
            .find(|row| position.y < row.y + self.line_height)
            .map(|row| row.logical_line)
    }
}

fn decimal_digit_count(value: usize) -> usize {
    value.ilog10() as usize + 1
}

#[cfg(test)]
#[path = "tests/gutter_tests.rs"]
mod tests;
