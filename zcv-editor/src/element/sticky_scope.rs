//! 粘性作用域吸顶（Sticky Scope）。
//!
//! 直接消费 `MultiBufferSnapshot::symbols_containing` 提供的 Tree-sitter 作用域链与稳定源锚点，不维护独立的大纲缓存或语法解析通路；
//! 滚动时仅跟随视口首行读取当前显示快照。

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Entity, Font, InteractiveElement, IntoElement, Pixels,
    StyledText, Window, div, point, prelude::*, size,
};

use zcv_language::OutlineItem;
use zcv_multi_buffer::{ExcerptDiffKind, MultiBufferAnchor, MultiBufferOffset};
use zcv_text::Affinity;
use zcv_theme::color;
use zcv_ui::{Divider, MouseInteraction};

use super::EditorLayout;
use crate::{
    display_map::{
        DisplayBias, DisplayBlockKind, DisplayColumn, DisplayPoint, DisplayRow, DisplaySnapshot,
        FILE_HEADER_HEIGHT,
    },
    gutter::GutterDimensions,
    view::Editor,
};

/// 粘性作用域默认最多同时显示的作用域层数。
const MAX_STICKY_SCOPE_DEPTH: usize = 4;

/// 一行待吸顶展示的语义作用域。
#[derive(Clone, Debug)]
pub(super) struct StickyScopeLine {
    pub(super) item: OutlineItem<MultiBufferAnchor>,
    pub(super) source_line_number: usize,
    pub(super) start_row: DisplayRow,
}

/// 当前帧粘性作用域的布局结果。
pub(super) struct StickyScopeLayout {
    pub(super) element: AnyElement,
    /// 按裁剪框计算后的可见高度（用于 diff 操作栏避让）。
    pub(super) visible_height: Pixels,
    /// 绘制裁剪框（保证被下一个文件头顶出时不会越过粘性文件头）。
    pub(super) clip_bounds: Bounds<Pixels>,
}

/// 计算当前视口需要吸顶显示的作用域列表（按外层到内层排列）。
///
/// 仅在 `probe_row` 为正文行且存在跨多行包裹作用域时返回结果。
/// 每个槽位依次向上判断作用域起始行是否已被视口顶部越过，并确保闭合行尚未离开槽位。
pub(super) fn compute_sticky_scope_lines(
    display_snapshot: &DisplaySnapshot,
    probe_row: DisplayRow,
    scroll_offset_y: Pixels,
    max_lines: usize,
) -> Vec<StickyScopeLine> {
    if max_lines == 0 || probe_row.get() >= display_snapshot.line_count() {
        return Vec::new();
    }
    if display_snapshot
        .rows(probe_row, 1)
        .next()
        .is_none_or(|row| row.block().is_some())
    {
        return Vec::new();
    }
    let Ok(probe_offset) = display_snapshot.display_point_to_offset_with_bias(
        DisplayPoint::new(probe_row, DisplayColumn::ZERO),
        DisplayBias::Left,
    ) else {
        return Vec::new();
    };
    let buffer = display_snapshot.buffer_snapshot();
    let probe_anchor = buffer.anchor_at(probe_offset, Affinity::Before);
    let symbols = buffer.symbols_containing(probe_anchor);
    if symbols.is_empty() {
        return Vec::new();
    }

    let mut result = Vec::with_capacity(symbols.len().min(max_lines));
    for item in symbols {
        if result.len() >= max_lines {
            break;
        }
        let (Ok(Some(start_offset)), Ok(Some(end_offset))) = (
            buffer.projected_anchor_offset(&item.range.start),
            buffer.projected_anchor_offset(&item.range.end),
        ) else {
            continue;
        };
        let (Ok(start_point), Ok(end_point)) = (
            display_snapshot.offset_to_display_point_with_bias(start_offset, DisplayBias::Left),
            display_snapshot.offset_to_display_point_with_bias(end_offset, DisplayBias::Left),
        ) else {
            continue;
        };
        let start_row = start_point.row();
        let end_row = end_point.row();
        // 单行声明无需吸顶。
        if end_row <= start_row {
            continue;
        }
        // 同一行出现嵌套声明时只保留外层，避免重复行占满吸顶区。
        if result
            .last()
            .is_some_and(|prev: &StickyScopeLine| prev.start_row == start_row)
        {
            continue;
        }
        let slot_row = probe_row.get() + result.len();
        let passed_top = start_row.get() < slot_row
            || (start_row.get() == slot_row && scroll_offset_y > Pixels::ZERO);
        // 作用域闭合行已到达当前槽位时不再吸顶，防止遮盖闭合行。
        if !passed_top || end_row.get() <= slot_row {
            continue;
        }
        let source_line_number = source_line_number_for_offset(buffer, start_offset);
        result.push(StickyScopeLine {
            item,
            source_line_number,
            start_row,
        });
    }
    result
}

/// 将组合文档偏移解析为 1-based 源行号（与 gutter 和状态栏口径一致）。
fn source_line_number_for_offset(
    buffer: &zcv_multi_buffer::MultiBufferSnapshot,
    offset: MultiBufferOffset,
) -> usize {
    let Ok(line) = buffer.byte_to_line(offset) else {
        return 1;
    };
    match buffer.excerpt_for_output_line(line.get()) {
        Some(excerpt) if excerpt.diff_kind() == Some(ExcerptDiffKind::Deleted) => {
            excerpt.source_start_line() + line.get() - excerpt.output_start_line()
        }
        Some(excerpt) => excerpt
            .source_line_for_output_line(line.get())
            .unwrap_or(line.get() + 1),
        None => line.get() + 1,
    }
}

/// 计算粘性作用域在下一个文件头靠近时的 Y 坐标；未靠近时固定在 `base_top`。
pub(super) fn sticky_scope_origin_y(
    base_top: Pixels,
    scope_height: Pixels,
    next_buffer_header_y: Option<Pixels>,
) -> Pixels {
    let Some(next_y) = next_buffer_header_y else {
        return base_top;
    };
    if next_y < base_top + scope_height {
        next_y - scope_height
    } else {
        base_top
    }
}

/// 构建粘性作用域布局所需的帧参数。
pub(super) struct StickyScopeBuildParams {
    pub(super) start_row: DisplayRow,
    pub(super) scroll_offset_y: Pixels,
    pub(super) sticky_header_bottom: Option<Pixels>,
    pub(super) gutter_dimensions: Option<GutterDimensions>,
    pub(super) font: Font,
    pub(super) font_size: Pixels,
}

/// 按当前帧视口计算并预布局粘性作用域元素。
pub(super) fn build_sticky_scope(
    layout: &EditorLayout,
    params: StickyScopeBuildParams,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) -> Option<StickyScopeLayout> {
    let StickyScopeBuildParams {
        start_row,
        scroll_offset_y,
        sticky_header_bottom,
        gutter_dimensions,
        font,
        font_size,
    } = params;
    let base_top = sticky_header_bottom.unwrap_or_else(|| layout.block_clip_bounds.top());
    let probe_row = if sticky_header_bottom.is_some() {
        DisplayRow::new(start_row.get().saturating_add(FILE_HEADER_HEIGHT))
    } else {
        start_row
    };
    let available_height = (layout.block_clip_bounds.bottom() - base_top).max(Pixels::ZERO);
    let max_lines = if layout.line_height > Pixels::ZERO {
        ((available_height / layout.line_height).floor() as usize / 3).min(MAX_STICKY_SCOPE_DEPTH)
    } else {
        0
    };
    let lines = compute_sticky_scope_lines(
        &layout.display_snapshot,
        probe_row,
        scroll_offset_y,
        max_lines,
    );
    if lines.is_empty() {
        return None;
    }

    let scope_height = layout.line_height * lines.len() as f32;
    let next_buffer_header_y = layout
        .blocks
        .iter()
        .find(|block| block.row > start_row && block.block.kind == DisplayBlockKind::BufferHeader)
        .map(|block| block.origin.y);
    let origin_y = sticky_scope_origin_y(base_top, scope_height, next_buffer_header_y);
    let visible_height = next_buffer_header_y.map_or(scope_height, |next_y| {
        (next_y - base_top).clamp(Pixels::ZERO, scope_height)
    });
    if visible_height <= Pixels::ZERO {
        return None;
    }

    let colors = *color::current(cx);
    let width = layout.block_clip_bounds.size.width;
    let clip_bounds = Bounds::new(
        point(layout.block_clip_bounds.left(), base_top),
        size(width, visible_height),
    );
    let text_left_offset = gutter_dimensions.map_or(Pixels::ZERO, GutterDimensions::full_width);
    let line_height = layout.line_height;

    let mut container = div()
        .id("sticky-scope")
        .relative()
        .w_full()
        .h(scope_height)
        .flex()
        .flex_col()
        .bg(colors.editor_background)
        .occlude();

    for (index, scope) in lines.into_iter().enumerate() {
        let highlights = Editor::outline_item_highlights(&scope.item, cx);
        let item_for_click = scope.item.clone();
        let editor_for_click = editor.clone();
        let mut row = div()
            .id(("sticky-scope-row", index))
            .w_full()
            .h(line_height)
            .flex()
            .items_center()
            .cursor_pointer()
            .hover(|style| style.bg(colors.element_hover))
            .on_action_click(move |_, window, cx| {
                editor_for_click.update(cx, |editor, cx| {
                    editor.navigate_to_outline_item(&item_for_click, cx);
                    window.focus(&editor.focus_handle(), cx);
                });
            });

        if let Some(dimensions) = gutter_dimensions {
            row = row.child(
                div()
                    .w(dimensions.width)
                    .h_full()
                    .mr(dimensions.margin)
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .pr(dimensions.right_padding + dimensions.crease_width)
                    .font(font.clone())
                    .text_size(font_size)
                    .line_height(line_height)
                    .text_color(colors.text_muted)
                    .child(scope.source_line_number.to_string()),
            );
        }

        row = row.child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_hidden()
                .whitespace_nowrap()
                .flex()
                .items_center()
                .when(gutter_dimensions.is_none(), |el| el.pl(text_left_offset))
                .font(font.clone())
                .text_size(font_size)
                .line_height(line_height)
                .text_color(colors.text)
                .child(StyledText::new(scope.item.text).with_highlights(highlights)),
        );

        container = container.child(row);
    }

    container = container.child(Divider::bottom_overlay_subtle(cx));
    let mut element = container.into_any_element();
    let available_space = size(
        AvailableSpace::Definite(width),
        AvailableSpace::Definite(scope_height),
    );
    element.layout_as_root(available_space, window, cx);
    element.prepaint_as_root(
        point(layout.block_clip_bounds.left(), origin_y),
        available_space,
        window,
        cx,
    );

    Some(StickyScopeLayout {
        element,
        visible_height,
        clip_bounds,
    })
}
