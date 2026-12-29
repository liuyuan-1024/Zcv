use gpui::{Context, Render, TestAppContext, Window, div, prelude::*};

use super::IconFrame;
use crate::{
    Button, ButtonSize, INNER_INSET, OUTER_INSET, SvgIcon, Tab, TabBar, bar_height, content_inset,
    control_inset, row_height,
};

#[gpui::test]
fn icon_frame_and_control_bar_align_with_content_inset(cx: &mut TestAppContext) {
    struct AlignmentHost;
    impl Render for AlignmentHost {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let bar_h = bar_height(window, cx);
            let bar_row = |inset, selector: &'static str, child: gpui::AnyElement| {
                div()
                    .w_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(bar_h)
                    .px(inset)
                    .child(div().debug_selector(move || selector.into()).child(child))
            };
            div()
                .flex()
                .flex_col()
                .child(bar_row(
                    OUTER_INSET,
                    "compact-button",
                    Button::icon("compact-btn", "icons/check.svg", ButtonSize::Compact)
                        .into_any_element(),
                ))
                .child(bar_row(
                    INNER_INSET,
                    "canvas-button",
                    Button::icon("canvas-btn", "icons/check.svg", ButtonSize::Medium)
                        .into_any_element(),
                ))
                .child(bar_row(
                    OUTER_INSET,
                    "compact-frame",
                    IconFrame::new(SvgIcon::new("icons/check.svg")).into_any_element(),
                ))
                .child(
                    div().flex().pl(content_inset(window, cx)).child(
                        div()
                            .debug_selector(|| "content-icon".into())
                            .child(SvgIcon::new("icons/check.svg")),
                    ),
                )
                .child(
                    TabBar::new().render(
                        cx,
                        window,
                        [Tab::new("first-tab")
                            .start_slot(
                                div()
                                    .debug_selector(|| "tab-start-icon".into())
                                    .child(SvgIcon::new("icons/check.svg")),
                            )
                            .end_slot(Button::icon(
                                "tab-close",
                                "icons/close.svg",
                                ButtonSize::Compact,
                            ))
                            .child("Cargo.toml")
                            .into_any_element()],
                    ),
                )
        }
    }

    let (_, visual) = cx.add_window_view(|_, _| AlignmentHost);
    let [
        compact_btn,
        canvas_btn,
        compact_frame,
        content_icon,
        tab_icon,
    ] = [
        "compact-button",
        "canvas-button",
        "compact-frame",
        "content-icon",
        "tab-start-icon",
    ]
    .map(|id| visual.debug_bounds(id).unwrap());

    assert_eq!(compact_frame.size, compact_btn.size);
    assert_eq!(compact_frame.center().x, compact_btn.center().x);
    // L0 底座栏按钮、L1 画布栏按钮、Tab 起始图标与 content_inset 裸图标落在同一光学垂线。
    for (name, a, b) in [
        ("L0 按钮", compact_btn.center().x, content_icon.center().x),
        ("L1 按钮", canvas_btn.center().x, content_icon.center().x),
        ("Tab 起始图标", tab_icon.center().x, compact_btn.center().x),
    ] {
        assert!(
            (f32::from(a) - f32::from(b)).abs() < 0.5,
            "{name} 中心 ({a:?}) 应与基准 ({b:?}) 对齐"
        );
    }

    let (content, control, bar_h, row_h) = visual.update(|window, cx| {
        (
            content_inset(window, cx),
            control_inset(window, cx),
            bar_height(window, cx),
            row_height(window, cx),
        )
    });
    assert!(bar_h > row_h && control < content);
}
