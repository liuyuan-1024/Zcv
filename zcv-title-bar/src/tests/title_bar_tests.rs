use std::{cell::RefCell, rc::Rc};

use gpui::{Bounds, Context, Pixels, TestAppContext, canvas, px};

use super::*;

struct TopBarLayout {
    title_bar: TitleBar,
    frame_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
    search_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
}

impl gpui::Render for TopBarLayout {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let frame_bounds = self.frame_bounds.clone();
        let search_bounds = self.search_bounds.clone();
        self.title_bar
            .render(
                "test-title-bar",
                div().child(div().w(px(12.0)).h(px(40.0))).child(
                    canvas(
                        move |bounds, _, _| *search_bounds.borrow_mut() = Some(bounds),
                        |_, _, _, _| {},
                    )
                    .w(px(120.0))
                    .h(px(20.0)),
                ),
                window,
                cx,
            )
            .child(
                canvas(
                    move |bounds, _, _| *frame_bounds.borrow_mut() = Some(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }
}

#[gpui::test]
fn top_bar_centers_search_with_a_bottom_border(cx: &mut TestAppContext) {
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
        // 边缘吸附到设备像素后，奇偶高度不同的两个矩形中心最多相差半个物理像素。
        let center_y = |bounds: Bounds<Pixels>| {
            let bounds = bounds.to_device_pixels(scale_factor);
            (bounds.top().0 + bounds.bottom().0) as f32 / 2.0
        };
        let offset = (center_y(frame) - center_y(search)).abs();
        assert!(
            offset <= 0.5,
            "缩放 {scale_factor} 下搜索框垂直偏移 {offset} 个物理像素，顶栏 {frame:?}，搜索框 {search:?}"
        );
    }
}

#[cfg(target_os = "macos")]
struct NativeControlsInsetLayout {
    title_bar: TitleBar,
    content_bounds: Rc<RefCell<Option<Bounds<Pixels>>>>,
}

#[cfg(target_os = "macos")]
impl gpui::Render for NativeControlsInsetLayout {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let content_bounds = self.content_bounds.clone();
        self.title_bar.render(
            "test-native-title-bar",
            div().child(canvas(
                move |bounds, _, _| *content_bounds.borrow_mut() = Some(bounds),
                |_, _, _, _| {},
            )),
            window,
            cx,
        )
    }
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn top_bar_content_starts_after_native_window_controls(cx: &mut TestAppContext) {
    let content_bounds = Rc::new(RefCell::new(None));
    let (_, cx) = cx.add_window_view(|window, _| {
        window.set_rem_size(px(scale::DEFAULT_UI_SIZE));
        NativeControlsInsetLayout {
            title_bar: TitleBar::default(),
            content_bounds: content_bounds.clone(),
        }
    });
    cx.run_until_parked();

    let expected_at_default = cx.update(|window, cx| {
        let bar_height = TitleBar::height(window, cx);
        platform::leading_inset(window, bar_height)
    });
    let content = content_bounds.borrow().expect("顶栏内容应完成布局");
    assert_eq!(content.left(), expected_at_default);

    cx.update(|window, _| {
        window.set_rem_size(px(scale::DEFAULT_UI_SIZE * 2.0));
        window.refresh();
    });
    cx.run_until_parked();

    let expected_doubled = cx.update(|window, cx| {
        let bar_height = TitleBar::height(window, cx);
        platform::leading_inset(window, bar_height)
    });
    let content = content_bounds
        .borrow()
        .expect("调整字号后顶栏内容应重新布局");
    assert_eq!(content.left(), expected_doubled);
    assert!(
        expected_doubled > expected_at_default,
        "字号放大时同心留白应同步增大"
    );
}
