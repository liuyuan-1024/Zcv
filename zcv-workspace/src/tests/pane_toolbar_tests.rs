use gpui::{FocusHandle, Focusable, Pixels, TestAppContext, div, px};
use zcv_settings::{SettingsStore, UserSettings};

use super::*;
use crate::Item;

struct TestItem(FocusHandle);
impl EventEmitter<()> for TestItem {}
impl Focusable for TestItem {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}
impl Render for TestItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl Item for TestItem {
    type Event = ();
    fn tab_content_text(&self, _: &App) -> gpui::SharedString {
        "测试 Item".into()
    }
}

struct MockToolbarItem {
    selector: &'static str,
    width: Pixels,
    height: Pixels,
    location: PaneToolbarItemLocation,
    move_to_right_on_active: bool,
}

impl EventEmitter<PaneToolbarItemEvent> for MockToolbarItem {}

impl Render for MockToolbarItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let selector = self.selector;
        div()
            .debug_selector(move || selector.into())
            .w(self.width)
            .h(self.height)
    }
}

impl PaneToolbarItemView for MockToolbarItem {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        if self.move_to_right_on_active && item.is_some() {
            PaneToolbarItemLocation::PrimaryRight
        } else {
            self.location
        }
    }
}

struct PaneToolbarHost(Entity<PaneToolbar>);
impl Render for PaneToolbarHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(320.0)).child(self.0.clone())
    }
}

#[gpui::test]
fn pane_toolbar_repositioning_height_and_action_gap(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 活动 Item 变化时，工具项按新位置重排。
    let toolbar = cx.new(|_| PaneToolbar::new());
    let active = cx.new(|cx| TestItem(cx.focus_handle()));
    cx.add_window_view(|window, cx| {
        let probe = cx.new(|_| MockToolbarItem {
            selector: "probe",
            width: px(20.0),
            height: px(20.0),
            location: PaneToolbarItemLocation::PrimaryLeft,
            move_to_right_on_active: true,
        });
        toolbar.update(cx, |tb, cx| tb.add_item(probe, window, cx));
        assert_eq!(
            toolbar.read(cx).items[0].1,
            PaneToolbarItemLocation::PrimaryLeft
        );
        toolbar.update(cx, |tb, cx| {
            tb.set_active_item(Some(&active as &dyn ItemHandle), window, cx)
        });
        assert_eq!(
            toolbar.read(cx).items[0].1,
            PaneToolbarItemLocation::PrimaryRight
        );
        PaneToolbarHost(toolbar.clone())
    });

    // 2. 单行工具栏高度为 row_height 加底部 S4 留白。
    let (_, visual) = cx.add_window_view(|window, cx| {
        let tb = cx.new(|_| PaneToolbar::new());
        let item = cx.new(|_| MockToolbarItem {
            selector: "input-sized-item",
            width: px(120.0),
            height: px(26.0),
            location: PaneToolbarItemLocation::PrimaryLeft,
            move_to_right_on_active: false,
        });
        tb.update(cx, |tb, cx| tb.add_item(item, window, cx));
        PaneToolbarHost(tb)
    });
    let (expected_total, expected_bottom) = visual.update(|window, cx| {
        let row_h = row_height(window, cx);
        let bottom = scale::to_pixels(scale::S4, window);
        (window.pixel_snap(row_h + bottom), window.pixel_snap(bottom))
    });
    let bar = visual
        .debug_bounds("pane-toolbar")
        .expect("单行工具栏应参与布局");
    let item = visual
        .debug_bounds("input-sized-item")
        .expect("工具项应参与布局");
    assert_eq!(bar.size.height, expected_total);
    assert!(f32::from(bar.bottom() - item.bottom()) >= f32::from(expected_bottom) - 0.5);

    // 3. 右侧可见工具项之间使用统一的 BAR_ACTION_GAP。
    let second = cx.new(|_| MockToolbarItem {
        selector: "right-second",
        width: px(24.0),
        height: px(20.0),
        location: PaneToolbarItemLocation::Hidden,
        move_to_right_on_active: false,
    });
    let second_for_view = second.clone();
    let (_, visual) = cx.add_window_view(|window, cx| {
        let tb = cx.new(|_| PaneToolbar::new());
        let first = cx.new(|_| MockToolbarItem {
            selector: "right-first",
            width: px(24.0),
            height: px(20.0),
            location: PaneToolbarItemLocation::PrimaryRight,
            move_to_right_on_active: false,
        });
        tb.update(cx, |tb, cx| {
            tb.add_item(first, window, cx);
            tb.add_item(second_for_view, window, cx);
        });
        PaneToolbarHost(tb)
    });
    assert!(visual.debug_bounds("right-second").is_none());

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
    let expected_gap = visual.update(|window, _| scale::to_pixels(zcv_ui::BAR_ACTION_GAP, window));
    let actual_gap = second.left() - first.right();
    assert!(
        (f32::from(actual_gap) - f32::from(expected_gap)).abs() <= 1.0,
        "右侧工具项间距期望 {expected_gap:?}，实际 {actual_gap:?}"
    );
}
