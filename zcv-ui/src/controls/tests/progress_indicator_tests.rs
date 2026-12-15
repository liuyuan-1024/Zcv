use gpui::{point, px};

use super::{arc_path, arc_point};

#[test]
fn full_progress_draws_the_entire_ring() {
    let center = point(px(6.0), px(6.0));
    let full = arc_path(center, px(5.0), px(2.0), 0.0, 1.0);

    assert!(full.is_some(), "应绘制完整圆环");
}

#[test]
fn a_quarter_ring_starts_at_the_top_and_rotates_clockwise() {
    let center = point(px(6.0), px(6.0));
    let radius = px(5.0);
    assert!(arc_path(center, radius, px(2.0), 0.0, 0.25).is_some());
    assert!(arc_path(center, radius, px(2.0), 0.25, 0.25).is_some());

    let top = arc_point(center, radius, 0.0);
    let right = arc_point(center, radius, 0.25);
    let bottom = arc_point(center, radius, 0.5);

    assert!((top.x - px(6.0)).abs() < px(0.01));
    assert!((top.y - px(1.0)).abs() < px(0.01));
    assert!((right.x - px(11.0)).abs() < px(0.01));
    assert!((right.y - px(6.0)).abs() < px(0.01));
    assert!((bottom.x - px(6.0)).abs() < px(0.01));
    assert!((bottom.y - px(11.0)).abs() < px(0.01));
}
