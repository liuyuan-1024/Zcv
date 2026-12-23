use std::cell::RefCell;

use gpui::{
    Context, KeyBinding, KeyUpEvent, Keystroke, Render, TestAppContext, VisualTestContext, px,
};

use super::*;

#[test]
fn default_labels_are_confirm_skip_cancel() {
    let overlay = ConfirmOverlay::new("confirm", "目标已存在");
    assert_eq!(overlay.message.as_ref(), "目标已存在");
    assert_eq!(overlay.confirm_label.as_ref(), "确认");
    assert_eq!(overlay.skip_label.as_deref(), Some("跳过"));
    assert_eq!(overlay.cancel_label.as_ref(), "取消");
    assert!(overlay.detail.is_none(), "默认无副文案");
}

#[test]
fn builder_methods_override_labels_and_detail() {
    let overlay = ConfirmOverlay::new("confirm", "目标已存在")
        .detail("第 2/5 项")
        .confirm_label("覆盖")
        .skip_label("不覆盖")
        .cancel_label("全部取消");
    assert_eq!(
        overlay.detail.as_ref().map(|detail| detail.as_ref()),
        Some("第 2/5 项")
    );
    assert_eq!(overlay.confirm_label.as_ref(), "覆盖");
    assert_eq!(overlay.skip_label.as_deref(), Some("不覆盖"));
    assert_eq!(overlay.cancel_label.as_ref(), "全部取消");

    let two_button = ConfirmOverlay::new("confirm", "放弃未暂存更改").without_skip();
    assert!(two_button.skip_label.is_none());
}

#[gpui::test]
fn confirm_mask_blocks_clicks_and_scroll_behind_it(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, ScrollDelta, ScrollEvent, ScrollHandle, point};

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
                answers.borrow_mut().push(answer);
            }));
        if self.two_buttons {
            overlay = overlay.without_skip();
        }
        div().size_full().child(overlay)
    }
}

fn press_enter(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("enter");
    visual.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").expect("Enter 应能解析"),
    });
}

#[gpui::test]
fn tab_and_shift_tab_cycle_buttons_and_enter_activates_selected(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.bind_keys([KeyBinding::new("escape", zcv_actions::Cancel, None)]);
    });
    let answers = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&answers);
    let (_, visual) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        InteractiveOverlayHost {
            focus,
            two_buttons: false,
            answers: captured,
        }
    });

    // 默认自动聚焦 Confirm → Tab 到 Skip → Enter 提交 Skip
    visual.simulate_keystrokes("tab");
    press_enter(visual);
    // Skip → Tab 到 Cancel → Enter 提交 Cancel
    visual.simulate_keystrokes("tab");
    press_enter(visual);
    // Cancel → Tab 回到 Confirm → Shift+Tab 回到 Cancel → Enter 提交 Cancel
    visual.simulate_keystrokes("tab shift-tab");
    press_enter(visual);
    // Escape 始终提交 Cancel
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
}

#[gpui::test]
fn two_button_overlay_cycles_between_confirm_and_cancel(cx: &mut TestAppContext) {
    let answers = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&answers);
    let (_, visual) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        InteractiveOverlayHost {
            focus,
            two_buttons: true,
            answers: captured,
        }
    });

    // Confirm → Tab 跳过 Skip 直接到 Cancel → Enter 提交 Cancel
    let viewport = visual.update(|window, _| window.viewport_size());
    let card = visual
        .debug_bounds("confirm-overlay-card")
        .expect("确认卡片应已渲染");
    assert!(card.top() > px(0.0), "确认卡片顶部不能被窗口裁切");
    assert!(
        (f32::from(card.center().y) - f32::from(viewport.height) / 2.0).abs() < 2.0,
        "确认卡片应垂直居中于窗口内"
    );
    visual.simulate_keystrokes("tab");
    press_enter(visual);
    // Cancel → Shift+Tab 回到 Confirm → Enter 提交 Confirm
    visual.simulate_keystrokes("shift-tab");
    press_enter(visual);

    assert_eq!(
        *answers.borrow(),
        vec![ConfirmAnswer::Cancel, ConfirmAnswer::Confirm]
    );
}
