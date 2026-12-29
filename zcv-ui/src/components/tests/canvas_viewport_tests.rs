use gpui::{
    Context, Render, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase,
    VisualTestContext, px,
};

use super::*;

struct CanvasViewportTestView {
    focus: FocusHandle,
    viewport: CanvasViewport,
}

impl Render for CanvasViewportTestView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let viewport = &self.viewport;
        CanvasViewportElement {
            content_size: Some(size(px(100.), px(100.))),
            content: Some(Box::new(|_| div().size_full().into_any_element())),
            content_scale: 2.,
            options: CanvasViewportOptions::new(
                &self.focus,
                "CanvasViewportTest",
                "preview-viewport-test-scroll",
                Rgba::default(),
            ),
            scroll_handle: viewport.scroll_handle.clone(),
            centered_layout_scale: viewport.centered_layout_scale.clone(),
            centered_viewport: viewport.centered_viewport.clone(),
            center_after_layout: viewport.center_after_layout.clone(),
        }
    }
}

fn send_scroll(cx: &mut VisualTestContext, delta: ScrollDelta) {
    cx.simulate_event(ScrollEvent {
        position: point(px(20.), px(20.)),
        delta,
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    cx.refresh().unwrap();
}

#[test]
fn centered_scroll_offset_tracks_scaled_content_before_layout() {
    assert_eq!(centered_scroll_offset(px(800.), 1.), px(0.));
    assert_eq!(centered_scroll_offset(px(800.), 1.5), px(-200.));
    assert_eq!(centered_scroll_offset(px(800.), 0.5), px(0.));
}

/// 首次布局后居中标志清零；单轴输入不串轴，触控板二维输入保留且受边界钳制。
#[gpui::test]
fn viewport_centers_after_layout_and_scroll_preserves_axes(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| CanvasViewportTestView {
        focus: cx.focus_handle(),
        viewport: CanvasViewport::new(),
    });
    cx.refresh().expect("预览视口应完成首次绘制");
    cx.read_entity(&view, |v, _| assert!(!v.viewport.center_after_layout.get()));

    for delta in [
        ScrollDelta::Lines(point(0., -1.)),
        ScrollDelta::Lines(point(-1., 0.)),
        ScrollDelta::Pixels(point(px(-12.), px(-8.))),
    ] {
        let before = cx.read_entity(&view, |v, _| v.viewport.scroll_handle.offset());
        send_scroll(cx, delta);
        let after = cx.read_entity(&view, |v, _| v.viewport.scroll_handle.offset());
        match delta {
            ScrollDelta::Lines(lines) if lines.x == 0. => {
                assert_eq!(after.x, before.x);
                assert!(after.y < before.y);
            }
            ScrollDelta::Lines(_) => {
                assert!(after.x < before.x);
                assert_eq!(after.y, before.y);
            }
            ScrollDelta::Pixels(pixels) => assert_eq!(after, before + pixels),
        }
    }

    send_scroll(cx, ScrollDelta::Pixels(point(px(100000.), px(100000.))));
    cx.read_entity(&view, |v, _| {
        assert_eq!(v.viewport.scroll_handle.offset(), point(px(0.), px(0.)));
    });
    send_scroll(cx, ScrollDelta::Pixels(point(px(-100000.), px(-100000.))));
    cx.read_entity(&view, |v, _| {
        let vp = v.viewport.centered_viewport.get().unwrap();
        assert_eq!(
            v.viewport.scroll_handle.offset(),
            point(-vp.width, -vp.height)
        );
    });
}
