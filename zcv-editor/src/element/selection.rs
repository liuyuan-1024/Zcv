//! 选区、背景片段与括号几何。

use std::ops::Range;

use gpui::{App, Bounds, PaintQuad, Pixels, Rgba, TextRun, Window, fill, point, px};

use zcv_language::BracketPair;
use zcv_multi_buffer::{MultiBufferOffset, MultiBufferRange};
use zcv_theme::color;
use zcv_ui::selection::{
    ALL_STRAIGHT, BOTTOM_LEFT, BOTTOM_RIGHT, Corner, CornerStyle, SelectionContourLine,
    SelectionSegmentShape, TOP_LEFT, TOP_RIGHT, paint_selection_segment, selection_corner_radius,
    selection_line_end_overshoot, selection_segment_shapes,
};

use super::{
    BackgroundFragment, CursorLayoutParams, CursorPaint, EditorLayout, LayoutLine,
    SelectedWhitespaceMarkers,
    caret::{layout_caret_at_buffer_offset, local_byte_for_display_column},
    text::inline_background_color,
};
use crate::{
    display_map::{DisplayColumn, DisplayRange},
    selection::SelectionSet,
};

/// 把选区布局为每行的投影片段（供背景片段合成管线使用）；传入 `cursor` 时一并布局光标 quad。
pub(super) fn layout_selections(
    selections: &SelectionSet,
    layout: &EditorLayout,
    cursor: Option<CursorLayoutParams>,
    window: &mut Window,
    cx: &App,
) -> (Vec<Vec<SelectionSegmentShape>>, Vec<CursorPaint>) {
    let mut per_line_segments = vec![Vec::new(); layout.lines.len()];
    let mut caret_quads = Vec::new();

    for selection in selections.as_slice().iter().copied() {
        // 选区存在时也在 head（活动端）绘制光标，表示输入插入点。
        let caret = cursor.and_then(|cursor| {
            layout_caret_at_buffer_offset(
                selection.head(),
                selection.bias(),
                layout,
                cursor,
                window,
                cx,
            )
        });
        if selection.is_caret() {
            if let Some(caret) = caret {
                caret_quads.push(caret);
            }
            continue;
        }
        if let Ok(ranges) = layout
            .display_snapshot
            .project_text_range(selection.range())
        {
            for range in ranges {
                layout_selection_segments(
                    range,
                    layout,
                    layout.line_height,
                    &mut per_line_segments,
                );
            }
            if let Some(caret) = caret {
                caret_quads.push(caret);
            }
            continue;
        }
    }

    (per_line_segments, caret_quads)
}

pub(super) fn layout_selected_whitespace(
    selections: &SelectionSet,
    layout: &EditorLayout,
    line_height: Pixels,
    window: &mut Window,
    cx: &App,
) -> Option<SelectedWhitespaceMarkers> {
    let mut ranges = Vec::new();
    for selection in selections
        .as_slice()
        .iter()
        .copied()
        .filter(|selection| !selection.is_caret())
    {
        if let Ok(projected) = layout
            .display_snapshot
            .project_text_range(selection.range())
        {
            ranges.extend(projected);
        }
    }
    if ranges.is_empty() {
        return None;
    }

    let mut positions = Vec::new();
    for line in &layout.lines {
        let row = line.row;
        for whitespace in &line.whitespaces {
            let column = DisplayColumn::new(whitespace.display_column);
            let selected = ranges.iter().any(|range| {
                let start = range.start();
                let end = range.end();
                (row > start.row() || (row == start.row() && column >= start.column()))
                    && (row < end.row() || (row == end.row() && column < end.column()))
            });
            if !selected || whitespace.byte_range.end > line.line.text.len() {
                continue;
            }
            let start_x = line.line.x_for_index(whitespace.byte_range.start);
            let end_x = line.line.x_for_index(whitespace.byte_range.end);
            positions.push((
                point(line.origin.x + start_x, line.origin.y),
                end_x - start_x,
            ));
        }
    }
    if positions.is_empty() {
        return None;
    }

    let marker = "•";
    let text_style = window.text_style();
    let font_size = text_style.font_size.to_pixels(window.rem_size()) / 2.;
    let symbol = window.text_system().shape_line(
        marker.into(),
        font_size,
        &[TextRun {
            len: marker.len(),
            font: text_style.font(),
            color: color::current(cx).editor_invisible.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    let origins = positions
        .into_iter()
        .map(|(origin, whitespace_width)| {
            point(
                origin.x + (whitespace_width - symbol.width).max(Pixels::ZERO) / 2.,
                origin.y,
            )
        })
        .collect();

    Some(SelectedWhitespaceMarkers {
        symbol,
        origins,
        line_height,
    })
}

/// 把单个投影选区切分为各显示行的片段：跨行连续段合并为轮廓（行间隙处断开），轮廓上下文在 finish_selection_contour 中计算每行四角样式。
fn layout_selection_segments(
    range: DisplayRange,
    layout: &EditorLayout,
    line_height: Pixels,
    per_line: &mut [Vec<SelectionSegmentShape>],
) {
    let corner_radius = selection_corner_radius(line_height);
    let line_end_overshoot = selection_line_end_overshoot(corner_radius);
    let start = range.start();
    let end = range.end();

    // 轮廓：连续显示行（行间隙处断开），行内为布局行索引与行内水平区间。
    let mut contour: Vec<SelectionContourLine> = Vec::new();
    let mut previous_y: Option<Pixels> = None;
    for (ix, line) in layout.lines.iter().enumerate() {
        let row = line.row;
        if row < start.row() || row > end.row() {
            continue;
        }
        if row == end.row() && row != start.row() && end.column() == DisplayColumn::ZERO {
            continue;
        }

        let tab_width = layout.display_snapshot.tab_width_at(row).get();
        let start_byte = if row == start.row() {
            local_byte_for_display_column(line, start.column().get(), tab_width)
        } else {
            0
        };
        let end_byte = if row == end.row() {
            local_byte_for_display_column(line, end.column().get(), tab_width)
        } else {
            line.line.len()
        };
        let start_x = line.origin.x + line.line.x_for_index(start_byte);
        let mut end_x = line.origin.x + line.line.x_for_index(end_byte);
        if row != end.row() {
            end_x += line_end_overshoot;
        }
        if end_x <= start_x {
            continue;
        }
        if previous_y.is_some_and(|previous| line.origin.y != previous + line_height) {
            push_segment_shapes(&contour, corner_radius, per_line);
            contour.clear();
        }
        contour.push(SelectionContourLine {
            index: ix,
            start_x,
            end_x,
        });
        previous_y = Some(line.origin.y);
    }
    push_segment_shapes(&contour, corner_radius, per_line);
}

/// 把连续行轮廓转成片段形状并按行分发。
fn push_segment_shapes(
    contour: &[SelectionContourLine],
    corner_radius: Pixels,
    per_line: &mut [Vec<SelectionSegmentShape>],
) {
    for shape in selection_segment_shapes(contour, corner_radius) {
        per_line[shape.index].push(shape);
    }
}

/// 背景片段合成管线：把选区与 run 背景（搜索高亮、语法背景）合成为每行互不重叠的着色片段，一次绘制。
/// 源按边界切分、重叠处按 base → 选区 → run 顺序混合（维持既有视觉层级），选区片段携带角样式（轮廓首末行外角圆角、行阶梯处宽行内凹/窄行外凸），run 片段为直角矩形。
pub(super) fn layout_background_fragments(
    layout: &EditorLayout,
    selection_segments: &[Vec<SelectionSegmentShape>],
    cx: &App,
) -> Vec<Vec<BackgroundFragment>> {
    let colors = color::current(cx);
    let selection_background = colors.editor_selection_background;
    layout
        .lines
        .iter()
        .zip(selection_segments)
        .map(|(line, segments)| {
            layout_line_background_fragments(line, segments, selection_background)
        })
        .collect()
}

pub(super) fn layout_line_background_fragments(
    line: &LayoutLine,
    selection_segments: &[SelectionSegmentShape],
    selection_background: Rgba,
) -> Vec<BackgroundFragment> {
    // 按所有背景源的边界切分，再合并相邻同色段。
    let mut boundaries = Vec::with_capacity(
        selection_segments.len() * 2
            + (line.backgrounds.diffs.len()
                + line.backgrounds.highlights.len()
                + line.backgrounds.runs.len())
                * 2,
    );
    for segment in selection_segments {
        boundaries.push(segment.start_x);
        boundaries.push(segment.end_x);
    }
    for (byte_range, _) in line.backgrounds.ranges() {
        // 背景字节区间属于完整行索引空间，须叠加行原点才能与选区同处绝对坐标。
        boundaries.push(line.origin.x + line.line.x_for_index(byte_range.start));
        boundaries.push(line.origin.x + line.line.x_for_index(byte_range.end));
    }
    if boundaries.is_empty() {
        return Vec::new();
    }
    boundaries.sort_unstable_by(|a, b| a.partial_cmp(b).expect("背景边界坐标必须可比较"));
    boundaries.dedup();

    let mut fragments: Vec<BackgroundFragment> = Vec::new();
    for span in boundaries.windows(2) {
        let start_x = span[0];
        let end_x = span[1];
        if end_x <= start_x {
            continue;
        }
        let selection = selection_segments
            .iter()
            .find(|segment| segment.start_x <= start_x && end_x <= segment.end_x);
        let covers = |(byte_range, _): &(Range<usize>, Rgba)| {
            let run_start = line.origin.x + line.line.x_for_index(byte_range.start);
            let run_end = line.origin.x + line.line.x_for_index(byte_range.end);
            run_start <= start_x && end_x <= run_end
        };
        let is_selection = selection.is_some();
        let Some(color) = inline_background_color(
            line.backgrounds
                .runs
                .iter()
                .filter(|range| covers(range))
                .chain(
                    line.backgrounds
                        .highlights
                        .iter()
                        .filter(|range| covers(range)),
                )
                .map(|(_, color)| *color),
            line.backgrounds
                .diffs
                .iter()
                .filter(|range| covers(range))
                .map(|(_, color)| *color),
            selection_segments
                .iter()
                .filter(|segment| segment.start_x <= start_x && end_x <= segment.end_x)
                .map(|_| selection_background),
        ) else {
            continue;
        };
        let corners = selection
            .map(|segment| segment_corners(segment, start_x, end_x))
            .unwrap_or(ALL_STRAIGHT);
        // 相邻片段同色且接缝两侧无角样式时合并，保持片段数最小。
        if let Some(last) = fragments.last_mut()
            && last.end_x == start_x
            && last.selection == is_selection
            && last.color == color
            && last.corners[TOP_RIGHT].style == CornerStyle::Straight
            && last.corners[BOTTOM_RIGHT].style == CornerStyle::Straight
            && corners[TOP_LEFT].style == CornerStyle::Straight
            && corners[BOTTOM_LEFT].style == CornerStyle::Straight
        {
            last.end_x = end_x;
            last.corners[TOP_RIGHT] = corners[TOP_RIGHT];
            last.corners[BOTTOM_RIGHT] = corners[BOTTOM_RIGHT];
            continue;
        }
        fragments.push(BackgroundFragment {
            start_x,
            end_x,
            color,
            selection: is_selection,
            corners,
        });
    }
    fragments
}

/// 片段角样式：只有与选区轮廓外缘重合的角才携带样式，内部接缝一律直角。
fn segment_corners(segment: &SelectionSegmentShape, start_x: Pixels, end_x: Pixels) -> [Corner; 4] {
    let mut corners = ALL_STRAIGHT;
    if start_x == segment.start_x {
        corners[TOP_LEFT] = segment.corners[TOP_LEFT];
        corners[BOTTOM_LEFT] = segment.corners[BOTTOM_LEFT];
    }
    if end_x == segment.end_x {
        corners[TOP_RIGHT] = segment.corners[TOP_RIGHT];
        corners[BOTTOM_RIGHT] = segment.corners[BOTTOM_RIGHT];
    }
    corners
}

pub(super) fn layout_bracket_pair(
    pair: BracketPair,
    layout: &EditorLayout,
    line_height: Pixels,
    quads: &mut Vec<PaintQuad>,
    cx: &App,
) {
    let bracket_background = color::current(cx).editor_document_highlight_bracket_background;
    for range in [pair.open, pair.close] {
        let Ok(range) = MultiBufferRange::new(
            MultiBufferOffset::new(range.start),
            MultiBufferOffset::new(range.end),
        ) else {
            continue;
        };
        let Ok(projected) = layout.display_snapshot.project_text_range(range) else {
            continue;
        };
        for range in projected {
            layout_projected_range_quad(range, layout, line_height, bracket_background, quads);
        }
    }
}

pub(super) fn layout_projected_range_quad(
    range: DisplayRange,
    layout: &EditorLayout,
    line_height: Pixels,
    background: Rgba,
    selection_quads: &mut Vec<PaintQuad>,
) {
    let start = range.start();
    let end = range.end();
    for line in &layout.lines {
        let row = line.row;
        if row < start.row() || row > end.row() {
            continue;
        }
        if row == end.row() && row != start.row() && end.column() == DisplayColumn::ZERO {
            continue;
        }

        let tab_width = layout.display_snapshot.tab_width_at(row).get();
        let (local_start, local_end) = if line.logical_line.is_none() {
            (0, line.line.len())
        } else {
            let start_byte = if row == start.row() {
                local_byte_for_display_column(line, start.column().get(), tab_width)
            } else {
                0
            };
            let end_byte = if row == end.row() {
                local_byte_for_display_column(line, end.column().get(), tab_width)
            } else {
                line.line.len()
            };
            (start_byte, end_byte)
        };
        let start_x = line.line.x_for_index(local_start);
        let mut end_x = line.line.x_for_index(local_end);
        if end_x <= start_x && row != end.row() {
            end_x = start_x + px(8.);
        }
        if end_x <= start_x {
            continue;
        }
        selection_quads.push(fill(
            Bounds::from_corners(
                point(line.origin.x + start_x, line.origin.y),
                point(line.origin.x + end_x, line.origin.y + line_height),
            ),
            background,
        ));
    }
}

/// 投影非空白文本区间的连续轮廓形状（去除每行首尾空白，忽略纯空白行与非逻辑行），复用选区圆角算法。
pub(super) fn layout_projected_non_whitespace_shapes(
    range: DisplayRange,
    layout: &EditorLayout,
    line_height: Pixels,
    out: &mut Vec<SelectionSegmentShape>,
) {
    let corner_radius = selection_corner_radius(line_height);
    let start = range.start();
    let end = range.end();
    let mut contour: Vec<SelectionContourLine> = Vec::new();
    let mut previous_y: Option<Pixels> = None;
    for (ix, line) in layout.lines.iter().enumerate() {
        let row = line.row;
        if row < start.row() || row > end.row() {
            continue;
        }
        if row == end.row() && row != start.row() && end.column() == DisplayColumn::ZERO {
            continue;
        }
        if line.logical_line.is_none() {
            continue;
        }

        let tab_width = layout.display_snapshot.tab_width_at(row).get();
        let start_byte = if row == start.row() {
            local_byte_for_display_column(line, start.column().get(), tab_width)
        } else {
            0
        };
        let end_byte = if row == end.row() {
            local_byte_for_display_column(line, end.column().get(), tab_width)
        } else {
            line.line.len()
        };
        if end_byte <= start_byte || end_byte > line.line.text.len() {
            continue;
        }
        let slice = &line.line.text[start_byte..end_byte];
        let trimmed_start = slice.trim_start();
        if trimmed_start.is_empty() {
            continue;
        }
        let trimmed = trimmed_start.trim_end();
        let non_ws_start = start_byte + (slice.len() - trimmed_start.len());
        let non_ws_end = non_ws_start + trimmed.len();
        let start_x = line.origin.x + line.line.x_for_index(non_ws_start);
        let end_x = line.origin.x + line.line.x_for_index(non_ws_end);
        if end_x <= start_x {
            continue;
        }
        if previous_y.is_some_and(|previous| line.origin.y != previous + line_height) {
            out.extend(selection_segment_shapes(&contour, corner_radius));
            contour.clear();
        }
        contour.push(SelectionContourLine {
            index: ix,
            start_x,
            end_x,
        });
        previous_y = Some(line.origin.y);
    }
    out.extend(selection_segment_shapes(&contour, corner_radius));
}

/// 通用范围高亮绘制单元（标注、未来符号/引用高亮等共享同一套非空白圆角绘制原语）。
pub(super) struct RangeHighlight {
    pub(super) color: Rgba,
    pub(super) shapes: Vec<SelectionSegmentShape>,
}

/// 把组合文本范围投影为非空白圆角轮廓形状。
pub(super) fn layout_non_whitespace_range_shapes(
    range: MultiBufferRange,
    layout: &EditorLayout,
) -> Vec<SelectionSegmentShape> {
    let mut shapes = Vec::new();
    if let Ok(ranges) = layout.display_snapshot.project_text_range(range) {
        for part in ranges {
            layout_projected_non_whitespace_shapes(part, layout, layout.line_height, &mut shapes);
        }
    }
    shapes
}

/// 按统一圆角规则绘制一组范围高亮。
pub(super) fn paint_range_highlights(
    highlights: &[RangeHighlight],
    layout: &EditorLayout,
    window: &mut Window,
) {
    let line_height = layout.line_height;
    let corner_radius = selection_corner_radius(line_height);
    for highlight in highlights {
        for shape in &highlight.shapes {
            let y = layout.lines[shape.index].origin.y;
            paint_selection_segment(
                Bounds::from_corners(point(shape.start_x, y), point(shape.end_x, y + line_height)),
                shape.corners,
                corner_radius,
                highlight.color.into(),
                window,
            );
        }
    }
}
