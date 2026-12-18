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
