//! 差异块控件、命中区域与背景绘制。

use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, Entity, Pixels, Point, Rgba, Window, fill, point, px, size,
};

use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_multi_buffer::DiffRowStatus;
use zcv_theme::color;

use super::{DiffHunkControls, EditorLayout, LayoutLine};
use crate::{
    DiffLayout,
    display_map::{EditorHunkMarkerKind, HunkControlTarget, is_hollow_hunk},
    view::Editor,
};

pub(super) fn contains_hunk_region(bounds: Bounds<Pixels>, point: Point<Pixels>) -> bool {
    point.x >= bounds.left()
        && point.x <= bounds.right()
        && point.y >= bounds.top()
        && point.y <= bounds.bottom()
}

pub(super) fn build_diff_hunk_controls(
    layout: &EditorLayout,
    hunks: &[(usize, Range<usize>, HunkControlTarget)],
    sticky_header_height: Pixels,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<DiffHunkControls> {
    let Some(delegate) = editor.read(cx).diff_hunk_delegate() else {
        return Vec::new();
    };
    let hovered_hunk = editor.read(cx).hovered_diff_hunk();
    let mut controls = Vec::new();
    let sticky_top = layout.text_clip_bounds.top() + sticky_header_height;
    for (hunk_index, rows, hunk) in hunks {
        let Some(visible_line) = layout
            .lines
            .iter()
            .find(|line| rows.contains(&line.row.get()))
        else {
            continue;
        };
        let hunk_start_y = visible_line.origin.y
            - layout.line_height * visible_line.row.get().saturating_sub(rows.start) as f32;
        let hunk_end_y = hunk_start_y + layout.line_height * rows.len() as f32;
        let visible_top = hunk_start_y.max(sticky_top);
        let visible_bottom = hunk_end_y.min(layout.text_clip_bounds.bottom());
        if visible_top >= visible_bottom {
            continue;
        }
        let hover_bounds = Bounds {
            origin: point(layout.text_clip_bounds.left(), visible_top),
            size: size(
                layout.text_clip_bounds.size.width,
                visible_bottom - visible_top,
            ),
        };
        let element = if hovered_hunk == Some(*hunk_index)
            || hover_bounds.contains(&window.mouse_position())
        {
            let Some(mut element) = delegate.render_hunk_controls(
                hunk,
                rows.start,
                layout.line_height,
                editor,
                window,
                cx,
            ) else {
                continue;
            };
            let available_space = size(AvailableSpace::MinContent, AvailableSpace::MinContent);
            let element_size = element.layout_as_root(available_space, window, cx);
            let origin_y = if hunk_start_y >= sticky_top {
                hunk_start_y
            } else {
                sticky_top.min(hunk_end_y - layout.line_height)
            };
            let origin = point(
                (layout.text_clip_bounds.right() - element_size.width)
                    .max(layout.text_clip_bounds.left()),
                origin_y,
            );
            element.prepaint_as_root(origin, available_space, window, cx);
            Some((element, Bounds::new(origin, element_size)))
        } else {
            None
        };
        let (element, control_bounds) = element.map_or((None, None), |(element, bounds)| {
            (Some(element), Some(bounds))
        });
        controls.push(DiffHunkControls {
            hunk_index: *hunk_index,
            hover_bounds,
            control_bounds,
            element,
        });
    }

    controls
}

/// gutter diff 色条宽度（0.275 × 行高）。
pub(super) fn gutter_strip_width(line_height: Pixels) -> Pixels {
    (line_height * 0.275).floor()
}

pub(super) fn deleted_hunk_triangle_points(
    bounds: Bounds<Pixels>,
    strip_width: Pixels,
) -> [Point<Pixels>; 3] {
    let half = strip_width * 0.8;
    // 三角锚定在删除点行的行首（bounds.top）：
    // 删除点 = hunk.range.start 对应行的起始边界，软换行时 hitbox 覆盖整行，行首即该行第一个子行的行首（与上一行的边界）。
    [
        point(bounds.left(), bounds.top() - half),
        point(bounds.left(), bounds.top() + half),
        point(bounds.right(), bounds.top()),
    ]
}

/// 统一解析工作区单行的差异背景色：
/// - `Unified` 模式下仅展开态行着色；
/// - `Split` 模式下右栏所有修改/新增行统一以 `Added` 绿底着色。
pub(super) fn row_diff_background_color(
    colors: &color::ThemeColors,
    status: DiffRowStatus,
    layout: DiffLayout,
) -> Option<Rgba> {
    match layout {
        DiffLayout::Unified => status
            .expanded
            .then(|| diff_hunk_background_color(colors, status.kind, status.staging))
            .flatten(),
        DiffLayout::Split => {
            let kind = if status.kind == DiffHunkKind::Modified {
                DiffHunkKind::Added
            } else {
                status.kind
            };
            diff_hunk_background_color(colors, kind, status.staging)
        }
    }
}

pub(super) fn diff_hunk_background_color(
    colors: &color::ThemeColors,
    kind: DiffHunkKind,
    staging: DiffHunkStaging,
) -> Option<Rgba> {
    match (kind, is_hollow_hunk(staging)) {
        (DiffHunkKind::Added, true) => Some(colors.editor_diff_added_hollow_background),
        (DiffHunkKind::Added, false) => Some(colors.editor_diff_added_background),
        (DiffHunkKind::Deleted, true) => Some(colors.editor_diff_deleted_hollow_background),
        (DiffHunkKind::Deleted, false) => Some(colors.editor_diff_deleted_background),
        (DiffHunkKind::Modified, _) => None,
    }
}

/// 已暂存（hollow）块的水平边框色：比行背景更实，勾出空心块轮廓。
fn diff_hollow_border_color(colors: &color::ThemeColors, kind: DiffHunkKind) -> Option<Rgba> {
    match kind {
        DiffHunkKind::Added => Some(colors.editor_diff_added_hollow_border),
        DiffHunkKind::Deleted => Some(colors.editor_diff_deleted_hollow_border),
        DiffHunkKind::Modified => None,
    }
}

/// hunk 类型对应的 version control 色（gutter 竖条用）。
pub(super) fn version_control_hunk_color(colors: &color::ThemeColors, kind: DiffHunkKind) -> Rgba {
    match kind {
        DiffHunkKind::Added => colors.version_control_added,
        DiffHunkKind::Modified => colors.version_control_modified,
        DiffHunkKind::Deleted => colors.version_control_deleted,
    }
}

/// 注入 hunk 的正文背景色：内容差异语义与普通 diff 共用主题颜色。
pub(super) fn editor_hunk_background_color(
    colors: &color::ThemeColors,
    kind: DiffHunkKind,
) -> Rgba {
    match kind {
        DiffHunkKind::Added => colors.editor_diff_added_background,
        DiffHunkKind::Deleted => colors.editor_diff_deleted_background,
        DiffHunkKind::Modified => colors.editor_diff_added_background,
    }
}

/// 注入 hunk 的 gutter 与滚动条颜色：状态标记语义独立于正文背景语义。
pub(super) fn editor_hunk_marker_color(
    colors: &color::ThemeColors,
    kind: EditorHunkMarkerKind,
) -> Rgba {
    match kind {
        EditorHunkMarkerKind::Diff(kind) => version_control_hunk_color(colors, kind),
        EditorHunkMarkerKind::Conflict => colors.status_conflict,
    }
}

fn visible_block_endpoints<'a>(
    lines: &'a [LayoutLine],
    block: &Range<usize>,
) -> Option<(&'a LayoutLine, &'a LayoutLine)> {
    let mut first: Option<&LayoutLine> = None;
    let mut last: Option<&LayoutLine> = None;
    for line in lines.iter().filter(|line| block.contains(&line.row.get())) {
        if first.is_none() {
            first = Some(line);
        }
        last = Some(line);
    }
    Some((first?, last?))
}

/// 一个连续显示行区间在当前窗口内的纵向范围，以及首 / 末行是否可见。
///
/// 块的端点滚出窗口时不画对应水平边框，避免在视口边缘出现一条假线。
pub(super) fn visible_block_extent(
    lines: &[LayoutLine],
    block: &Range<usize>,
    line_height: Pixels,
) -> Option<(Pixels, Pixels, bool, bool)> {
    let (first, last) = visible_block_endpoints(lines, block)?;
    // lines 按显示行升序排列，首尾行即块在窗口内的上下边界。
    let top = first.origin.y;
    let bottom = last.origin.y + line_height;
    let start_visible = first.row.get() == block.start;
    let end_visible = last.row.get() + 1 == block.end;
    Some((top, bottom, start_visible, end_visible))
}

/// 画 hollow 块的上 / 下 1px 边框；相邻行之间不画线。
///
/// 边框色取块首 / 末行的空心边框色（比行背景更实，保证空心轮廓清楚）。
pub(super) fn paint_hollow_block_edges(
    window: &mut Window,
    lines: &[LayoutLine],
    block: &Range<usize>,
    line_height: Pixels,
    left: Pixels,
    right: Pixels,
    colors: &color::ThemeColors,
) {
    let Some((first, last)) = visible_block_endpoints(lines, block) else {
        return;
    };
    let bounds = Bounds::from_corners(
        point(left, first.origin.y),
        point(right, last.origin.y + line_height),
    );
    if first.row.get() == block.start
        && let Some(color) = first
            .git_diff
            .and_then(|status| diff_hollow_border_color(colors, status.kind))
    {
        paint_horizontal_block_edges(window, bounds, true, false, color);
    }
    if last.row.get() + 1 == block.end
        && let Some(color) = last
            .git_diff
            .and_then(|status| diff_hollow_border_color(colors, status.kind))
    {
        paint_horizontal_block_edges(window, bounds, false, true, color);
    }
}

/// 画 hollow 块的完整边框（上 / 下 / 左 / 右），用于 gutter 竖条。
pub(super) fn paint_hollow_block_outline(
    window: &mut Window,
    lines: &[LayoutLine],
    block: &Range<usize>,
    line_height: Pixels,
    left: Pixels,
    right: Pixels,
    color: Rgba,
) {
    let Some((top, bottom, start_visible, end_visible)) =
        visible_block_extent(lines, block, line_height)
    else {
        return;
    };
    paint_horizontal_block_edges(
        window,
        Bounds::from_corners(point(left, top), point(right, bottom)),
        start_visible,
        end_visible,
        color,
    );
    // 左右竖边跨越整个可见范围；竖条很窄，读起来是一条 hollow 色带而不是实心块。
    let thickness = px(1.);
    window.paint_quad(fill(
        Bounds::from_corners(point(left, top), point(left + thickness, bottom)),
        color,
    ));
    window.paint_quad(fill(
        Bounds::from_corners(point(right - thickness, top), point(right, bottom)),
        color,
    ));
}

/// 画块的上 / 下水平边框，端点不可见时跳过。
fn paint_horizontal_block_edges(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    start_visible: bool,
    end_visible: bool,
    color: Rgba,
) {
    let thickness = px(1.);
    if start_visible {
        window.paint_quad(fill(
            Bounds::from_corners(
                point(bounds.left(), bounds.top()),
                point(bounds.right(), bounds.top() + thickness),
            ),
            color,
        ));
    }
    if end_visible {
        window.paint_quad(fill(
            Bounds::from_corners(
                point(bounds.left(), bounds.bottom() - thickness),
                point(bounds.right(), bounds.bottom()),
            ),
            color,
        ));
    }
}
