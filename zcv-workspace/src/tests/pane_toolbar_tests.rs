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

impl EventEmitter<PaneToolbarItemEvent> for LocationProbe {}

impl Render for LocationProbe {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

impl PaneToolbarItemView for LocationProbe {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        if item.is_some() {
            PaneToolbarItemLocation::PrimaryRight
        } else {
            PaneToolbarItemLocation::PrimaryLeft
        }
    }
}

#[gpui::test]
fn active_item_change_repositions_pane_toolbar_items(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let pane_toolbar = cx.new(|_| PaneToolbar::new());
    let active = cx.new(|cx| TestItem {
        focus: cx.focus_handle(),
    });
    cx.add_window_view(|window, cx| {
        let probe = cx.new(|_| LocationProbe);
        pane_toolbar.update(cx, |pane_toolbar, cx| {
            pane_toolbar.add_item(probe, window, cx)
        });
        assert_eq!(
            pane_toolbar.read(cx).items[0].1,
            PaneToolbarItemLocation::PrimaryLeft,
            "无活动 Item 时应落在初始位置"
        );

        pane_toolbar.update(cx, |pane_toolbar, cx| {
            pane_toolbar.set_active_item(Some(&active as &dyn ItemHandle), window, cx)
        });
        assert_eq!(
            pane_toolbar.read(cx).items[0].1,
            PaneToolbarItemLocation::PrimaryRight,
            "活动 Item 变化后工具项应按新位置重排"
        );
        TestView
    });
}

struct SizedPaneToolbarItem {
    selector: &'static str,
    height: gpui::Pixels,
}

impl EventEmitter<PaneToolbarItemEvent> for SizedPaneToolbarItem {}

impl Render for SizedPaneToolbarItem {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let selector = self.selector;
        div()
            .debug_selector(move || selector.into())
            .w(gpui::px(120.0))
            .h(self.height)
    }
}

impl PaneToolbarItemView for SizedPaneToolbarItem {
    fn set_active_pane_item(
        &mut self,
        _item: Option<&dyn ItemHandle>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        PaneToolbarItemLocation::PrimaryLeft
    }
}

struct PaneToolbarHost {
    pane_toolbar: Entity<PaneToolbar>,
}

impl Render for PaneToolbarHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().w(gpui::px(320.0)).child(self.pane_toolbar.clone())
    }
}

#[gpui::test]
fn single_row_pane_toolbar_uses_row_height_with_bottom_inset(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    let (_, visual) = cx.add_window_view(|window, cx| {
        let pane_toolbar = cx.new(|_| PaneToolbar::new());
        let item = cx.new(|_| SizedPaneToolbarItem {
            selector: "input-sized-item",
            height: gpui::px(26.0),
        });
        pane_toolbar.update(cx, |pane_toolbar, cx| {
            pane_toolbar.add_item(item, window, cx)
        });
        PaneToolbarHost { pane_toolbar }
    });

    let (expected_total, expected_bottom) = visual.update(|window, cx| {
        let row_h = row_height(window, cx);
        let bottom = zcv_theme::scale::to_pixels(zcv_theme::scale::S4, window);
        (window.pixel_snap(row_h + bottom), window.pixel_snap(bottom))
    });
    let bar = visual
        .debug_bounds("pane-toolbar")
        .expect("单行工具栏应参与布局");
    let item = visual
        .debug_bounds("input-sized-item")
        .expect("工具项应参与布局");

    assert_eq!(
        bar.size.height, expected_total,
        "单行工具栏应为 row_height 加底部 S4 留白"
    );
    assert!(
        f32::from(bar.bottom() - item.bottom()) >= f32::from(expected_bottom) - 0.5,
        "26px 输入框底部应保留 S4 呼吸留白"
    );
}

#[gpui::test]
fn primary_right_inserts_divider_only_between_multiple_visible_groups(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    struct FixedLocationItem {
        selector: &'static str,
        location: PaneToolbarItemLocation,
    }

    impl EventEmitter<PaneToolbarItemEvent> for FixedLocationItem {}

    impl Render for FixedLocationItem {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .debug_selector({
                    let selector = self.selector;
                    move || selector.into()
                })
                .w(gpui::px(24.0))
                .h(gpui::px(20.0))
        }
    }

    impl PaneToolbarItemView for FixedLocationItem {
        fn set_active_pane_item(
            &mut self,
            _active_pane_item: Option<&dyn ItemHandle>,
            _window: &mut Window,
            _cx: &mut Context<Self>,
        ) -> PaneToolbarItemLocation {
            self.location
        }
    }

    let second = cx.new(|_| FixedLocationItem {
        selector: "right-second",
        location: PaneToolbarItemLocation::Hidden,
    });
    let second_for_view = second.clone();
    let (_, visual) = cx.add_window_view(|window, cx| {
        let pane_toolbar = cx.new(|_| PaneToolbar::new());
        let first = cx.new(|_| FixedLocationItem {
            selector: "right-first",
            location: PaneToolbarItemLocation::PrimaryRight,
        });
        pane_toolbar.update(cx, |pane_toolbar, cx| {
            pane_toolbar.add_item(first, window, cx);
            pane_toolbar.add_item(second_for_view, window, cx);
        });
        PaneToolbarHost { pane_toolbar }
    });
    assert!(
        visual.debug_bounds("pane-toolbar-group-divider").is_none(),
        "只有一个可见右侧工具项时不应渲染分隔线"
    );

    second.update(visual, |item, cx| {
        item.location = PaneToolbarItemLocation::PrimaryRight;
        cx.emit(PaneToolbarItemEvent::ChangeLocation(
            PaneToolbarItemLocation::PrimaryRight,
        ));
    });
    visual.run_until_parked();
    visual.refresh().unwrap();

    let first = visual.debug_bounds("right-first").unwrap();
    let second = visual.debug_bounds("right-second").unwrap();
    let divider = visual
        .debug_bounds("pane-toolbar-group-divider")
        .expect("存在两个可见右侧工具项时应渲染组间分隔线");
    assert!(
        divider.left() >= first.right() && divider.right() <= second.left(),
        "分隔线应位于两个右侧工具组之间：first={first:?}, divider={divider:?}, second={second:?}"
    );
}
