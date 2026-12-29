//! 浮层呈现原语的行为测试：建议宽度、窗口收缩、外部点击与侧向翻转。

use std::{cell::Cell, rc::Rc};

use gpui::{
    Modifiers, Pixels, Render, ScrollHandle, Size, TestAppContext, VisualTestContext, Window, div,
    point, prelude::*, px, size,
};

use crate::{OverlayAnchor, OverlayPlacement, OverlaySide, overlay};

struct OverlayHost(OverlayAnchor);

impl Render for OverlayHost {
    fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().relative().w(px(100.0)).h(px(24.0)).child(
            overlay(window)
                .anchor(self.0)
                .min_width(px(200.0))
                .child(div()),
        )
    }
}

fn resize_last(visual: &mut VisualTestContext, window_size: Size<Pixels>) {
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, window_size);
}

#[gpui::test]
fn suggested_width_and_narrow_window_shrinking(cx: &mut TestAppContext) {
    let (_, visual) = cx.add_window_view(|_, _| OverlayHost(OverlayAnchor::AtTrigger));
    resize_last(visual, size(px(720.0), px(600.0)));
    let width = visual.debug_bounds("overlay-panel").unwrap().size.width;
    assert!(
        width >= px(200.0),
        "短内容浮层应保持建议宽度：实际 {width:?}"
    );

    let narrow = size(px(150.0), px(300.0));
    let pos = point(px(16.0), px(16.0));
    for anchor in [
        OverlayAnchor::AtLocalPosition(pos),
        OverlayAnchor::AtPosition(pos),
        OverlayAnchor::AtTrigger,
    ] {
        let (_, visual) = cx.add_window_view(|_, _| OverlayHost(anchor));
        resize_last(visual, narrow);
        let width = visual.debug_bounds("overlay-panel").unwrap().size.width;
        assert!(
            (px(130.0)..=narrow.width).contains(&width),
            "窄窗口中浮层应尽量利用窗口宽度：实际 {width:?}"
        );
    }
}

struct TriggerOutsideHost {
    open: Rc<Cell<bool>>,
    external_clicks: Rc<Cell<usize>>,
}

impl Render for TriggerOutsideHost {
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let (open_trigger, open_dismiss) = (self.open.clone(), self.open.clone());
        let external_clicks = self.external_clicks.clone();
        let weak = cx.weak_entity();
        div()
            .size_full()
            .flex()
            .items_start()
            .gap(px(40.0))
            .p(px(40.0))
            .child(
                div()
                    .id("trigger-container")
                    .relative()
                    .child(
                        div()
                            .id("trigger-button")
                            .debug_selector(|| "overlay-trigger".into())
                            .w(px(100.0))
                            .h(px(28.0))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                open_trigger.set(!open_trigger.get());
                                cx.notify();
                            })),
                    )
                    .when(self.open.get(), |el| {
                        el.child(
                            overlay(window)
                                .anchor(OverlayAnchor::AtTrigger)
                                .on_dismiss(move |_, _, cx| {
                                    open_dismiss.set(false);
                                    let _ = weak.update(cx, |_, cx| cx.notify());
                                })
                                .child(div().w(px(120.0)).h(px(80.0))),
                        )
                    }),
            )
            .child(
                div()
                    .id("external-button")
                    .debug_selector(|| "external-button".into())
                    .w(px(100.0))
                    .h(px(28.0))
                    .on_click(move |_, _, _| external_clicks.set(external_clicks.get() + 1)),
            )
    }
}

#[gpui::test]
fn outside_click_reaches_external_button_and_trigger_toggles_cleanly(cx: &mut TestAppContext) {
    let open = Rc::new(Cell::new(true));
    let external_clicks = Rc::new(Cell::new(0));
    let (_, visual) = cx.add_window_view(|_, _| TriggerOutsideHost {
        open: open.clone(),
        external_clicks: external_clicks.clone(),
    });
    resize_last(visual, size(px(720.0), px(600.0)));

    let panel = visual.debug_bounds("overlay-panel").unwrap();
    let trigger = visual.debug_bounds("overlay-trigger").unwrap();
    let external = visual.debug_bounds("external-button").unwrap();

    visual.simulate_click(panel.center(), Modifiers::default());
    assert!(
        open.get() && external_clicks.get() == 0,
        "面板内点击保持打开且不触发外部"
    );

    // 再次点击触发器自身直接关闭，不应在 mouse_down 关闭后又被 on_click 重新打开。
    visual.simulate_click(trigger.center(), Modifiers::default());
    assert!(!open.get() && visual.debug_bounds("overlay-panel").is_none());

    // 重新打开后点击外部按钮，一次点击同时关闭浮层并触发外部按钮。
    visual.simulate_click(trigger.center(), Modifiers::default());
    assert!(open.get());
    visual.simulate_click(external.center(), Modifiers::default());
    assert!(!open.get() && external_clicks.get() == 1);
}

struct SideOverlayHost {
    trigger_left: Pixels,
    trigger_top: Pixels,
    placement: Rc<Cell<Option<OverlayPlacement>>>,
}

impl Render for SideOverlayHost {
    fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let placement = self.placement.clone();
        div().size_full().relative().child(
            div()
                .id("side-trigger")
                .debug_selector(|| "side-trigger".into())
                .absolute()
                .left(self.trigger_left)
                .top(self.trigger_top)
                .w(px(160.0))
                .h(px(28.0))
                .child(
                    overlay(window)
                        .anchor(OverlayAnchor::AtTriggerSide)
                        .min_width(px(180.0))
                        .priority(2)
                        .on_layout(move |layout, _, _| placement.set(Some(layout)))
                        .child(
                            div()
                                .debug_selector(|| "side-panel".into())
                                .w(px(180.0))
                                .h(px(120.0)),
                        ),
                ),
        )
    }
}

#[gpui::test]
fn side_overlay_flips_left_stays_inside_viewport_and_tracks_scroll_clip(cx: &mut TestAppContext) {
    let placement = Rc::new(Cell::new(None));
    let (host, visual) = cx.add_window_view(|_, _| SideOverlayHost {
        trigger_left: px(40.0),
        trigger_top: px(40.0),
        placement: placement.clone(),
    });
    let update_and_measure = |visual: &mut VisualTestContext,
                              win_size: Option<Size<Pixels>>,
                              left: Pixels,
                              top: Pixels| {
        if let Some(s) = win_size {
            resize_last(visual, s);
        }
        host.update(visual, |h, cx| {
            h.trigger_left = left;
            h.trigger_top = top;
            cx.notify();
        });
        visual.run_until_parked();
        let layout = placement.get().expect("应上报侧向布局");
        assert_eq!(Some(layout.bounds), visual.debug_bounds("overlay-panel"));
        layout
    };

    let layout = update_and_measure(visual, Some(size(px(720.0), px(600.0))), px(40.0), px(40.0));
    assert!(layout.trigger_visible);
    assert_eq!(layout.side, OverlaySide::Right);
    assert!(layout.bounds.left() >= layout.trigger_bounds.right());

    // 靠近右边界时向左翻转。
    let layout = update_and_measure(visual, None, px(520.0), px(40.0));
    assert_eq!(layout.side, OverlaySide::Left);
    assert!(layout.bounds.right() <= layout.trigger_bounds.left());

    // 靠近底部时不能超出视口底部。
    let layout = update_and_measure(visual, None, px(40.0), px(540.0));
    assert!(layout.bounds.bottom() <= px(600.0));

    // 极窄窗口下留在视口内且保持可操作宽度。
    let layout = update_and_measure(visual, Some(size(px(260.0), px(220.0))), px(60.0), px(40.0));
    assert!(layout.bounds.left() >= px(0.0) && layout.bounds.right() <= px(260.0));
    assert!(layout.bounds.top() >= px(0.0) && layout.bounds.bottom() <= px(220.0));
    assert!(layout.bounds.size.width > px(100.0));

    // 触发器滚出裁剪区时上报不可见。
    struct ScrolledHost(ScrollHandle, Rc<Cell<Option<OverlayPlacement>>>);
    impl Render for ScrolledHost {
        fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let placement = self.1.clone();
            div()
                .id("scroll-parent")
                .w(px(220.0))
                .h(px(90.0))
                .overflow_y_scroll()
                .track_scroll(&self.0)
                .children((0usize..10).map(|ix| {
                    let placement = placement.clone();
                    div()
                        .id(("scroll-row", ix))
                        .relative()
                        .h(px(30.0))
                        .when(ix == 0, |el| {
                            el.child(
                                overlay(window)
                                    .anchor(OverlayAnchor::AtTriggerSide)
                                    .on_layout(move |layout, _, _| placement.set(Some(layout)))
                                    .child(div().w(px(120.0)).h(px(40.0))),
                            )
                        })
                }))
        }
    }
    let scroll = ScrollHandle::new();
    let scrolled_placement = Rc::new(Cell::new(None));
    let (_, visual) = cx.add_window_view({
        let (scroll, placement) = (scroll.clone(), scrolled_placement.clone());
        move |_, _| ScrolledHost(scroll, placement)
    });
    resize_last(visual, size(px(720.0), px(600.0)));
    assert!(scrolled_placement.get().is_some_and(|p| p.trigger_visible));

    scroll.scroll_to_item(8);
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    assert!(!scrolled_placement.get().unwrap().trigger_visible);
}
