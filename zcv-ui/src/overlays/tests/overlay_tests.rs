//! 浮层呈现原语的行为测试：建议宽度与窗口收缩。

use std::{cell::Cell, rc::Rc};

use gpui::{
    Modifiers, Pixels, Render, Size, TestAppContext, VisualTestContext, Window, div, point,
    prelude::*, px, size,
};

use crate::{OverlayAnchor, overlay};

/// 把浮层挂进窗口根节点，使浮层面板的实际布局可被测量。
struct OverlayHost {
    anchor: OverlayAnchor,
}

impl Render for OverlayHost {
    fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div().relative().w(px(100.0)).h(px(24.0)).child(
            overlay(window)
                .anchor(self.anchor)
                .min_width(px(200.0))
                .child(div()),
        )
    }
}

/// 挂载指定窗口尺寸的浮层，返回窗口级上下文。
fn open_overlay(
    cx: &mut TestAppContext,
    window_size: Size<Pixels>,
    anchor: OverlayAnchor,
) -> &mut VisualTestContext {
    let (_, visual) = cx.add_window_view(|_, _| OverlayHost { anchor });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, window_size);
    visual
}

/// 短内容浮层保持建议宽度，不被内容宽度限制得局促。
#[gpui::test]
fn suggested_width_floors_short_content(cx: &mut TestAppContext) {
    let visual = open_overlay(cx, size(px(720.0), px(600.0)), OverlayAnchor::AtTrigger);
    let width = visual
        .debug_bounds("overlay-panel")
        .expect("浮层面板应参与布局")
        .size
        .width;
    assert!(
        width >= px(200.0),
        "短内容浮层应保持建议宽度：实际 {width:?}"
    );
}

/// 窗口不够宽时浮层收缩到窗口内，不超出窗口边界。
#[gpui::test]
fn width_shrinks_in_narrow_window(cx: &mut TestAppContext) {
    let window_size = size(px(150.0), px(300.0));
    let position = point(px(16.0), px(16.0));
    for anchor in [
        OverlayAnchor::AtLocalPosition(position),
        OverlayAnchor::AtPosition(position),
        OverlayAnchor::AtTrigger,
    ] {
        let visual = open_overlay(cx, window_size, anchor);
        let width = visual
            .debug_bounds("overlay-panel")
            .expect("窄窗口浮层应参与布局")
            .size
            .width;
        assert!(
            (px(130.0)..=window_size.width).contains(&width),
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
        let open_for_trigger = self.open.clone();
        let open_for_dismiss = self.open.clone();
        let external_clicks = self.external_clicks.clone();
        let is_open = self.open.get();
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
                                open_for_trigger.set(!open_for_trigger.get());
                                cx.notify();
                            })),
                    )
                    .when(is_open, |el| {
                        el.child(
                            overlay(window)
                                .anchor(OverlayAnchor::AtTrigger)
                                .on_dismiss(move |_, _, cx| {
                                    open_for_dismiss.set(false);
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
                    .on_click(move |_, _, _| {
                        external_clicks.set(external_clicks.get() + 1);
                    }),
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
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(720.0), px(600.0)));

    let panel = visual
        .debug_bounds("overlay-panel")
        .expect("浮层面板应参与布局");
    let trigger = visual
        .debug_bounds("overlay-trigger")
        .expect("触发器应参与布局");
    let external = visual
        .debug_bounds("external-button")
        .expect("外部按钮应参与布局");

    visual.simulate_click(panel.center(), Modifiers::default());
    assert!(open.get(), "面板内部点击应保持浮层打开");
    assert_eq!(external_clicks.get(), 0, "面板内部点击不应触发外部按钮");

    // 再次点击触发器自身应正常收起，不应在 mouse_down 关闭后又被 on_click 重新打开。
    visual.simulate_click(trigger.center(), Modifiers::default());
    assert!(!open.get(), "点击同一触发器应直接关闭浮层");
    assert!(
        visual.debug_bounds("overlay-panel").is_none(),
        "关闭后浮层面板应移除"
    );

    // 重新打开后点击外部按钮，应一次点击同时关闭浮层并触发外部按钮。
    visual.simulate_click(trigger.center(), Modifiers::default());
    assert!(open.get(), "再次点击触发器应重新打开浮层");
    visual.simulate_click(external.center(), Modifiers::default());
    assert!(!open.get(), "点击外部按钮应关闭浮层");
    assert_eq!(
        external_clicks.get(),
        1,
        "点击外部按钮应一次点击直达，无需第二次点击"
    );
}

struct SideOverlayHost {
    trigger_left: Pixels,
    trigger_top: Pixels,
    trigger_width: Pixels,
    trigger_height: Pixels,
    placement: Rc<Cell<Option<crate::OverlayPlacement>>>,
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
                .w(self.trigger_width)
                .h(self.trigger_height)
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
fn side_overlay_flips_left_and_stays_inside_narrow_and_short_viewports(cx: &mut TestAppContext) {
    let placement = Rc::new(Cell::new(None));
    let (host, visual) = cx.add_window_view(|_, _| SideOverlayHost {
        trigger_left: px(40.0),
        trigger_top: px(40.0),
        trigger_width: px(160.0),
        trigger_height: px(28.0),
        placement: placement.clone(),
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(720.0), px(600.0)));
    let layout = placement.get().expect("常规窗口应上报侧向布局");
    assert_eq!(
        Some(layout.bounds),
        visual.debug_bounds("overlay-panel"),
        "子菜单命中区域应与实际面板一致"
    );
    assert!(layout.trigger_visible);
    assert_eq!(layout.side, crate::OverlaySide::Right);
    assert!(layout.bounds.left() >= layout.trigger_bounds.right());

    // 靠近右侧边界时向右空间不足，应向左翻转。
    host.update(visual, |host, cx| {
        host.trigger_left = px(520.0);
        cx.notify();
    });
    visual.run_until_parked();
    let layout = placement.get().expect("右边界附近应上报侧向布局");
    assert_eq!(
        Some(layout.bounds),
        visual.debug_bounds("overlay-panel"),
        "子菜单命中区域应与实际面板一致"
    );
    assert_eq!(layout.side, crate::OverlaySide::Left);
    assert!(layout.bounds.right() <= layout.trigger_bounds.left());

    // 靠近底部时不能超出视口底部。
    host.update(visual, |host, cx| {
        host.trigger_left = px(40.0);
        host.trigger_top = px(540.0);
        cx.notify();
    });
    visual.run_until_parked();
    let layout = placement.get().expect("底部附近应上报侧向布局");
    assert_eq!(
        Some(layout.bounds),
        visual.debug_bounds("overlay-panel"),
        "子菜单命中区域应与实际面板一致"
    );
    assert!(layout.bounds.bottom() <= px(600.0));

    // 极窄窗口下仍留在安全边距内且保持可操作宽度。
    visual.simulate_window_resize(window, size(px(260.0), px(220.0)));
    host.update(visual, |host, cx| {
        host.trigger_left = px(60.0);
        host.trigger_top = px(40.0);
        cx.notify();
    });
    visual.run_until_parked();
    let layout = placement.get().expect("窄窗口下应上报侧向布局");
    assert_eq!(
        Some(layout.bounds),
        visual.debug_bounds("overlay-panel"),
        "子菜单命中区域应与实际面板一致"
    );
    assert!(layout.bounds.left() >= px(0.0) && layout.bounds.right() <= px(260.0));
    assert!(layout.bounds.top() >= px(0.0) && layout.bounds.bottom() <= px(220.0));
    assert!(layout.bounds.size.width > px(100.0));
}

struct ScrolledSideOverlayHost {
    scroll: gpui::ScrollHandle,
    placement: Rc<Cell<Option<crate::OverlayPlacement>>>,
}

impl Render for ScrolledSideOverlayHost {
    fn render(&mut self, window: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let placement = self.placement.clone();
        div()
            .id("scroll-parent")
            .w(px(220.0))
            .h(px(90.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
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

#[gpui::test]
fn side_overlay_reports_invisible_when_trigger_scrolls_out_of_clip(cx: &mut TestAppContext) {
    let scroll = gpui::ScrollHandle::new();
    let placement = Rc::new(Cell::new(None));
    let (_, visual) = cx.add_window_view({
        let scroll = scroll.clone();
        let placement = placement.clone();
        move |_, _| ScrolledSideOverlayHost { scroll, placement }
    });
    let window = *visual.windows().last().expect("窗口应已创建");
    visual.simulate_window_resize(window, size(px(720.0), px(600.0)));
    assert!(placement.get().is_some_and(|p| p.trigger_visible));

    scroll.scroll_to_item(8);
    visual.update(|window, _| window.refresh());
    visual.run_until_parked();
    let layout = placement.get().expect("滚出可见区后应上报不可见状态");
    assert!(!layout.trigger_visible);
}
