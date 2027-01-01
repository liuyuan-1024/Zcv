//! `DiffLayout::Split` 模式的单帧左栏布局、只读选区与同帧贝塞尔流桥绘制。
//!
//! 复用 `element/text.rs` 的 `shape_text_piece`、`LineBackgrounds`、`ContrastStyle` 与 `FragmentedLine`，
//! 使左栏基线文本获得与右栏一致的语法高亮对比度校正、词级差异着色、圆角选区与精确像素命中测试。

use std::{ops::Range, sync::Arc};

use gpui::{
    App, Bounds, ContentMask, HighlightStyle, Hsla, PathBuilder, Pixels, Point, Rgba, ShapedLine,
    TextAlign, TextRun, Window, fill, point, px, size,
};
use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_multi_buffer::DiffRowStatus;
use zcv_theme::color;
use zcv_ui::selection::selection_corner_radius;

use super::{
    ContrastStyle, EditorFrameCache, FragmentedLine, LineBackgrounds, LineFragment,
    diff::{diff_hunk_background_color, version_control_hunk_color},
    text::{TextPieceShaper, shape_text_piece},
};
use crate::{
    display_map::{DisplayRow, DisplaySnapshot, SplitRow, split_layout::SplitLeftCell},
    gutter::GutterDimensions,
    view::SplitLeftSelection,
};

/// 中央贝塞尔流桥宽度（像素）。
pub(super) const SPLIT_FLOW_BRIDGE_WIDTH: Pixels = px(28.);

/// 双栏布局的像素几何切片。
#[derive(Clone, Copy, Debug)]
pub(super) struct SplitPaneGeometry {
    pub(super) left_bounds: Bounds<Pixels>,
    pub(super) left_gutter_bounds: Bounds<Pixels>,
    pub(super) left_gutter_dimensions: GutterDimensions,
    pub(super) left_text_left: Pixels,
    pub(super) left_text_clip_bounds: Bounds<Pixels>,
    pub(super) bridge_bounds: Bounds<Pixels>,
    pub(super) right_bounds: Bounds<Pixels>,
}

impl SplitPaneGeometry {
    pub(super) fn compute(
        bounds: Bounds<Pixels>,
        text_right: Pixels,
        scrollbar_width: Pixels,
        left_gutter_dimensions: GutterDimensions,
    ) -> Self {
        let content_total = (bounds.size.width - scrollbar_width).max(Pixels::ZERO);
        let half_width = ((content_total - SPLIT_FLOW_BRIDGE_WIDTH) / 2.0).max(Pixels::ZERO);
        let left_bounds = Bounds {
            origin: bounds.origin,
            size: size(half_width, bounds.size.height),
        };
        let bridge_bounds = Bounds {
            origin: point(left_bounds.right(), bounds.top()),
            size: size(SPLIT_FLOW_BRIDGE_WIDTH, bounds.size.height),
        };
        let right_bounds = Bounds {
            origin: point(bridge_bounds.right(), bounds.top()),
            size: size(
                (text_right - bridge_bounds.right()).max(Pixels::ZERO),
                bounds.size.height,
            ),
        };
        let left_gutter_bounds = Bounds {
            origin: left_bounds.origin,
            size: size(
                left_gutter_dimensions.width.min(left_bounds.size.width),
                left_bounds.size.height,
            ),
        };
        let left_text_left = left_bounds.left() + left_gutter_dimensions.full_width();
        let left_text_clip_left = left_bounds.left() + left_gutter_dimensions.width;
        let left_text_clip_bounds = Bounds {
            origin: point(left_text_clip_left, left_bounds.top()),
            size: size(
                (left_bounds.right() - left_text_clip_left).max(Pixels::ZERO),
                left_bounds.size.height,
            ),
        };
        Self {
            left_bounds,
            left_gutter_bounds,
            left_gutter_dimensions,
            left_text_left,
            left_text_clip_bounds,
            bridge_bounds,
            right_bounds,
        }
    }
}

/// 左栏可见单行的塑形结果。
pub(super) struct SplitLeftLayoutLine {
    pub(super) display_row: usize,
    pub(super) y: Pixels,
    pub(super) line_number: Option<(Pixels, Arc<ShapedLine>)>,
    pub(super) line: FragmentedLine,
    pub(super) backgrounds: LineBackgrounds,
    pub(super) diff_status: Option<DiffRowStatus>,
}

/// 同帧计算出的单个贝塞尔流桥几何。
pub(super) struct SplitFlowPaint {
    pub(super) left_y: Range<Pixels>,
    pub(super) right_y: Range<Pixels>,
    pub(super) kind: DiffHunkKind,
    pub(super) staging: DiffHunkStaging,
}

/// 本帧双栏绘制与左栏命中测试所需的只读预计算数据。
pub(super) struct SplitPanePrepaint {
    pub(super) geometry: SplitPaneGeometry,
    pub(super) line_height: Pixels,
    pub(super) scroll_offset_x: Pixels,
    pub(super) left_lines: Vec<SplitLeftLayoutLine>,
    pub(super) left_empty_spans: Vec<Range<Pixels>>,
    pub(super) right_empty_spans: Vec<Range<Pixels>>,
    pub(super) aligned_spans: Vec<Range<Pixels>>,
    pub(super) flow_paints: Vec<SplitFlowPaint>,
}

impl SplitPanePrepaint {
    /// 将左栏内的鼠标像素坐标映射为 `(display_row, byte_in_rendered_line)`。
    pub(super) fn hit_test_left_position(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        if self.left_lines.is_empty() {
            return None;
        }
        let line = self
            .left_lines
            .iter()
            .find(|line| position.y >= line.y && position.y < line.y + self.line_height)
            .or_else(|| {
                if position.y < self.left_lines.first()?.y {
                    self.left_lines.first()
                } else {
                    self.left_lines.last()
                }
            })?;
        let local_x =
            (position.x - (self.geometry.left_text_left - self.scroll_offset_x)).max(Pixels::ZERO);
        let byte = line.line.closest_index_for_x(local_x);
        Some((line.display_row, byte))
    }

    /// 返回指定可见左栏行的渲染字节长度（用于双击选整行）。
    pub(super) fn left_line_len(&self, display_row: usize) -> usize {
        self.left_lines
            .iter()
            .find(|line| line.display_row == display_row)
            .map_or(0, |line| line.line.len())
    }
}

/// `layout_split_pane` 的输入参数包。
pub(super) struct SplitPaneLayoutParams<'a> {
    pub(super) display_snapshot: &'a DisplaySnapshot,
    pub(super) geometry: SplitPaneGeometry,
    pub(super) visible_rows: Range<usize>,
    pub(super) start_row: DisplayRow,
    pub(super) scroll_offset: Point<Pixels>,
    pub(super) line_height: Pixels,
    pub(super) left_selection: Option<SplitLeftSelection>,
    pub(super) minimum_contrast_for_highlights: f32,
}

/// 基于当前帧的 `DisplaySnapshot` 布局双栏左栏与同帧流桥几何。
pub(super) fn layout_split_pane(
    params: SplitPaneLayoutParams<'_>,
    frame_cache: &mut EditorFrameCache,
    window: &mut Window,
    cx: &App,
) -> Option<SplitPanePrepaint> {
    let SplitPaneLayoutParams {
        display_snapshot,
        geometry,
        visible_rows,
        start_row,
        scroll_offset,
        line_height,
        left_selection,
        minimum_contrast_for_highlights,
    } = params;
    let split = display_snapshot.split_layout()?;
    let buffer = display_snapshot.buffer_snapshot();
    let highlight_styles = display_snapshot.highlight_styles(cx);
    let colors = *color::current(cx);
    let contrast = ContrastStyle {
        editor_background: colors.canvas,
        selection_background: colors.editor_selection_background,
        minimum: minimum_contrast_for_highlights,
    };
    let text_style = window.text_style();
    let font_size = text_style.font_size.to_pixels(window.rem_size());
    let base_run = TextRun {
        len: 0,
        font: text_style.font(),
        color: text_style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    let row_y = |row: usize| -> Pixels {
        geometry.left_bounds.top() + line_height * (row as isize - start_row.get() as isize) as f32
            - scroll_offset.y
    };

    let mut left_lines = Vec::new();
    let mut left_empty_spans: Vec<Range<Pixels>> = Vec::new();
    let mut right_empty_spans: Vec<Range<Pixels>> = Vec::new();
    let mut aligned_spans: Vec<Range<Pixels>> = Vec::new();

    let shape_ctx = LeftCellShapeContext {
        buffer,
        highlight_styles: &highlight_styles,
        base_run: &base_run,
        colors: &colors,
        contrast,
        geometry: &geometry,
        font_size,
        left_selection: left_selection.and_then(SplitLeftSelection::ordered_non_empty),
    };

    for (offset, split_row) in split.rows_in_range(visible_rows.clone()).iter().enumerate() {
        let display_row = visible_rows.start + offset;
        let y0 = row_y(display_row);
        let y1 = y0 + line_height;

        match split_row {
            SplitRow::FullSpan { .. } => {}
            SplitRow::Aligned { left, right } => {
                push_merged_span(&mut aligned_spans, y0..y1);
                if let Some(cell) = left {
                    left_lines.push(shape_left_cell(
                        display_row,
                        cell,
                        y0,
                        &shape_ctx,
                        frame_cache,
                        window,
                    ));
                } else {
                    push_merged_span(&mut left_empty_spans, y0..y1);
                }
                if right.is_none() {
                    push_merged_span(&mut right_empty_spans, y0..y1);
                }
            }
        }
    }

    let flow_paints = split
        .flow_connectors_in_range(visible_rows)
        .map(|connector| {
            let edge = |rows: &Range<usize>| {
                if rows.is_empty() {
                    let y = row_y(rows.start);
                    y..y
                } else {
                    row_y(rows.start)..row_y(rows.end)
                }
            };
            SplitFlowPaint {
                left_y: edge(&connector.left_rows),
                right_y: edge(&connector.right_rows),
                kind: connector.kind,
                staging: connector.staging,
            }
        })
        .collect();

    Some(SplitPanePrepaint {
        geometry,
        line_height,
        scroll_offset_x: scroll_offset.x,
        left_lines,
        left_empty_spans,
        right_empty_spans,
        aligned_spans,
        flow_paints,
    })
}

fn push_merged_span(spans: &mut Vec<Range<Pixels>>, next: Range<Pixels>) {
    if let Some(last) = spans.last_mut()
        && (f32::from(last.end) - f32::from(next.start)).abs() <= 0.5
    {
        last.end = next.end;
        return;
    }
    spans.push(next);
}

struct LeftCellShapeContext<'a> {
    buffer: &'a zcv_multi_buffer::MultiBufferSnapshot,
    highlight_styles: &'a [HighlightStyle],
    base_run: &'a TextRun,
    colors: &'a color::ThemeColors,
    contrast: ContrastStyle,
    geometry: &'a SplitPaneGeometry,
    font_size: Pixels,
    left_selection: Option<((usize, usize), (usize, usize))>,
}

fn shape_left_cell(
    display_row: usize,
    cell: &SplitLeftCell,
    y: Pixels,
    ctx: &LeftCellShapeContext<'_>,
    frame_cache: &mut EditorFrameCache,
    window: &Window,
) -> SplitLeftLayoutLine {
    let line_number = cell.is_first_wrap_row.then(|| {
        let number = (cell.base_line + 1).to_string();
        let number_color = match cell.diff_status.map(|status| status.kind) {
            Some(kind) => version_control_hunk_color(ctx.colors, kind),
            None => ctx.colors.editor_line_number,
        };
        let run = TextRun {
            len: number.len(),
            color: number_color.into(),
            ..ctx.base_run.clone()
        };
        let shaped = frame_cache.shape_line(&number, ctx.font_size, &[run], window.text_system());
        let x = ctx.geometry.left_gutter_bounds.right()
            - ctx.geometry.left_gutter_dimensions.right_padding
            - ctx.geometry.left_gutter_dimensions.crease_width
            - shaped.width;
        (x, shaped)
    });

    let Some((file_base, (rendered, raw_to_rendered, abs_seg_range))) = ctx
        .buffer
        .diff_base_for_buffer(cell.buffer_id)
        .and_then(|base| cell.expand_rendered_line(&base).map(|res| (base, res)))
    else {
        return SplitLeftLayoutLine {
            display_row,
            y,
            line_number,
            line: FragmentedLine {
                fragments: Vec::new(),
                text: String::new(),
            },
            backgrounds: LineBackgrounds::default(),
            diff_status: cell.diff_status,
        };
    };

    let raw_len = raw_to_rendered.len().saturating_sub(1);
    let abs_seg_start = abs_seg_range.start;
    let spans = file_base.base_highlights(abs_seg_range);

    // 构建语法高亮 TextRun。
    let mut runs = Vec::new();
    let mut cursor = 0usize;
    for span in spans {
        let s_out = raw_to_rendered[span.range.start.saturating_sub(abs_seg_start).min(raw_len)];
        let e_out = raw_to_rendered[span.range.end.saturating_sub(abs_seg_start).min(raw_len)];
        if e_out <= cursor {
            continue;
        }
        let s_clamped = s_out.max(cursor);
        if s_clamped > cursor {
            runs.push(TextRun {
                len: s_clamped - cursor,
                ..ctx.base_run.clone()
            });
        }
        let mut run = TextRun {
            len: e_out - s_clamped,
            ..ctx.base_run.clone()
        };
        if let Some(style) = ctx.highlight_styles.get(span.capture as usize) {
            if let Some(color) = style.color {
                run.color = color;
            }
            if let Some(weight) = style.font_weight {
                run.font.weight = weight;
            }
            if let Some(font_style) = style.font_style {
                run.font.style = font_style;
            }
        }
        runs.push(run);
        cursor = e_out;
    }
    if cursor < rendered.len() {
        runs.push(TextRun {
            len: rendered.len() - cursor,
            ..ctx.base_run.clone()
        });
    }

    // 统一构建 LineBackgrounds（词级差异 + 左栏选区），直接复用 element/text.rs 的 shape_text_piece。
    let mut backgrounds = LineBackgrounds::default();
    for range in cell.word_diffs.iter() {
        let s_out = raw_to_rendered[range.start.min(raw_len)];
        let e_out = raw_to_rendered[range.end.min(raw_len)];
        if s_out < e_out {
            backgrounds
                .diffs
                .push((s_out..e_out, ctx.colors.version_control_word_deleted));
        }
    }
    if let Some(((start_row, start_byte), (end_row, end_byte))) = ctx.left_selection
        && display_row >= start_row
        && display_row <= end_row
    {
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
        if s < e {
            backgrounds.selections.push(s..e);
        }
    }

    let mut shaper = TextPieceShaper {
        contrast: ctx.contrast,
        font_size: ctx.font_size,
        frame_cache,
        text_system: window.text_system(),
    };
    let fragments = shape_text_piece(&rendered, &runs, 0, &backgrounds, &mut shaper)
        .into_iter()
        .map(LineFragment::Text)
        .collect();

    SplitLeftLayoutLine {
        display_row,
        y,
        line_number,
        line: FragmentedLine {
            fragments,
            text: rendered,
        },
        backgrounds,
        diff_status: cell.diff_status,
    }
}

/// 在同一渲染帧中绘制左栏基线内容、左右斜线空白槽位及中央贝塞尔流桥。
pub(super) fn paint_split_pane(prepaint: &SplitPanePrepaint, window: &mut Window, cx: &mut App) {
    let colors = *color::current(cx);
    let geom = prepaint.geometry;
    let line_height = prepaint.line_height;
    let corner_radius = selection_corner_radius(line_height);

    // 1. 左栏：空槽斜线、整行 diff 底色、行号、选区/词级差异背景与塑形文本。
    window.with_content_mask(
        Some(ContentMask {
            bounds: geom.left_bounds,
        }),
        |window| {
            for span in &prepaint.left_empty_spans {
                paint_hatched_empty_slot(
                    Bounds::from_corners(
                        point(geom.left_bounds.left(), span.start),
                        point(geom.left_bounds.right(), span.end),
                    ),
                    &colors,
                    window,
                );
            }

            for line in &prepaint.left_lines {
                if let Some(status) = line.diff_status
                    && let Some(bg) =
                        diff_hunk_background_color(&colors, status.kind, status.staging)
                {
                    window.paint_quad(fill(
                        Bounds::from_corners(
                            point(geom.left_bounds.left(), line.y),
                            point(geom.left_bounds.right(), line.y + line_height),
                        ),
                        bg,
                    ));
                }
            }

            window.with_content_mask(
                Some(ContentMask {
                    bounds: geom.left_gutter_bounds,
                }),
                |window| {
                    for line in &prepaint.left_lines {
                        if let Some((x, shaped)) = &line.line_number {
                            let _ = shaped.paint(
                                point(*x, line.y),
                                line_height,
                                TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                    }
                },
            );

            window.with_content_mask(
                Some(ContentMask {
                    bounds: geom.left_text_clip_bounds,
                }),
                |window| {
                    let origin_x = geom.left_text_left - prepaint.scroll_offset_x;
                    for line in &prepaint.left_lines {
                        // 先画选区背景，再画词级 diff 背景（与右栏层级一致）。
                        for range in &line.backgrounds.selections {
                            let x0 = origin_x + line.line.x_for_index(range.start);
                            let x1 = origin_x + line.line.x_for_index(range.end);
                            if x1 > x0 {
                                window.paint_quad(
                                    fill(
                                        Bounds::from_corners(
                                            point(x0, line.y),
                                            point(x1, line.y + line_height),
                                        ),
                                        colors.editor_selection_background,
                                    )
                                    .corner_radii(corner_radius),
                                );
                            }
                        }
                        for (range, bg) in &line.backgrounds.diffs {
                            let x0 = origin_x + line.line.x_for_index(range.start);
                            let x1 = origin_x + line.line.x_for_index(range.end);
                            if x1 > x0 {
                                window.paint_quad(fill(
                                    Bounds::from_corners(
                                        point(x0, line.y),
                                        point(x1, line.y + line_height),
                                    ),
                                    *bg,
                                ));
                            }
                        }
                        let mut x = origin_x;
                        for fragment in &line.line.fragments {
                            if let LineFragment::Text(shaped) = fragment {
                                let _ = shaped.paint(
                                    point(x, line.y),
                                    line_height,
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                                x += shaped.width;
                            }
                        }
                    }
                },
            );
        },
    );

    // 2. 右栏斜线空白槽位。
    window.with_content_mask(
        Some(ContentMask {
            bounds: geom.right_bounds,
        }),
        |window| {
            for span in &prepaint.right_empty_spans {
                paint_hatched_empty_slot(
                    Bounds::from_corners(
                        point(geom.right_bounds.left(), span.start),
                        point(geom.right_bounds.right(), span.end),
                    ),
                    &colors,
                    window,
                );
            }
        },
    );

    // 3. 中央流桥：底色、左右细分隔线与同帧三次贝塞尔「流入流出」色带。
    window.with_content_mask(
        Some(ContentMask {
            bounds: geom.bridge_bounds,
        }),
        |window| {
            let mut bridge_bg = colors.canvas_secondary;
            bridge_bg.a *= 0.25;
            let mut border = colors.border_variant;
            border.a *= 0.7;

            for span in &prepaint.aligned_spans {
                let h = span.end - span.start;
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(geom.bridge_bounds.left(), span.start),
                        point(geom.bridge_bounds.right(), span.end),
                    ),
                    bridge_bg,
                ));
                window.paint_quad(fill(
                    Bounds::new(
                        point(geom.bridge_bounds.left(), span.start),
                        size(px(1.), h),
                    ),
                    border,
                ));
                window.paint_quad(fill(
                    Bounds::new(
                        point(geom.bridge_bounds.right() - px(1.), span.start),
                        size(px(1.), h),
                    ),
                    border,
                ));
            }

            let x0 = geom.bridge_bounds.left();
            let x1 = geom.bridge_bounds.right();
            let cx_mid = x0 + (x1 - x0) * 0.5;

            for flow in &prepaint.flow_paints {
                let fill_color = flow_ribbon_color(&colors, flow.kind, flow.staging);
                let (ly0, ly1) = (flow.left_y.start, flow.left_y.end);
                let (ry0, ry1) = (flow.right_y.start, flow.right_y.end);

                let mut ribbon = PathBuilder::fill();
                ribbon.move_to(point(x0, ly0));
                ribbon.cubic_bezier_to(point(x1, ry0), point(cx_mid, ly0), point(cx_mid, ry0));
                ribbon.line_to(point(x1, ry1));
                ribbon.cubic_bezier_to(point(x0, ly1), point(cx_mid, ry1), point(cx_mid, ly1));
                ribbon.close();
                if let Ok(path) = ribbon.build() {
                    window.paint_path(path, fill_color);
                }
            }
        },
    );
}

fn paint_hatched_empty_slot(
    bounds: Bounds<Pixels>,
    colors: &color::ThemeColors,
    window: &mut Window,
) {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let mut bg = colors.canvas_secondary;
    bg.a *= 0.42;
    let mut hatch = colors.border_variant;
    hatch.a *= 0.38;
    window.paint_quad(fill(bounds, bg));

    let step = 10.0_f32;
    let mut builder = PathBuilder::stroke(px(1.));
    let mut x = -height;
    while x < width {
        let x0 = x.max(0.0);
        let y0 = (x0 - x).min(height);
        let x1 = (x + height).min(width);
        let y1 = (x1 - x).min(height);
        if x1 > x0 {
            builder.move_to(point(
                bounds.origin.x + px(x0),
                bounds.origin.y + px(height - y0),
            ));
            builder.line_to(point(
                bounds.origin.x + px(x1),
                bounds.origin.y + px(height - y1),
            ));
        }
        x += step;
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, hatch);
    }
}

fn flow_ribbon_color(
    colors: &color::ThemeColors,
    kind: DiffHunkKind,
    staging: DiffHunkStaging,
) -> Hsla {
    let mut fill_rgba: Rgba = match kind {
        DiffHunkKind::Added => colors.version_control_added,
        DiffHunkKind::Deleted => colors.version_control_deleted,
        DiffHunkKind::Modified => colors.version_control_modified,
    };
    let is_hollow = matches!(
        staging,
        DiffHunkStaging::Staged | DiffHunkStaging::StagingPending
    );
    fill_rgba.a = if is_hollow { 0.14 } else { 0.24 };
    fill_rgba.into()
}
