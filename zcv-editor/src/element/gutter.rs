//! 行号槽控件构建与绘制。

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, CursorStyle, Entity, IntoElement, PathBuilder,
    TextAlign, Window, fill, point, px, size,
};
use zcv_buffer_diff::DiffHunkKind;
use zcv_theme::color;
use zcv_ui::Button;

use super::{
    EditorLayout, PrepaintState,
    annotations::{self, AnnotationPaint},
    diff::{
        deleted_hunk_triangle_points, diff_hunk_background_color, editor_hunk_background_color,
        editor_hunk_marker_color, gutter_strip_width, paint_hollow_block_edges,
        paint_hollow_block_outline, version_control_hunk_color,
    },
};
use crate::{
    display_map::is_hollow_hunk,
    gutter::{ANNOTATION_SLOT, ANNOTATION_SLOT_LEFT},
    view::Editor,
};

/// 空心差异块 gutter 状态竖条保留一半不透明度。
const HOLLOW_STRIP_OPACITY: f32 = 0.5;

/// 标注按钮的按下和释放由行号槽统一处理，保留跨行拖拽。
pub(super) fn build_gutter_controls(
    layout: &EditorLayout,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let mut toggles = Vec::new();
    let Some(gutter) = &layout.gutter else {
        return toggles;
    };
    let available_space = size(
        AvailableSpace::MinContent,
        AvailableSpace::Definite(layout.line_height * 0.55),
    );
    let can_annotate = editor.read(cx).can_annotate();
    let hovered_line = can_annotate
        .then(|| gutter.exact_row_line_for_position(window.mouse_position()))
        .flatten();
    let marks = if hovered_line.is_some() {
        editor.read(cx).annotation_marks(cx)
    } else {
        Vec::new()
    };
    for row in &gutter.rows {
        if hovered_line == Some(row.logical_line)
            && !marks.iter().any(|m| m.covers_line(row.logical_line))
        {
            let side = px(ANNOTATION_SLOT).min(gutter.line_height);
            let mut add = Button::icon(
                ("gutter-add-annotation", row.logical_line.get()),
                "icons/plus.svg",
            )
            .inline_height(side)
            .label("添加标注（上下拖动可选择多行）")
            .into_any_element();
            let space = size(
                AvailableSpace::Definite(side),
                AvailableSpace::Definite(side),
            );
            let origin = point(
                gutter.bounds.left() + px(ANNOTATION_SLOT_LEFT) + (px(ANNOTATION_SLOT) - side) / 2.,
                row.origin.y + (gutter.line_height - side) / 2.,
            );
            add.layout_as_root(space, window, cx);
            add.prepaint_as_root(origin, space, window, cx);
            toggles.push(add);
        }
        let Some(folded) = row.crease else {
            continue;
        };
        let path = if folded {
            "icons/chevron_right.svg"
        } else {
            "icons/chevron_down.svg"
        };
        let line = row.logical_line;
        let editor = editor.clone();
        let focus = editor.read(cx).focus_handle();
        let mut toggle = Button::icon(("gutter_crease", line.get()), path)
            .label(if folded { "展开" } else { "折叠" })
            .on_click(move |_event, window, cx| {
                window.focus(&focus, cx);
                editor.update(cx, |editor, cx| editor.toggle_fold_at_line(line, cx));
            })
            .into_any_element();
        let toggle_size = toggle.layout_as_root(available_space, window, cx);
        let crease_left = gutter.bounds.right() - gutter.crease_width;
        let origin = point(
            crease_left + (gutter.crease_width - toggle_size.width) / 2.0,
            row.origin.y + (layout.line_height - toggle_size.height) / 2.0,
        );
        toggle.prepaint_as_root(origin, available_space, window, cx);
        toggles.push(toggle);
    }
    toggles
}

pub(super) fn paint_gutter(
    prepaint: &mut PrepaintState,
    can_annotate: bool,
    annotation_paints: &[AnnotationPaint],
    window: &mut Window,
    cx: &mut App,
) {
    let Some(gutter) = &prepaint.layout.gutter else {
        return;
    };
    for bounds in prepaint.layout.active_line_background_bounds(
        gutter.bounds.left(),
        prepaint.layout.text_clip_bounds.right(),
    ) {
        window.paint_quad(fill(
            bounds,
            color::current(cx).editor_active_line_background,
        ));
    }
    if let Some(hitbox) = &prepaint.gutter_hitbox {
        window.set_cursor_style(CursorStyle::IBeam, hitbox);
    }
    for hitbox in &prepaint.annotation_slot_hitboxes {
        window.set_cursor_style(CursorStyle::PointingHand, hitbox);
    }
    // hunk 色带可点击：hover 时手型光标。
    for (hitbox, _, _, _) in prepaint.deleted_hunk_hitboxes.iter() {
        if hitbox.is_hovered(window) {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        }
    }
    // 折叠占位符可点击：hover 时手型光标（crease 箭头由 Button 自带 cursor_pointer）。
    for (hitbox, _) in prepaint.placeholder_hitboxes.iter() {
        if hitbox.is_hovered(window) {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        }
    }

    let colors = color::current(cx);
    // diff 行 gutter 背景：只画展开态行（展开的修改块旧行红、修改行绿），未展开的 hunk 不整行着色，只保留左侧竖条提示。
    let strip_width = gutter_strip_width(gutter.line_height);
    for (rows, content_kind, marker_kind) in prepaint.editor_hunk_parts.iter() {
        for line in &prepaint.layout.lines {
            if !rows.contains(&line.row.get()) {
                continue;
            }
            window.paint_quad(fill(
                Bounds::from_corners(
                    point(gutter.bounds.left(), line.origin.y),
                    point(
                        prepaint.layout.text_clip_bounds.left(),
                        line.origin.y + gutter.line_height,
                    ),
                ),
                editor_hunk_background_color(colors, *content_kind),
            ));
            window.paint_quad(fill(
                Bounds::from_corners(
                    point(gutter.bounds.left(), line.origin.y),
                    point(
                        gutter.bounds.left() + strip_width,
                        line.origin.y + gutter.line_height,
                    ),
                ),
                editor_hunk_marker_color(colors, *marker_kind),
            ));
        }
    }
    for line in &prepaint.layout.lines {
        let Some(status) = line.git_diff.filter(|status| status.expanded) else {
            continue;
        };
        // 展开态没有 Modified 类型行（展开后旧行标 Deleted、修改行标 Added）。
        let Some(background) = diff_hunk_background_color(colors, status.kind, status.staging)
        else {
            continue;
        };
        let bounds = Bounds::from_corners(
            point(gutter.bounds.left(), line.origin.y),
            point(gutter.bounds.right(), line.origin.y + gutter.line_height),
        );
        window.paint_quad(fill(bounds, background));
    }
    // hollow 块的水平边框按连续行区间合并绘制，避免相邻行边框叠加成逐行网格。
    for block in prepaint.hollow_blocks.iter() {
        paint_hollow_block_edges(
            window,
            &prepaint.layout.lines,
            block,
            gutter.line_height,
            gutter.bounds.left(),
            gutter.bounds.right(),
            colors,
        );
    }
    // git diff 竖条：hunk 状态色（不随展开变化）；
    // 展开的修改块竖条保持黄色并覆盖整个 hunk（旧行 + 修改行）。
    for (rows, kind, staging) in prepaint.hunk_strips.iter() {
        let strip_color = version_control_hunk_color(colors, *kind);
        let hollow = is_hollow_hunk(*staging);
        for line in prepaint
            .layout
            .lines
            .iter()
            .filter(|line| rows.contains(&line.row.get()))
        {
            let bounds = Bounds::from_corners(
                point(gutter.bounds.left(), line.origin.y),
                point(
                    gutter.bounds.left() + strip_width,
                    line.origin.y + gutter.line_height,
                ),
            );
            let background = if hollow {
                strip_color.opacity(HOLLOW_STRIP_OPACITY)
            } else {
                strip_color
            };
            window.paint_quad(fill(bounds, background));
        }
        // 竖条的 hollow 边框按整块绘制，水平边不逐行叠加。
        if hollow {
            paint_hollow_block_outline(
                window,
                &prepaint.layout.lines,
                rows,
                gutter.line_height,
                gutter.bounds.left(),
                gutter.bounds.left() + strip_width,
                strip_color,
            );
        }
    }
    // 折叠的纯删除块：三角形只负责视觉，点击由同一几何范围的 hunk hitbox 处理。
    for (hitbox, _, kind, expanded) in prepaint.deleted_hunk_hitboxes.iter() {
        if *kind == DiffHunkKind::Deleted && !expanded {
            let bounds = hitbox.bounds;
            let [top, bottom, tip] = deleted_hunk_triangle_points(bounds, strip_width);
            let mut triangle = PathBuilder::fill();
            triangle.move_to(top);
            triangle.line_to(bottom);
            triangle.line_to(tip);
            triangle.close();
            if let Ok(path) = triangle.build() {
                window.paint_path(path, colors.version_control_deleted);
            }
        }
    }
    // 行号槽按钮与正文使用独立裁剪区。
    window.paint_layer(|window| {
        for toggle in &mut prepaint.gutter_controls {
            toggle.paint(window, cx);
        }
    });
    if can_annotate {
        annotations::paint_gutter_capsules(annotation_paints, window);
    }
    for row in &gutter.rows {
        if row
            .shaped_line_number
            .paint(
                row.origin,
                gutter.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            )
            .is_err()
        {
            // 单个字形绘制失败只跳过该行，不能让整个窗口崩溃。
            continue;
        }
    }
}
