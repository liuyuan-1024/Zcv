//! 可见文本塑形与视口布局。

use std::{cell::RefCell, ops::Range, sync::Arc};

use gpui::{
    App, AvailableSpace, Bounds, Hsla, Pixels, Rgba, ShapedLine, TextRun, Window, WindowTextSystem,
    point, size,
};

use zcv_buffer_diff::DiffHunkKind;
use zcv_multi_buffer::DiffRowStatus;
use zcv_text::Line;
use zcv_theme::color;
use zcv_ui::ensure_minimum_contrast;

use super::{
    CARET_WIDTH, ContrastStyle, EditorFrameCache, EditorGeometry, EditorLayout, FragmentedLine,
    LayoutBlock, LayoutLine, LineBackgrounds, LineFragment, RowPiece, VisibleLineLayoutParams,
    VisibleViewport, diff::version_control_hunk_color, flush_text_piece,
};
use crate::{
    custom_blocks::BlockStyle,
    display_map::{
        DisplayBlockSource, DisplayRow, DisplayRowEvent, DisplaySnapshot, HighlightStyles,
        RenderedWhitespace, SearchDecorationSnapshot, byte_for_display_column, chunk_to_run,
    },
    gutter::{GutterLayout, GutterLineNumber, GutterRow},
    view::{EditorPresentation, SoftWrap},
};

/// 半透明背景按绘制顺序合成，保留底层行背景透出的比例。
pub(super) fn composite_background(bottom: Rgba, top: Rgba) -> Rgba {
    let alpha = top.a + bottom.a * (1.0 - top.a);
    if alpha == 0.0 {
        return gpui::rgba(0x00000000);
    }
    Rgba {
        r: (top.r * top.a + bottom.r * bottom.a * (1.0 - top.a)) / alpha,
        g: (top.g * top.a + bottom.g * bottom.a * (1.0 - top.a)) / alpha,
        b: (top.b * top.a + bottom.b * bottom.a * (1.0 - top.a)) / alpha,
        a: alpha,
    }
}

/// 行内背景的层叠顺序与既有绘制一致；整行 Git 背景不参与字色修正。
pub(super) fn inline_background_color(
    runs: impl IntoIterator<Item = Rgba>,
    diffs: impl IntoIterator<Item = Rgba>,
    selections: impl IntoIterator<Item = Rgba>,
) -> Option<Rgba> {
    runs.into_iter()
        .chain(diffs)
        .chain(selections)
        .reduce(composite_background)
}

pub(super) fn text_run_with_contrast(
    mut run: TextRun,
    background: Option<Hsla>,
    minimum: f32,
) -> TextRun {
    if let Some(background) = background {
        run.color = ensure_minimum_contrast(run.color, background, minimum);
    }
    run
}

pub(super) struct TextPieceShaper<'a> {
    pub(super) contrast: ContrastStyle,
    pub(super) font_size: Pixels,
    pub(super) frame_cache: &'a mut EditorFrameCache,
    pub(super) text_system: &'a WindowTextSystem,
}

/// 背景边界同时约束塑形，字形不能跨越需要独立着色的文本范围。
pub(super) fn shape_text_piece(
    text: &str,
    runs: &[TextRun],
    start: usize,
    backgrounds: &LineBackgrounds,
    shaper: &mut TextPieceShaper<'_>,
) -> Vec<Arc<ShapedLine>> {
    if text.is_empty()
        || (backgrounds.diffs.is_empty()
            && backgrounds.highlights.is_empty()
            && backgrounds.runs.is_empty()
            && backgrounds.selections.is_empty())
    {
        return vec![shaper.frame_cache.shape_line(
            text,
            shaper.font_size,
            runs,
            shaper.text_system,
        )];
    }
    let mut boundaries = vec![0, text.len()];
    for (range, _) in backgrounds.ranges() {
        if range.start < start + text.len() && range.end > start {
            boundaries.push(range.start.saturating_sub(start));
            boundaries.push((range.end - start).min(text.len()));
        }
    }
    for range in &backgrounds.selections {
        if range.start < start + text.len() && range.end > start {
            boundaries.push(range.start.saturating_sub(start));
            boundaries.push((range.end - start).min(text.len()));
        }
    }
    boundaries.sort_unstable();
    boundaries.dedup();
    let mut fragments = Vec::with_capacity(boundaries.len().saturating_sub(1));
    let mut run_index = 0;
    let mut run_start = 0;
    for boundary in boundaries.windows(2) {
        let range = boundary[0]..boundary[1];
        let byte = start + range.start;
        let background = backgrounds.contrast_color_at(byte, shaper.contrast);
        let mut piece_runs = Vec::new();
        let mut byte = range.start;
        while byte < range.end {
            let run = &runs[run_index];
            let run_end = run_start + run.len;
            let end = run_end.min(range.end);
            piece_runs.push(text_run_with_contrast(
                TextRun {
                    len: end - byte,
                    ..run.clone()
                },
                background,
                shaper.contrast.minimum,
            ));
            byte = end;
            if byte == run_end {
                run_start = run_end;
                run_index += 1;
            }
        }
        fragments.push(shaper.frame_cache.shape_line(
            &text[range],
            shaper.font_size,
            &piece_runs,
            shaper.text_system,
        ));
    }
    fragments
}

pub(super) fn calculate_wrap_width(
    soft_wrap: SoftWrap,
    text_layout_width: Pixels,
    preferred_line_length: usize,
    em_advance: Pixels,
) -> Option<Pixels> {
    match soft_wrap {
        SoftWrap::None => None,
        SoftWrap::EditorWidth => Some(text_layout_width),
        SoftWrap::Bounded => Some(text_layout_width.min(em_advance * preferred_line_length as f32)),
    }
}

pub(super) fn visible_display_row_range(
    start_row: DisplayRow,
    line_count: usize,
    viewport_height: Pixels,
    scroll_offset_y: Pixels,
    line_height: Pixels,
) -> Range<usize> {
    let start = start_row.get().min(line_count);
    let count = ((viewport_height + scroll_offset_y) / line_height).ceil() as usize + 1;
    start..(start + count).min(line_count)
}

fn source_line_byte_range(snapshot: &DisplaySnapshot, lines: &Range<Line>) -> Option<Range<usize>> {
    let buffer = snapshot.buffer_snapshot();
    let start = buffer.line_start_byte(lines.start).ok()?.get();
    let end = if lines.end < Line::new(buffer.line_count()) {
        buffer
            .line_start_byte(lines.end)
            .map_or(buffer.len_bytes().get(), |offset| offset.get())
    } else {
        buffer.len_bytes().get()
    };
    Some(start..end)
}

/// 返回换行和绘制共同使用的右侧安全边界。
pub(super) fn wrap_edge_safety(soft_wrap: SoftWrap, em_advance: Pixels) -> Pixels {
    if soft_wrap == SoftWrap::None {
        Pixels::ZERO
    } else {
        // 软换行行尾保留一个字符宽度，并额外容纳光标，避免字形贴住裁剪边界。
        em_advance.max(CARET_WIDTH) + CARET_WIDTH
    }
}

pub(super) fn source_ranges_bounds(ranges: &[Range<Line>]) -> Option<Range<Line>> {
    let first = ranges.first()?.start;
    let last = ranges.last()?.end;
    Some(first..last)
}

pub(super) fn layout_visible_lines_from_viewport(
    viewport: VisibleViewport<'_>,
    presentation: EditorPresentation,
    search_decorations: Option<&SearchDecorationSnapshot>,
    params: VisibleLineLayoutParams<'_>,
    frame_cache: &mut EditorFrameCache,
    window: &mut Window,
    cx: &mut App,
) -> EditorLayout {
    let VisibleViewport {
        display_snapshot,
        diff_decorations,
        placeholder_mode,
        visible_source_ranges,
        visible_source_lines,
        selection_ranges,
        minimum_contrast_for_highlights,
    } = viewport;
    let VisibleLineLayoutParams {
        geometry:
            EditorGeometry {
                text_bounds,
                text_clip_bounds,
                gutter: gutter_geometry,
            },
        active_lines,
        fold_anchor_lines,
        start_row,
        scroll_offset,
        primary_caret_column,
        line_height,
    } = params;
    let line_count = display_snapshot.line_count();
    let start = start_row.get().min(line_count.saturating_sub(1));
    let visible_count =
        ((text_bounds.size.height + scroll_offset.y) / line_height).ceil() as usize + 1;
    let end = (start + visible_count).min(line_count);
    let mut word_diff_rows = vec![Vec::new(); end.saturating_sub(start)];
    let colors = *color::current(cx);
    let contrast = ContrastStyle {
        editor_background: colors.canvas,
        selection_background: colors.editor_selection_background,
        minimum: minimum_contrast_for_highlights,
    };
    for (kind, range) in diff_decorations.visible_word_diff_highlights(&(start..end)) {
        let background = match kind {
            DiffHunkKind::Added => colors.version_control_word_added,
            DiffHunkKind::Deleted => colors.version_control_word_deleted,
            DiffHunkKind::Modified => continue,
        };
        let row_end = if range.end().column().get() == 0 {
            range.end().row().get()
        } else {
            range.end().row().get() + 1
        };
        for row in range.start().row().get().max(start)..row_end.min(end) {
            word_diff_rows[row - start].push((range, background));
        }
    }
    let text_style = window.text_style();
    let font_size = text_style.font_size.to_pixels(window.rem_size());
    let mut lines = Vec::with_capacity(end.saturating_sub(start));
    let mut blocks = Vec::new();
    let mut gutter_rows = Vec::with_capacity(end.saturating_sub(start));
    let block_left = gutter_geometry
        .as_ref()
        .map_or(text_clip_bounds.left(), |(bounds, _)| bounds.left());
    let block_clip_bounds = Bounds::new(
        point(block_left, text_clip_bounds.top()),
        size(
            (text_clip_bounds.right() - block_left).max(Pixels::ZERO),
            text_clip_bounds.size.height,
        ),
    );
    // 语法高亮只在基础 buffer chunk 的真实行范围内查询；
    // fold/tab/wrap 都是其后的 chunk 变换，不能用显示片段长度反推 buffer 字节坐标。
    let visible_highlights = frame_cache.visible_highlights(
        display_snapshot.version(),
        placeholder_mode,
        visible_source_ranges,
        |ranges| display_snapshot.highlighted_spans_for_source_ranges(ranges.iter().cloned()),
    );
    // capture 索引 → 样式的预展开表：渲染每 run 一次数组索引，不再逐 run 做字符串回退查找。
    let highlight_styles = display_snapshot.highlight_styles(cx);
    // 搜索高亮：独立背景覆盖层。
    let visible_byte_range = visible_source_lines
        .as_ref()
        .and_then(|range| source_line_byte_range(display_snapshot, range));
    let search_backgrounds: Vec<(Range<usize>, Rgba)> =
        match search_decorations.zip(visible_byte_range) {
            Some((decorations, visible_range)) => {
                let colors = color::current(cx);
                decorations
                    .visible_ranges(visible_range)
                    .map(|(index, range)| {
                        (
                            range.start().get()..range.end().get(),
                            if decorations.is_active(index) {
                                colors.search_active_match_background
                            } else {
                                colors.search_match_background
                            },
                        )
                    })
                    .collect()
            }
            None => Vec::new(),
        };

    // 基础 run：样式段在其上合并。
    let base = TextRun {
        len: 0,
        font: text_style.font(),
        // placeholder 行用提示色。
        color: if placeholder_mode {
            color::current(cx).text_placeholder.into()
        } else {
            text_style.color
        },
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    // 水平视口窗口化：未换行时只塑形可见列附近（±边距）的文本；换行行已受行宽约束。
    // 列 ↔ 字节按等宽换算，行首含 tab 的行在管线侧退回整行上限。
    let font_id = window.text_system().resolve_font(&text_style.font());
    let em_advance = window
        .text_system()
        .em_advance(font_id, font_size)
        .expect("编辑器字体必须包含拉丁字形");
    let horizontal_window = if !display_snapshot.is_wrapped() {
        let scroll_cols = (scroll_offset.x / em_advance).floor() as usize;
        let visible_cols = (text_clip_bounds.size.width / em_advance).ceil() as usize;
        let margin = 64usize;
        let viewport_start = scroll_cols.saturating_sub(margin);
        let viewport_end = scroll_cols + visible_cols + margin;
        // 正常帧围绕当前水平视口塑形；
        // 自动滚动帧的主光标若在窗口外，改为围绕主光标塑形。
        // 这使布局后能得到其真实 x 坐标，再由 ScrollManager 统一钳制水平偏移，而无需物化整条长行。
        let (start, end) = primary_caret_column
            .filter(|column| *column < viewport_start || *column > viewport_end)
            .map(|column| {
                let start = column.saturating_sub(margin);
                (start, start + visible_cols + margin * 2)
            })
            .unwrap_or((viewport_start, viewport_end));
        Some((start, end))
    } else {
        None
    };
    // 颜色在本帧取一次，供 push_line 与 for_each_row 共享，避免两个闭包各自借 cx。
    let colors = *color::current(cx);
    let mut push_line = |row: usize,
                         git_diff: Option<DiffRowStatus>,
                         logical_line: Option<Line>,
                         gutter_line: Option<Line>,
                         gutter_number: Option<usize>,
                         pieces: Vec<RowPiece>,
                         highlights: Vec<(Range<usize>, Rgba)>,
                         text: String,
                         utf16_start: usize,
                         whitespaces: Vec<RenderedWhitespace>,
                         window_start_column: usize,
                         window_prefix: &str| {
        let mut fragments = Vec::with_capacity(pieces.len().max(1));
        let mut width = Pixels::ZERO;
        let mut backgrounds = LineBackgrounds {
            highlights,
            ..Default::default()
        };
        let mut row_tab_width = None;
        let mut resolve_tab_width = || {
            *row_tab_width.get_or_insert_with(|| {
                if text.as_bytes().contains(&b'\t') {
                    display_snapshot.tab_width_at(DisplayRow::new(row)).get()
                } else {
                    1
                }
            })
        };
        for (range, background) in &word_diff_rows[row - start] {
            let start_byte = if row == range.start().row().get() {
                byte_for_display_column(
                    &text,
                    window_start_column,
                    range.start().column().get(),
                    resolve_tab_width(),
                )
            } else {
                0
            };
            let end_byte = if row == range.end().row().get() {
                byte_for_display_column(
                    &text,
                    window_start_column,
                    range.end().column().get(),
                    resolve_tab_width(),
                )
            } else {
                text.len()
            };
            if start_byte < end_byte {
                backgrounds.diffs.push((start_byte..end_byte, *background));
            }
        }
        for range in &selection_ranges {
            if row < range.start().row().get() || row > range.end().row().get() {
                continue;
            }
            let start_byte = if row == range.start().row().get() {
                byte_for_display_column(
                    &text,
                    window_start_column,
                    range.start().column().get(),
                    resolve_tab_width(),
                )
            } else {
                0
            };
            let end_byte = if row == range.end().row().get() {
                byte_for_display_column(
                    &text,
                    window_start_column,
                    range.end().column().get(),
                    resolve_tab_width(),
                )
            } else {
                text.len()
            };
            if start_byte < end_byte {
                backgrounds.selections.push(start_byte..end_byte);
            }
        }
        let mut byte_offset = 0usize;
        for piece in &pieces {
            match piece {
                RowPiece::Text { runs, .. } => {
                    for run in runs {
                        if let Some(background) = run.background_color {
                            backgrounds
                                .runs
                                .push((byte_offset..byte_offset + run.len, background.into()));
                        }
                        byte_offset += run.len;
                    }
                }
                RowPiece::Element { text, .. } => byte_offset += text.len(),
            }
        }
        let mut byte_offset = 0usize;
        for piece in pieces {
            match piece {
                RowPiece::Text {
                    text: piece_text,
                    runs,
                } => {
                    let len = piece_text.len();
                    let mut shaper = TextPieceShaper {
                        contrast,
                        font_size,
                        frame_cache,
                        text_system: window.text_system(),
                    };
                    for shaped in
                        shape_text_piece(&piece_text, &runs, byte_offset, &backgrounds, &mut shaper)
                    {
                        width += shaped.width;
                        fragments.push(LineFragment::Text(shaped));
                    }
                    byte_offset += len;
                }
                RowPiece::Element {
                    renderer,
                    text: placeholder,
                } => {
                    let available_width = if renderer.constrain_width {
                        let run = TextRun {
                            len: placeholder.len(),
                            ..base.clone()
                        };
                        AvailableSpace::Definite(
                            window
                                .text_system()
                                .shape_line(placeholder.clone().into(), font_size, &[run], None)
                                .width,
                        )
                    } else {
                        AvailableSpace::MinContent
                    };
                    let mut element = (renderer.render)(cx);
                    let element_size = element.layout_as_root(
                        size(available_width, AvailableSpace::Definite(line_height)),
                        window,
                        cx,
                    );
                    let offset = point(width, (line_height - element_size.height) / 2.0);
                    width += element_size.width;
                    byte_offset += placeholder.len();
                    fragments.push(LineFragment::Element {
                        id: renderer.id,
                        element: RefCell::new(Some(element)),
                        size: element_size,
                        len: placeholder.len(),
                        offset,
                    });
                }
            }
        }
        let window_prefix_width = if window_prefix.is_empty() {
            Pixels::ZERO
        } else {
            let prefix_run = TextRun {
                len: window_prefix.len(),
                ..base.clone()
            };
            frame_cache
                .shape_line(
                    window_prefix,
                    font_size,
                    &[prefix_run],
                    window.text_system(),
                )
                .width
        };
        lines.push(LayoutLine {
            row: DisplayRow::new(row),
            logical_line,
            active: logical_line.is_some_and(|line| active_lines.contains(&line)),
            origin: point(
                // 窗口化行：文本从窗口起点开始，行原点随窗口起点列右移。
                text_bounds.left() - scroll_offset.x + window_prefix_width,
                text_bounds.top() + line_height * (row - start) - scroll_offset.y,
            ),
            line: FragmentedLine { fragments, text },
            backgrounds,
            whitespaces,
            global_utf16_start: utf16_start,
            window_start_column,
            git_diff,
            is_placeholder: placeholder_mode,
        });
        if let (Some(logical_line), Some((gutter_bounds, dimensions))) =
            (logical_line, gutter_geometry)
        {
            let row_y = text_bounds.top() + line_height * (row - start) - scroll_offset.y;
            let (line_number, crease) = if let Some(gutter_line) = gutter_line {
                let number = gutter_number
                    .unwrap_or_else(|| gutter_line.get() + 1)
                    .to_string();
                let active = active_lines.contains(&gutter_line);
                // 行号按 diff 状态着色（只取行级类型，暂存状态不改变行号色）。
                let number_color = match (active, git_diff.map(|status| status.kind)) {
                    (_, Some(kind)) => version_control_hunk_color(&colors, kind),
                    (true, None) => colors.editor_active_line_number,
                    (false, None) => colors.editor_line_number,
                };
                let run = TextRun {
                    len: number.len(),
                    font: text_style.font(),
                    color: number_color.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped =
                    frame_cache.shape_line(&number, font_size, &[run], window.text_system());
                let x = gutter_bounds.right()
                    - dimensions.right_padding
                    - dimensions.crease_width
                    - shaped.width;
                // 折叠入口行始终显示展开指示；其余折叠按钮来自光标行或悬停视口查询。
                let crease = fold_anchor_lines.contains(&gutter_line).then_some(true);
                (Some(GutterLineNumber { x, shaped }), crease)
            } else {
                (None, None)
            };
            gutter_rows.push(GutterRow {
                display_row: DisplayRow::new(row),
                logical_line,
                y: row_y,
                line_number,
                crease,
            });
        }
    };

    let block_rows = display_snapshot.block_row_range_for_display_rows(start..end);
    if !block_rows.is_empty() {
        let window_for_chunks = horizontal_window;
        let mut chunks = display_snapshot.chunks(
            block_rows,
            HighlightStyles {
                spans: &visible_highlights,
                styles: &highlight_styles,
                backgrounds: &search_backgrounds,
                marked: presentation.marked_ranges(),
            },
            window_for_chunks,
        );
        chunks.for_each_row(|row| match row {
            DisplayRowEvent::Block { row, height, block } => {
                let display_row = display_snapshot.block_to_display_row(row);
                if display_row.get() + height <= start || display_row.get() >= end {
                    return;
                }
                blocks.push(LayoutBlock {
                    row: display_row,
                    height,
                    origin: point(
                        if matches!(
                            &block.source,
                            DisplayBlockSource::Custom(custom)
                                if custom.style == BlockStyle::AlignedToText
                        ) {
                            text_bounds.left()
                        } else {
                            block_clip_bounds.left()
                        },
                        text_bounds.top() + line_height * (display_row.get() as f32 - start as f32)
                            - scroll_offset.y,
                    ),
                    block: block.clone(),
                });
            }
            DisplayRowEvent::Text { row, chunks } => {
                let display_row = display_snapshot.block_to_display_row(row.row).get();
                if display_row < start || display_row >= end {
                    return;
                }
                let mut row_text = String::new();
                let mut pieces: Vec<RowPiece> = Vec::new();
                let mut row_highlights = Vec::new();
                let mut pending_text = String::new();
                let mut pending_runs: Vec<TextRun> = Vec::new();
                let mut row_whitespaces = Vec::new();
                if row.indent > 0 {
                    let indent = " ".repeat(row.indent);
                    row_text.push_str(&indent);
                    pending_text.push_str(&indent);
                    pending_runs.push(TextRun {
                        len: row.indent,
                        ..base.clone()
                    });
                }
                for mut text_chunk in chunks.by_ref() {
                    let display_start = row_text.len();
                    row_text.push_str(text_chunk.text);
                    if let Some(background) = text_chunk.background {
                        row_highlights.push((display_start..row_text.len(), background));
                    }
                    row_whitespaces.extend(text_chunk.text.char_indices().filter_map(
                        |(offset, ch)| {
                            (!text_chunk.is_tab && !text_chunk.is_placeholder && ch.is_whitespace())
                                .then_some(RenderedWhitespace {
                                    byte_range: display_start + offset
                                        ..display_start + offset + ch.len_utf8(),
                                    display_column: row.window_start_column
                                        + row.indent
                                        + row_text[display_start..display_start + offset]
                                            .chars()
                                            .count(),
                                })
                        },
                    ));
                    if let Some(renderer) = text_chunk.renderer.take() {
                        flush_text_piece(&mut pieces, &mut pending_text, &mut pending_runs);
                        pieces.push(RowPiece::Element {
                            renderer,
                            text: text_chunk.text.to_owned(),
                        });
                    } else {
                        let mut run = chunk_to_run(&text_chunk, base.clone());
                        if text_chunk.is_placeholder {
                            run.color = colors.text_placeholder.into();
                        }
                        pending_text.push_str(text_chunk.text);
                        pending_runs.push(run);
                    }
                }
                flush_text_piece(&mut pieces, &mut pending_text, &mut pending_runs);
                let source_line = Line::new(row.source_line);
                let is_source_line = match row.excerpt {
                    Some(excerpt) => excerpt
                        .source_line_for_output_line(source_line.get())
                        .is_some(),
                    None => true,
                };
                let (gutter_line, gutter_number) = if row.fragment_index == 0 && is_source_line {
                    match row.excerpt {
                        Some(excerpt) => (
                            Some(source_line),
                            excerpt.source_line_for_output_line(source_line.get()),
                        ),
                        None => (Some(source_line), Some(source_line.get() + 1)),
                    }
                } else {
                    (None, None)
                };
                push_line(
                    display_row,
                    row.diff_status,
                    is_source_line.then_some(source_line),
                    gutter_line,
                    gutter_number,
                    pieces,
                    row_highlights,
                    row_text,
                    row.utf16_start,
                    row_whitespaces,
                    row.window_start_column,
                    row.window_prefix.as_ref(),
                );
            }
        });
    }

    EditorLayout {
        lines,
        blocks,
        indent_guides: Vec::new(),
        gutter: gutter_geometry.map(|(bounds, dimensions)| GutterLayout {
            bounds,
            line_height,
            rows: gutter_rows,
            crease_width: dimensions.crease_width,
        }),
        block_clip_bounds,
        text_clip_bounds,
        line_height,
        // 命中测试用真实 buffer 的快照（placeholder 行的映射已单独拦截）。
        display_snapshot: display_snapshot.clone(),
    }
}
