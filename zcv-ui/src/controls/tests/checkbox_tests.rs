use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, Modifiers, MouseButton, Pixels, Render, ScrollDelta, ScrollEvent, ScrollHandle,
    TestAppContext, Window, div, point, prelude::*, px,
};

use super::Checkbox;
use crate::{ButtonSize, TreeRowFrame, row_height};

fn assert_close(actual: Pixels, expected: Pixels, what: &str) {
    assert!(
        (f32::from(actual) - f32::from(expected)).abs() < 0.5,
        "{what} 应在布局取整容差内：实际 {actual:?}，期望 {expected:?}"
    );
}

struct CheckboxHost {
    ui_size: Pixels,
    hit_size: Pixels,
    row_height: Pixels,
    checkbox_clicks: Rc<Cell<usize>>,
    row_clicks: Rc<Cell<usize>>,
}

impl Render for CheckboxHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let checkbox_clicks = self.checkbox_clicks.clone();
        let row_clicks = self.row_clicks.clone();
        div()
            .id("checkbox-host-row")
            .debug_selector(|| "checkbox-host-row".into())
            .w(px(200.0))
            .h(self.row_height)
            .flex()
            .items_center()
            .justify_between()
            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                row_clicks.set(row_clicks.get() + 1);
            })
            .child(div().debug_selector(|| "row-label".into()).child("文件.rs"))
            .child(div().debug_selector(|| "checkbox-hit-slot".into()).child(
                Checkbox::new("test-checkbox", true).on_click(move |_, _| {
                    checkbox_clicks.set(checkbox_clicks.get() + 1);
                }),
            ))
    }
}

#[gpui::test]
fn checkbox_decouples_visual_box_from_compact_hit_target(cx: &mut TestAppContext) {
    let checkbox_clicks = Rc::new(Cell::new(0));
    let row_clicks = Rc::new(Cell::new(0));
    let (host, cx) = cx.add_window_view(|window, cx| CheckboxHost {
        ui_size: window.rem_size(),
        hit_size: ButtonSize::Compact.square_size(window, cx),
        row_height: row_height(window, cx),
        checkbox_clicks: checkbox_clicks.clone(),
        row_clicks: row_clicks.clone(),
    });

    let (ui_size, hit_size, row_height) = cx.read_entity(&host, |host, _| {
        (host.ui_size, host.hit_size, host.row_height)
    });
    let hit_bounds = cx
        .debug_bounds("checkbox-hit-slot")
        .expect("复选框热区应参与布局");
    let box_bounds = cx
        .debug_bounds("checkbox-box")
        .expect("复选框视觉方框应参与布局");
    let label_bounds = cx.debug_bounds("row-label").expect("行标签应参与布局");

    assert!(hit_size > ui_size, "紧凑热区应大于视觉图标尺寸");
    assert!(hit_size <= row_height, "紧凑热区不应撑破树行高度");
    assert_close(hit_bounds.size.width, hit_size, "复选框热区宽度");
    assert_close(hit_bounds.size.height, hit_size, "复选框热区高度");
    assert_close(box_bounds.size.width, ui_size, "复选框视觉方框宽度");
    assert_close(box_bounds.size.height, ui_size, "复选框视觉方框高度");
    assert_close(
        box_bounds.center().x,
        hit_bounds.center().x,
        "视觉方框应水平居中于热区",
    );
    assert_close(
        box_bounds.center().y,
        hit_bounds.center().y,
        "视觉方框应垂直居中于热区",
    );

    // 点击在视觉方框之外、但在热区以内的边缘区域，仍应命中复选框且不穿透父行。
    let edge_in_hit_target = point(
        (hit_bounds.left() + box_bounds.left()) / 2.0,
        hit_bounds.center().y,
    );
    assert!(
        edge_in_hit_target.x < box_bounds.left() && edge_in_hit_target.x > hit_bounds.left(),
        "测试点应落在视觉方框外、热区内的边缘带"
    );
    cx.simulate_click(edge_in_hit_target, Modifiers::default());
    assert_eq!(checkbox_clicks.get(), 1, "热区边缘点击应触发复选框");
    assert_eq!(row_clicks.get(), 0, "热区边缘点击不得穿透触发父行");

    // 点击父行其他位置应正常触发父行。
    cx.simulate_click(label_bounds.center(), Modifiers::default());
    assert_eq!(row_clicks.get(), 1);
}

#[gpui::test]
fn checkbox_keeps_row_hover_and_list_scrolling(cx: &mut TestAppContext) {
    struct CheckboxList {
        hovered: Rc<Cell<bool>>,
        scroll: ScrollHandle,
        checked: Rc<Cell<bool>>,
    }

    impl Render for CheckboxList {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let hovered = self.hovered.clone();
            let checked = self.checked.clone();
            div()
                .id("changes")
                .w(px(240.))
                .h(px(100.))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    TreeRowFrame::default()
                        .content("文件.rs")
                        .trailing(
                            Checkbox::new("stage", checked.get())
                                .on_click(move |_, _| checked.set(true)),
                        )
                        .interactive("file", window, cx)
                        .debug_selector(|| "file-row".into())
                        .on_hover(move |inside, _, _| hovered.set(*inside))
                        .on_click(|_, _, _| panic!("点击复选框不应触发行点击")),
                )
                .child(div().h(px(400.)))
        }
    }

    let hovered = Rc::new(Cell::new(false));
    let scroll = ScrollHandle::new();
    let checked = Rc::new(Cell::new(false));
    let (_, cx) = cx.add_window_view(|_, _| CheckboxList {
        hovered: hovered.clone(),
        scroll: scroll.clone(),
        checked: checked.clone(),
    });
    let row = cx.debug_bounds("file-row").unwrap();
    let checkbox = cx.debug_bounds("checkbox-box").unwrap();
    cx.simulate_mouse_move(row.center(), None, Modifiers::default());
    assert!(hovered.get(), "进入文件行应触发行悬停");
    cx.simulate_mouse_move(checkbox.center(), None, Modifiers::default());
    assert!(hovered.get(), "移到复选框时应保留整行悬停");
    cx.simulate_click(checkbox.center(), Modifiers::default());
    assert!(checked.get(), "点击复选框应触发自身操作");
    cx.simulate_event(ScrollEvent {
        position: checkbox.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-50.))),
        ..Default::default()
    });
    assert!(scroll.offset().y < px(0.), "在复选框上滚动应移动列表");
    cx.simulate_mouse_move(
        row.bottom_right() + point(px(1.), px(1.)),
        None,
        Modifiers::default(),
    );
    assert!(!hovered.get(), "离开文件行应取消悬停");
}
