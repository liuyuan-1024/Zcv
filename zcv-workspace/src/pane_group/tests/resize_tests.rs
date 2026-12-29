use gpui::size;

use super::*;

fn dummy_record(
    basis: usize,
    ix: usize,
    axis: Axis,
    position: Pixels,
    span_start: Pixels,
    span_end: Pixels,
) -> SplitDividerRecord {
    SplitDividerRecord {
        id: DividerId { basis, ix },
        axis,
        position,
        span_start,
        span_end,
        gap: px(6.0),
        resize: ResizeContext {
            axis,
            ix,
            child_start: Point::default(),
            container_origin: Point::default(),
            container_size: size(px(800.0), px(600.0)),
            gap: px(6.0),
            flexes: Arc::new(Mutex::new(vec![1.0, 1.0])),
            workspace: WeakEntity::new_invalid(),
        },
    }
}

#[test]
fn resolve_snap_supports_hysteresis_and_alt_bypass() {
    let targets = [px(300.0), px(500.0)];
    let mut lock = None;

    assert_eq!(
        resolve_snap(px(280.0), &mut lock, &targets, false),
        (px(280.0), None)
    );
    assert_eq!(lock, None);

    assert_eq!(
        resolve_snap(px(295.0), &mut lock, &targets, false),
        (px(300.0), Some(px(300.0)))
    );
    assert_eq!(lock, Some(px(300.0)));

    assert_eq!(
        resolve_snap(px(307.0), &mut lock, &targets, false),
        (px(300.0), Some(px(300.0)))
    );

    assert_eq!(
        resolve_snap(px(310.0), &mut lock, &targets, false),
        (px(310.0), None)
    );
    assert_eq!(lock, None);

    assert_eq!(
        resolve_snap(px(301.0), &mut lock, &targets, true),
        (px(301.0), None)
    );
}

#[test]
fn detect_intersections_finds_aligned_cross_and_ignores_offset_t_junctions() {
    let gap = px(6.0);
    let staggered = vec![
        dummy_record(0, 0, Axis::Vertical, px(300.0), px(0.0), px(800.0)),
        dummy_record(
            10,
            0,
            Axis::Horizontal,
            px(400.0),
            px(0.0),
            px(300.0) - gap * 0.5,
        ),
        dummy_record(
            20,
            0,
            Axis::Horizontal,
            px(360.0),
            px(300.0) + gap * 0.5,
            px(600.0),
        ),
    ];
    assert!(detect_intersections(&staggered).is_empty());

    let aligned = vec![
        dummy_record(0, 0, Axis::Vertical, px(300.0), px(0.0), px(800.0)),
        dummy_record(
            10,
            0,
            Axis::Horizontal,
            px(400.0),
            px(0.0),
            px(300.0) - gap * 0.5,
        ),
        dummy_record(
            20,
            0,
            Axis::Horizontal,
            px(400.5),
            px(300.0) + gap * 0.5,
            px(600.0),
        ),
    ];
    let intersections = detect_intersections(&aligned);
    assert_eq!(intersections.len(), 1);
    assert_eq!(intersections[0].center, point(px(400.0), px(300.0)));
    assert_eq!(intersections[0].vertical_ids.len(), 2);
    assert_eq!(intersections[0].horizontal_ids.len(), 1);
}

#[test]
fn apply_resize_to_target_aligns_divider_center_precisely() {
    let flexes = Arc::new(Mutex::new(vec![1.0, 1.0]));
    let gap = px(6.0);
    let ctx = ResizeContext {
        axis: Axis::Horizontal,
        ix: 0,
        child_start: point(px(0.0), px(0.0)),
        container_origin: point(px(0.0), px(0.0)),
        container_size: size(px(606.0), px(400.0)),
        gap,
        flexes: flexes.clone(),
        workspace: WeakEntity::new_invalid(),
    };
    assert!(apply_resize_to_target(&ctx, px(353.0)));
    let guard = flexes.lock().unwrap();
    let left_width = px(600.0) * (guard[0] / 2.0);
    let new_center = left_width + gap * 0.5;
    assert!((f32::from(new_center) - 353.0).abs() < 0.01);
}

#[test]
fn equalize_adjacent_pair_preserves_other_panes_in_multi_split() {
    let flexes = Arc::new(Mutex::new(vec![0.4, 1.2, 1.4]));
    equalize_adjacent_pair(&flexes, 0);
    let guard = flexes.lock().unwrap();
    assert!((guard[0] - 0.8).abs() < 1e-4);
    assert!((guard[1] - 0.8).abs() < 1e-4);
    assert!((guard[2] - 1.4).abs() < 1e-4);
}

#[test]
fn adjacent_leaf_edges_splits_across_nested_card_gaps() {
    let h_divider = dummy_record(0, 0, Axis::Vertical, px(303.0), px(0.0), px(806.0));
    let top_left = Bounds::new(point(px(0.0), px(0.0)), size(px(400.0), px(300.0)));
    let top_right = Bounds::new(point(px(406.0), px(0.0)), size(px(400.0), px(300.0)));
    let bottom_left = Bounds::new(point(px(0.0), px(306.0)), size(px(400.0), px(300.0)));
    let bottom_right = Bounds::new(point(px(406.0), px(306.0)), size(px(400.0), px(300.0)));
    let leaves = [top_left, top_right, bottom_left, bottom_right];

    let edges = adjacent_leaf_edges(&h_divider, &leaves);
    assert_eq!(edges.len(), 4);
    assert!(edges.contains(&(CanvasEdge::Bottom, top_left)));
    assert!(edges.contains(&(CanvasEdge::Bottom, top_right)));
    assert!(edges.contains(&(CanvasEdge::Top, bottom_left)));
    assert!(edges.contains(&(CanvasEdge::Top, bottom_right)));
}
