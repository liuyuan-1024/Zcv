use std::cell::RefCell;

use gpui::{
    Context, KeyBinding, KeyUpEvent, Keystroke, Modifiers, MouseButton, Render, ScrollDelta,
    ScrollEvent, ScrollHandle, TestAppContext, VisualTestContext, point, px,
};

use super::*;

#[test]
fn default_labels_and_builder_overrides() {
    let overlay = ConfirmOverlay::new("confirm", "目标已存在");
    assert_eq!(overlay.message.as_ref(), "目标已存在");
    assert!(overlay.confirm_label.is_none());
    assert!(overlay.skip_enabled);
    assert!(overlay.skip_label.is_none());
    assert!(overlay.cancel_label.is_none());
    assert!(overlay.detail.is_none());

    let custom = ConfirmOverlay::new("confirm", "目标已存在")
        .detail("第 2/5 项")
        .confirm_label("覆盖")
        .skip_label("不覆盖")
        .cancel_label("全部取消");
    assert_eq!(custom.detail.as_deref(), Some("第 2/5 项"));
    assert_eq!(custom.confirm_label.as_deref(), Some("覆盖"));
    assert!(custom.skip_enabled);
    assert_eq!(custom.skip_label.as_deref(), Some("不覆盖"));
    assert_eq!(custom.cancel_label.as_deref(), Some("全部取消"));

    let two_button = ConfirmOverlay::new("confirm", "放弃未暂存更改").without_skip();
    assert!(!two_button.skip_enabled);
    assert!(two_button.skip_label.is_none());
}

#[gpui::test]
fn confirm_mask_blocks_clicks_and_scroll_behind_it(cx: &mut TestAppContext) {
    struct OverlayHost(ScrollHandle);
    impl Render for OverlayHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .id("background")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.0)
                        .on_mouse_down(MouseButton::Left, |_, _, _| panic!("点击穿透了确认遮罩"))
                        .child(div().h(px(3000.))),
                )
                .child(ConfirmOverlay::new("tree-conflict", "目标已存在：a.txt"))
        }
    }
    let scroll = ScrollHandle::new();
    let (_, cx) = cx.add_window_view(|_, _| OverlayHost(scroll.clone()));
    let mask = point(px(20.), px(20.));
    cx.simulate_click(mask, Modifiers::default());
    cx.simulate_event(ScrollEvent {
        position: mask,
        delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
        ..Default::default()
    });
    assert_eq!(scroll.offset().y, px(0.));
}

struct InteractiveOverlayHost {
    focus: FocusHandle,
    two_buttons: bool,
    answers: Rc<RefCell<Vec<ConfirmAnswer>>>,
}

impl Render for InteractiveOverlayHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let answers = Rc::clone(&self.answers);
        let mut overlay = ConfirmOverlay::new("interactive-confirm", "存在未保存的文件")
            .focus_handle(self.focus.clone())
            .on_answer(Rc::new(move |answer, _, _| {
                answers.borrow_mut().push(answer)
            }));
        if self.two_buttons {
            overlay = overlay.without_skip();
        }
        div().size_full().child(overlay)
    }
}

fn open_interactive(
    cx: &mut TestAppContext,
    two_buttons: bool,
) -> (Rc<RefCell<Vec<ConfirmAnswer>>>, &mut VisualTestContext) {
    let answers = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&answers);
    let (_, visual) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        InteractiveOverlayHost {
            focus,
            two_buttons,
            answers: captured,
        }
    });
    (answers, visual)
}

fn press_enter(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("enter");
    visual.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").expect("Enter 应能解析"),
    });
}

#[gpui::test]
fn keyboard_navigation_cycles_three_and_two_button_overlays(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.bind_keys([KeyBinding::new("escape", zcv_actions::Cancel, None)]);
    });

    // 三按钮：Confirm → Tab(Skip) → Tab(Cancel) → Tab(Confirm)+Shift+Tab(Cancel) → Escape(Cancel)
    let (answers, visual) = open_interactive(cx, false);
    for keys in ["tab", "tab", "tab shift-tab"] {
        visual.simulate_keystrokes(keys);
        press_enter(visual);
    }
    visual.simulate_keystrokes("escape");
    assert_eq!(
        *answers.borrow(),
        vec![
            ConfirmAnswer::Skip,
            ConfirmAnswer::Cancel,
            ConfirmAnswer::Cancel,
            ConfirmAnswer::Cancel,
        ]
    );

    // 两按钮：垂直居中，Confirm ↔ Cancel 循环。
    let (answers, visual) = open_interactive(cx, true);
    let viewport = visual.update(|window, _| window.viewport_size());
    let card = visual.debug_bounds("confirm-overlay-card").unwrap();
    assert!(card.top() > px(0.0), "确认卡片顶部不能被窗口裁切");
    assert!(
        (f32::from(card.center().y) - f32::from(viewport.height) / 2.0).abs() < 2.0,
        "确认卡片应垂直居中于窗口内"
    );
    for keys in ["tab", "shift-tab"] {
        visual.simulate_keystrokes(keys);
        press_enter(visual);
    }
    assert_eq!(
        *answers.borrow(),
        vec![ConfirmAnswer::Cancel, ConfirmAnswer::Confirm]
    );
}
