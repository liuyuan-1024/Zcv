use gpui::{
    Context, Pixels, Render, ScrollDelta, ScrollEvent, ScrollHandle, TestAppContext, point, px,
};
use std::{cell::Cell, rc::Rc};

use super::*;
use zcv_theme::scale;

fn expected_height(ui_line: Pixels, size: ButtonSize, window: &Window) -> Pixels {
    ui_line + scale::to_pixels(size.padding(), window) * 2.0
}

/// 结构尺寸是 rem 派生的分数值，布局会取整到像素；断言留半像素容差。
fn assert_close(actual: Pixels, expected: Pixels, what: &str) {
    assert!(
        (f32::from(actual) - f32::from(expected)).abs() < 0.5,
        "{what} 应在布局取整容差内：实际 {actual:?}，期望 {expected:?}"
    );
}

struct ButtonHeightHost {
    default_height: Pixels,
}

impl Render for ButtonHeightHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "icon-button".into())
                    .child(Button::icon("icon", "icons/close.svg", ButtonSize::Compact)),
            )
            .child(
                div().debug_selector(|| "text-button".into()).child(
                    Button::text("text", "关闭", ButtonSize::Compact).style(ButtonStyle::Solid),
                ),
            )
            .child(
                div()
                    .debug_selector(|| "icon-text-button".into())
                    .child(Button::icon_text(
                        "icon-text",
                        "icons/close.svg",
                        "关闭",
                        ButtonSize::Compact,
                    )),
            )
    }
}

#[gpui::test]
fn content_and_visual_style_share_the_default_height(cx: &mut TestAppContext) {
    let (host, cx) = cx.add_window_view(|window, cx| ButtonHeightHost {
        default_height: expected_height(
            typography::ui_line_at(window.rem_size(), cx),
            ButtonSize::Compact,
            window,
        ),
    });
    let icon = cx.debug_bounds("icon-button").expect("图标按钮应参与布局");
    let text = cx.debug_bounds("text-button").expect("文字按钮应参与布局");
    let icon_text = cx
        .debug_bounds("icon-text-button")
        .expect("图文按钮应参与布局");
    let default_height = cx.read_entity(&host, |host, _| host.default_height);

    assert_eq!(icon.size.height, text.size.height);
    assert_eq!(text.size.height, icon_text.size.height);
    assert_close(icon.size.height, default_height, "按钮高度");
}

struct LooseButtonHost {
    compact_height: Pixels,
    loose_height: Pixels,
}

impl Render for LooseButtonHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "loose-icon".into())
                    .child(Button::icon(
                        "loose-icon-btn",
                        "icons/close.svg",
                        ButtonSize::Loose,
                    )),
            )
            .child(div().debug_selector(|| "loose-text".into()).child(
                Button::text("loose-text-btn", "确定", ButtonSize::Loose).style(ButtonStyle::Solid),
            ))
    }
}

#[gpui::test]
fn loose_size_scales_height_and_padding(cx: &mut TestAppContext) {
    let mut rem_size = Pixels::ZERO;
    let (host, cx) = cx.add_window_view(|window, cx| {
        rem_size = window.rem_size();
        LooseButtonHost {
            compact_height: expected_height(
                typography::ui_line_at(window.rem_size(), cx),
                ButtonSize::Compact,
                window,
            ),
            loose_height: expected_height(
                typography::ui_line_at(window.rem_size(), cx),
                ButtonSize::Loose,
                window,
            ),
        }
    });
    let icon = cx
        .debug_bounds("loose-icon")
        .expect("宽松图标按钮应参与布局");
    let text = cx
        .debug_bounds("loose-text")
        .expect("宽松文字按钮应参与布局");

    // 宽松高度 = 字号 + scale::S6×2，与紧凑档位差 2×(scale::S6−scale::S2)。
    let (compact_height, expected) =
        cx.read_entity(&host, |host, _| (host.compact_height, host.loose_height));
    assert_close(icon.size.height, expected, "宽松图标按钮高度");
    assert_close(text.size.height, expected, "宽松文字按钮高度");
    assert_close(
        icon.size.height,
        compact_height + scale::to_pixels_at(scale::S6, rem_size) * 2.0
            - scale::to_pixels_at(scale::S2, rem_size) * 2.0,
        "宽松与紧凑档位的差值",
    );
}

struct ScrollButtonHost {
    hovered: Rc<Cell<bool>>,
    scroll: ScrollHandle,
    button_clicks: Rc<Cell<usize>>,
    row_clicks: Rc<Cell<usize>>,
}

impl Render for ScrollButtonHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let hovered = self.hovered.clone();
        let button_clicks = self.button_clicks.clone();
        let row_clicks = self.row_clicks.clone();
        div()
            .id("scroll-button-host")
            .w(px(200.0))
            .h(px(100.0))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .id("button-row")
                    .on_hover(move |inside, _, _| hovered.set(*inside))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {
                        panic!("按钮按下不应触发行操作")
                    })
                    .child(div().debug_selector(|| "disabled-button".into()).child(
                        Button::text("disabled", "不可用", ButtonSize::Compact).disabled(true),
                    ))
                    .on_click(move |_, _, _| row_clicks.set(row_clicks.get() + 1))
                    .child(
                        div().debug_selector(|| "scrollable-button".into()).child(
                            Button::text("scrollable-button", "移除", ButtonSize::Compact)
                                .on_click(move |_, _, _| {
                                    button_clicks.set(button_clicks.get() + 1)
                                }),
                        ),
                    ),
            )
            .child(div().h(px(1000.0)).child("列表内容"))
    }
}

#[gpui::test]
fn button_keeps_click_isolation_but_allows_parent_scrolling(cx: &mut TestAppContext) {
    let button_clicks = Rc::new(Cell::new(0));
    let row_clicks = Rc::new(Cell::new(0));
    let scroll = ScrollHandle::new();
    let hovered = Rc::new(Cell::new(false));
    let (_, cx) = cx.add_window_view(|_, _| ScrollButtonHost {
        hovered: hovered.clone(),
        scroll: scroll.clone(),
        button_clicks: button_clicks.clone(),
        row_clicks: row_clicks.clone(),
    });
    let button = cx
        .debug_bounds("scrollable-button")
        .expect("按钮应参与布局");
    cx.simulate_mouse_move(button.center(), None, gpui::Modifiers::default());
    assert!(hovered.get(), "按钮热区应保留父行悬停");
    let disabled = cx.debug_bounds("disabled-button").unwrap();
    cx.simulate_mouse_move(disabled.center(), None, gpui::Modifiers::default());
    assert!(hovered.get(), "禁用按钮也应保留父行悬停");
    cx.simulate_click(disabled.center(), gpui::Modifiers::default());
    assert_eq!(row_clicks.get(), 0, "禁用按钮不能触发行点击");
    cx.simulate_click(button.center(), gpui::Modifiers::default());
    assert_eq!(button_clicks.get(), 1);
    assert_eq!(row_clicks.get(), 0, "行内按钮不能触发所在行的点击");
    cx.simulate_event(ScrollEvent {
        position: button.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-20.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(
        scroll.offset().y < Pixels::ZERO,
        "按钮不能遮蔽父容器的滚轮事件"
    );
    let moved = cx
        .debug_bounds("scrollable-button")
        .expect("滚动后仍应测量按钮");
    assert!(moved.top() < button.top(), "滚动后按钮实际位置应上移");
    assert_eq!(button_clicks.get(), 1, "滚动不能触发按钮点击");
}
