use std::sync::Arc;

use gpui::{Empty, Pixels, TestAppContext, px, size};
use zcv_activity::{ActivityChanged, ActivityPhase, ActivitySource, BackgroundActivity};
use zcv_language::LanguageRegistry;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_theme::scale;

use super::*;
use crate::{ActivityIndicator, Workspace, test_support::empty_workspace};

fn assert_gap(actual: Pixels, expected: Pixels, context: &str) {
    assert!(
        (f32::from(actual) - f32::from(expected)).abs() <= 1.0,
        "{context}，期望 {expected:?}，实际 {actual:?}"
    );
}

struct StatusBarHost {
    bar: Entity<StatusBar>,
    _workspace: Entity<Workspace>,
}

impl Render for StatusBarHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().flex().flex_col().child(self.bar.clone())
    }
}

struct FixedStatusItem {
    selector: &'static str,
    width: gpui::Pixels,
    visible: bool,
}

impl FixedStatusItem {
    fn new(selector: &'static str, width: f32, visible: bool) -> Self {
        Self {
            selector,
            width: px(width),
            visible,
        }
    }

    fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.visible = visible;
        cx.notify();
    }
}

impl StatusItemView for FixedStatusItem {
    fn set_active_pane_item(&mut self, _: Option<&dyn ItemHandle>, _: &mut Context<Self>) {}
}

impl Render for FixedStatusItem {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return Empty.into_any_element();
        }
        let selector = self.selector;
        div()
            .debug_selector(move || selector.into())
            .flex_none()
            .w(self.width)
            .h(px(20.0))
            .into_any_element()
    }
}

struct ProgressSource(Entity<Option<String>>);

impl ActivitySource for ProgressSource {
    fn observe(&self, changed: ActivityChanged, cx: &mut App) -> Subscription {
        cx.observe(&self.0, move |_, cx| changed(cx))
    }

    fn collect(&self, activities: &mut Vec<BackgroundActivity>, cx: &App) {
        if let Some(progress) = self.0.read(cx).clone() {
            activities.push(
                BackgroundActivity::new("同步仓库", ActivityPhase::Running)
                    .with_progress(move || Some(progress.clone())),
            );
        }
    }
}

#[gpui::test]
fn activity_indicator_uses_full_available_middle_width_without_truncating_early(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    let progress = cx.new(|_| {
        Some("Receiving objects: 84% (12345/14696), 128.40 MiB | 12.34 MiB/s — ".repeat(4))
    });

    let (_, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let pane = workspace.read(cx).active_pane().clone();
        let bar = cx.new(|cx| StatusBar::new(pane, cx));
        let left_btn = cx.new(|_| FixedStatusItem::new("left-btn", 80.0, true));
        let right_btn = cx.new(|_| FixedStatusItem::new("right-btn", 80.0, true));
        let indicator = cx
            .new(|cx| ActivityIndicator::new(vec![Box::new(ProgressSource(progress.clone()))], cx));
        bar.update(cx, |bar, cx| {
            bar.add_left_item(left_btn, cx);
            bar.add_left_item(indicator, cx);
            bar.add_right_item(right_btn, cx);
        });
        StatusBarHost {
            bar,
            _workspace: workspace,
        }
    });

    let window = visual.windows()[0];
    visual.simulate_window_resize(window, size(px(1000.0), px(200.0)));
    visual.run_until_parked();

    let gap = visual.update(|window, _| scale::to_pixels(Bar::ACTION_GAP, window));
    let left_btn = visual.debug_bounds("left-btn").expect("左侧按钮应完成布局");
    let right_btn = visual
        .debug_bounds("right-btn")
        .expect("右侧按钮应完成布局");
    let indicator = visual
        .debug_bounds("workspace-background-task")
        .expect("长进度后台任务提示应显示");

    assert_eq!(left_btn.size.width, px(80.0), "左侧固定按钮不应被压缩");
    assert_eq!(right_btn.size.width, px(80.0), "右侧固定按钮不应被压缩");
    assert!(
        indicator.right() > px(500.0),
        "长进度提示应突破 50% 中线继续向右侧可用空间延展，实际右边界 {:?}",
        indicator.right()
    );
    assert_gap(
        indicator.left() - left_btn.right(),
        gap,
        "长进度提示左侧间距",
    );
    assert_gap(
        right_btn.left() - indicator.right(),
        gap,
        "长进度提示右侧间距",
    );

    // 切换为短文本时，热区应收缩至内容自然宽度，不铺满中间空白。
    progress.update(visual, |state, cx| {
        *state = Some("3/10".into());
        cx.notify();
    });
    visual.run_until_parked();
    let short_indicator = visual
        .debug_bounds("workspace-background-task")
        .expect("短进度后台任务提示应显示");
    assert!(
        short_indicator.size.width < px(250.0),
        "短进度提示不应占满中间空白，实际宽度 {:?}",
        short_indicator.size.width
    );

    // 活动结束时应隐藏；再次产生任务时应重新显示。
    progress.update(visual, |state, cx| {
        *state = None;
        cx.notify();
    });
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("workspace-background-task").is_none(),
        "无活动任务时指示器应隐藏"
    );

    progress.update(visual, |state, cx| {
        *state = Some("恢复任务".into());
        cx.notify();
    });
    visual.run_until_parked();
    assert!(
        visual.debug_bounds("workspace-background-task").is_some(),
        "再次产生任务时指示器应重新显示"
    );
}

#[gpui::test]
fn hidden_status_items_do_not_add_extra_gaps_between_buttons(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let languages = Arc::new(LanguageRegistry::new());
    let toggleable = cx.new(|_| FixedStatusItem::new("right-mid", 60.0, false));

    let (_, visual) = cx.add_window_view(|window, cx| {
        let workspace = cx.new(|cx| empty_workspace(languages, window, cx));
        let pane = workspace.read(cx).active_pane().clone();
        let bar = cx.new(|cx| StatusBar::new(pane, cx));
        let left_a = cx.new(|_| FixedStatusItem::new("left-a", 40.0, true));
        let left_hidden = cx.new(|_| FixedStatusItem::new("left-hidden", 40.0, false));
        let left_b = cx.new(|_| FixedStatusItem::new("left-b", 40.0, true));
        let right_a = cx.new(|_| FixedStatusItem::new("right-a", 40.0, true));
        let right_hidden = cx.new(|_| FixedStatusItem::new("right-hidden", 40.0, false));
        let right_b = cx.new(|_| FixedStatusItem::new("right-b", 40.0, true));
        bar.update(cx, |bar, cx| {
            bar.add_left_item(left_a, cx);
            bar.add_left_item(left_hidden, cx);
            bar.add_left_item(left_b, cx);
            bar.add_right_item(right_a, cx);
            bar.add_right_item(toggleable.clone(), cx);
            bar.add_right_item(right_hidden, cx);
            bar.add_right_item(right_b, cx);
        });
        StatusBarHost {
            bar,
            _workspace: workspace,
        }
    });

    let window = visual.windows()[0];
    visual.simulate_window_resize(window, size(px(900.0), px(200.0)));
    visual.run_until_parked();

    let gap = visual.update(|window, _| scale::to_pixels(Bar::ACTION_GAP, window));
    let left_a = visual.debug_bounds("left-a").expect("left-a 应存在");
    let left_b = visual.debug_bounds("left-b").expect("left-b 应存在");
    let right_a = visual.debug_bounds("right-a").expect("right-a 应存在");
    let right_b = visual.debug_bounds("right-b").expect("right-b 应存在");

    assert_gap(
        left_b.left() - left_a.right(),
        gap,
        "左侧隐藏项不应产生额外间距",
    );
    assert_gap(
        right_b.left() - right_a.right(),
        gap,
        "右侧隐藏项不应产生额外间距",
    );

    // 动态显示中间项后，两侧相邻按钮间距仍全部保持统一。
    toggleable.update(visual, |item, cx| item.set_visible(true, cx));
    visual.run_until_parked();
    let right_a = visual.debug_bounds("right-a").expect("right-a 应存在");
    let right_mid = visual.debug_bounds("right-mid").expect("right-mid 应显示");
    let right_b = visual.debug_bounds("right-b").expect("right-b 应存在");
    assert_gap(
        right_mid.left() - right_a.right(),
        gap,
        "right-a 与 right-mid 间距",
    );
    assert_gap(
        right_b.left() - right_mid.right(),
        gap,
        "right-mid 与 right-b 间距",
    );
}
