use gpui::{
    AppContext, Context, Entity, InteractiveElement, Modifiers, Render, TestAppContext,
    VisualTestContext,
};

use super::*;

#[derive(Clone, Default)]
struct TestScrollHandle {
    requested_offset: Rc<Cell<Point<Pixels>>>,
    drag_started: Rc<Cell<bool>>,
}

impl ScrollableHandle for TestScrollHandle {
    fn max_offset(&self, _: &App) -> Point<Pixels> {
        point(px(1000.), px(1000.))
    }
    fn set_offset(&self, point: Point<Pixels>, _: &mut App) {
        self.requested_offset.set(point);
    }
    fn offset(&self, _: &App) -> Point<Pixels> {
        // 模拟异步容器：拖拽事件之间，已呈现的偏移尚未更新。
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
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.render_count.set(self.render_count.get() + 1);
        div()
            .size_full()
            .relative()
            .child(div().absolute().inset_0().child(self.scrollbar.clone()))
            .children(self.covered.then(|| div().absolute().inset_0().occlude()))
    }
}

fn open_scrollbar(
    cx: &mut TestAppContext,
    vertical: bool,
    covered: bool,
) -> (
    Entity<ScrollbarTestView>,
    TestScrollHandle,
    Rc<Cell<usize>>,
    &mut VisualTestContext,
) {
    let handle = TestScrollHandle::default();
    let render_count = Rc::new(Cell::new(0));
    let (h, r) = (handle.clone(), Rc::clone(&render_count));
    let (view, visual) = cx.add_window_view(move |_, cx| ScrollbarTestView {
        covered,
        scrollbar: if vertical {
            Scrollbar::vertical(h, cx.entity_id())
        } else {
            Scrollbar::horizontal(h, cx.entity_id())
        },
        render_count: r,
    });
    visual.refresh().expect("测试窗口应完成首次绘制");
    (view, handle, render_count, visual)
}

#[gpui::test]
fn scrollbar_dragging_axes_and_occlusion(cx: &mut TestAppContext) {
    // 1. 纵向拖拽在异步偏移未刷新时仍连续累积。
    let (_, handle, _, visual) = open_scrollbar(cx, true, false);
    let thumb =
        visual.update(|w, _| point(w.bounds().right() - px(4.), w.bounds().top() + px(10.)));
    visual.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    assert!(handle.drag_started.get(), "按下滑块应开始拖拽");
    visual.refresh().unwrap();
    visual.simulate_mouse_move(
        point(thumb.x, thumb.y + px(120.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let first = handle.requested_offset.get();
    visual.simulate_mouse_move(
        point(thumb.x, thumb.y + px(240.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    assert!(handle.requested_offset.get().y < first.y, "连续拖动应累积");

    // 2. 横向拖拽保留纵向偏移。
    let (_, handle, _, visual) = open_scrollbar(cx, false, false);
    let thumb =
        visual.update(|w, _| point(w.bounds().left() + px(10.), w.bounds().bottom() - px(4.)));
    visual.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    visual.refresh().unwrap();
    visual.simulate_mouse_move(
        thumb + point(px(120.), px(-20.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let offset = handle.requested_offset.get();
    assert!(offset.x < Pixels::ZERO);
    assert_eq!(offset.y, visual.update(|_, cx| handle.offset(cx).y));

    // 3. 被浮层遮挡的滚动条不响应按下。
    let (_, handle, _, visual) = open_scrollbar(cx, true, true);
    let thumb = visual.update(|w, _| point(w.bounds().right() - px(4.), px(10.)));
    visual.simulate_mouse_down(thumb, MouseButton::Left, Modifiers::default());
    assert!(!handle.drag_started.get(), "浮层下的滚动条不应响应按下");
}

#[gpui::test]
fn hovering_scrollbar_thumb_transitions_state_and_refreshes_immediately(cx: &mut TestAppContext) {
    let (view, _, render_count, visual) = open_scrollbar(cx, true, false);
    let interaction = visual.read_entity(&view, |v, _| Rc::clone(&v.scrollbar.interaction));
    assert_eq!(interaction.state(), ThumbState::Idle);

    let (right, top) = visual.update(|w, _| (w.bounds().right(), w.bounds().top()));
    let inside = point(right - px(4.), top + px(10.));
    let outside = point(right - px(100.), top + px(10.));

    let before_enter = render_count.get();
    visual.simulate_mouse_move(inside, None, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(interaction.state(), ThumbState::Hovered);
    assert!(
        render_count.get() > before_enter,
        "进入悬停态应立即触发重绘"
    );

    let after_enter = render_count.get();
    visual.simulate_mouse_move(
        point(inside.x, inside.y + px(4.)),
        None,
        Modifiers::default(),
    );
    visual.run_until_parked();
    assert_eq!(interaction.state(), ThumbState::Hovered);
    assert_eq!(
        render_count.get(),
        after_enter,
        "悬停态未变化时不应多余重绘"
    );

    visual.simulate_mouse_move(outside, None, Modifiers::default());
    visual.run_until_parked();
    assert_eq!(interaction.state(), ThumbState::Idle);
    assert!(render_count.get() > after_enter, "退出悬停态应立即触发重绘");
}
