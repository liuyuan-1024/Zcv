//! 行内标注的 gutter 胶囊与正文非空白圆角高亮布局和绘制。

use std::{collections::BTreeSet, ops::Range, rc::Rc};

use gpui::{App, Bounds, DispatchPhase, Entity, MouseMoveEvent, Pixels, Rgba, Window, fill, point, px};
use zcv_multi_buffer::{MultiBufferOffset, MultiBufferRange};
use zcv_text::Line;
use zcv_theme::color;
use zcv_ui::{SelectionSegmentShape, paint_selection_segment, selection_corner_radius};

use super::{EditorLayout, selection};
use crate::{
    gutter::{ANNOTATION_SLOT, ANNOTATION_SLOT_LEFT},
    view::Editor,
};

const ANNOTATION_BAR_WIDTH: f32 = 3.;
const ANNOTATION_CAP_INSET: f32 = 4.;

pub(super) struct AnnotationPaint {
    color: Rgba,
    active: bool,
    capsule: Option<Bounds<Pixels>>,
    text_shapes: Vec<SelectionSegmentShape>,
}

pub(super) fn layout_annotations(
    editor: &Entity<Editor>,
    layout: &Rc<EditorLayout>,
    window: &mut Window,
    cx: &App,
) -> (Vec<AnnotationPaint>, BTreeSet<Line>) {
    let mouse_position = window.mouse_position();
    let drag_start = editor.read(cx).annotation_drag();
    let preview = drag_start
        .and_then(|start| {
            let gutter = layout.gutter.as_ref()?;
            let end = gutter.logical_line_for_position(point(
                gutter.bounds.left() + px(1.),
                mouse_position.y,
            ))?;
            editor.read(cx).annotation_line_range(start, end, cx)
        })
        .or_else(|| editor.read(cx).annotation_new_draft_range(cx));
    let marks = editor.read(cx).annotation_marks(cx);
    let marked_lines = marks
        .iter()
        .flat_map(|m| (m.line.get()..=m.end_line.get()).map(Line::new))
        .collect::<BTreeSet<_>>();

    let layout_annotation = |range: &Range<MultiBufferOffset>, start_line: Line, end_line: Line| {
        let mut text_shapes = Vec::new();
        if let Ok(multi_range) = MultiBufferRange::new(range.start, range.end)
            && let Ok(ranges) = layout.display_snapshot.project_text_range(multi_range)
        {
            for part in ranges {
                selection::layout_projected_non_whitespace_shapes(
                    part,
                    layout,
                    layout.line_height,
                    &mut text_shapes,
                );
            }
        }
        let mut capsule = None;
        let mut gutter_hit = None;
        if let Some(gutter) = &layout.gutter {
            let mut first = None;
            let mut last = None;
            for line in &layout.lines {
                if let Some(logical) = line.logical_line
                    && start_line <= logical
                    && logical <= end_line
                {
                    if first.is_none() {
                        first = Some((logical, line.origin.y));
                    }
                    last = Some((logical, line.origin.y));
                }
            }
            if let (Some((first_line, first_y)), Some((last_line, last_y))) = (first, last) {
                let top_y = if first_line == start_line {
                    first_y + px(ANNOTATION_CAP_INSET)
                } else {
                    first_y
                };
                let bottom_y = if last_line == end_line {
                    last_y + gutter.line_height - px(ANNOTATION_CAP_INSET)
                } else {
                    last_y + gutter.line_height
                };
                if bottom_y > top_y {
                    let slot_left = gutter.bounds.left() + px(ANNOTATION_SLOT_LEFT);
                    let bar_width = px(ANNOTATION_BAR_WIDTH);
                    let bar_left = slot_left + (px(ANNOTATION_SLOT) - bar_width) / 2.;
                    capsule = Some(Bounds::from_corners(
                        point(bar_left, top_y),
                        point(bar_left + bar_width, bottom_y),
                    ));
                    let hit = Bounds::from_corners(
                        point(slot_left, top_y),
                        point(slot_left + px(ANNOTATION_SLOT), bottom_y),
                    )
                    .intersect(&gutter.bounds);
                    if hit.size.width > Pixels::ZERO && hit.size.height > Pixels::ZERO {
                        gutter_hit = Some(hit);
                    }
                }
            }
        }
        (text_shapes, capsule, gutter_hit)
    };

    let mut annotation_paints = Vec::with_capacity(marks.len() + usize::from(preview.is_some()));
    let mut annotation_hit_regions = Vec::new();
    for mark in &marks {
        let (text_shapes, capsule, gutter_hit) =
            layout_annotation(&mark.range, mark.line, mark.end_line);
        let mut hovered = false;
        if !mark.expanded {
            for shape in &text_shapes {
                let y = layout.lines[shape.index].origin.y;
                let bounds = Bounds::from_corners(
                    point(shape.start_x, y),
                    point(shape.end_x, y + layout.line_height),
                );
                let clipped = bounds.intersect(&layout.text_clip_bounds);
                let inside = clipped.contains(&mouse_position);
                hovered |= inside;
                annotation_hit_regions.push((clipped, inside));
            }
            if let Some(hit) = gutter_hit {
                let inside = hit.contains(&mouse_position);
                hovered |= inside;
                annotation_hit_regions.push((hit, inside));
            }
        }
        annotation_paints.push(AnnotationPaint {
            color: mark.color,
            active: mark.expanded || hovered,
            capsule,
            text_shapes,
        });
    }
    if let Some((range, start_line, end_line)) = &preview {
        let (text_shapes, capsule, _) = layout_annotation(range, *start_line, *end_line);
        annotation_paints.push(AnnotationPaint {
            color: color::current(cx).accent,
            active: true,
            capsule,
            text_shapes,
        });
    }
    if !annotation_hit_regions.is_empty() {
        let editor = editor.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture
                && annotation_hit_regions
                    .iter()
                    .any(|(bounds, inside)| bounds.contains(&event.position) != *inside)
            {
                cx.notify(editor.entity_id());
            }
        });
    }
    (annotation_paints, marked_lines)
}

pub(super) fn paint_gutter_capsules(annotation_paints: &[AnnotationPaint], window: &mut Window) {
    for paint in annotation_paints {
        if let Some(capsule) = paint.capsule {
            let mut color = paint.color;
            color.a = if paint.active { 1.0 } else { 0.55 };
            window.paint_quad(fill(capsule, color).corner_radii(px(ANNOTATION_BAR_WIDTH / 2.)));
        }
    }
}

pub(super) fn paint_text_highlights(
    annotation_paints: &[AnnotationPaint],
    layout: &EditorLayout,
    window: &mut Window,
) {
    let line_height = layout.line_height;
    let corner_radius = selection_corner_radius(line_height);
    for paint in annotation_paints {
        if !paint.active {
            continue;
        }
        let mut fill_color = paint.color;
        fill_color.a = 0.06;
        for shape in &paint.text_shapes {
            let y = layout.lines[shape.index].origin.y;
            paint_selection_segment(
                Bounds::from_corners(
                    point(shape.start_x, y),
                    point(shape.end_x, y + line_height),
                ),
                shape.corners,
                corner_radius,
                fill_color.into(),
                window,
            );
        }
    }
}
