//! 行内标注的 gutter 胶囊与正文非空白圆角高亮布局和绘制。

use std::{collections::BTreeSet, rc::Rc};

use gpui::{
    App, Bounds, DispatchPhase, Entity, MouseMoveEvent, Pixels, Rgba, Window, fill, point, px,
};
use zcv_multi_buffer::MultiBufferRange;
use zcv_text::Line;
use zcv_theme::color;
use zcv_ui::selection::SelectionSegmentShape;

use super::{
    EditorLayout,
    selection::{self, RangeHighlight},
};
use crate::{gutter::GutterSlotKind, view::Editor};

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
    let annotations = layout.display_snapshot.annotation_decorations();
    let entries = annotations.as_deref().map_or(&[][..], |a| a.entries());
    let marked_lines = entries
        .iter()
        .flat_map(|entry| (entry.start_line.get()..=entry.end_line.get()).map(Line::new))
        .collect::<BTreeSet<_>>();

    let layout_annotation = |range: MultiBufferRange, start_line: Line, end_line: Line| {
        let text_shapes = selection::layout_non_whitespace_range_shapes(range, layout);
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
                    let slot_x = gutter.slot_x_range(GutterSlotKind::Annotation);
                    let slot_width = slot_x.end - slot_x.start;
                    let bar_width = px(ANNOTATION_BAR_WIDTH);
                    let bar_left = slot_x.start + (slot_width - bar_width) / 2.;
                    capsule = Some(Bounds::from_corners(
                        point(bar_left, top_y),
                        point(bar_left + bar_width, bottom_y),
                    ));
                    let hit = Bounds::from_corners(
                        point(slot_x.start, top_y),
                        point(slot_x.end, bottom_y),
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

    let mut annotation_paints = Vec::with_capacity(entries.len() + usize::from(preview.is_some()));
    let mut annotation_hit_regions = Vec::new();
    for entry in entries {
        let (text_shapes, capsule, gutter_hit) =
            layout_annotation(entry.range, entry.start_line, entry.end_line);
        let mut hovered = false;
        if !entry.expanded {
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
            color: entry.color,
            active: entry.expanded || hovered,
            capsule,
            text_shapes,
        });
    }
    if let Some((range, start_line, end_line)) = &preview
        && let Ok(multi_range) = MultiBufferRange::new(range.start, range.end)
    {
        let (text_shapes, capsule, _) = layout_annotation(multi_range, *start_line, *end_line);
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
    let highlights: Vec<RangeHighlight> = annotation_paints
        .iter()
        .filter(|paint| paint.active)
        .map(|paint| {
            let mut color = paint.color;
            color.a = 0.06;
            RangeHighlight {
                color,
                shapes: paint.text_shapes.clone(),
            }
        })
        .collect();
    selection::paint_range_highlights(&highlights, layout, window);
}
