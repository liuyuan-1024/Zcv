use std::{cell::RefCell, rc::Rc};

use gpui::{Bounds, Canvas, Context, Pixels, Render, TestAppContext, canvas, px};

use super::*;

type BoundsSlot = Rc<RefCell<Option<Bounds<Pixels>>>>;

fn capture_bounds(slot: BoundsSlot) -> Canvas<()> {
    canvas(
        move |bounds, _, _| *slot.borrow_mut() = Some(bounds),
        |_, _, _, _| {},
    )
}

#[gpui::test]
fn top_bar_centers_search_with_a_bottom_border(cx: &mut TestAppContext) {
    struct TopBarLayout {
        title_bar: TitleBar,
        frame_bounds: BoundsSlot,
        search_bounds: BoundsSlot,
    }
    impl Render for TopBarLayout {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.title_bar
                .render(
                    "test-title-bar",
                    div().child(div().w(px(12.0)).h(px(40.0))).child(
                        capture_bounds(self.search_bounds.clone())
                            .w(px(120.0))
                            .h(px(20.0)),
                    ),
                    window,
                    cx,
                )
                .child(
                    capture_bounds(self.frame_bounds.clone())
                        .absolute()
                        .inset_0(),
                )
        }
    }

    let frame_bounds = Rc::new(RefCell::new(None));
    let search_bounds = Rc::new(RefCell::new(None));
    let (_, visual) = cx.add_window_view(|_, _| TopBarLayout {
        title_bar: TitleBar::default(),
        frame_bounds: frame_bounds.clone(),
        search_bounds: search_bounds.clone(),
    });
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        visual.simulate_scale_factor_change(scale);
        visual.run_until_parked();
        let scale_factor = visual.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.scale_factor()
        });
        let frame = frame_bounds.take().expect("顶栏应完成布局");
        let search = search_bounds.take().expect("搜索框应完成布局");
        let center_y = |b: Bounds<Pixels>| {
            let b = b.to_device_pixels(scale_factor);
            (b.top().0 + b.bottom().0) as f32 / 2.0
        };
        let offset = (center_y(frame) - center_y(search)).abs();
        assert!(
            offset <= 0.5,
            "缩放 {scale_factor} 下搜索框垂直偏移 {offset}px，顶栏 {frame:?}，搜索框 {search:?}"
        );
    }
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn top_bar_content_starts_after_native_window_controls(cx: &mut TestAppContext) {
    struct InsetLayout(TitleBar, BoundsSlot);
    impl Render for InsetLayout {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.render(
                "test-native-title-bar",
                div().child(capture_bounds(self.1.clone())),
                window,
                cx,
            )
        }
    }

    let content_bounds = Rc::new(RefCell::new(None));
    let (_, visual) = cx.add_window_view(|window, _| {
        window.set_rem_size(px(scale::DEFAULT_UI_SIZE));
        InsetLayout(TitleBar::default(), content_bounds.clone())
    });
    visual.run_until_parked();

    let expected_inset = |visual: &mut gpui::VisualTestContext| {
        visual.update(|window, cx| platform::leading_inset(window, bar_height(window, cx)))
    };
    let expected_default = expected_inset(visual);
    assert_eq!(content_bounds.borrow().unwrap().left(), expected_default);

    visual.update(|window, _| {
        window.set_rem_size(px(scale::DEFAULT_UI_SIZE * 2.0));
        window.refresh();
    });
    visual.run_until_parked();
    let expected_doubled = expected_inset(visual);
    assert_eq!(content_bounds.borrow().unwrap().left(), expected_doubled);
    assert!(
        expected_doubled > expected_default,
        "字号放大时同心留白应同步增大"
    );
}
