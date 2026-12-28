use super::*;
use gpui::{
    Context, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Render, TestAppContext, Window,
    point,
};

#[gpui::test]
fn resize_handle_requires_a_complete_double_click(cx: &mut TestAppContext) {
    #[derive(Default)]
    struct Host {
        resets: usize,
        parent_presses: usize,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let view = cx.entity();
            div()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| this.parent_presses += 1),
                )
                .child(
                    Divider::resize_handle(
                        "handle",
                        ResizeEdge::CanvasLeft,
                        false,
                        move |cx| {
                            view.update(cx, |this, _| this.resets += 1);
                        },
                        cx,
                    )
                    .left_0()
                    .top_0(),
                )
        }
    }

    let (host, cx) = cx.add_window_view(|_, _| Host::default());
    let inside = point(px(2.), px(30.));
    let outside = point(px(100.), px(30.));
    for (down, up, click_count) in [
        (outside, inside, 2),
        (inside, outside, 2),
        (inside, inside, 1),
        (inside, inside, 2),
    ] {
        cx.simulate_event(MouseDownEvent {
            position: down,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: up,
            modifiers: Modifiers::default(),
            button: MouseButton::Left,
            click_count,
        });
    }
    host.read_with(cx, |host, _| {
        assert_eq!(host.resets, 1);
        assert_eq!(host.parent_presses, 1);
    });
}

#[test]
fn horizontal_scroll_overflow_tracks_left_and_right_edges() {
    assert_eq!(horizontal_scroll_overflow(px(0.0), px(0.0)), (false, false));
    assert_eq!(
        horizontal_scroll_overflow(px(0.0), px(120.0)),
        (false, true)
    );
    assert_eq!(
        horizontal_scroll_overflow(px(-40.0), px(120.0)),
        (true, true)
    );
    assert_eq!(
        horizontal_scroll_overflow(px(-120.0), px(120.0)),
        (true, false)
    );
}
