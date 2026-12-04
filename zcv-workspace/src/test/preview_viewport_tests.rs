use super::*;
use gpui::{
    Context, Render, ScrollDelta, ScrollEvent, ScrollSource, TestAppContext, TouchPhase, px,
};

struct PreviewViewportTestView {
    focus: FocusHandle,
    viewport: PreviewViewport,
}

impl Render for PreviewViewportTestView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = &self.viewport;
        PreviewViewportElement {
            content_size: Some(size(px(100.), px(100.))),
            content: Some(Box::new(|_| div().size_full().into_any_element())),
            content_scale: 2.,
            options: PreviewViewportOptions::new(
                &self.focus,
                "PreviewViewportTest",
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

#[test]
fn centered_scroll_offset_tracks_scaled_content_before_layout() {
    assert_eq!(centered_scroll_offset(px(800.), 1.), px(0.));
    assert_eq!(centered_scroll_offset(px(800.), 1.5), px(-200.));
    assert_eq!(centered_scroll_offset(px(800.), 0.5), px(0.));
}

#[gpui::test]
fn viewport_centers_only_after_scroll_layout_is_available(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| PreviewViewportTestView {
        focus: cx.focus_handle(),
        viewport: PreviewViewport::new(),
    });

    cx.refresh().expect("预览视口应完成首次绘制");

    cx.read_entity(&view, |view, _| {
        assert!(!view.viewport.center_after_layout.get());
    });
}

/// 单轴输入不能串轴，触控板的二维输入必须完整保留。
#[gpui::test]
fn viewport_scroll_preserves_input_axes(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|_, cx| PreviewViewportTestView {
        focus: cx.focus_handle(),
        viewport: PreviewViewport::new(),
    });
    cx.refresh().unwrap();
    for delta in [
        ScrollDelta::Lines(point(0., -1.)),
        ScrollDelta::Lines(point(-1., 0.)),
        ScrollDelta::Pixels(point(px(-12.), px(-8.))),
    ] {
        let before = cx.read_entity(&view, |view, _| view.viewport.scroll_handle.offset());
        cx.simulate_event(ScrollEvent {
            position: point(px(20.), px(20.)),
            delta,
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
            source: ScrollSource::Pointer,
        });
        cx.refresh().unwrap();
        let after = cx.read_entity(&view, |view, _| view.viewport.scroll_handle.offset());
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
    cx.simulate_event(ScrollEvent {
        position: point(px(20.), px(20.)),
        delta: ScrollDelta::Pixels(point(px(100000.), px(100000.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    cx.refresh().unwrap();
    cx.read_entity(&view, |view, _| {
        assert_eq!(view.viewport.scroll_handle.offset(), point(px(0.), px(0.)));
    });
    cx.simulate_event(ScrollEvent {
        position: point(px(20.), px(20.)),
        delta: ScrollDelta::Pixels(point(px(-100000.), px(-100000.))),
        modifiers: Default::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    });
    cx.refresh().unwrap();
    cx.read_entity(&view, |view, _| {
        let viewport = view.viewport.centered_viewport.get().unwrap();
        assert_eq!(
            view.viewport.scroll_handle.offset(),
            point(-viewport.width, -viewport.height),
        );
    });
}
