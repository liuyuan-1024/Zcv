use super::*;
use gpui::TestAppContext;

#[gpui::test]
fn dragging_the_thumb_targets_the_matching_history_offset(cx: &mut TestAppContext) {
    let handle = TerminalScrollHandle {
        state: Rc::new(RefCell::new(ScrollHandleState {
            line_height: px(16.),
            total_lines: 30,
            viewport_lines: 10,
            display_offset: 4,
        })),
        requested_display_offset: Rc::new(Cell::new(None)),
    };

    cx.update(|cx| {
        assert_eq!(handle.max_offset(cx).y, px(320.));
        assert_eq!(handle.offset(cx).y, px(-256.));

        handle.set_offset(point(px(0.), px(-80.)), cx);
    });
    assert_eq!(handle.take_requested_display_offset(), Some(15));
}
