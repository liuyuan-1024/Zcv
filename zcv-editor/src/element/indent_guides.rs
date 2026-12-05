//! 缩进参考线的布局与绘制。

use std::collections::HashMap;

use gpui::{App, Bounds, Font, Hsla, Pixels, SharedString, TextRun, Window, fill, point, px, size};

use zcv_multi_buffer::IndentGuide;
use zcv_theme::color;

use super::{EditorLayout, IndentGuideLayout};

/// 缩进参考线塑形所需的字体环境；聚成一项，避免布局函数参数过多。
pub(super) struct IndentGuideShaper<'a> {
    pub(super) window: &'a mut Window,
    pub(super) font: &'a Font,
    pub(super) font_size: Pixels,
}

pub(super) fn layout_indent_guides(
    layout: &EditorLayout,
    guides: &[IndentGuide],
    active_indices: &[usize],
    content_left: Pixels,
    text_left: Pixels,
    shaper: &mut IndentGuideShaper<'_>,
) -> Vec<IndentGuideLayout> {
    let mut result = Vec::new();
    // 每个语言的 `tab_size` 对应一个真实塑形的缩进宽度；同一帧内按值复用。
    let mut indent_widths: HashMap<usize, Pixels> = HashMap::new();
    for (index, guide) in guides.iter().enumerate() {
        let single_indent_width = *indent_widths.entry(guide.tab_size).or_insert_with(|| {
            column_pixels(shaper.window, shaper.font, shaper.font_size, guide.tab_size)
        });
        let x = content_left + single_indent_width * guide.depth as f32;
        if x < text_left || x >= layout.text_clip_bounds.right() {
            continue;
        }
        let mut segment: Option<IndentGuideLayout> = None;
        for line in &layout.lines {
            if !line
                .logical_line
                .is_some_and(|row| guide.start_row <= row && row <= guide.end_row)
            {
                if let Some(ended) = segment.take() {
                    result.push(ended);
                }
                continue;
            }
            if let Some(current) = segment.as_mut()
                && line.origin.y == current.origin.y + current.length
            {
                current.length += layout.line_height;
                continue;
            }
            if let Some(ended) = segment.take() {
                result.push(ended);
            }
            segment = Some(IndentGuideLayout {
                origin: point(x, line.origin.y),
                length: layout.line_height,
                active: active_indices.contains(&index),
                settings: guide.settings,
            });
        }
        if let Some(ended) = segment {
            result.push(ended);
        }
    }
    result
}

/// 一列按编辑器字体实际塑形的像素宽度。
///
/// 缩进参考线必须落在文本真实的前导空白上，而不是用字形 `m` 的 advance 近似；
/// 按同一字体塑形 `columns` 个空格取得宽度。
pub(super) fn column_pixels(
    window: &mut Window,
    font: &Font,
    font_size: Pixels,
    columns: usize,
) -> Pixels {
    let run = TextRun {
        len: columns,
        font: font.clone(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(
            SharedString::from(" ".repeat(columns)),
            font_size,
            &[run],
            None,
        )
        .width
}

pub(super) fn paint_indent_guides(guides: &[IndentGuideLayout], window: &mut Window, cx: &App) {
    let colors = color::current(cx);
    for guide in guides {
        let line_color = if guide.active {
            colors.editor_indent_guide_active
        } else {
            colors.editor_indent_guide
        };
        let line_width = px(guide.settings.line_width as f32);
        window.paint_quad(fill(
            window.pixel_snap_bounds(Bounds::new(guide.origin, size(line_width, guide.length))),
            line_color,
        ));
    }
}
