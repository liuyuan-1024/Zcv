use std::{cell::Cell, rc::Rc, thread, time::Duration};

use gpui::{
    AppContext, Context, Entity, Modifiers, MouseButton, Render, TestAppContext, VisualTestContext,
    Window, div, point, prelude::*, px,
};
use zcv_theme::color;

use super::{MINIMUM_RESUME_DURATION, PERSISTENT_BORDER_TINT, ToastAction, ToastKind, ToastLayer};

fn step_frame(cx: &mut VisualTestContext, sleep_ms: u64) {
    thread::sleep(Duration::from_millis(sleep_ms));
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

#[gpui::test]
fn temporary_toast_countdown_pauses_and_resumes_without_jumping(cx: &mut TestAppContext) {
    let (layer, cx) = cx.add_window_view(|_, _| ToastLayer::default());
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let id = layer.update(cx, |layer, cx| {
        let id = layer.show(
            ToastKind::Info,
            "临时提示",
            vec![],
            Some(Duration::from_secs(1)),
            cx,
        );
        layer.show(ToastKind::Info, "常驻提示", vec![], None, cx);
        id
    });
    assert!(cx.debug_bounds("toast-countdown-0").is_some());
    assert!(cx.debug_bounds("toast-countdown-1").is_none());
    let fraction = |layer: &ToastLayer, cx: &gpui::App| {
        layer.toasts[0]
            .countdown
            .as_ref()
            .expect("临时提示应有倒计时")
            .fraction_at(cx.background_executor().now())
    };

    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(750));
    assert_eq!(cx.read_entity(&layer, fraction), 0.25);
    layer.update(cx, |layer, cx| layer.pause_dismiss_timer(id, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(2));
    assert_eq!(cx.read_entity(&layer, fraction), 0.25);

    layer.update(cx, |layer, cx| {
        layer.start_dismiss_timer(id, MINIMUM_RESUME_DURATION, cx)
    });
    assert_eq!(cx.read_entity(&layer, fraction), 0.25);
    cx.run_until_parked();
    cx.executor().advance_clock(MINIMUM_RESUME_DURATION / 2);
    assert_eq!(cx.read_entity(&layer, fraction), 0.125);
    cx.executor().advance_clock(MINIMUM_RESUME_DURATION / 2);
    cx.run_until_parked();
    assert!(cx.debug_bounds("toast-countdown-0").is_none());
    assert!(cx.debug_bounds("toast-1").is_some());
}

#[gpui::test]
fn toast_borders_lifetimes_and_independent_expiration(cx: &mut TestAppContext) {
    // 仅常驻提示带语义色边框混合。
    let layer = cx.new(|_| ToastLayer::default());
    layer.update(cx, |layer, cx| {
        for kind in [
            ToastKind::Success,
            ToastKind::Info,
            ToastKind::Warning,
            ToastKind::Error,
        ] {
            let temp = layer.show(kind, "临时提示", vec![], Some(Duration::from_secs(8)), cx);
            layer.pause_dismiss_timer(temp, cx);
            layer.show(kind, "常驻提示", vec![], None, cx);
        }
    });
    cx.read_entity(&layer, |layer, cx| {
        let colors = color::current(cx);
        let expected = [
            colors.status_success,
            colors.status_info,
            colors.status_warning,
            colors.status_error,
        ];
        assert_eq!(layer.toasts.len(), expected.len() * 2);
        for ([temp, persistent], status_color) in
            layer.toasts.as_chunks::<2>().0.iter().zip(expected)
        {
            let (_, _, temp_border) = temp.appearance(colors);
            let (_, icon_color, persistent_border) = persistent.appearance(colors);
            assert_eq!(temp_border, colors.border);
            assert_eq!(icon_color, status_color);
            assert_eq!(
                persistent_border,
                colors
                    .border
                    .blend(status_color.opacity(PERSISTENT_BORDER_TINT))
            );
            assert_ne!(persistent_border, temp_border);
        }
    });

    // 多条提示保持各自操作与生命周期，跨实例 hide 不影响本实例。
    let layer = cx.new(|_| ToastLayer::default());
    let (first, second, persistent) = layer.update(cx, |layer, cx| {
        let first = layer.show(
            ToastKind::Info,
            "第一条",
            vec![],
            Some(Duration::from_secs(5)),
            cx,
        );
        let second = layer.show(
            ToastKind::Error,
            "第二条",
            vec![
                ToastAction::new("覆盖", |_, _| {}),
                ToastAction::new("还原", |_, _| {}),
                ToastAction::new("取消", |_, _| {}),
            ],
            None,
            cx,
        );
        let persistent = layer.show(ToastKind::Info, "第三条", vec![], None, cx);
        (first, second, persistent)
    });
    cx.read_entity(&layer, |l, _| {
        assert_eq!((l.toasts.len(), l.toasts[1].actions.len()), (3, 3));
    });
    layer.update(cx, |l, cx| l.hide(second, cx));
    cx.read_entity(&layer, |l, _| {
        assert_eq!(
            l.toasts.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![first, persistent]
        );
    });
    let other_layer = cx.new(|_| ToastLayer::default());
    let other_id = other_layer.update(cx, |l, cx| {
        l.show(ToastKind::Info, "其他", vec![], None, cx)
    });
    layer.update(cx, |l, cx| l.hide(other_id, cx));
    cx.read_entity(&layer, |l, _| assert_eq!(l.toasts.len(), 2));

    // 定时提示各自过期，暂停的提示在恢复后才过期，常驻提示始终保留。
    let layer = cx.new(|_| ToastLayer::default());
    let (first, second, persistent) = layer.update(cx, |layer, cx| {
        let first = layer.show(
            ToastKind::Info,
            "第一条",
            vec![],
            Some(Duration::from_secs(2)),
            cx,
        );
        let second = layer.show(
            ToastKind::Info,
            "第二条",
            vec![],
            Some(Duration::from_secs(1)),
            cx,
        );
        let persistent = layer.show(ToastKind::Error, "常驻", vec![], None, cx);
        (first, second, persistent)
    });
    layer.update(cx, |l, cx| l.pause_dismiss_timer(first, cx));
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    cx.read_entity(&layer, |l, _| {
        assert_eq!(
            l.toasts.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![first, persistent]
        );
        assert!(!l.toasts.iter().any(|t| t.id == second));
    });
    layer.update(cx, |l, cx| {
        l.start_dismiss_timer(first, MINIMUM_RESUME_DURATION, cx)
    });
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    cx.read_entity(&layer, |l, _| {
        assert_eq!(
            l.toasts.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![persistent]
        );
    });
}

#[gpui::test]
fn toast_stack_animation_pushes_older_toasts_smoothly(cx: &mut TestAppContext) {
    // 1. 新提示从下方出现并逐帧将旧提示向上推。
    let (layer, visual) = cx.add_window_view(|_, _| ToastLayer::default());
    layer.update(visual, |l, cx| {
        l.show(ToastKind::Info, "旧提示", vec![], None, cx);
    });
    let old_before = visual.debug_bounds("toast-0").expect("旧提示应显示");
    assert!(old_before.size.height > px(40.0), "首条提示不应被裁剪");
    assert!(old_before.bottom() <= visual.update(|w, _| w.bounds()).bottom());

    layer.update(visual, |l, cx| {
        l.show(ToastKind::Info, "新提示", vec![], None, cx);
    });
    let old_start = visual.debug_bounds("toast-0").unwrap();
    assert!(old_before.top() - old_start.top() < px(16.0));
    step_frame(visual, 100);
    let old_mid = visual.debug_bounds("toast-0").unwrap();
    step_frame(visual, 250);
    let old_after = visual.debug_bounds("toast-0").unwrap();
    let new = visual.debug_bounds("toast-1").unwrap();
    assert!(old_start.top() > old_mid.top() && old_mid.top() > old_after.top());
    assert!(old_after.top() < old_before.top() && old_after.bottom() < new.top());

    // 2. 多行高提示按实际测量高度推动旧提示。
    let (layer, visual) = cx.add_window_view(|_, _| ToastLayer::default());
    layer.update(visual, |l, cx| {
        l.show(ToastKind::Info, "旧提示", vec![], None, cx);
    });
    let old_before = visual.debug_bounds("toast-0").unwrap();
    layer.update(visual, |l, cx| {
        l.show(
            ToastKind::Error,
            "这条提示有多行内容，需要在固定宽度内自动换行，同时还要容纳多个操作按钮。文件在磁盘上发生了变化，请检查当前编辑内容后再决定如何处理。",
            vec![
                ToastAction::new("覆盖磁盘文件", |_, _| {}),
                ToastAction::new("还原当前内容", |_, _| {}),
                ToastAction::new("稍后处理", |_, _| {}),
            ],
            None,
            cx,
        );
    });
    let old_start = visual.debug_bounds("toast-0").unwrap();
    let tall_start = visual.debug_bounds("toast-1").unwrap();
    assert!(tall_start.size.height > old_start.size.height);
    assert!((old_start.top() - old_before.top()).abs() < px(2.0));
    step_frame(visual, 350);
    let old_after = visual.debug_bounds("toast-0").unwrap();
    let tall_after = visual.debug_bounds("toast-1").unwrap();
    assert!(old_after.top() < old_before.top() && old_after.bottom() < tall_after.top());

    // 3. 连续弹出不跳变，关闭最新提示不重播入场动画。
    let (layer, visual) = cx.add_window_view(|_, _| ToastLayer::default());
    layer.update(visual, |l, cx| {
        l.show(ToastKind::Info, "第一条", vec![], None, cx);
    });
    assert!(visual.debug_bounds("toast-0").is_some());
    layer.update(visual, |l, cx| {
        l.show(ToastKind::Info, "第二条", vec![], None, cx);
    });
    assert!(visual.debug_bounds("toast-1").is_some());
    step_frame(visual, 100);
    let before_third = visual.debug_bounds("toast-0").unwrap();
    let newest = layer.update(visual, |l, cx| {
        l.show(ToastKind::Info, "第三条", vec![], None, cx)
    });
    let after_third = visual.debug_bounds("toast-0").unwrap();
    assert!((after_third.top() - before_third.top()).abs() < px(2.0));

    layer.update(visual, |l, cx| l.hide(newest, cx));
    let after_close = visual.debug_bounds("toast-0").unwrap();
    step_frame(visual, 350);
    assert_eq!(
        after_close.top(),
        visual.debug_bounds("toast-0").unwrap().top(),
        "关闭提示不应重播入场动画"
    );
}

#[gpui::test]
fn toast_stack_overflow_actions_hit_isolation_and_shadow_padding(cx: &mut TestAppContext) {
    // 1. 溢出时最新提示保持在窗口内。
    let (layer, visual) = cx.add_window_view(|_, _| ToastLayer::default());
    visual.update(|_, cx| cx.set_reduce_motion(true));
    layer.update(visual, |l, cx| {
        for index in 0..12 {
            l.show(
                ToastKind::Info,
                format!("第 {index} 条提示"),
                vec![],
                None,
                cx,
            );
        }
    });
    let latest = visual.debug_bounds("toast-11").expect("最新提示应显示");
    let win = visual.update(|w, _| w.bounds());
    assert!(latest.top() >= win.top() && latest.bottom() <= win.bottom());

    // 2. 渲染全部操作按钮并仅关闭所选提示。
    let (layer, visual) = cx.add_window_view(|_, _| ToastLayer::default());
    visual.update(|_, cx| cx.set_reduce_motion(true));
    let chosen = Rc::new(Cell::new(None));
    layer.update(visual, |l, cx| {
        l.show(ToastKind::Info, "已有提示", vec![], None, cx);
        let actions = ["覆盖", "还原", "取消"]
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                let chosen = chosen.clone();
                ToastAction::new(label, move |_, _| chosen.set(Some(index)))
            })
            .collect();
        l.show(ToastKind::Error, "文件已改动", actions, None, cx);
    });
    assert!(visual.debug_bounds("toast-0").is_some());
    visual.run_until_parked();
    let [first, second, third] = ["toast-action-1-0", "toast-action-1-1", "toast-action-1-2"]
        .map(|id| visual.debug_bounds(id).unwrap());
    assert!(first.left() < second.left() && second.left() < third.left());
    visual.simulate_click(second.center(), Modifiers::default());
    assert_eq!(chosen.get(), Some(1));
    assert!(visual.debug_bounds("toast-1").is_none());
    assert!(visual.debug_bounds("toast-0").is_some());

    // 3. 提示区阻止点击穿透，区外仍可操作工作区；四边内边距容纳气泡阴影。
    struct Host {
        layer: Entity<ToastLayer>,
        clicks: Rc<Cell<usize>>,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.clicks.clone();
            div()
                .size_full()
                .relative()
                .child(
                    div()
                        .size_full()
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            clicks.set(clicks.get() + 1)
                        }),
                )
                .child(self.layer.clone())
        }
    }
    let layer = cx.new(|_| ToastLayer::default());
    let clicks = Rc::new(Cell::new(0));
    let (_, visual) = cx.add_window_view(|_, _| Host {
        layer: layer.clone(),
        clicks: clicks.clone(),
    });
    layer.update(visual, |l, cx| {
        l.show(ToastKind::Info, "提示", vec![], None, cx)
    });
    let stack = visual.debug_bounds("toast-stack").unwrap();
    let bubble = visual.debug_bounds("toast-0").unwrap();
    visual.simulate_click(bubble.center(), Modifiers::default());
    assert_eq!(clicks.get(), 0, "提示内部点击不能穿透");
    visual.simulate_click(point(px(20.), px(20.)), Modifiers::default());
    assert_eq!(clicks.get(), 1, "提示以外仍应能操作工作区");

    let needs = visual.update(|_, cx| {
        zcv_theme::shadow::light(cx)
            .into_iter()
            .fold([0.0_f32; 4], |[l, r, t, b], s| {
                let reach = f32::from(s.blur_radius) + f32::from(s.spread_radius);
                let (ox, oy) = (f32::from(s.offset.x), f32::from(s.offset.y));
                [
                    l.max((reach - ox).max(0.0)),
                    r.max((reach + ox).max(0.0)),
                    t.max((reach - oy).max(0.0)),
                    b.max((reach + oy).max(0.0)),
                ]
            })
    });
    for (side, actual, need) in [
        ("左", bubble.left() - stack.left(), needs[0]),
        ("右", stack.right() - bubble.right(), needs[1]),
        ("顶", bubble.top() - stack.top(), needs[2]),
        ("底", stack.bottom() - bubble.bottom(), needs[3]),
    ] {
        assert!(
            f32::from(actual) >= need,
            "{side}侧内边距 ({actual:?}) 必须容纳气泡阴影 ({need}px)"
        );
    }
}
