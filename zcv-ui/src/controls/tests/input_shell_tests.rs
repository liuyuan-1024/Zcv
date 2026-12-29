use gpui::{Context, Render, TestAppContext, Window, div, prelude::*, px};
use zcv_theme::{fixed, scale, typography};

use super::InputShell;
use crate::{Button, ButtonSize, SvgIcon, bar_height};

#[gpui::test]
fn internal_slot_buttons_keep_equal_inset_and_fit_within_bar_height(cx: &mut TestAppContext) {
    struct Host;
    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let ui_line = typography::ui_line_at(window.rem_size(), cx);
            let line_box = || div().w_full().h(ui_line).into_any_element();
            let wrap = |sel: &'static str, shell: InputShell| {
                div()
                    .w_full()
                    .debug_selector(move || sel.into())
                    .child(shell)
            };
            div()
                .w(px(320.0))
                .flex()
                .flex_col()
                .gap(scale::S6)
                .child(wrap(
                    "shell-with-internal",
                    InputShell::new(line_box()).internal(
                        div()
                            .debug_selector(|| "internal-button".into())
                            .child(Button::icon(
                                "shell-case",
                                "icons/case_sensitive.svg",
                                ButtonSize::Inline,
                            )),
                    ),
                ))
                .child(wrap("shell-without-internal", InputShell::new(line_box())))
                .child(wrap(
                    "shell-on-shell-leading",
                    InputShell::new(line_box()).on_shell().leading(
                        SvgIcon::new("icons/magnifying_glass.svg").size(window.rem_size()),
                    ),
                ))
        }
    }

    let (_, visual) = cx.add_window_view(|_, _| Host);
    let [with_internal, without_internal, on_shell_leading, button] = [
        "shell-with-internal",
        "shell-without-internal",
        "shell-on-shell-leading",
        "internal-button",
    ]
    .map(|id| visual.debug_bounds(id).unwrap());

    let (slot_inset, bar_h) = visual.update(|window, cx| {
        (
            scale::to_pixels(InputShell::SLOT_INSET, window),
            bar_height(window, cx),
        )
    });
    let expected_gap = f32::from(slot_inset + fixed::HAIRLINE);
    for (edge, gap) in [
        ("上", button.top() - with_internal.top()),
        ("下", with_internal.bottom() - button.bottom()),
        ("右", with_internal.right() - button.right()),
    ] {
        assert!(
            (f32::from(gap) - expected_gap).abs() <= 1.0,
            "内部按钮距{edge}边缘 ({gap:?}) 应等于边框 + SLOT_INSET ({expected_gap})"
        );
    }

    assert_eq!(with_internal.size.height, without_internal.size.height);
    assert_eq!(with_internal.size.height, on_shell_leading.size.height);
    let vertical_breathing = f32::from(bar_h - fixed::HAIRLINE - with_internal.size.height);
    assert!(
        vertical_breathing >= 6.0,
        "单行 InputShell 在 bar_height 内应保留至少 6px 总呼吸空间，当前 {vertical_breathing}px"
    );
}
