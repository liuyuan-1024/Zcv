use super::*;
use gpui::{
    Context, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render,
    TestAppContext, Window, point,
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
                        ResizeHandleKind::Straight(Axis::Vertical),
                        |_, _, _| {},
                        move |_, cx| {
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

#[gpui::test]
fn resize_handle_tracks_drag_until_release_and_skips_double_click_reset(cx: &mut TestAppContext) {
    #[derive(Default)]
    struct Host {
        moves: Vec<ResizeDragEvent>,
        resets: usize,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let resize_view = cx.entity();
            let reset_view = cx.entity();
            div().size_full().child(
                Divider::resize_handle(
                    "handle",
                    ResizeHandleKind::Straight(Axis::Vertical),
                    move |event, _, cx| {
                        resize_view.update(cx, |this, _| this.moves.push(event));
                    },
                    move |_, cx| {
                        reset_view.update(cx, |this, _| this.resets += 1);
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
    let dragged_far = point(px(120.), px(30.));

    // 1. 按下并拖离 6px 热区：持续收到 on_resize，即使拖回热区松开也不误触双击复位。
    cx.simulate_event(MouseDownEvent {
        position: inside,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(MouseMoveEvent {
        position: dragged_far,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    cx.simulate_event(MouseUpEvent {
        position: inside,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
    });

    // 2. 在窗口外释放后，后续鼠标移动不再触发 on_resize。
    cx.simulate_event(MouseDownEvent {
        position: inside,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        position: point(px(-10.), px(-10.)),
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
    });
    cx.simulate_event(MouseMoveEvent {
        position: point(px(200.), px(30.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    });

    // 3. 兜底：若窗口外松开且丢失 MouseUp，移回窗口（pressed_button=None）时立即收口。
    cx.simulate_event(MouseDownEvent {
        position: inside,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    cx.simulate_event(MouseMoveEvent {
        position: point(px(160.), px(30.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    });
    cx.simulate_event(MouseMoveEvent {
        position: point(px(180.), px(30.)),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });

    host.read_with(cx, |host, _| {
        let phases: Vec<ResizeDragPhase> = host.moves.iter().map(|e| e.phase).collect();
        assert_eq!(
            phases,
            vec![
                ResizeDragPhase::Start,
                ResizeDragPhase::Move,
                ResizeDragPhase::End,
                ResizeDragPhase::Start,
                ResizeDragPhase::End,
                ResizeDragPhase::Start,
                ResizeDragPhase::End,
            ]
        );
        let drag_move = &host.moves[1];
        assert_eq!(drag_move.start_position, inside);
        assert_eq!(drag_move.position, dragged_far);
        assert_eq!(drag_move.delta, dragged_far - inside);
        assert_eq!(host.resets, 0);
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
