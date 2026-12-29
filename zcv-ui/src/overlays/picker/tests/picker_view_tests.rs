use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    AppContext, Entity, EventEmitter, FocusHandle, KeyBinding, ScrollDelta, ScrollEvent,
    TestAppContext, actions, anchored, deferred, point, px, size,
};
use zcv_actions::Newline;

use super::*;
use crate::{
    Button, ButtonSize, EditorFactory, ErasedEditor, ErasedEditorEvent, ListItem, PICKER_WIDTH,
    PickerPopover, PopoverHost, PopoverLayer,
};

struct StubEditor {
    text: String,
    focus_handle: FocusHandle,
}
impl EventEmitter<ErasedEditorEvent> for StubEditor {}
impl Render for StubEditor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .h(px(20.0))
            .child(self.text.clone())
    }
}

#[derive(Clone)]
struct StubEditorHandle(Entity<StubEditor>);
impl ErasedEditor for StubEditorHandle {
    fn text(&self, cx: &App) -> String {
        self.0.read(cx).text.clone()
    }
    fn set_text(&self, text: &str, cx: &mut App) {
        self.0.update(cx, |e, cx| {
            e.text = text.to_string();
            cx.emit(ErasedEditorEvent::Edited);
            cx.notify();
        });
    }
    fn set_placeholder_text(&self, _: &str, _: &mut App) {}
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.0.read(cx).focus_handle.clone()
    }
    fn select_all(&self, _: &mut Window, _: &mut App) {}
    fn subscribe(
        &self,
        mut cb: Box<dyn FnMut(ErasedEditorEvent, &mut Window, &mut App) + 'static>,
        window: &mut Window,
        cx: &mut App,
    ) -> Subscription {
        window.subscribe(&self.0, cx, move |_, e: &ErasedEditorEvent, w, cx| {
            cb(*e, w, cx)
        })
    }
    fn render(&self) -> AnyElement {
        self.0.clone().into_any_element()
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        EditorFactory::register(cx, |cx| {
            Arc::new(StubEditorHandle(cx.new(|cx| StubEditor {
                text: String::new(),
                focus_handle: cx.focus_handle(),
            })))
        });
    });
}

enum RowStyle {
    Plain,
    Tall,
    RichAction,
    FixedHeight(Rc<Cell<usize>>),
}

struct FlexDelegate {
    count: usize,
    selected: Rc<Cell<usize>>,
    query: String,
    confirmed: Rc<Cell<Option<usize>>>,
    secondary: Rc<Cell<Option<usize>>>,
    footer_count: usize,
    footer_confirmed: Rc<Cell<Option<usize>>>,
    style: RowStyle,
}

impl FlexDelegate {
    fn new(count: usize, style: RowStyle) -> Self {
        Self {
            count,
            selected: Rc::new(Cell::new(0)),
            query: String::new(),
            confirmed: Rc::new(Cell::new(None)),
            secondary: Rc::new(Cell::new(None)),
            footer_count: 0,
            footer_confirmed: Rc::new(Cell::new(None)),
            style,
        }
    }
    fn with_selected(self, ix: usize) -> Self {
        self.selected.set(ix);
        self
    }
    fn with_footer(mut self, count: usize) -> Self {
        self.footer_count = count;
        self
    }
}

impl PickerDelegate for FlexDelegate {
    fn match_count(&self) -> usize {
        self.count
    }
    fn selected_index(&self) -> usize {
        self.selected.get()
    }
    fn set_selected_index(&mut self, ix: usize) {
        self.selected.set(ix);
    }
    fn update_matches(&mut self, query: String, _: &mut Context<Picker<Self>>) {
        self.query = query;
    }
    fn confirm(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {
        self.confirmed.set(Some(self.selected.get()));
    }
    fn confirm_secondary(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {
        self.secondary.set(Some(self.selected.get()));
    }
    fn footer_count(&self) -> usize {
        self.footer_count
    }
    fn render_footer_item(
        &self,
        ix: usize,
        _: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        div()
            .h(px(24.0))
            .child(format!("动作 {ix}"))
            .into_any_element()
    }
    fn confirm_footer_item(&mut self, ix: usize, _: &mut Window, _: &mut Context<Picker<Self>>) {
        self.footer_confirmed.set(Some(ix));
    }
    fn render_match(
        &self,
        ix: usize,
        selected: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        match &self.style {
            RowStyle::Plain => div().child(format!("候选 {ix}")).into_any_element(),
            RowStyle::Tall => ListItem::new(ix)
                .toggle_state(selected)
                .child("项目")
                .subtitle("超长路径文本，用于验证换行后列表高度受限于容器：".repeat(30))
                .into_any_element(),
            RowStyle::RichAction => ListItem::new(ix)
                .toggle_state(selected)
                .child(format!("项目 {ix}"))
                .subtitle(format!(
                    "/Users/liuyuan/projects/project-{ix}/very-long-project-path-name"
                ))
                .end_slot(
                    div()
                        .debug_selector(move || format!("picker-action-{ix}"))
                        .child(Button::icon(
                            ("scroll-action", ix),
                            "icons/trash.svg",
                            ButtonSize::Compact,
                        )),
                )
                .into_any_element(),
            RowStyle::FixedHeight(counter) => {
                counter.set(counter.get() + 1);
                div()
                    .h(px(28.0))
                    .child(format!("项目 {ix}"))
                    .into_any_element()
            }
        }
    }
}

struct PopoverWrapper {
    picker: Entity<Picker<FlexDelegate>>,
}
impl Render for PopoverWrapper {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let popover = div().occlude().child(
            div()
                .bg(gpui::rgba(0xFF000000))
                .overflow_hidden()
                .child(self.picker.clone()),
        );
        deferred(
            anchored()
                .anchor(gpui::Anchor::TopLeft)
                .position(point(Pixels::ZERO, Pixels::ZERO))
                .position_mode(gpui::AnchoredPositionMode::Local)
                .child(popover),
        )
        .with_priority(1)
        .into_any_element()
    }
}

struct HostPopoverWrapper {
    popover: PickerPopover<FlexDelegate>,
}
impl Render for HostPopoverWrapper {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().child(
            div()
                .relative()
                .h(px(24.0))
                .children(self.popover.render(window, cx)),
        )
    }
}

struct FocusPopoverHost {
    first: PickerPopover<FlexDelegate>,
    second: PickerPopover<FlexDelegate>,
    persistent: PopoverHost,
    previous: FocusHandle,
    other: FocusHandle,
}
impl Render for FocusPopoverHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(div().track_focus(&self.previous))
            .child(div().track_focus(&self.other))
            .child(div().track_focus(&self.first.focus_handle()))
            .child(div().track_focus(&self.second.focus_handle()))
            .child(div().track_focus(&self.persistent.focus_handle()))
            .children(self.first.render(window, cx))
            .children(self.second.render(window, cx))
    }
}

actions!(picker_tests, [EditorDelete, PickerDelete]);

struct PickerWithContext {
    focus: FocusHandle,
    picker: Entity<Picker<FlexDelegate>>,
    editor_fired: Rc<Cell<bool>>,
    picker_fired: Rc<Cell<bool>>,
}
impl Render for PickerWithContext {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .key_context("RecentProjects")
            .on_action(cx.listener(|this, _: &EditorDelete, _, _| this.editor_fired.set(true)))
            .on_action(cx.listener(|this, _: &PickerDelete, _, _| this.picker_fired.set(true)))
            .child(self.picker.clone())
    }
}

#[gpui::test]
fn tall_rows_visible_height_and_search_input_query(cx: &mut TestAppContext) {
    init(cx);
    // 超长换行行在自适应浮层中受 max_h 约束
    let (_, cx) = cx.add_window_view(|w, cx| PopoverWrapper {
        picker: cx.new(|cx| Picker::new(FlexDelegate::new(2, RowStyle::Tall), px(300.0), w, cx)),
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    let list = cx.debug_bounds("picker-list").unwrap();
    assert!(list.size.height > px(0.0) && list.bottom() <= PICKER_MAX_HEIGHT);
    assert!(cx.debug_bounds("picker-match-0").is_some());

    // 虚拟化列表有确定可见高度，输入驱动 query
    let (picker, cx) = cx.add_window_view(|w, cx| {
        Picker::new(FlexDelegate::new(2, RowStyle::Plain), px(300.0), w, cx)
    });
    assert!(cx.debug_bounds("picker-list").unwrap().size.height > px(0.0));
    let input = cx.read_entity(&picker, |p, _| p.search_input().clone());
    cx.update(|_, cx| input.set_text("分支", cx));
    cx.run_until_parked();
    cx.read_entity(&picker, |p, cx| {
        assert_eq!(p.search_input().text(cx), "分支");
        assert_eq!(p.delegate().query, "分支");
    });
}

#[gpui::test]
fn mouse_keyboard_selection_and_key_context_precedence(cx: &mut TestAppContext) {
    init(cx);
    let delegate = FlexDelegate::new(2, RowStyle::Plain);
    let (selected, confirmed) = (delegate.selected.clone(), delegate.confirmed.clone());
    let (picker, cx) = cx.add_window_view(move |w, cx| {
        cx.bind_keys([
            KeyBinding::new("down", MoveDown, Some("Editor")),
            KeyBinding::new("down", picker::SelectNext, Some("Picker")),
            KeyBinding::new("enter", Newline, Some("Editor")),
            KeyBinding::new("enter", picker::Confirm, Some("Picker")),
        ]);
        Picker::new(delegate, px(300.0), w, cx)
    });
    let input = cx.read_entity(&picker, |p, _| p.search_input().clone());
    cx.update(|w, cx| w.focus(&input.focus_handle(cx), cx));

    let row = cx.debug_bounds("picker-match-1").unwrap();
    cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
    assert_eq!((selected.get(), confirmed.get()), (1, None));
    cx.simulate_keystrokes("down");
    assert_eq!(selected.get(), 0);
    cx.simulate_keystrokes("enter");
    assert_eq!(confirmed.get(), Some(0));

    // Editor 绑定优先于普通 Picker，但复合 context 优先于 Editor
    for (picker_ctx, expect_editor, expect_picker) in [
        ("Picker", true, false),
        ("Picker || (RecentProjects > Picker > Editor)", false, true),
    ] {
        let (ef, pf) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let (view, cx) = cx.add_window_view({
            let (ef, pf) = (ef.clone(), pf.clone());
            move |w, cx| {
                cx.bind_keys([
                    KeyBinding::new("cmd-backspace", EditorDelete, Some("Editor")),
                    KeyBinding::new("cmd-backspace", PickerDelete, Some(picker_ctx)),
                ]);
                PickerWithContext {
                    focus: cx.focus_handle(),
                    picker: cx.new(|cx| {
                        Picker::new(FlexDelegate::new(2, RowStyle::Plain), px(300.0), w, cx)
                    }),
                    editor_fired: ef,
                    picker_fired: pf,
                }
            }
        });
        let input = cx.read_entity(&view, |v, cx| v.picker.read(cx).search_input().clone());
        cx.update(|w, cx| w.focus(&input.focus_handle(cx), cx));
        cx.simulate_keystrokes("cmd-backspace");
        assert_eq!((ef.get(), pf.get()), (expect_editor, expect_picker));
    }
}

#[gpui::test]
fn picker_zoom_anchor_wheel_scroll_and_selected_item_reveal(cx: &mut TestAppContext) {
    init(cx);
    // 窗口缩放保留同一锚点行并重测行高
    let (picker, visual) = cx.add_window_view(|w, cx| {
        Picker::new(
            FlexDelegate::new(30, RowStyle::RichAction).with_selected(10),
            px(300.0),
            w,
            cx,
        )
    });
    visual.simulate_window_resize(visual.windows()[0], size(px(500.0), px(400.0)));
    let list_state = visual.read_entity(&picker, |p, _| p.list_state.clone());
    let heights = [(14.0, 300.0), (22.0, 340.0), (10.0, 260.0)].map(|(sz, width)| {
        visual.update(|w, cx| {
            picker.update(cx, |p, cx| {
                p.width = px(width);
                cx.notify();
            });
            w.set_rem_size(px(sz));
            w.refresh();
        });
        visual.run_until_parked();
        assert_eq!(list_state.logical_scroll_top().item_ix, 10);
        list_state.bounds_for_item(10).unwrap().size.height
    });
    assert!(heights[2] < heights[0] && heights[0] < heights[1]);

    // 滚轮滚动到底部且 matches_updated 保持滚动位置
    let (picker, cx) = cx.add_window_view(|w, cx| {
        Picker::new(
            FlexDelegate::new(30, RowStyle::RichAction),
            px(300.0),
            w,
            cx,
        )
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    cx.update(|w, cx| w.simulate_next_frame(cx));
    let list_bounds = cx.debug_bounds("picker-list").unwrap();
    let list_state = cx.read_entity(&picker, |p, _| p.list_state.clone());
    assert_eq!(list_state.viewport_bounds(), list_bounds);
    assert!(list_state.max_offset_for_scrollbar().y > px(0.0));

    let btn = cx.debug_bounds("picker-action-0").unwrap().center();
    cx.simulate_event(ScrollEvent {
        position: btn,
        delta: ScrollDelta::Pixels(point(px(0.), px(-500.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let offset = list_state.logical_scroll_top();
    assert!(offset.item_ix > 0 || offset.offset_in_item > px(0.0));
    for _ in 0..20 {
        cx.simulate_event(ScrollEvent {
            position: btn,
            delta: ScrollDelta::Pixels(point(px(0.), px(-200.))),
            ..Default::default()
        });
        cx.run_until_parked();
    }
    let last = cx.debug_bounds("picker-match-29").unwrap();
    assert!(last.top() >= list_bounds.top() && last.bottom() <= list_bounds.bottom());
    let before = list_state.logical_scroll_top();
    picker.update(cx, |p, cx| p.matches_updated(cx));
    cx.refresh().unwrap();
    let after = list_state.logical_scroll_top();
    assert_eq!(
        (after.item_ix, after.offset_in_item),
        (before.item_ix, before.offset_in_item)
    );

    // 超出首屏的选中项在打开和重置查询后均可见
    let (picker, cx) = cx.add_window_view(|w, cx| {
        Picker::new(
            FlexDelegate::new(30, RowStyle::RichAction).with_selected(29),
            px(300.0),
            w,
            cx,
        )
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    cx.update(|w, cx| w.simulate_next_frame(cx));
    let viewport = cx.debug_bounds("picker-list").unwrap();
    let sel = cx.debug_bounds("picker-match-29").unwrap();
    assert!(sel.top() >= viewport.top() && sel.bottom() <= viewport.bottom());
    cx.simulate_event(ScrollEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(10000.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&picker, |p, _| p.list_state.logical_scroll_top().item_ix),
        0
    );
    picker.update(cx, |p, cx| p.set_query("", cx));
    let sel = cx.debug_bounds("picker-match-29").unwrap();
    assert!(sel.top() >= viewport.top() && sel.bottom() <= viewport.bottom());
}

#[gpui::test]
fn picker_scrollbar_drags_and_does_not_intercept_short_results(cx: &mut TestAppContext) {
    struct ScrollbarPickerWrapper {
        picker: Entity<Picker<FlexDelegate>>,
        results_only: bool,
    }
    impl Render for ScrollbarPickerWrapper {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if self.results_only {
                self.picker
                    .update(cx, |p, cx| p.render_results(p.width, w, cx))
            } else {
                self.picker.clone().into_any_element()
            }
        }
    }

    init(cx);
    for results_only in [false, true] {
        let (view, cx) = cx.add_window_view(|w, cx| ScrollbarPickerWrapper {
            picker: cx.new(|cx| {
                Picker::new(
                    FlexDelegate::new(30, RowStyle::RichAction),
                    px(300.0),
                    w,
                    cx,
                )
            }),
            results_only,
        });
        cx.refresh().unwrap();
        cx.update(|w, cx| w.simulate_next_frame(cx));
        cx.refresh().unwrap();
        let state = cx.read_entity(&view, |v, cx| v.picker.read(cx).list_state.clone());
        let bounds = cx.debug_bounds("picker-list").unwrap();
        assert!(
            bounds.size.height <= PICKER_MAX_HEIGHT
                && state.max_offset_for_scrollbar().y > Pixels::ZERO
        );
        let thumb = point(bounds.right() - px(6.0), bounds.top() + px(10.0));
        cx.simulate_mouse_down(thumb, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.refresh().unwrap();
        cx.simulate_mouse_move(
            point(thumb.x, thumb.y + px(100.0)),
            Some(gpui::MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_up(
            point(thumb.x, thumb.y + px(100.0)),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        cx.refresh().unwrap();
        let off = state.logical_scroll_top();
        assert!(off.item_ix > 0 || off.offset_in_item > Pixels::ZERO);
    }

    // 少量结果无溢出时滚动条不拦截右侧点击
    let delegate = FlexDelegate::new(2, RowStyle::Plain);
    let confirmed = delegate.confirmed.clone();
    let (picker, cx) = cx.add_window_view(|w, cx| Picker::new(delegate, px(300.0), w, cx));
    cx.refresh().unwrap();
    cx.update(|w, cx| w.simulate_next_frame(cx));
    cx.refresh().unwrap();
    assert_eq!(
        cx.read_entity(&picker, |p, _| p.list_state.max_offset_for_scrollbar().y),
        Pixels::ZERO
    );
    let bounds = cx.debug_bounds("picker-list").unwrap();
    assert!(bounds.size.height < PICKER_MAX_HEIGHT);
    cx.simulate_click(
        point(bounds.right() - px(6.0), bounds.top() + px(10.0)),
        gpui::Modifiers::default(),
    );
    assert_eq!(confirmed.get(), Some(0));
}

#[gpui::test]
fn popover_focus_restoration_overlay_scroll_and_narrow_shrink(cx: &mut TestAppContext) {
    init(cx);
    // 浮层切换、关闭与持久化输入框共享原始焦点
    let (host, cx) = cx.add_window_view(|window, cx| {
        let layer = PopoverLayer::default();
        let mut new_popover = |cx: &mut Context<FocusPopoverHost>| {
            let picker = cx.new(|cx| {
                Picker::new(
                    FlexDelegate::new(30, RowStyle::RichAction),
                    px(300.0),
                    window,
                    cx,
                )
            });
            PickerPopover::new(picker, layer.clone(), window, cx)
        };
        FocusPopoverHost {
            first: new_popover(cx),
            second: new_popover(cx),
            persistent: PopoverHost::new(cx.focus_handle(), cx.entity_id(), layer),
            previous: cx.focus_handle(),
            other: cx.focus_handle(),
        }
    });
    let (previous, other) = cx.read_entity(&host, |h, _| (h.previous.clone(), h.other.clone()));

    cx.update(|w, cx| w.focus(&previous, cx));
    host.update_in(cx, |h, w, cx| h.first.toggle(w, cx));
    cx.run_until_parked();
    host.update_in(cx, |h, w, cx| h.second.toggle(w, cx));
    cx.run_until_parked();
    host.update_in(cx, |h, w, cx| h.second.dismiss(w, cx));
    cx.update(|w, _| assert!(previous.is_focused(w)));

    host.update_in(cx, |h, w, cx| h.first.toggle(w, cx));
    cx.run_until_parked();
    cx.update(|w, cx| w.focus(&other, cx));
    host.update_in(cx, |h, w, cx| h.first.dismiss(w, cx));
    cx.update(|w, _| assert!(other.is_focused(w)));

    cx.update(|w, cx| w.focus(&previous, cx));
    host.update_in(cx, |h, w, cx| {
        h.first.toggle(w, cx);
        h.persistent.activate(w, cx);
        w.focus(&h.persistent.focus_handle(), cx);
        assert!(!h.first.is_open());
    });
    host.update_in(cx, |h, w, cx| h.persistent.dismiss(w, cx));
    cx.update(|w, _| assert!(previous.is_focused(w)));
    host.update_in(cx, |h, w, cx| {
        h.persistent.activate(w, cx);
        w.focus(&h.persistent.focus_handle(), cx);
        h.first.toggle(w, cx);
        assert!(!h.persistent.is_open());
    });
    host.update_in(cx, |h, w, cx| h.first.dismiss(w, cx));
    cx.update(|w, _| assert!(previous.is_focused(w)));

    // Host 浮层内滚动与窄窗口收缩
    let (wrapper, cx) = cx.add_window_view(|w, cx| {
        let picker = cx.new(|cx| {
            Picker::new(
                FlexDelegate::new(30, RowStyle::RichAction),
                PICKER_WIDTH,
                w,
                cx,
            )
        });
        let popover = PickerPopover::new(picker, PopoverLayer::default(), w, cx);
        popover.toggle(w, cx);
        HostPopoverWrapper { popover }
    });
    let overlay_win = *cx.windows().last().unwrap();
    cx.simulate_window_resize(overlay_win, size(px(500.0), px(300.0)));
    let list_bounds = cx.debug_bounds("picker-list").unwrap();
    let list_state = cx.read_entity(&wrapper, |w, cx| {
        w.popover.picker().read(cx).list_state.clone()
    });
    assert_eq!(list_state.viewport_bounds(), list_bounds);
    assert!(list_bounds.bottom() <= px(300.0));
    cx.simulate_event(ScrollEvent {
        position: point(list_bounds.left() + px(10.0), list_bounds.top() + px(10.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-500.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    let off = list_state.logical_scroll_top();
    assert!(off.item_ix > 0 || off.offset_in_item > px(0.0));
    let visible = list_state.bounds_for_item(off.item_ix).unwrap();
    assert!(visible.top() < list_bounds.bottom() && visible.bottom() > list_bounds.top());

    cx.simulate_window_resize(overlay_win, size(px(300.0), px(300.0)));
    assert!(cx.debug_bounds("overlay-panel").unwrap().size.width <= px(300.0));
}

#[gpui::test]
fn match_reset_only_renders_visible_rows(cx: &mut TestAppContext) {
    init(cx);
    let rendered = Rc::new(Cell::new(0));
    let (picker, cx) = cx.add_window_view({
        let rendered = rendered.clone();
        move |w, cx| {
            Picker::new(
                FlexDelegate::new(8_192, RowStyle::FixedHeight(rendered)),
                px(300.0),
                w,
                cx,
            )
        }
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    cx.update(|w, cx| w.simulate_next_frame(cx));
    rendered.set(0);
    picker.update(cx, |p, cx| p.matches_updated(cx));
    cx.refresh().unwrap();
    assert!(rendered.get() < 256);
}

#[gpui::test]
#[ignore]
fn picker_match_reset_cost(cx: &mut TestAppContext) {
    use std::time::Instant;
    init(cx);
    let rendered = Rc::new(Cell::new(0));
    let (picker, cx) = cx.add_window_view({
        let rendered = rendered.clone();
        move |w, cx| {
            Picker::new(
                FlexDelegate::new(8_192, RowStyle::FixedHeight(rendered)),
                px(300.0),
                w,
                cx,
            )
        }
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    cx.update(|w, cx| w.simulate_next_frame(cx));
    let mut samples = Vec::new();
    for _ in 0..5 {
        rendered.set(0);
        let start = Instant::now();
        picker.update(cx, |p, cx| p.matches_updated(cx));
        cx.refresh().unwrap();
        samples.push(start.elapsed().as_secs_f64() * 1_000.0);
    }
    samples.sort_by(f64::total_cmp);
    println!("Picker 8192 行重置中位数 {:.3} ms", samples[2]);
}

#[gpui::test]
fn picker_footer_pinning_tab_cycling_and_secondary_confirm(cx: &mut TestAppContext) {
    init(cx);
    // 列表滚动时底栏保持固定
    let (picker, cx) = cx.add_window_view(|w, cx| {
        Picker::new(
            FlexDelegate::new(40, RowStyle::FixedHeight(Rc::new(Cell::new(0)))).with_footer(1),
            px(300.0),
            w,
            cx,
        )
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(400.0), px(300.0)));
    let list_bounds = cx.debug_bounds("picker-list").unwrap();
    let footer_before = cx.debug_bounds("picker-footer").unwrap();
    assert!(footer_before.top() >= list_bounds.bottom());
    cx.simulate_event(ScrollEvent {
        position: list_bounds.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-400.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    let off = cx.read_entity(&picker, |p, _| p.list_state.logical_scroll_top());
    assert!(off.item_ix > 0 || off.offset_in_item > px(0.0));
    assert_eq!(cx.debug_bounds("picker-footer").unwrap(), footer_before);

    // Tab 在列表与底栏间切换并支持次确认
    let delegate = FlexDelegate::new(3, RowStyle::Plain).with_footer(2);
    let (primary, secondary, footer) = (
        delegate.confirmed.clone(),
        delegate.secondary.clone(),
        delegate.footer_confirmed.clone(),
    );
    let (picker, visual) = cx.add_window_view(|w, cx| Picker::new(delegate, px(300.0), w, cx));
    visual.update(|w, cx| {
        w.activate_window();
        w.focus(&picker.read(cx).focus_handle(), cx);
    });
    visual.run_until_parked();

    visual.dispatch_action(picker::SelectNext);
    assert_eq!(
        picker.read_with(visual, |p, _| p.delegate().selected_index()),
        1
    );

    visual.dispatch_action(picker::CycleSection);
    visual.dispatch_action(picker::SelectNext);
    visual.dispatch_action(picker::Confirm);
    assert_eq!((footer.get(), primary.get()), (Some(1), None));
    assert_eq!(
        picker.read_with(visual, |p, _| p.delegate().selected_index()),
        1
    );

    visual.dispatch_action(picker::CycleSection);
    visual.dispatch_action(picker::SecondaryConfirm);
    assert_eq!(secondary.get(), Some(1));
    visual.dispatch_action(picker::Confirm);
    assert_eq!(primary.get(), Some(1));
}
