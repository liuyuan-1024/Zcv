use gpui::{Context, Render, TestAppContext, Window, div, prelude::*};

use super::IconFrame;
use crate::{
    Button, SvgIcon, Tab, bar_height, content_inset, control_bar, control_inset, row_height,
    tree_vertical_inset,
};

struct IconFrameAlignmentHost;

impl Render for IconFrameAlignmentHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(
                control_bar(window, cx)
                    .debug_selector(|| "control-bar".into())
                    .child(
                        div()
                            .debug_selector(|| "compact-button".into())
                            .child(Button::icon("compact-btn", "icons/check.svg")),
                    ),
            )
            .child(
                control_bar(window, cx).child(
                    div()
                        .debug_selector(|| "compact-frame".into())
                        .child(IconFrame::new(SvgIcon::new("icons/check.svg"))),
                ),
            )
            .child(
                div()
                    .flex()
                    .pl(content_inset(window))
                    .debug_selector(|| "content-row".into())
                    .child(
                        div()
                            .debug_selector(|| "content-icon".into())
                            .child(SvgIcon::new("icons/check.svg")),
                    ),
            )
            .child(
                div().flex().child(
                    Tab::new("first-tab")
                        .start_slot(
                            div()
                                .debug_selector(|| "tab-start-icon".into())
                                .child(SvgIcon::new("icons/check.svg")),
                        )
                        .end_slot(Button::icon("tab-close", "icons/close.svg"))
                        .child("Cargo.toml"),
                ),
            )
    }
}

#[gpui::test]
fn icon_frame_and_control_bar_align_with_content_inset(cx: &mut TestAppContext) {
    let (_, visual) = cx.add_window_view(|_, _| IconFrameAlignmentHost);

    let compact_button = visual
        .debug_bounds("compact-button")
        .expect("紧凑图标按钮应参与布局");
    let compact_frame = visual
        .debug_bounds("compact-frame")
        .expect("紧凑展示图标框应参与布局");
    assert_eq!(compact_frame.size, compact_button.size);
    assert_eq!(compact_frame.center().x, compact_button.center().x);

    // 验证 ControlBar 内的紧凑控件中心、Tab 起始图标中心与 content_inset 下的裸图标中心落在同一垂线。
    let content_icon = visual
        .debug_bounds("content-icon")
        .expect("纯内容图标应参与布局");
    let tab_start_icon = visual
        .debug_bounds("tab-start-icon")
        .expect("首个 Tab 图标应参与布局");
    assert!(
        (f32::from(compact_button.center().x) - f32::from(content_icon.center().x)).abs() < 0.5,
        "ControlBar 内按钮图形中心 ({:?}) 应与 content_inset 纯内容图标中心 ({:?}) 对齐",
        compact_button.center().x,
        content_icon.center().x
    );
    assert!(
        (f32::from(tab_start_icon.center().x) - f32::from(compact_button.center().x)).abs() < 0.5,
        "首个 Tab 图标中心 ({:?}) 应与下方 ControlBar 按钮图形中心 ({:?}) 对齐",
        tab_start_icon.center().x,
        compact_button.center().x
    );

    let (content, control, tree_vertical, rem_size, bar_h, row_h) = visual.update(|window, cx| {
        (
            content_inset(window),
            control_inset(window, cx),
            tree_vertical_inset(window, cx),
            window.rem_size(),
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
    assert!(
        tree_vertical < control,
        "树列表垂直留白 ({tree_vertical:?}) 应小于控件边距 ({control:?})"
    );
    let tree_icon_top = tree_vertical + (row_h - rem_size) / 2.0;
    assert!(
        (f32::from(tree_icon_top) - f32::from(content)).abs() < 0.5,
        "树首行图标距顶 ({tree_icon_top:?}) 应与 content_inset ({content:?}) 达成 1:1 光学等宽"
    );
}
