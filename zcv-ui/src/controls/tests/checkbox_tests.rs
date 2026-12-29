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

#[gpui::test]
fn checkbox_decouples_visual_box_from_compact_hit_target(cx: &mut TestAppContext) {
    struct CheckboxHost {
        ui_size: Pixels,
        hit_size: Pixels,
        row_height: Pixels,
        checkbox_clicks: Rc<Cell<usize>>,
        row_clicks: Rc<Cell<usize>>,
    }
    impl Render for CheckboxHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (checkbox_clicks, row_clicks) =
                (self.checkbox_clicks.clone(), self.row_clicks.clone());
            div()
                .id("checkbox-host-row")
                .w(px(200.0))
                .h(self.row_height)
                .flex()
                .items_center()
                .justify_between()
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    row_clicks.set(row_clicks.get() + 1)
                })
                .child(div().debug_selector(|| "row-label".into()).child("文件.rs"))
                .child(
                    div().debug_selector(|| "checkbox-hit-slot".into()).child(
                        Checkbox::new("test-checkbox", true)
                            .on_click(move |_, _| checkbox_clicks.set(checkbox_clicks.get() + 1)),
                    ),
                )
        }
    }

    let (checkbox_clicks, row_clicks) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (host, cx) = cx.add_window_view(|window, cx| CheckboxHost {
        ui_size: window.rem_size(),
        hit_size: ButtonSize::Compact.square_size(window, cx),
        row_height: row_height(window, cx),
        checkbox_clicks: checkbox_clicks.clone(),
        row_clicks: row_clicks.clone(),
    });
    let (ui_size, hit_size, row_h) =
        cx.read_entity(&host, |h, _| (h.ui_size, h.hit_size, h.row_height));
    let [hit, visual_box, label] =
        ["checkbox-hit-slot", "checkbox-box", "row-label"].map(|id| cx.debug_bounds(id).unwrap());

    assert!(hit_size > ui_size && hit_size <= row_h);
    for (actual, expected, what) in [
        (hit.size.width, hit_size, "热区宽度"),
        (hit.size.height, hit_size, "热区高度"),
        (visual_box.size.width, ui_size, "视觉方框宽度"),
        (visual_box.size.height, ui_size, "视觉方框高度"),
        (visual_box.center().x, hit.center().x, "水平居中"),
        (visual_box.center().y, hit.center().y, "垂直居中"),
    ] {
        assert_close(actual, expected, what);
    }

    // 视觉方框外、热区内的边缘带仍命中复选框且不穿透父行。
    let edge = point((hit.left() + visual_box.left()) / 2.0, hit.center().y);
    assert!(edge.x < visual_box.left() && edge.x > hit.left());
    cx.simulate_click(edge, Modifiers::default());
    assert_eq!((checkbox_clicks.get(), row_clicks.get()), (1, 0));

    cx.simulate_click(label.center(), Modifiers::default());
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
            let (hovered, checked) = (self.hovered.clone(), self.checked.clone());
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

    let (hovered, scroll, checked) = (
        Rc::new(Cell::new(false)),
        ScrollHandle::new(),
        Rc::new(Cell::new(false)),
    );
    let (_, cx) = cx.add_window_view(|_, _| CheckboxList {
        hovered: hovered.clone(),
        scroll: scroll.clone(),
        checked: checked.clone(),
    });
    let row = cx.debug_bounds("file-row").unwrap();
    let checkbox = cx.debug_bounds("checkbox-box").unwrap();

    cx.simulate_mouse_move(row.center(), None, Modifiers::default());
    assert!(hovered.get());
    cx.simulate_mouse_move(checkbox.center(), None, Modifiers::default());
    assert!(hovered.get(), "移到复选框时应保留整行悬停");
    cx.simulate_click(checkbox.center(), Modifiers::default());
    assert!(checked.get());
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
    assert!(!hovered.get());
}
