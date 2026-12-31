//! 行号槽预绘制、控件构建、绘制与点击分发。

use std::{collections::BTreeSet, ops::Range, sync::Arc};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, CursorStyle, Entity, FocusHandle, Hitbox,
    HitboxBehavior, InteractiveElement, IntoElement, MouseDownEvent, ParentElement, PathBuilder,
    Pixels, TextAlign, Window, div, fill, point, size,
};
use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_text::Line;
use zcv_theme::color;
use zcv_ui::{Button, ButtonSize};

use super::{
    EditorLayout,
    annotations::{self, AnnotationPaint},
    diff::{
        deleted_hunk_triangle_points, diff_hunk_background_color, editor_hunk_background_color,
        editor_hunk_marker_color, gutter_strip_width, paint_hollow_block_edges,
        paint_hollow_block_outline, version_control_hunk_color, visible_block_extent,
    },
};
use crate::{
    display_map::{
        DiffDecorationSnapshot, EditorHunkMarkerKind, decorations::HunkRendering, is_hollow_hunk,
    },
    gutter::GutterSlotKind,
    view::Editor,
};
use zcv_i18n::{key, t};

/// 空心差异块 gutter 状态竖条保留一半不透明度。
const HOLLOW_STRIP_OPACITY: f32 = 0.5;

/// hunk 色带 hitbox：命中区域 + 点击目标范围 + 类型 + 展开态标志。
type HunkHitbox = (Hitbox, usize, DiffHunkKind, bool);

pub(super) struct GutterPrepaint {
    hitbox: Hitbox,
    annotation_slot_hitboxes: Vec<Hitbox>,
    deleted_hunk_hitboxes: Arc<Vec<HunkHitbox>>,
    controls: Vec<AnyElement>,
}

impl GutterPrepaint {
    pub(super) fn deleted_hunk_hitboxes(&self) -> Arc<Vec<HunkHitbox>> {
        self.deleted_hunk_hitboxes.clone()
    }
}

pub(super) fn prepaint_gutter(
    layout: &EditorLayout,
    diff_decorations: &DiffDecorationSnapshot,
    hunk_render: &HunkRendering,
    editor: &Entity<Editor>,
    window: &mut Window,
    cx: &mut App,
) -> Option<GutterPrepaint> {
    let gutter = layout.gutter.as_ref()?;
    let hitbox = window.insert_hitbox(gutter.bounds, HitboxBehavior::Normal);

    let mut annotation_slot_hitboxes = Vec::new();
    if editor.read(cx).can_annotate() {
        let slot_x = gutter.slot_x_range(GutterSlotKind::Annotation);
        let mut span: Option<(Pixels, Pixels)> = None;
        let mut push_span = |top_y: Pixels, bottom_y: Pixels| {
            let bounds =
                Bounds::from_corners(point(slot_x.start, top_y), point(slot_x.end, bottom_y))
                    .intersect(&gutter.bounds);
            if bounds.size.width > Pixels::ZERO && bounds.size.height > Pixels::ZERO {
                annotation_slot_hitboxes.push(window.insert_hitbox(bounds, HitboxBehavior::Normal));
            }
        };
        for row in &gutter.rows {
            let top_y = row.y;
            let bottom_y = top_y + gutter.line_height;
            match &mut span {
                Some((_, end_y)) if (top_y - *end_y).abs() < gpui::px(0.5) => {
                    *end_y = bottom_y;
                }
                Some((start_y, end_y)) => {
                    push_span(*start_y, *end_y);
                    span = Some((top_y, bottom_y));
                }
                None => span = Some((top_y, bottom_y)),
            }
        }
        if let Some((start_y, end_y)) = span {
            push_span(start_y, end_y);
        }
    }

    let strip_width = gutter_strip_width(layout.line_height);
    let mut deleted_hunk_hitboxes = Vec::new();
    for (rows, index, kind) in &hunk_render.hit_regions {
        // 与绘制侧一致：按当前视口内的可见行建 hitbox，
        // 起点滚出视口时可见部分仍可点击（不再要求起点行可见）。
        let Some((top, bottom, _, _)) =
            visible_block_extent(&layout.lines, rows, layout.line_height)
        else {
            continue;
        };
        let expanded = diff_decorations.is_expanded(*index);
        deleted_hunk_hitboxes.push((
            window.insert_hitbox(
                Bounds::from_corners(
                    point(gutter.bounds.left(), top),
                    point(gutter.bounds.left() + strip_width, bottom),
                ),
                HitboxBehavior::BlockMouse,
            ),
            *index,
            *kind,
            expanded,
        ));
    }

    let controls = build_gutter_controls(layout, editor, window, cx);
    Some(GutterPrepaint {
        hitbox,
        annotation_slot_hitboxes,
        deleted_hunk_hitboxes: Arc::new(deleted_hunk_hitboxes),
        controls,
    })
}

/// 统一处理 gutter 左侧 diff 色带点击（优先级高于折叠占位符与正文选区）。
pub(super) fn handle_hunk_strip_mouse_down(
    deleted_hunk_hitboxes: &[HunkHitbox],
    editor: &Entity<Editor>,
    mouse_focus: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if let Some((_, index, _, _)) = deleted_hunk_hitboxes
        .iter()
        .find(|(hitbox, _, _, _)| hitbox.is_hovered(window))
    {
        editor.update(cx, |editor, cx| {
            editor.toggle_diff_hunk_at(*index, cx);
            cx.notify();
        });
        window.focus(mouse_focus, cx);
        cx.stop_propagation();
        return true;
    }
    false
}

/// 统一处理 gutter 标注槽位与行号区左键点击。
pub(super) fn handle_gutter_slot_mouse_down(
    layout: &EditorLayout,
    event: &MouseDownEvent,
    marked_lines: Option<&BTreeSet<Line>>,
    editor: &Entity<Editor>,
    mouse_focus: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let Some(gutter) = &layout.gutter else {
        return false;
    };
    if let Some(marked_lines) = marked_lines
        && let Some(line) = gutter.annotation_slot(event.position)
    {
        let has_mark = marked_lines.contains(&line);
        editor.update(cx, |e, cx| {
            if has_mark {
                e.toggle_line_annotations(line, cx);
            } else {
                e.begin_annotation_drag(line);
                cx.notify();
            }
        });
        window.focus(mouse_focus, cx);
        cx.stop_propagation();
        return true;
    }
    if let Some(line) = gutter.logical_line_for_position(event.position) {
        editor.update(cx, |editor, cx| {
            editor.select_line(line, event.modifiers.shift, cx);
            cx.notify();
        });
        window.focus(mouse_focus, cx);
        cx.stop_propagation();
        return true;
    }
    gutter.bounds.contains(&event.position)
}

/// 标注按钮的按下和释放由行号槽统一处理，保留跨行拖拽。
fn build_gutter_controls(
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
    let (can_annotate, dragging_annotation, draft_lines) = {
        let editor = editor.read(cx);
        (
            editor.can_annotate(),
            editor.annotation_drag().is_some(),
            editor.annotation_draft_lines(cx),
        )
    };
    let hovered_row = (can_annotate && !dragging_annotation)
        .then(|| {
            gutter
                .row_at(window.mouse_position())
                .map(|row| row.display_row)
        })
        .flatten();
    let annotations = hovered_row
        .is_some()
        .then(|| layout.display_snapshot.annotation_decorations())
        .flatten();
    let entries = annotations.as_deref().map_or(&[][..], |a| a.entries());
    let annotation_x = gutter.slot_x_range(GutterSlotKind::Annotation);
    let annotation_width = annotation_x.end - annotation_x.start;
    let crease_x = gutter.slot_x_range(GutterSlotKind::FoldCrease);
    let crease_width = crease_x.end - crease_x.start;

    for row in &gutter.rows {
        if hovered_row == Some(row.display_row)
            && !draft_lines
                .as_ref()
                .is_some_and(|range| range.contains(&row.logical_line))
            && !entries
                .iter()
                .any(|entry| entry.covers_line(row.logical_line))
        {
            let side = annotation_width.min(gutter.line_height);
            let mut add = div()
                .debug_selector(|| "gutter-add-annotation".into())
                .child(
                    Button::icon(
                        ("gutter-add-annotation", row.logical_line.get()),
                        "icons/plus.svg",
                        ButtonSize::Inline,
                    )
                    .inline_height(side)
                    .label(t(cx, key::editor::GUTTER_ADD_ANNOTATION)),
                )
                .into_any_element();
            let space = size(
                AvailableSpace::Definite(side),
                AvailableSpace::Definite(side),
            );
            let origin = point(
                annotation_x.start + (annotation_width - side) / 2.,
                row.y + (gutter.line_height - side) / 2.,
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
        let mut toggle = Button::icon(("gutter_crease", line.get()), path, ButtonSize::Compact)
            .label(if folded {
                t(cx, key::editor::EXPAND)
            } else {
                t(cx, key::editor::COLLAPSE)
            })
            .on_click(move |_event, window, cx| {
                window.focus(&focus, cx);
                editor.update(cx, |editor, cx| editor.toggle_fold_at_line(line, cx));
            })
            .into_any_element();
        let toggle_size = toggle.layout_as_root(available_space, window, cx);
        let origin = point(
            crease_x.start + (crease_width - toggle_size.width) / 2.0,
            row.y + (layout.line_height - toggle_size.height) / 2.0,
        );
        toggle.prepaint_as_root(origin, available_space, window, cx);
        toggles.push(toggle);
    }
    toggles
}

pub(super) struct GutterPaintData<'a> {
    pub(super) layout: &'a EditorLayout,
    pub(super) hunk_strips: &'a [(Range<usize>, DiffHunkKind, DiffHunkStaging)],
    pub(super) hollow_blocks: &'a [Range<usize>],
    pub(super) editor_hunk_parts: &'a [(Range<usize>, DiffHunkKind, EditorHunkMarkerKind)],
    pub(super) can_annotate: bool,
    pub(super) annotation_paints: &'a [AnnotationPaint],
}

pub(super) fn paint_gutter(
    gutter_prepaint: &mut Option<GutterPrepaint>,
    data: GutterPaintData<'_>,
    window: &mut Window,
    cx: &mut App,
) {
    let (Some(gutter), Some(prepaint)) = (&data.layout.gutter, gutter_prepaint.as_mut()) else {
        return;
    };
    for bounds in data
        .layout
        .active_line_background_bounds(gutter.bounds.left(), data.layout.text_clip_bounds.right())
    {
        window.paint_quad(fill(
            bounds,
            color::current(cx).editor_active_line_background,
        ));
    }
    window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);
    for hitbox in &prepaint.annotation_slot_hitboxes {
        window.set_cursor_style(CursorStyle::PointingHand, hitbox);
    }
    // hunk 色带可点击：hover 时手型光标。
    for (hitbox, _, _, _) in prepaint.deleted_hunk_hitboxes.iter() {
        if hitbox.is_hovered(window) {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        }
    }

    let colors = color::current(cx);
    // diff 行 gutter 背景：只画展开态行（展开的修改块旧行红、修改行绿），未展开的 hunk 不整行着色，只保留左侧竖条提示。
    let strip_width = gutter_strip_width(gutter.line_height);
    for (rows, content_kind, marker_kind) in data.editor_hunk_parts.iter() {
        for line in &data.layout.lines {
            if !rows.contains(&line.row.get()) {
                continue;
            }
            window.paint_quad(fill(
                Bounds::from_corners(
                    point(gutter.bounds.left(), line.origin.y),
                    point(
                        data.layout.text_clip_bounds.left(),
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
    for line in &data.layout.lines {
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
    for block in data.hollow_blocks.iter() {
        paint_hollow_block_edges(
            window,
            &data.layout.lines,
            block,
            gutter.line_height,
            gutter.bounds.left(),
            gutter.bounds.right(),
            colors,
        );
    }
    // git diff 竖条：hunk 状态色（不随展开变化）；
    // 展开的修改块竖条保持黄色并覆盖整个 hunk（旧行 + 修改行）。
    for (rows, kind, staging) in data.hunk_strips.iter() {
        let strip_color = version_control_hunk_color(colors, *kind);
        let hollow = is_hollow_hunk(*staging);
        for line in data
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
                &data.layout.lines,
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
        for toggle in &mut prepaint.controls {
            toggle.paint(window, cx);
        }
    });
    if data.can_annotate {
        annotations::paint_gutter_capsules(data.annotation_paints, window);
    }
    for row in &gutter.rows {
        let Some(number) = &row.line_number else {
            continue;
        };
        if number
            .shaped
            .paint(
                point(number.x, row.y),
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
