//! 状态栏后台活动指示器。

use std::rc::Rc;

use gpui::{Empty, Render, Subscription, Window, div, prelude::*};
use zcv_activity::{ActivityChanged, ActivityPhase, ActivitySource, BackgroundActivity};
use zcv_theme::color;
use zcv_ui::{
    BAR_ACTION_GAP, Button, ButtonSize, Clickable, ProgressIndicator, ProgressMode, TooltipSpec,
};

use crate::{ItemHandle, StatusItemView};

pub struct ActivityIndicator {
    sources: Vec<Box<dyn ActivitySource>>,
    _subscriptions: Vec<Subscription>,
}

impl ActivityIndicator {
    /// 按来源顺序选择主活动。
    pub fn new(sources: Vec<Box<dyn ActivitySource>>, cx: &mut Context<Self>) -> Self {
        let indicator = cx.weak_entity();
        let changed: ActivityChanged = Rc::new(move |cx| {
            let _ = indicator.update(cx, |_, cx| cx.notify());
        });
        let subscriptions = sources
            .iter()
            .map(|source| source.observe(changed.clone(), cx))
            .collect();
        Self {
            sources,
            _subscriptions: subscriptions,
        }
    }
}

impl StatusItemView for ActivityIndicator {
    fn set_active_pane_item(&mut self, _: Option<&dyn ItemHandle>, _: &mut Context<Self>) {}
}

impl Render for ActivityIndicator {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut activities = Vec::new();
        for source in &self.sources {
            source.collect(&mut activities, cx);
        }
        let mut activities = activities.into_iter();
        let Some(primary) = activities.next() else {
            return Empty.into_any_element();
        };
        let label = activity_label(&primary);
        let mut lines = vec![label.clone()];
        lines.extend(activities.map(|activity| activity_label(&activity)));
        let remaining = lines.len() - 1;
        let BackgroundActivity {
            progress,
            detail,
            cancel,
            ..
        } = primary;
        lines.extend(detail.map(|detail| detail.to_string()));

        let mut message = label;
        if let Some(progress) = progress.and_then(|read| read()) {
            lines.push(progress.clone());
            message.push_str(" · ");
            message.push_str(&progress);
        }
        let mut content = div()
            .min_w_0()
            .flex()
            .items_center()
            .child(div().min_w_0().truncate().child(message));
        if remaining > 0 {
            content = content.child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(format!("（另有 {remaining} 项）")),
            );
        }
        let indicator = Clickable::new("activity-indicator")
            .flex_shrink()
            .tooltip(TooltipSpec::from_lines(lines))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(BAR_ACTION_GAP)
                    .text_color(color::current(cx).text_muted)
                    .child(ProgressIndicator::new(
                        "activity-progress",
                        ProgressMode::Indeterminate,
                    ))
                    .child(content),
            );
        let cancel_button = cancel.map(|cancel| {
            Button::icon(
                "activity-indicator-cancel",
                "icons/close.svg",
                ButtonSize::Compact,
            )
            .label("取消任务")
            .on_click(move |_, _, cx| cancel(cx))
        });
        div()
            .debug_selector(|| "workspace-background-task".into())
            .min_w_0()
            .max_w_full()
            .flex()
            .items_center()
            .gap(BAR_ACTION_GAP)
            .child(indicator)
            .children(cancel_button)
            .into_any_element()
    }
}

fn activity_label(activity: &BackgroundActivity) -> String {
    let name = &activity.name;
    match activity.phase {
        ActivityPhase::Queued => format!("等待{name}…"),
        ActivityPhase::Running => format!("正在{name}"),
        ActivityPhase::Cancelling => format!("正在取消{name}…"),
        ActivityPhase::Confirming => format!("正在确认{name}结果…"),
    }
}
