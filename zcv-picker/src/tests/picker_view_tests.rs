use std::{cell::Cell, rc::Rc, sync::Arc};

use crate::{PICKER_WIDTH, PickerPopover};
use gpui::{
    AppContext, Entity, FocusHandle, KeyBinding, ScrollDelta, ScrollEvent, TestAppContext, actions,
    anchored, deferred, point, px, size,
};

use super::*;
use zcv_actions::Newline;
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_ui::{Button, ListItem, PopoverHost, PopoverLayer};

fn init(cx: &mut TestAppContext) {
    let languages = Arc::new(LanguageRegistry::new());
    cx.update(move |cx| zcv_editor::init(cx, languages));
}

#[gpui::test]
fn input_factory_is_scoped_to_each_app(cx: &mut TestAppContext) {
    let mut other = cx.new_app();
    let register = |app: &mut TestAppContext| {
        let languages = Arc::new(LanguageRegistry::new());
        let registry = Arc::downgrade(&languages);
        app.update(move |cx| zcv_editor::init(cx, languages));
        registry
    };
    let first = register(cx);
    let second = register(&mut other);
    assert!(first.upgrade().is_some() && second.upgrade().is_some());
    other.quit();
    drop(other);
    assert!(
        second.upgrade().is_none(),
        "应用销毁后应释放自己的语言注册表"
    );
    assert!(first.upgrade().is_some(), "另一个应用仍能创建输入框");
}

/// 行内含超长文本（换行后行高很大），用于验证列表高度受容器约束。
struct TallDelegate {
    selected: Rc<Cell<usize>>,
}

impl PickerDelegate for TallDelegate {
    fn match_count(&self) -> usize {
        2
    }

    fn selected_index(&self) -> usize {
        self.selected.get()
    }

    fn set_selected_index(&mut self, ix: usize) {
        self.selected.set(ix);
    }

    fn update_matches(&mut self, _: String, _: &mut Context<Picker<Self>>) {}

    fn confirm(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        index: usize,
        selected: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        ListItem::new(index)
            .toggle_state(selected)
            .child("项目")
            .subtitle("超长路径文本，用于验证换行后列表高度受限于容器：".repeat(30))
            .into_any_element()
    }
}

/// 模拟最近项目的浮层形态：deferred + anchored + auto 高度容器，与 recent_projects/view.rs 的真实浮层结构一致。
struct PopoverWrapper {
    picker: Entity<Picker<TallDelegate>>,
}

impl Render for PopoverWrapper {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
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

/// 换行后列表内容高于容器时，列表必须收缩在可用空间内滚动，不超出浮层高度。
#[gpui::test]
fn tall_rows_stay_within_picker_bounds(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let picker = cx.new(|cx| {
            Picker::new(
                TallDelegate {
                    selected: Rc::new(Cell::new(0)),
                },
                px(300.0),
                window,
                cx,
            )
        });
        PopoverWrapper { picker }
    });
    // 窗口高度 ≥ 浮层 max_h，模拟真实屏幕
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));

    let list = cx.debug_bounds("picker-list").expect("列表容器应参与布局");
    assert!(
        list.size.height > px(0.0),
        "自适应浮层中的列表高度应大于 0，实际 {list:?}"
    );
    assert!(list.bottom() <= PICKER_MAX_HEIGHT, "列表超出浮层 {list:?}");
    cx.debug_bounds("picker-match-0")
        .expect("自适应浮层中的第一条列表项应被渲染");
}

actions!(picker_tests, [EditorDelete, PickerDelete]);

/// 模拟 RecentProjects 根节点：提供 "RecentProjects" key context，并挂两个测试 action 的 handler，用于观察哪个 action 被 keymap 匹配派发。
struct PickerWithContext {
    focus: FocusHandle,
    picker: Entity<Picker<ConfirmDelegate>>,
    editor_fired: Rc<Cell<bool>>,
    picker_fired: Rc<Cell<bool>>,
}

impl PickerWithContext {
    fn new(
        editor_fired: Rc<Cell<bool>>,
        picker_fired: Rc<Cell<bool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: cx.focus_handle(),
            picker: cx.new(|cx| {
                Picker::new(
                    ConfirmDelegate {
                        confirmed: Rc::new(Cell::new(false)),
                        selected_index: Rc::new(Cell::new(0)),
                    },
                    px(300.0),
                    window,
                    cx,
                )
            }),
            editor_fired,
            picker_fired,
        }
    }
}

impl Render for PickerWithContext {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .key_context("RecentProjects")
            .on_action(cx.listener(|this, _: &EditorDelete, _, _| {
                this.editor_fired.set(true);
            }))
            .on_action(cx.listener(|this, _: &PickerDelete, _, _| {
                this.picker_fired.set(true);
            }))
            .child(self.picker.clone())
    }
}

struct TestDelegate {
    query: String,
}

impl PickerDelegate for TestDelegate {
    fn match_count(&self) -> usize {
        0
    }

    fn selected_index(&self) -> usize {
        0
    }

    fn set_selected_index(&mut self, _: usize) {}

    fn update_matches(&mut self, query: String, _: &mut Context<Picker<Self>>) {
        self.query = query;
    }

    fn confirm(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        _: usize,
        _: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        div().into_any_element()
    }
}

#[gpui::test]
fn search_input_drives_picker_query(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        Picker::new(
            TestDelegate {
                query: String::new(),
            },
            px(300.0),
            window,
            cx,
        )
    });
    let input = cx.read_entity(&picker, |picker, _| picker.search_input().clone());

    cx.update(|_, cx| input.set_text("分支", cx));
    cx.run_until_parked();

    cx.read_entity(&picker, |picker, cx| {
        // 查询文本的权威是 search_input；Picker 不再保留第二份副本。
        assert_eq!(picker.search_input().text(cx), "分支");
        assert_eq!(picker.delegate().query, "分支");
    });
}

struct ConfirmDelegate {
    confirmed: Rc<Cell<bool>>,
    selected_index: Rc<Cell<usize>>,
}

impl PickerDelegate for ConfirmDelegate {
    fn match_count(&self) -> usize {
        2
    }

    fn selected_index(&self) -> usize {
        self.selected_index.get()
    }

    fn set_selected_index(&mut self, index: usize) {
        self.selected_index.set(index);
    }

    fn update_matches(&mut self, _: String, _: &mut Context<Picker<Self>>) {}

    fn confirm(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {
        self.confirmed.set(true);
    }

    fn render_match(
        &self,
        _: usize,
        _: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        div().child("项目").into_any_element()
    }
}

#[gpui::test]
fn mouse_and_keyboard_share_selection_while_search_editor_is_focused(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let confirmed = Rc::new(Cell::new(false));
    let selected_index = Rc::new(Cell::new(0));
    let (picker, cx) = cx.add_window_view({
        let confirmed = confirmed.clone();
        let selected_index = selected_index.clone();
        move |window, cx| {
            cx.bind_keys([
                KeyBinding::new("down", MoveDown, Some("Editor")),
                KeyBinding::new("down", picker::SelectNext, Some("Picker")),
                KeyBinding::new("enter", Newline, Some("Editor")),
                KeyBinding::new("enter", picker::Confirm, Some("Picker")),
            ]);
            Picker::new(
                ConfirmDelegate {
                    confirmed,
                    selected_index,
                },
                px(300.0),
                window,
                cx,
            )
        }
    });
    let input = cx.read_entity(&picker, |picker, _| picker.search_input().clone());
    cx.update(|window, cx| {
        let focus = input.focus_handle(cx);
        window.focus(&focus, cx);
    });

    let row = cx
        .debug_bounds("picker-match-1")
        .expect("第二个候选项应可见");
    cx.simulate_mouse_move(row.center(), None, gpui::Modifiers::default());
    assert_eq!(selected_index.get(), 1);
    assert!(!confirmed.get(), "移动鼠标应只切换当前项");

    cx.simulate_keystrokes("down");
    assert_eq!(selected_index.get(), 0, "键盘应从鼠标选中项继续导航");

    cx.simulate_keystrokes("enter");
    assert!(confirmed.get());
}

/// 虚拟化列表必须获得确定高度，行才能被渲染出来。
#[gpui::test]
fn picker_list_has_visible_height(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (_view, cx) = cx.add_window_view(|window, cx| {
        Picker::new(
            ConfirmDelegate {
                confirmed: Rc::new(Cell::new(false)),
                selected_index: Rc::new(Cell::new(0)),
            },
            px(300.0),
            window,
            cx,
        )
    });
    let list_bounds = cx.debug_bounds("picker-list").expect("列表容器应参与布局");
    assert!(
        list_bounds.size.height > px(0.0),
        "列表高度应大于 0，实际 {list_bounds:?}"
    );
}

struct ScrollDelegate {
    selected_index: Rc<Cell<usize>>,
}

impl PickerDelegate for ScrollDelegate {
    fn match_count(&self) -> usize {
        30
    }

    fn selected_index(&self) -> usize {
        self.selected_index.get()
    }

    fn set_selected_index(&mut self, ix: usize) {
        self.selected_index.set(ix);
    }

    fn update_matches(&mut self, _: String, _: &mut Context<Picker<Self>>) {}

    fn confirm(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        index: usize,
        selected: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        ListItem::new(index)
            .toggle_state(selected)
            .child(format!("项目 {index}"))
            .subtitle(format!(
                "/Users/liuyuan/projects/project-{index}/very-long-project-path-name"
            ))
            .end_slot(
                div()
                    .debug_selector(move || format!("picker-action-{index}"))
                    .child(Button::icon(("scroll-action", index), "icons/trash.svg")),
            )
            .into_any_element()
    }
}

#[gpui::test]
fn picker_remeasures_rows_at_the_same_scroll_anchor_after_window_zoom(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (picker, visual) = cx.add_window_view(|window, cx| {
        Picker::new(
            ScrollDelegate {
                selected_index: Rc::new(Cell::new(10)),
            },
            px(300.0),
            window,
            cx,
        )
    });
    visual.simulate_window_resize(visual.windows()[0], size(px(500.0), px(400.0)));
    let list_state = visual.read_entity(&picker, |picker, _| picker.list_state.clone());
    let heights = [(14.0, 300.0), (22.0, 340.0), (10.0, 260.0)].map(|(size, width)| {
        visual.update(|window, cx| {
            picker.update(cx, |picker, cx| {
                picker.width = px(width);
                cx.notify();
            });
            window.set_rem_size(px(size));
            window.refresh();
        });
        visual.run_until_parked();
        assert_eq!(
            list_state.logical_scroll_top().item_ix,
            10,
            "缩放后应保留同一候选行作为滚动锚点"
        );
        list_state
            .bounds_for_item(10)
            .expect("锚点行应可见")
            .size
            .height
    });
    assert!(heights[2] < heights[0] && heights[0] < heights[1]);
}

#[gpui::test]
fn picker_list_scrolls_with_mouse_wheel(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        Picker::new(
            ScrollDelegate {
                selected_index: Rc::new(Cell::new(0)),
            },
            px(300.0),
            window,
            cx,
        )
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });

    let list_bounds = cx.debug_bounds("picker-list").expect("列表容器应参与布局");
    let list_state = cx.read_entity(&picker, |picker, _| picker.list_state.clone());
    assert_eq!(
        list_state.viewport_bounds(),
        list_bounds,
        "列表自身视口必须与可见区域一致"
    );
    assert_eq!(list_state.logical_scroll_top().item_ix, 0);

    assert!(
        list_state.max_offset_for_scrollbar().y > px(0.0),
        "列表内容应超过视口，实际最大滚动偏移 {:?}",
        list_state.max_offset_for_scrollbar()
    );
    let button_position = cx
        .debug_bounds("picker-action-0")
        .expect("第一行按钮应可见")
        .center();
    cx.simulate_event(ScrollEvent {
        position: button_position,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-500.0))),
        ..Default::default()
    });
    cx.run_until_parked();

    let offset = list_state.logical_scroll_top();
    assert!(
        offset.item_ix > 0 || offset.offset_in_item > px(0.0),
        "列表滚轮事件应改变滚动位置，实际 {offset:?}"
    );
    let first_visible = list_state.logical_scroll_top().item_ix;
    let visible_row = list_state
        .bounds_for_item(first_visible)
        .expect("滚动后应绘制新的可见行");
    assert!(visible_row.top() < list_bounds.bottom() && visible_row.bottom() > list_bounds.top());
    for _ in 0..20 {
        cx.simulate_event(ScrollEvent {
            position: button_position,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-200.0))),
            ..Default::default()
        });
        cx.run_until_parked();
    }
    let last = cx.debug_bounds("picker-match-29").unwrap_or_else(|| {
        panic!(
            "最后一项应被渲染；逻辑偏移 {:?}，视口 {:?}，最大偏移 {:?}，鼠标 {:?}",
            list_state.logical_scroll_top(),
            list_state.viewport_bounds(),
            list_state.max_offset_for_scrollbar(),
            button_position
        )
    });
    assert!(
        last.top() >= list_bounds.top() && last.bottom() <= list_bounds.bottom(),
        "应能滚动到最后一项，实际 {last:?}，视口 {list_bounds:?}"
    );
    let offset = list_state.logical_scroll_top();
    picker.update(cx, |picker, cx| picker.matches_updated(cx));
    cx.refresh().expect("数据源更新后应完成重绘");
    let refreshed = list_state.logical_scroll_top();
    assert_eq!(
        refreshed.item_ix, offset.item_ix,
        "刷新数据时不能跳回第一项"
    );
    assert_eq!(refreshed.offset_in_item, offset.offset_in_item);
}

struct HostPopoverWrapper {
    popover: PickerPopover<ScrollDelegate>,
}

struct ScrollbarPickerWrapper {
    picker: Entity<Picker<ScrollDelegate>>,
    results_only: bool,
}

impl Render for ScrollbarPickerWrapper {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.results_only {
            self.picker.update(cx, |picker, cx| {
                picker.render_results(picker.width, window, cx)
            })
        } else {
            self.picker.clone().into_any_element()
        }
    }
}

fn assert_picker_scrollbar_drags(cx: &mut TestAppContext, results_only: bool) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (view, cx) = cx.add_window_view(|window, cx| ScrollbarPickerWrapper {
        picker: cx.new(|cx| {
            Picker::new(
                ScrollDelegate {
                    selected_index: Rc::new(Cell::new(0)),
                },
                px(300.0),
                window,
                cx,
            )
        }),
        results_only,
    });
    cx.refresh().expect("选择器应完成布局");
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.refresh().expect("行高估计完成后应重新布局");
    let picker = cx.read_entity(&view, |view, _| view.picker.clone());
    let state = cx.read_entity(&picker, |picker, _| picker.list_state.clone());
    let bounds = cx.debug_bounds("picker-list").expect("结果区应可见");
    assert!(bounds.size.height <= PICKER_MAX_HEIGHT);
    assert!(state.max_offset_for_scrollbar().y > Pixels::ZERO);
    let thumb = point(bounds.right() - px(6.0), bounds.top() + px(10.0));
    cx.simulate_mouse_down(thumb, gpui::MouseButton::Left, gpui::Modifiers::default());
    cx.refresh().expect("按下滚动条后应刷新");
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
    cx.refresh().expect("拖动滚动条后应重新绘制");
    let offset = state.logical_scroll_top();
    assert!(
        offset.item_ix > 0 || offset.offset_in_item > Pixels::ZERO,
        "拖动统一滚动条应改变结果列表的滚动位置"
    );
}

#[gpui::test]
fn picker_scrollbar_drags_results(cx: &mut TestAppContext) {
    assert_picker_scrollbar_drags(cx, false);
}

#[gpui::test]
fn results_only_scrollbar_drags_results(cx: &mut TestAppContext) {
    assert_picker_scrollbar_drags(cx, true);
}

#[gpui::test]
fn picker_scrollbar_does_not_intercept_short_results(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let confirmed = Rc::new(Cell::new(false));
    let (picker, cx) = cx.add_window_view(|window, cx| {
        Picker::new(
            ConfirmDelegate {
                confirmed: confirmed.clone(),
                selected_index: Rc::new(Cell::new(0)),
            },
            px(300.0),
            window,
            cx,
        )
    });
    cx.refresh().expect("选择器应完成布局");
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.refresh().expect("行高估计完成后应重新布局");
    let state = cx.read_entity(&picker, |picker, _| picker.list_state.clone());
    assert_eq!(state.max_offset_for_scrollbar().y, Pixels::ZERO);
    let bounds = cx.debug_bounds("picker-list").expect("结果区应可见");
    assert!(
        bounds.size.height < PICKER_MAX_HEIGHT,
        "少量结果应按内容收缩"
    );
    cx.simulate_click(
        point(bounds.right() - px(6.0), bounds.top() + px(10.0)),
        gpui::Modifiers::default(),
    );
    assert!(confirmed.get(), "无溢出时滚动条不应拦截右侧的列表点击");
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
    first: PickerPopover<ScrollDelegate>,
    second: PickerPopover<ScrollDelegate>,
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

#[gpui::test]
fn picker_restores_the_original_focus_without_overwriting_a_new_target(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (host, cx) = cx.add_window_view(|window, cx| {
        let layer = PopoverLayer::default();
        let mut new_popover = |cx: &mut Context<FocusPopoverHost>| {
            let picker = cx.new(|cx| {
                Picker::new(
                    ScrollDelegate {
                        selected_index: Rc::new(Cell::new(0)),
                    },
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
    let (previous, other) =
        cx.read_entity(&host, |host, _| (host.previous.clone(), host.other.clone()));

    cx.update(|window, cx| window.focus(&previous, cx));
    host.update_in(cx, |host, window, cx| {
        host.first.toggle(window, cx);
    });
    cx.run_until_parked();
    host.update_in(cx, |host, window, cx| {
        host.second.toggle(window, cx);
    });
    cx.run_until_parked();
    host.update_in(cx, |host, window, cx| host.second.dismiss(window, cx));
    cx.update(|window, _| assert!(previous.is_focused(window)));

    host.update_in(cx, |host, window, cx| {
        host.first.toggle(window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.focus(&other, cx));
    host.update_in(cx, |host, window, cx| host.first.dismiss(window, cx));
    cx.update(|window, _| assert!(other.is_focused(window)));
}

#[gpui::test]
fn persistent_input_and_picker_share_the_original_focus(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (host, cx) = cx.add_window_view(|window, cx| {
        let layer = PopoverLayer::default();
        let mut new_popover = |cx: &mut Context<FocusPopoverHost>| {
            let picker = cx.new(|cx| {
                Picker::new(
                    ScrollDelegate {
                        selected_index: Rc::new(Cell::new(0)),
                    },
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
    let previous = cx.read_entity(&host, |host, _| host.previous.clone());
    cx.update(|window, cx| window.focus(&previous, cx));
    host.update_in(cx, |host, window, cx| {
        host.first.toggle(window, cx);
        host.persistent.activate(window, cx);
        window.focus(&host.persistent.focus_handle(), cx);
        assert!(!host.first.is_open());
    });
    host.update_in(cx, |host, window, cx| host.persistent.dismiss(window, cx));
    cx.update(|window, _| assert!(previous.is_focused(window)));

    host.update_in(cx, |host, window, cx| {
        host.persistent.activate(window, cx);
        window.focus(&host.persistent.focus_handle(), cx);
        host.first.toggle(window, cx);
        assert!(!host.persistent.is_open());
    });
    host.update_in(cx, |host, window, cx| host.first.dismiss(window, cx));
    cx.update(|window, _| assert!(previous.is_focused(window)));
}

#[gpui::test]
fn picker_list_scrolls_inside_host_overlay(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (wrapper, cx) = cx.add_window_view(|window, cx| {
        let picker = cx.new(|cx| {
            Picker::new(
                ScrollDelegate {
                    selected_index: Rc::new(Cell::new(0)),
                },
                px(300.0),
                window,
                cx,
            )
        });
        let popover = PickerPopover::new(picker, PopoverLayer::default(), window, cx);
        popover.toggle(window, cx);
        HostPopoverWrapper { popover }
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(300.0)));

    let picker = cx.read_entity(&wrapper, |wrapper, _| wrapper.popover.picker().clone());
    let list_bounds = cx.debug_bounds("picker-list").expect("列表容器应参与布局");
    let list_state = cx.read_entity(&picker, |picker, _| picker.list_state.clone());
    assert_eq!(list_state.viewport_bounds(), list_bounds);
    assert!(
        list_bounds.bottom() <= px(300.0),
        "浮层不能超出小窗口：{list_bounds:?}"
    );

    cx.simulate_event(ScrollEvent {
        position: point(list_bounds.left() + px(10.0), list_bounds.top() + px(10.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-500.0))),
        ..Default::default()
    });
    cx.run_until_parked();

    let offset = list_state.logical_scroll_top();
    assert!(
        offset.item_ix > 0 || offset.offset_in_item > px(0.0),
        "浮层内列表滚轮事件应改变滚动位置，实际 {offset:?}"
    );
    let top = offset.item_ix;
    let visible = list_state
        .bounds_for_item(top)
        .expect("浮层内滚动后应绘制新行");
    assert!(visible.top() < list_bounds.bottom() && visible.bottom() > list_bounds.top());
}

/// 窗口不够宽时选择器浮层收缩到窗口内：固定宽内容由面板外观裁剪，不溢出窗口。
#[gpui::test]
fn picker_overlay_shrinks_in_narrow_window(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (_wrapper, cx) = cx.add_window_view(|window, cx| {
        let picker = cx.new(|cx| {
            Picker::new(
                ScrollDelegate {
                    selected_index: Rc::new(Cell::new(0)),
                },
                PICKER_WIDTH,
                window,
                cx,
            )
        });
        let popover = PickerPopover::new(picker, PopoverLayer::default(), window, cx);
        popover.toggle(window, cx);
        HostPopoverWrapper { popover }
    });
    // 窗口 300px 窄于选择器固定宽 360px：浮层应收缩到窗口内。
    cx.simulate_window_resize(cx.windows()[0], size(px(300.0), px(300.0)));

    let panel = cx
        .debug_bounds("overlay-panel")
        .expect("选择器浮层应参与布局");
    assert!(
        panel.size.width <= px(300.0),
        "窄窗口中选择器浮层不应超出窗口：{panel:?}"
    );
}

#[gpui::test]
fn selected_item_beyond_first_viewport_is_visible_on_open_and_query_reset(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        Picker::new(
            ScrollDelegate {
                selected_index: Rc::new(Cell::new(29)),
            },
            px(300.0),
            window,
            cx,
        )
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });
    let viewport = cx.debug_bounds("picker-list").expect("结果视口应可见");
    let selected = cx
        .debug_bounds("picker-match-29")
        .expect("打开时选中项应被渲染");
    assert!(
        selected.top() >= viewport.top() && selected.bottom() <= viewport.bottom(),
        "打开时应定位到选中项：{selected:?}，视口 {viewport:?}"
    );
    cx.simulate_event(ScrollEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(10000.0))),
        ..Default::default()
    });
    cx.run_until_parked();
    let state = cx.read_entity(&picker, |picker, _| picker.list_state.clone());
    assert_eq!(
        state.logical_scroll_top().item_ix,
        0,
        "鼠标 {:?}，真实视口 {:?}，最大偏移 {:?}",
        viewport.center(),
        state.viewport_bounds(),
        state.max_offset_for_scrollbar()
    );
    picker.update(cx, |picker, cx| picker.set_query("", cx));
    let selected = cx
        .debug_bounds("picker-match-29")
        .expect("重开查询后选中项应被渲染");
    assert!(selected.top() >= viewport.top() && selected.bottom() <= viewport.bottom());
}

struct LargeDelegate {
    rendered: Rc<Cell<usize>>,
}

impl PickerDelegate for LargeDelegate {
    fn match_count(&self) -> usize {
        8_192
    }

    fn selected_index(&self) -> usize {
        0
    }

    fn set_selected_index(&mut self, _: usize) {}

    fn update_matches(&mut self, _: String, _: &mut Context<Picker<Self>>) {}

    fn confirm(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        index: usize,
        _: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        self.rendered.set(self.rendered.get() + 1);
        div()
            .h(px(28.0))
            .child(format!("项目 {index}"))
            .into_any_element()
    }
}

#[gpui::test]
fn match_reset_only_renders_visible_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let rendered = Rc::new(Cell::new(0));
    let (picker, cx) = cx.add_window_view({
        let rendered = rendered.clone();
        move |window, cx| Picker::new(LargeDelegate { rendered }, px(300.0), window, cx)
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });

    rendered.set(0);
    picker.update(cx, |picker, cx| picker.matches_updated(cx));
    cx.refresh().expect("匹配结果更新后应完成重绘");
    assert!(
        rendered.get() < 256,
        "8192 行重置后只应测量可见行，实际渲染 {} 行",
        rendered.get()
    );
}

#[gpui::test]
#[ignore]
fn picker_match_reset_cost(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    use std::time::Instant;

    init(cx);
    let rendered = Rc::new(Cell::new(0));
    let (picker, cx) = cx.add_window_view({
        let rendered = rendered.clone();
        move |window, cx| Picker::new(LargeDelegate { rendered }, px(300.0), window, cx)
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(500.0), px(500.0)));
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
    });

    let mut samples = Vec::new();
    let mut rendered_per_reset = Vec::new();
    for _ in 0..5 {
        rendered.set(0);
        let start = Instant::now();
        picker.update(cx, |picker, cx| picker.matches_updated(cx));
        cx.refresh().expect("匹配结果更新后应完成重绘");
        samples.push(start.elapsed().as_secs_f64() * 1_000.0);
        rendered_per_reset.push(rendered.get());
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "Picker 8192 行重置，耗时中位数 {:.3} ms，范围 {:.3}..{:.3} ms；每次渲染行数 {rendered_per_reset:?}",
        samples[2], samples[0], samples[4]
    );
}

/// 焦点在搜索框（Editor context）时，同一按键在 Editor 的绑定
/// 优先于普通 "Picker" context 绑定 —— 这是最近项目删除快捷键
/// 被 DeleteToBeginningOfLine 抢占的原因。
#[gpui::test]
fn editor_binding_wins_over_plain_picker_context(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let editor_fired = Rc::new(Cell::new(false));
    let picker_fired = Rc::new(Cell::new(false));
    let (view, cx) = cx.add_window_view({
        let editor_fired = editor_fired.clone();
        let picker_fired = picker_fired.clone();
        move |window, cx| {
            cx.bind_keys([
                KeyBinding::new("cmd-backspace", EditorDelete, Some("Editor")),
                KeyBinding::new("cmd-backspace", PickerDelete, Some("Picker")),
            ]);
            PickerWithContext::new(editor_fired, picker_fired, window, cx)
        }
    });
    let input = cx.read_entity(&view, |view, cx| {
        view.picker.read(cx).search_input().clone()
    });
    cx.update(|window, cx| {
        let focus = input.focus_handle(cx);
        window.focus(&focus, cx);
    });

    cx.simulate_keystrokes("cmd-backspace");

    assert!(editor_fired.get());
    assert!(!picker_fired.get());
}

/// 复合 context（RecentProjects > Picker > Editor）与 Editor 绑定同深度，
/// 后注册优先 —— 最近项目打开时删除快捷键覆盖 Editor 的 cmd-backspace。
#[gpui::test]
fn composite_context_binding_wins_over_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let editor_fired = Rc::new(Cell::new(false));
    let picker_fired = Rc::new(Cell::new(false));
    let (view, cx) = cx.add_window_view({
        let editor_fired = editor_fired.clone();
        let picker_fired = picker_fired.clone();
        move |window, cx| {
            cx.bind_keys([
                KeyBinding::new("cmd-backspace", EditorDelete, Some("Editor")),
                KeyBinding::new(
                    "cmd-backspace",
                    PickerDelete,
                    Some("Picker || (RecentProjects > Picker > Editor)"),
                ),
            ]);
            PickerWithContext::new(editor_fired, picker_fired, window, cx)
        }
    });
    let input = cx.read_entity(&view, |view, cx| {
        view.picker.read(cx).search_input().clone()
    });
    cx.update(|window, cx| {
        let focus = input.focus_handle(cx);
        window.focus(&focus, cx);
    });

    cx.simulate_keystrokes("cmd-backspace");

    assert!(
        picker_fired.get(),
        "复合 context 应优先于 Editor 的 cmd-backspace 绑定"
    );
    assert!(!editor_fired.get());
}

struct FooterScrollDelegate {
    selected_index: usize,
}

impl PickerDelegate for FooterScrollDelegate {
    fn match_count(&self) -> usize {
        40
    }

    fn selected_index(&self) -> usize {
        self.selected_index
    }

    fn set_selected_index(&mut self, ix: usize) {
        self.selected_index = ix;
    }

    fn update_matches(&mut self, _: String, _: &mut Context<Picker<Self>>) {}

    fn confirm(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {}

    fn render_match(
        &self,
        ix: usize,
        _: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        div()
            .h(px(28.0))
            .child(format!("项 {ix}"))
            .into_any_element()
    }

    fn footer_count(&self) -> usize {
        1
    }

    fn render_footer_item(
        &self,
        _: usize,
        _: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        div().h(px(24.0)).child("固定操作").into_any_element()
    }
}

#[gpui::test]
fn picker_footer_stays_pinned_while_list_scrolls(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        Picker::new(
            FooterScrollDelegate { selected_index: 0 },
            px(300.0),
            window,
            cx,
        )
    });
    cx.simulate_window_resize(cx.windows()[0], size(px(400.0), px(300.0)));

    let list_bounds = cx.debug_bounds("picker-list").expect("列表应可见");
    let footer_before = cx.debug_bounds("picker-footer").expect("底栏应可见");
    assert!(
        footer_before.top() >= list_bounds.bottom(),
        "底栏应位于列表下方：{footer_before:?} vs {list_bounds:?}"
    );

    cx.simulate_event(ScrollEvent {
        position: list_bounds.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-400.0))),
        ..Default::default()
    });
    cx.run_until_parked();

    let offset = cx.read_entity(&picker, |picker, _| picker.list_state.logical_scroll_top());
    assert!(
        offset.item_ix > 0 || offset.offset_in_item > px(0.0),
        "滚轮应滚动列表内容"
    );
    let footer_after = cx
        .debug_bounds("picker-footer")
        .expect("滚动后底栏仍应可见");
    assert_eq!(footer_after, footer_before, "列表滚动时底栏位置不得漂移");
}

struct InteractiveFooterDelegate {
    selected_index: usize,
    primary_confirmed: Rc<Cell<Option<usize>>>,
    secondary_confirmed: Rc<Cell<Option<usize>>>,
    footer_confirmed: Rc<Cell<Option<usize>>>,
}

impl PickerDelegate for InteractiveFooterDelegate {
    fn match_count(&self) -> usize {
        3
    }

    fn selected_index(&self) -> usize {
        self.selected_index
    }

    fn set_selected_index(&mut self, ix: usize) {
        self.selected_index = ix;
    }

    fn update_matches(&mut self, _: String, _: &mut Context<Picker<Self>>) {}

    fn confirm(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {
        self.primary_confirmed.set(Some(self.selected_index));
    }

    fn confirm_secondary(&mut self, _: &mut Window, _: &mut Context<Picker<Self>>) {
        self.secondary_confirmed.set(Some(self.selected_index));
    }

    fn render_match(
        &self,
        ix: usize,
        _: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        div().child(format!("候选 {ix}")).into_any_element()
    }

    fn footer_count(&self) -> usize {
        2
    }

    fn render_footer_item(
        &self,
        ix: usize,
        _: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        div().child(format!("动作 {ix}")).into_any_element()
    }

    fn confirm_footer_item(&mut self, ix: usize, _: &mut Window, _: &mut Context<Picker<Self>>) {
        self.footer_confirmed.set(Some(ix));
    }
}

#[gpui::test]
fn picker_tab_cycles_between_list_and_footer_and_supports_secondary_confirm(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    init(cx);
    let primary_confirmed = Rc::new(Cell::new(None));
    let secondary_confirmed = Rc::new(Cell::new(None));
    let footer_confirmed = Rc::new(Cell::new(None));
    let (picker, visual) = cx.add_window_view(|window, cx| {
        Picker::new(
            InteractiveFooterDelegate {
                selected_index: 0,
                primary_confirmed: primary_confirmed.clone(),
                secondary_confirmed: secondary_confirmed.clone(),
                footer_confirmed: footer_confirmed.clone(),
            },
            px(300.0),
            window,
            cx,
        )
    });
    visual.update(|window, cx| {
        window.activate_window();
        window.focus(&picker.read(cx).focus_handle(), cx);
    });
    visual.run_until_parked();

    // 在列表区域向下移动选中第 1 项。
    visual.dispatch_action(picker::SelectNext);
    assert_eq!(
        picker.read_with(visual, |picker, _| picker.delegate().selected_index()),
        1
    );

    // Tab 切到底栏，再向下移动到第 2 个底栏项，按 Enter 触发底栏确认而非列表确认。
    visual.dispatch_action(picker::CycleSection);
    visual.dispatch_action(picker::SelectNext);
    visual.dispatch_action(picker::Confirm);
    assert_eq!(footer_confirmed.get(), Some(1));
    assert_eq!(primary_confirmed.get(), None);
    assert_eq!(
        picker.read_with(visual, |picker, _| picker.delegate().selected_index()),
        1,
        "底栏上下移动不得改写列表选中项"
    );

    // Tab 切回列表，Shift+Enter 触发次确认，Enter 触发主确认。
    visual.dispatch_action(picker::CycleSection);
    visual.dispatch_action(picker::SecondaryConfirm);
    assert_eq!(secondary_confirmed.get(), Some(1));
    visual.dispatch_action(picker::Confirm);
    assert_eq!(primary_confirmed.get(), Some(1));
}
