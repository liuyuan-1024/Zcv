use gpui::{Context, Render, TestAppContext, Window, div, prelude::*};

use super::IconFrame;
use crate::{
    Button, ButtonSize, INNER_INSET, OUTER_INSET, SvgIcon, Tab, TabBar, bar_height, content_inset,
    control_inset, row_height,
};

struct IconFrameAlignmentHost;

impl Render for IconFrameAlignmentHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(bar_height(window, cx))
                    .px(OUTER_INSET)
                    .debug_selector(|| "control-bar".into())
                    .child(
                        div()
                            .debug_selector(|| "compact-button".into())
                            .child(Button::icon(
                                "compact-btn",
                                "icons/check.svg",
                                ButtonSize::Compact,
                            )),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(bar_height(window, cx))
                    .px(INNER_INSET)
                    .child(
                        div()
                            .debug_selector(|| "canvas-button".into())
                            .child(Button::icon(
                                "canvas-btn",
                                "icons/check.svg",
                                ButtonSize::Medium,
                            )),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(bar_height(window, cx))
                    .px(OUTER_INSET)
                    .child(
                        div()
                            .debug_selector(|| "compact-frame".into())
                            .child(IconFrame::new(SvgIcon::new("icons/check.svg"))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .pl(content_inset(window, cx))
                    .debug_selector(|| "content-row".into())
                    .child(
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

#[gpui::test]
fn icon_frame_and_control_bar_align_with_content_inset(cx: &mut TestAppContext) {
    let (_, visual) = cx.add_window_view(|_, _| IconFrameAlignmentHost);

    let compact_button = visual
        .debug_bounds("compact-button")
        .expect("底座栏紧凑图标按钮应参与布局");
    let canvas_button = visual
        .debug_bounds("canvas-button")
        .expect("画布栏常规图标按钮应参与布局");
    let compact_frame = visual
        .debug_bounds("compact-frame")
        .expect("紧凑展示图标框应参与布局");
    assert_eq!(compact_frame.size, compact_button.size);
    assert_eq!(compact_frame.center().x, compact_button.center().x);

    // 验证 L0 底座栏按钮、L1 画布栏按钮、Tab 起始图标与 content_inset 裸图标全部落在同一光学垂线。
    let content_icon = visual
        .debug_bounds("content-icon")
        .expect("纯内容图标应参与布局");
    let tab_start_icon = visual
        .debug_bounds("tab-start-icon")
        .expect("首个 Tab 图标应参与布局");
    assert!(
        (f32::from(compact_button.center().x) - f32::from(content_icon.center().x)).abs() < 0.5,
        "L0 底座栏按钮图形中心 ({:?}) 应与 content_inset 纯内容图标中心 ({:?}) 对齐",
        compact_button.center().x,
        content_icon.center().x
    );
    assert!(
        (f32::from(canvas_button.center().x) - f32::from(content_icon.center().x)).abs() < 0.5,
        "L1 画布栏按钮图形中心 ({:?}) 应与 content_inset 纯内容图标中心 ({:?}) 对齐",
        canvas_button.center().x,
        content_icon.center().x
    );
    assert!(
        (f32::from(tab_start_icon.center().x) - f32::from(compact_button.center().x)).abs() < 0.5,
        "首个 Tab 图标中心 ({:?}) 应与下方 ControlBar 按钮图形中心 ({:?}) 对齐",
        tab_start_icon.center().x,
        compact_button.center().x
    );

    let (content, control, bar_h, row_h) = visual.update(|window, cx| {
        (
            content_inset(window, cx),
            control_inset(window, cx),
            bar_height(window, cx),
            row_height(window, cx),
        )
    });
    assert!(
        bar_h > row_h,
        "栏高 ({bar_h:?}) 应大于密集列表行高 ({row_h:?})"
    );
    assert!(
        control < content,
        "控件边距 ({control:?}) 应小于纯内容视觉边距 ({content:?})"
    );
}
