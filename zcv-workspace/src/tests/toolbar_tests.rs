use gpui::{FocusHandle, Focusable, TestAppContext, div};

use super::*;
use crate::Item;
use zcv_settings::{SettingsStore, UserSettings};

struct TestItem {
    focus: FocusHandle,
}

impl EventEmitter<()> for TestItem {}

impl Focusable for TestItem {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TestItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl Item for TestItem {
    type Event = ();

    fn tab_content_text(&self, _cx: &App) -> gpui::SharedString {
        "测试 Item".into()
    }
}

struct TestView;

impl Render for TestView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 活动 Item 为 None 时落在 PrimaryLeft，出现活动 Item 后移到 PrimaryRight。
struct LocationProbe;

impl EventEmitter<ToolbarItemEvent> for LocationProbe {}

impl Render for LocationProbe {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl ToolbarItemView for LocationProbe {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        if item.is_some() {
            ToolbarItemLocation::PrimaryRight
        } else {
            ToolbarItemLocation::PrimaryLeft
        }
    }
}

#[gpui::test]
fn active_item_change_repositions_toolbar_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let toolbar = cx.new(|_| Toolbar::new());
    let active = cx.new(|cx| TestItem {
        focus: cx.focus_handle(),
    });
    cx.add_window_view(|window, cx| {
        let probe = cx.new(|_| LocationProbe);
        toolbar.update(cx, |toolbar, cx| toolbar.add_item(probe, window, cx));
        assert_eq!(
            toolbar.read(cx).items[0].1,
            ToolbarItemLocation::PrimaryLeft,
            "无活动 Item 时应落在初始位置"
        );

        toolbar.update(cx, |toolbar, cx| {
            toolbar.set_active_item(Some(&active as &dyn ItemHandle), window, cx)
        });
        assert_eq!(
            toolbar.read(cx).items[0].1,
            ToolbarItemLocation::PrimaryRight,
            "活动 Item 变化后工具项应按新位置重排"
        );
        TestView
    });
}

struct SizedToolbarItem {
    selector: &'static str,
    height: gpui::Pixels,
}

impl EventEmitter<ToolbarItemEvent> for SizedToolbarItem {}

impl Render for SizedToolbarItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let selector = self.selector;
        div()
            .debug_selector(move || selector.into())
            .w(gpui::px(120.0))
            .h(self.height)
    }
}

impl ToolbarItemView for SizedToolbarItem {
    fn set_active_pane_item(
        &mut self,
        _item: Option<&dyn ItemHandle>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        ToolbarItemLocation::PrimaryLeft
    }
}

struct ToolbarHost {
    toolbar: Entity<Toolbar>,
}

impl Render for ToolbarHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(gpui::px(320.0)).child(self.toolbar.clone())
    }
}

#[gpui::test]
fn single_row_toolbar_aligns_with_bar_height_and_keeps_input_breathing(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    let (_, visual) = cx.add_window_view(|window, cx| {
        let toolbar = cx.new(|_| Toolbar::new());
        let item = cx.new(|_| SizedToolbarItem {
            selector: "input-sized-item",
            height: gpui::px(26.0),
        });
        toolbar.update(cx, |toolbar, cx| toolbar.add_item(item, window, cx));
        ToolbarHost { toolbar }
    });

    let expected_bar_h = visual.update(|window, cx| bar_height(window, cx));
    let bar = visual
        .debug_bounds("pane-toolbar")
        .expect("单行工具栏应参与布局");
    let item = visual
        .debug_bounds("input-sized-item")
        .expect("工具项应参与布局");

    assert_eq!(
        bar.size.height, expected_bar_h,
        "单行工具栏应严格对齐 bar_height 地平线"
    );
    let top_gap = f32::from(item.top() - bar.top());
    let bottom_gap = f32::from(bar.bottom() - item.bottom());
    assert!(
        top_gap >= 3.0 && bottom_gap >= 3.0,
        "26px 输入框在单行工具栏中上下应保有充足呼吸空间：top_gap={top_gap}, bottom_gap={bottom_gap}"
    );
}
