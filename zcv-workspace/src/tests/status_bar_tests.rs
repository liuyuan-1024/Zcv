use std::sync::Arc;

use gpui::{Empty, Pixels, TestAppContext, VisualTestContext, px, size};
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
    width: Pixels,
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

fn setup_status_bar(
    cx: &mut TestAppContext,
    width: f32,
    configure: impl FnOnce(&mut StatusBar, &mut Context<StatusBar>) + 'static,
) -> (&mut VisualTestContext, Pixels) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let (_, visual) = cx.add_window_view(move |window, cx| {
        let workspace = cx.new(|cx| empty_workspace(Arc::new(LanguageRegistry::new()), window, cx));
        let pane = workspace.read(cx).active_pane().clone();
        let bar = cx.new(|cx| StatusBar::new(pane, cx));
        bar.update(cx, configure);
        StatusBarHost {
            bar,
            _workspace: workspace,
        }
    });
    let window = *visual.windows().last().unwrap();
    visual.simulate_window_resize(window, size(px(width), px(200.0)));
    visual.run_until_parked();
    let gap = visual.update(|window, _| scale::to_pixels(BAR_ACTION_GAP, window));
    (visual, gap)
}

#[gpui::test]
fn activity_indicator_uses_full_available_middle_width_without_truncating_early(
    cx: &mut TestAppContext,
) {
    let progress = cx.new(|_| {
        Some("Receiving objects: 84% (12345/14696), 128.40 MiB | 12.34 MiB/s — ".repeat(4))
    });
    let progress_for_bar = progress.clone();
    let (visual, gap) = setup_status_bar(cx, 1000.0, move |bar, cx| {
        let left_btn = cx.new(|_| FixedStatusItem::new("left-btn", 80.0, true));
        let right_btn = cx.new(|_| FixedStatusItem::new("right-btn", 80.0, true));
        let indicator = cx
            .new(|cx| ActivityIndicator::new(vec![Box::new(ProgressSource(progress_for_bar))], cx));
        bar.add_left_item(left_btn, cx);
        bar.add_left_item(indicator, cx);
        bar.add_right_item(right_btn, cx);
    });

    let left_btn = visual.debug_bounds("left-btn").unwrap();
    let right_btn = visual.debug_bounds("right-btn").unwrap();
    let indicator = visual
        .debug_bounds("workspace-background-task")
        .expect("长进度提示应显示");
    assert_eq!(left_btn.size.width, px(80.0));
    assert_eq!(right_btn.size.width, px(80.0));
    assert!(
        indicator.right() > px(500.0),
        "长进度提示应突破 50% 中线延展"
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

    // 切换短文本、隐藏与重新显示。
    progress.update(visual, |s, cx| {
        *s = Some("3/10".into());
        cx.notify();
    });
    visual.run_until_parked();
    let short = visual.debug_bounds("workspace-background-task").unwrap();
    assert!(short.size.width < px(250.0), "短进度提示不应占满中间空白");

    progress.update(visual, |s, cx| {
        *s = None;
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("workspace-background-task").is_none());

    progress.update(visual, |s, cx| {
        *s = Some("恢复任务".into());
        cx.notify();
    });
    visual.run_until_parked();
    assert!(visual.debug_bounds("workspace-background-task").is_some());
}

#[gpui::test]
fn hidden_status_items_do_not_add_extra_gaps_between_buttons(cx: &mut TestAppContext) {
    let toggleable = cx.new(|_| FixedStatusItem::new("right-mid", 60.0, false));
    let toggleable_for_bar = toggleable.clone();
    let (visual, gap) = setup_status_bar(cx, 900.0, move |bar, cx| {
        for (sel, vis) in [("left-a", true), ("left-hidden", false), ("left-b", true)] {
            bar.add_left_item(cx.new(|_| FixedStatusItem::new(sel, 40.0, vis)), cx);
        }
        bar.add_right_item(cx.new(|_| FixedStatusItem::new("right-a", 40.0, true)), cx);
        bar.add_right_item(toggleable_for_bar, cx);
        bar.add_right_item(
            cx.new(|_| FixedStatusItem::new("right-hidden", 40.0, false)),
            cx,
        );
        bar.add_right_item(cx.new(|_| FixedStatusItem::new("right-b", 40.0, true)), cx);
    });

    let b = |visual: &mut VisualTestContext, sel| visual.debug_bounds(sel).unwrap();
    assert_gap(
        b(visual, "left-b").left() - b(visual, "left-a").right(),
        gap,
        "左侧隐藏项不应产生额外间距",
    );
    assert_gap(
        b(visual, "right-b").left() - b(visual, "right-a").right(),
        gap,
        "右侧隐藏项不应产生额外间距",
    );

    toggleable.update(visual, |item, cx| {
        item.visible = true;
        cx.notify();
    });
    visual.run_until_parked();
    assert_gap(
        b(visual, "right-mid").left() - b(visual, "right-a").right(),
        gap,
        "right-a 与 right-mid 间距",
    );
    assert_gap(
        b(visual, "right-b").left() - b(visual, "right-mid").right(),
        gap,
        "right-mid 与 right-b 间距",
    );
}
