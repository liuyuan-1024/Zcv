use super::*;
use gpui::px;

#[test]
fn drag_scroll_uses_actual_vertical_displacement_at_both_edges() {
    let pointer = point(px(100.), px(50.));
    let max = point(px(40.), px(100.));
    for (from, request, to, hit_y) in [
        (-98., -12., -100., 52.),
        (-2., 12., 0., 48.),
        (-50., -12., -62., 62.),
    ] {
        let current = point(px(-3.), px(from));
        let delta = point(px(8.), px(request));
        assert_eq!(
            drag_scroll(current, max, pointer, delta),
            Some((point(current.x, px(to)), point(pointer.x, px(hit_y))))
        );
    }
}

#[test]
fn drag_scroll_stops_when_only_horizontal_overflow_remains() {
    let max = point(px(40.), px(100.));
    for (y, dy) in [(0., 12.), (-100., -12.), (-50., 0.)] {
        assert_eq!(
            drag_scroll(
                point(px(0.), px(y)),
                max,
                Point::default(),
                point(px(8.), px(dy))
            ),
            None
        );
    }
}
