use super::*;
use DiffHunkKind::*;
use zcv_buffer_diff::DiffHunkKind;

fn track_bounds(height: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(0.), px(0.)),
        size: size(px(15.), px(height)),
    }
}

fn git_marker(kind: DiffHunkKind) -> ScrollbarMarkerKind {
    ScrollbarMarkerKind::Git(EditorHunkMarkerKind::Diff(kind))
}

#[test]
fn scrollbar_marker_and_cursor_geometry() {
    // 绝对映射（per_pixel=2：行 5 → 62.5..75.0，与 thumb 坐标系一致）。
    let markers = marker_geometry(
        [(5..6, git_marker(Modified))],
        track_bounds(100.),
        2.0,
        px(25.),
    );
    assert_eq!(markers.len(), 1);
    assert_eq!(markers[0].y_range, px(62.5)..px(75.));
    assert_eq!(px(62.5) * 2.0, px(125.));

    // 最小高度：不溢出保留 25px，极端缩放夹取到 5px。
    let normal = marker_geometry(
        [(0..1, git_marker(Added))],
        track_bounds(200.),
        0.0,
        px(25.),
    );
    assert_eq!(normal[0].y_range, px(0.)..px(25.));
    let clamped = marker_geometry(
        [(0..1, git_marker(Added))],
        track_bounds(200.),
        40.0,
        px(25.),
    );
    assert_eq!(clamped[0].y_range.end - clamped[0].y_range.start, px(5.));

    // 同色相邻合并，异色保持独立。
    let merged = marker_geometry(
        [(0..1, git_marker(Added)), (1..2, git_marker(Added))],
        track_bounds(200.),
        0.0,
        px(25.),
    );
    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].y_range, px(0.)..px(50.));
    let split = marker_geometry(
        [(0..1, git_marker(Added)), (1..2, git_marker(Deleted))],
        track_bounds(200.),
        0.0,
        px(25.),
    );
    assert_eq!(split.len(), 2);

    // 超出轨道丢弃 & 三列划分。
    assert!(
        marker_geometry(
            [(10..11, git_marker(Modified))],
            track_bounds(100.),
            2.0,
            px(25.)
        )
        .is_empty()
    );
    assert_eq!(
        marker_column_x_range_at(track_bounds(200.), 0),
        px(1.)..px(5.)
    );

    // 光标标记：满宽、固定 2px 高、超出轨道丢弃。
    let cur = cursor_marker_geometry([5], track_bounds(100.), 2.0, px(25.));
    assert_eq!(cur.len(), 1);
    assert_eq!(cur[0].origin, point(px(1.), px(62.5)));
    assert_eq!(cur[0].size, size(px(14.), px(2.)));
    assert_eq!(
        cursor_marker_geometry([1], track_bounds(100.), 0.0, px(25.))[0].origin,
        point(px(1.), px(25.))
    );
    assert!(cursor_marker_geometry([10], track_bounds(100.), 2.0, px(25.)).is_empty());
}

#[test]
fn scrollbar_thumb_geometry() {
    let track = Bounds {
        origin: point(px(10.), px(20.)),
        size: size(px(15.), px(200.)),
    };
    let (bounds, per_pixel) = thumb_geometry(track, px(300.), px(0.)).unwrap();
    assert_eq!(per_pixel, 2.5);
    assert_eq!(bounds.size, size(px(15.), px(80.)));
    assert_eq!(bounds.origin, point(px(10.), px(20.)));

    let (bounds, per_pixel) = thumb_geometry(track, px(300.), px(300.)).unwrap();
    assert_eq!(per_pixel, 2.5);
    assert_eq!(bounds.origin.y, px(140.));

    // 无溢出时不显示 thumb。
    assert_eq!(thumb_geometry(track_bounds(200.), px(0.), px(0.)), None);
    assert_eq!(thumb_geometry(track_bounds(200.), px(-5.), px(0.)), None);

    // 最小 thumb 高度夹取到 25px。
    let (bounds, _) = thumb_geometry(track_bounds(200.), px(1_900.), px(0.)).unwrap();
    assert_eq!(bounds.size.height, px(25.));
    let (_, per_pixel) = thumb_geometry(track_bounds(200.), px(1_900.), px(1_900.)).unwrap();
    assert_eq!(per_pixel, 1_900. / 175.);
}

#[test]
fn stale_or_resized_marker_refresh_is_discarded() {
    // 1. 轨道尺寸变化时丢弃旧尺寸在途结果。
    let (size_a, size_b) = (size(px(15.), px(100.)), size(px(15.), px(200.)));
    let mut state = ScrollbarMarkerState::default();
    state.observe_track_size(size_a);
    assert!(state.should_refresh());
    state.finish_refresh(size_a, 7, 7, [Some(Arc::from(Vec::new())), None, None]);
    assert!(!state.should_refresh());
    assert_eq!(state.marker_groups[0].as_ref().map(|g| g.len()), Some(0));

    state.observe_track_size(size_b);
    assert!(state.should_refresh());
    state.finish_refresh(size_a, 7, 7, [None, None, None]);
    assert!(state.dirty);
    assert_eq!(state.marker_groups[0].as_ref().map(|g| g.len()), Some(0));

    // 2. 显示版本推进后丢弃旧版本结果，版本匹配时正常安装。
    let mut state = ScrollbarMarkerState::default();
    let groups = [
        Some(Arc::from(vec![ScrollbarMarker {
            y_range: px(0.)..px(5.),
            kind: ScrollbarMarkerKind::Search,
        }])),
        None,
        None,
    ];
    state.observe_track_size(size_a);
    state.finish_refresh(size_a, 1, 2, groups.clone());
    assert!(state.marker_groups[0].is_none() && state.dirty);
    state.finish_refresh(size_a, 2, 2, groups);
    assert!(state.marker_groups[0].is_some());
}
