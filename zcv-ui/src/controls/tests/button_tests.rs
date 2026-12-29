use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, Modifiers, MouseButton, Pixels, Render, ScrollDelta, ScrollEvent, ScrollHandle,
    TestAppContext, point, px,
};
use zcv_theme::scale;

use super::*;

fn expected_height(ui_line: Pixels, size: ButtonSize, window: &Window) -> Pixels {
    ui_line + scale::to_pixels(size.padding(), window) * 2.0
}

fn assert_close(actual: Pixels, expected: Pixels, what: &str) {
    assert!(
        (f32::from(actual) - f32::from(expected)).abs() < 0.5,
        "{what} 应在布局取整容差内：实际 {actual:?}，期望 {expected:?}"
    );
}

#[gpui::test]
fn button_sizes_and_styles_match_expected_heights(cx: &mut TestAppContext) {
    struct HeightHost {
        compact: Pixels,
        loose: Pixels,
    }
    impl Render for HeightHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let wrap = |sel: &'static str, btn: Button| {
                div().debug_selector(move || sel.into()).child(btn)
            };
            div()
                .flex()
                .flex_col()
                .child(wrap(
                    "icon-button",
                    Button::icon("icon", "icons/close.svg", ButtonSize::Compact),
                ))
                .child(wrap(
                    "text-button",
                    Button::text("text", "关闭", ButtonSize::Compact).style(ButtonStyle::Solid),
                ))
                .child(wrap(
                    "icon-text-button",
                    Button::icon_text("icon-text", "icons/close.svg", "关闭", ButtonSize::Compact),
                ))
                .child(wrap(
                    "loose-icon",
                    Button::icon("loose-icon-btn", "icons/close.svg", ButtonSize::Loose),
                ))
                .child(wrap(
                    "loose-text",
                    Button::text("loose-text-btn", "确定", ButtonSize::Loose)
                        .style(ButtonStyle::Solid),
                ))
        }
    }

    let mut rem_size = Pixels::ZERO;
    let (host, cx) = cx.add_window_view(|window, cx| {
        rem_size = window.rem_size();
        let line = typography::ui_line_at(rem_size, cx);
        HeightHost {
            compact: expected_height(line, ButtonSize::Compact, window),
            loose: expected_height(line, ButtonSize::Loose, window),
        }
    });
    let (compact, loose) = cx.read_entity(&host, |h, _| (h.compact, h.loose));
    let [icon, text, icon_text, loose_icon, loose_text] = [
        "icon-button",
        "text-button",
        "icon-text-button",
        "loose-icon",
        "loose-text",
    ]
    .map(|id| cx.debug_bounds(id).unwrap().size.height);

    assert_eq!(icon, text);
    assert_eq!(text, icon_text);
    assert_close(icon, compact, "紧凑按钮高度");
    assert_close(loose_icon, loose, "宽松图标按钮高度");
    assert_close(loose_text, loose, "宽松文字按钮高度");
    assert_close(
        loose_icon,
        compact + scale::to_pixels_at(scale::S6, rem_size) * 2.0
            - scale::to_pixels_at(scale::S2, rem_size) * 2.0,
        "宽松与紧凑档位的差值",
    );
}

#[gpui::test]
fn button_keeps_click_isolation_but_allows_parent_scrolling(cx: &mut TestAppContext) {
    struct ScrollButtonHost {
        hovered: Rc<Cell<bool>>,
        scroll: ScrollHandle,
        button_clicks: Rc<Cell<usize>>,
        row_clicks: Rc<Cell<usize>>,
    }
    impl Render for ScrollButtonHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (hovered, button_clicks, row_clicks) = (
                self.hovered.clone(),
                self.button_clicks.clone(),
                self.row_clicks.clone(),
            );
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
                        .on_mouse_down(MouseButton::Left, |_, _, _| {
                            panic!("按钮按下不应触发行操作")
                        })
                        .on_click(move |_, _, _| row_clicks.set(row_clicks.get() + 1))
                        .child(div().debug_selector(|| "disabled-button".into()).child(
                            Button::text("disabled", "不可用", ButtonSize::Compact).disabled(true),
                        ))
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
    let button = cx.debug_bounds("scrollable-button").unwrap();
    let disabled = cx.debug_bounds("disabled-button").unwrap();

    cx.simulate_mouse_move(button.center(), None, Modifiers::default());
    assert!(hovered.get(), "按钮热区应保留父行悬停");
    cx.simulate_mouse_move(disabled.center(), None, Modifiers::default());
    assert!(hovered.get(), "禁用按钮也应保留父行悬停");
    cx.simulate_click(disabled.center(), Modifiers::default());
    assert_eq!(row_clicks.get(), 0, "禁用按钮不能触发行点击");
    cx.simulate_click(button.center(), Modifiers::default());
    assert_eq!((button_clicks.get(), row_clicks.get()), (1, 0));

    cx.simulate_event(ScrollEvent {
        position: button.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-20.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(
        scroll.offset().y < Pixels::ZERO,
        "按钮不能遮蔽父容器滚轮事件"
    );
    assert!(cx.debug_bounds("scrollable-button").unwrap().top() < button.top());
    assert_eq!(button_clicks.get(), 1, "滚动不能触发按钮点击");
}
