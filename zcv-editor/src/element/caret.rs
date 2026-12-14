//! 光标布局与显示位置命中。

use gpui::{App, BorderStyle, Bounds, Pixels, Point, TextRun, Window, fill, outline, point, size};
use unicode_segmentation::UnicodeSegmentation;

use zcv_multi_buffer::MultiBufferOffset;
use zcv_settings::CursorShape;
use zcv_theme::color;

use super::{CARET_WIDTH, CursorLayoutParams, CursorPaint, EditorLayout, LayoutLine};
use crate::{
    display_map::{DisplayBias, DisplayPoint, DisplaySnapshot, byte_for_display_column},
    selection::SelectionSet,
};

pub(super) fn layout_primary_caret(
    selections: &SelectionSet,
    layout: &EditorLayout,
    cursor: CursorLayoutParams,
) -> Option<Bounds<Pixels>> {
    let display_point = layout
        .display_snapshot
        .selection_head_display_point(*selections.primary())
        .ok()?;
    let line = layout
        .lines
        .iter()
        .find(|line| line.row == display_point.row())?;
    let local_byte = local_byte_for_display_point(line, display_point, &layout.display_snapshot);
    let origin = point(
        line.origin.x + line.line.x_for_index(local_byte),
        line.origin.y,
    );
    let width = caret_character_width(line, local_byte, cursor.em_advance);
    Some(cursor_bounds(
        cursor.shape,
        origin,
        width,
        cursor.line_height,
    ))
}

pub(super) fn layout_caret_at_buffer_offset(
    offset: MultiBufferOffset,
    bias: DisplayBias,
    layout: &EditorLayout,
    cursor: CursorLayoutParams,
    window: &mut Window,
    cx: &App,
) -> Option<CursorPaint> {
    let display_point = layout
        .display_snapshot
        .offset_to_display_point_with_bias(offset, bias)
        .ok()?;
    let line = layout
        .lines
        .iter()
        .find(|line| line.row == display_point.row())?;
    let local_byte = local_byte_for_display_point(line, display_point, &layout.display_snapshot);
    let origin = point(
        line.origin.x + line.line.x_for_index(local_byte),
        line.origin.y,
    );
    let mut width = caret_character_width(line, local_byte, cursor.em_advance);
    let colors = color::current(cx);
    let block_text = if cursor.shape == CursorShape::Block {
        line.line.text.get(local_byte..).and_then(|remaining| {
            let grapheme = remaining.graphemes(true).next()?;
            if grapheme == "\n" || grapheme.is_empty() {
                return None;
            }
            let font = line
                .line
                .font_id_for_index(local_byte)
                .and_then(|id| window.text_system().get_font_for_id(id))
                .unwrap_or_else(|| window.text_style().font());
            let run = TextRun {
                len: grapheme.len(),
                font,
                color: colors.editor_background.into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let text = window.text_system().shape_line(
                grapheme.to_owned().into(),
                cursor.font_size,
                &[run],
                None,
            );
            if !grapheme
                .chars()
                .all(|character| character.is_ascii_whitespace())
            {
                width = width.max(text.width);
            }
            Some((text, origin))
        })
    } else {
        None
    };
    let bounds = cursor_bounds(cursor.shape, origin, width, cursor.line_height);
    let quad = if cursor.shape == CursorShape::Hollow {
        outline(bounds, colors.editor_cursor, BorderStyle::Solid)
    } else {
        fill(bounds, colors.editor_cursor)
    };
    Some(CursorPaint {
        quad,
        block_text,
        animated_bounds: None,
    })
}

fn caret_character_width(line: &LayoutLine, local_byte: usize, em_advance: Pixels) -> Pixels {
    let end = line
        .line
        .text
        .get(local_byte..)
        .and_then(|remaining| remaining.graphemes(true).next())
        .map(|grapheme| local_byte + grapheme.len());
    end.map(|end| line.line.x_for_index(end) - line.line.x_for_index(local_byte))
        .filter(|width| *width > Pixels::ZERO)
        .unwrap_or(em_advance)
}

pub(super) fn cursor_bounds(
    shape: CursorShape,
    origin: Point<Pixels>,
    character_width: Pixels,
    line_height: Pixels,
) -> Bounds<Pixels> {
    match shape {
        CursorShape::Bar => Bounds::new(origin, size(CARET_WIDTH, line_height)),
        CursorShape::Block | CursorShape::Hollow => {
            Bounds::new(origin, size(character_width, line_height))
        }
        CursorShape::Underline => Bounds::new(
            point(origin.x, origin.y + line_height - CARET_WIDTH),
            size(character_width, CARET_WIDTH),
        ),
    }
}

pub(super) fn local_byte_for_display_point(
    line: &LayoutLine,
    point: DisplayPoint,
    display_snapshot: &DisplaySnapshot,
) -> usize {
    local_byte_for_display_column(
        line,
        point.column().get(),
        display_snapshot.tab_width_at(point.row()).get(),
    )
}

/// 显示列（完整显示行坐标）→ 布局行片内字节。
///
/// line.line.text 可能只是整行的水平窗口（起点列为 line.window_start_column），
/// 也可能带换行续行的假缩进；这里统一沿显示列规则换算。
/// 调用方不得再按字符序号近似，否则水平滚动后选区与装饰几何会整体偏移窗口起点。
pub(super) fn local_byte_for_display_column(
    line: &LayoutLine,
    column: usize,
    tab_width: usize,
) -> usize {
    byte_for_display_column(&line.line.text, line.window_start_column, column, tab_width)
}
