use gpui::{Context, Render, TestAppContext, Window, div, prelude::*, px};
use zcv_theme::{fixed, scale, typography};

use super::InputShell;
use crate::{Button, ButtonSize, SvgIcon, bar_height};

struct InputShellLayoutHost;

impl Render for InputShellLayoutHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui_line = typography::ui_line_at(window.rem_size(), cx);
        let with_internal = InputShell::new(div().w_full().h(ui_line).into_any_element()).internal(
            div()
                .debug_selector(|| "internal-button".into())
                .child(Button::icon(
                    "shell-case",
                    "icons/case_sensitive.svg",
                    ButtonSize::Inline,
                )),
        );
        let without_internal = InputShell::new(div().w_full().h(ui_line).into_any_element());
        let on_shell_with_leading = InputShell::new(div().w_full().h(ui_line).into_any_element())
            .on_shell()
            .leading(SvgIcon::new("icons/magnifying_glass.svg").size(window.rem_size()));

        div()
            .w(px(320.0))
            .flex()
            .flex_col()
            .gap(scale::S6)
            .child(
                div()
                    .w_full()
                    .debug_selector(|| "shell-with-internal".into())
                    .child(with_internal),
            )
            .child(
                div()
                    .w_full()
                    .debug_selector(|| "shell-without-internal".into())
                    .child(without_internal),
            )
            .child(
                div()
                    .w_full()
                    .debug_selector(|| "shell-on-shell-leading".into())
                    .child(on_shell_with_leading),
            )
    }
}

#[gpui::test]
fn internal_slot_buttons_keep_equal_inset_and_fit_within_bar_height(cx: &mut TestAppContext) {
    let (_, visual) = cx.add_window_view(|_, _| InputShellLayoutHost);

    let with_internal = visual
        .debug_bounds("shell-with-internal")
        .expect("带内部插槽的 InputShell 应参与布局");
    let without_internal = visual
        .debug_bounds("shell-without-internal")
        .expect("无内部插槽的 InputShell 应参与布局");
    let on_shell_leading = visual
        .debug_bounds("shell-on-shell-leading")
        .expect("带前置图标的 L0 InputShell 应参与布局");
    let button = visual
        .debug_bounds("internal-button")
        .expect("内部插槽按钮应参与布局");

    let (slot_inset, bar_h) = visual.update(|window, cx| {
        (
            scale::to_pixels(InputShell::SLOT_INSET, window),
            bar_height(window, cx),
        )
    });
    let expected_edge_gap = f32::from(slot_inset + fixed::HAIRLINE);

    let top_gap = f32::from(button.top() - with_internal.top());
    let bottom_gap = f32::from(with_internal.bottom() - button.bottom());
    let right_gap = f32::from(with_internal.right() - button.right());

    // Taffy 按整像素取整，非 14px 字号下 rem 换算可能产生 ≤ 1px 舍入偏差。
    assert!(
        (top_gap - expected_edge_gap).abs() <= 1.0,
        "内部按钮距上边缘 ({top_gap}) 应等于边框 + SLOT_INSET ({expected_edge_gap})"
    );
    assert!(
        (bottom_gap - expected_edge_gap).abs() <= 1.0,
        "内部按钮距下边缘 ({bottom_gap}) 应等于边框 + SLOT_INSET ({expected_edge_gap})"
    );
    assert!(
        (right_gap - expected_edge_gap).abs() <= 1.0,
        "内部按钮距右边缘 ({right_gap}) 应等于边框 + SLOT_INSET ({expected_edge_gap})"
    );

    assert_eq!(
        with_internal.size.height, without_internal.size.height,
        "有/无内部插槽的单行 InputShell 高度应一致"
    );
    assert_eq!(
        with_internal.size.height, on_shell_leading.size.height,
        "带前置图标的 L0 InputShell 高度应与标准单行一致"
    );
    let available = bar_h - fixed::HAIRLINE;
    let vertical_breathing = f32::from(available - with_internal.size.height);
    assert!(
        vertical_breathing >= 6.0,
        "单行 InputShell ({:?}) 在 bar_height 可用高度 ({:?}) 内应保留至少 6px 总呼吸空间（上下各 ≥ 3px），当前仅剩 {vertical_breathing}px",
        with_internal.size.height,
        available
    );
}
