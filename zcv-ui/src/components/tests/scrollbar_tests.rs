use super::*;

use gpui::{AppContext, Context, InteractiveElement, Modifiers, Render, TestAppContext};

#[derive(Clone, Default)]
struct TestScrollHandle {
    requested_offset: Rc<Cell<Point<Pixels>>>,
    drag_started: Rc<Cell<bool>>,
}

impl ScrollableHandle for TestScrollHandle {
    fn max_offset(&self, _cx: &App) -> Point<Pixels> {
        point(px(1000.), px(1000.))
    }

    fn set_offset(&self, point: Point<Pixels>, _cx: &mut App) {
        self.requested_offset.set(point);
    }

    fn offset(&self, _cx: &App) -> Point<Pixels> {
        // 模拟异步容器：拖拽事件之间，已呈现的偏移还没有更新。
        point(Pixels::ZERO, px(-8.))
    }

    fn drag_started(&self) {
        self.drag_started.set(true);
    }
}

struct ScrollbarTestView {
    covered: bool,
    scrollbar: Scrollbar<TestScrollHandle>,
    render_count: Rc<Cell<usize>>,
}

impl Render for ScrollbarTestView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.render_count.set(self.render_count.get() + 1);
        div()
            .size_full()
            .relative()
            .child(div().absolute().inset_0().child(self.scrollbar.clone()))
            .children(self.covered.then(|| div().absolute().inset_0().occlude()))
    }
}

#[gpui::test]
fn dragging_the_scrollbar_thumb_updates_its_handle(cx: &mut TestAppContext) {
    let handle = TestScrollHandle::default();
    let render_count = Rc::new(Cell::new(0));
    let handle_for_view = handle.clone();
    let (_, cx) = cx.add_window_view(move |_window, cx| ScrollbarTestView {
        covered: false,
        scrollbar: Scrollbar::vertical(handle_for_view, cx.entity_id()),
        render_count,
    });
    cx.refresh().expect("测试窗口应完成首次绘制");

    let (right, top) = cx.update(|window, _| (window.bounds().right(), window.bounds().top()));
    let thumb = point(right - px(4.), top + px(10.));
    cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    assert!(handle.drag_started.get(), "按下滑块应开始拖拽");
    cx.refresh().expect("按下滑块后应刷新");
    cx.simulate_mouse_move(
        point(thumb.x, thumb.y + px(120.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let first_offset = handle.requested_offset.get();
    cx.simulate_mouse_move(
        point(thumb.x, thumb.y + px(240.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );

    assert!(
        handle.requested_offset.get().y < first_offset.y,
        "异步偏移尚未刷新时，连续拖动仍应累积"
    );
}

#[gpui::test]
fn horizontal_drag_preserves_vertical_offset(cx: &mut TestAppContext) {
    let handle = TestScrollHandle::default();
    let handle_for_view = handle.clone();
    let (_, cx) = cx.add_window_view(move |_, cx| ScrollbarTestView {
        covered: false,
        scrollbar: Scrollbar::horizontal(handle_for_view, cx.entity_id()),
        render_count: Rc::default(),
    });
    cx.refresh().expect("测试窗口应完成首次绘制");
    let thumb = cx.update(|window, _| {
        point(
            window.bounds().left() + px(10.),
            window.bounds().bottom() - px(4.),
        )
    });
    cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    cx.refresh().expect("按下滑块后应刷新");
    cx.simulate_mouse_move(
        thumb + point(px(120.), px(-20.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let offset = handle.requested_offset.get();
    assert!(offset.x < Pixels::ZERO);
    assert_eq!(offset.y, cx.update(|_, cx| handle.offset(cx).y));
}

#[gpui::test]
fn hovering_scrollbar_thumb_transitions_state_and_refreshes_immediately(cx: &mut TestAppContext) {
    let handle = TestScrollHandle::default();
    let render_count = Rc::new(Cell::new(0));
    let render_count_for_view = Rc::clone(&render_count);
    let (view, cx) = cx.add_window_view(move |_window, cx| ScrollbarTestView {
        covered: false,
        scrollbar: Scrollbar::vertical(handle, cx.entity_id()),
        render_count: render_count_for_view,
    });
    let interaction = cx.read_entity(&view, |view, _| Rc::clone(&view.scrollbar.interaction));
    cx.refresh().expect("测试窗口应完成首次绘制");
    assert_eq!(interaction.state(), ThumbState::Idle);

    let (right, top) = cx.update(|window, _| (window.bounds().right(), window.bounds().top()));
    let inside_thumb = point(right - px(4.), top + px(10.));
    let outside_thumb = point(right - px(100.), top + px(10.));

    let before_enter = render_count.get();
    cx.simulate_mouse_move(inside_thumb, None, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(
        interaction.state(),
        ThumbState::Hovered,
        "移入滑块热区应立即切到 Hovered"
    );
    assert!(
        render_count.get() > before_enter,
        "进入悬停态应立即触发重绘，不依赖外部事件"
    );

    let after_enter = render_count.get();
    cx.simulate_mouse_move(
        point(inside_thumb.x, inside_thumb.y + px(4.)),
        None,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert_eq!(interaction.state(), ThumbState::Hovered);
    assert_eq!(
        render_count.get(),
        after_enter,
        "悬停态未变化时不应触发多余重绘"
    );

    cx.simulate_mouse_move(outside_thumb, None, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(
        interaction.state(),
        ThumbState::Idle,
        "移出滑块热区应立即回到 Idle"
    );
    assert!(render_count.get() > after_enter, "退出悬停态应立即触发重绘");
}

#[gpui::test]
fn covered_scrollbar_cannot_start_dragging(cx: &mut TestAppContext) {
    let handle = TestScrollHandle::default();
    let handle_for_view = handle.clone();
    let (_, cx) = cx.add_window_view(move |_, cx| ScrollbarTestView {
        covered: true,
        scrollbar: Scrollbar::vertical(handle_for_view, cx.entity_id()),
        render_count: Rc::new(Cell::new(0)),
    });
    let thumb = cx.update(|window, _| point(window.bounds().right() - px(4.), px(10.)));
    cx.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    assert!(!handle.drag_started.get(), "浮层下的滚动条不应响应按下");
}
