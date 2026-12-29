use std::time::{Duration, Instant};

use gpui::{Context, Render, ScrollHandle, TestAppContext, Window, div, prelude::*, px};

use super::{Tab, TabBar, TabIndicatorState, advance_indicator};

#[test]
fn tab_indicator_spring_slide_redirect_and_snap_cases() {
    let mut state = TabIndicatorState::default();
    let t0 = Instant::now();

    // 首次选中直接落位，不触发动画。
    assert_eq!(
        advance_indicator(&mut state, Some(1), Some((px(4.0), px(80.0))), t0, false),
        (Some((px(4.0), px(80.0))), false)
    );
    // 切换标签从旧位置起跳并请求帧。
    assert_eq!(
        advance_indicator(&mut state, Some(2), Some((px(88.0), px(120.0))), t0, false),
        (Some((px(4.0), px(80.0))), true)
    );
    // 过渡中点：弹簧平滑推进且速度为正。
    let mid_time = t0 + Duration::from_millis(60);
    let (mid_pos, animating) = advance_indicator(
        &mut state,
        Some(2),
        Some((px(88.0), px(120.0))),
        mid_time,
        false,
    );
    let (mid_x, mid_w) = mid_pos.expect("中点应有插值位置");
    assert!(mid_x > px(4.0) && mid_x < px(88.0));
    assert!(mid_w > px(80.0) && mid_w < px(120.0));
    assert!(state.x.velocity > 0.0 && animating);

    // 足够长时间后收敛并停止请求帧。
    let end_time = mid_time + Duration::from_millis(500);
    assert_eq!(
        advance_indicator(
            &mut state,
            Some(2),
            Some((px(88.0), px(120.0))),
            end_time,
            false
        ),
        (Some((px(88.0), px(120.0))), false)
    );

    // 中途改向：保留当前位置与速度，不回弹重启。
    let mut state = TabIndicatorState::default();
    advance_indicator(&mut state, Some(1), Some((px(0.0), px(100.0))), t0, false);
    advance_indicator(&mut state, Some(2), Some((px(100.0), px(100.0))), t0, false);
    let mid_time = t0 + Duration::from_millis(50);
    let (mid_pos, _) = advance_indicator(
        &mut state,
        Some(2),
        Some((px(100.0), px(100.0))),
        mid_time,
        false,
    );
    let mid_velocity = state.x.velocity;
    assert!(mid_velocity > 0.0);
    let (redirect_start, animating) = advance_indicator(
        &mut state,
        Some(3),
        Some((px(200.0), px(140.0))),
        mid_time,
        false,
    );
    assert_eq!(
        (redirect_start, state.x.velocity, animating),
        (mid_pos, mid_velocity, true)
    );

    // 同标签尺寸变化与 reduce_motion 均直接瞬移。
    let mut state = TabIndicatorState::default();
    advance_indicator(&mut state, Some(1), Some((px(10.0), px(80.0))), t0, false);
    assert_eq!(
        advance_indicator(&mut state, Some(1), Some((px(50.0), px(96.0))), t0, false),
        (Some((px(50.0), px(96.0))), false)
    );
    assert_eq!(
        advance_indicator(&mut state, Some(2), Some((px(160.0), px(90.0))), t0, true),
        (Some((px(160.0), px(90.0))), false)
    );
}

#[gpui::test]
fn tab_bar_renders_and_switches_active_tab_cleanly(cx: &mut TestAppContext) {
    struct Host {
        active: usize,
        scroll_handle: ScrollHandle,
    }
    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let tabs = ["alpha.rs", "beta_long_name.rs", "gamma.rs"]
                .into_iter()
                .enumerate()
                .map(|(ix, title)| {
                    Tab::new(("tab", ix))
                        .selected(self.active == ix)
                        .managed_indicator()
                        .child(title)
                        .into_any_element()
                });
            div().w(px(400.0)).child(
                TabBar::new()
                    .track_scroll(&self.scroll_handle)
                    .active_tab(Some((self.active, self.active as u64)))
                    .render(cx, window, tabs),
            )
        }
    }

    let (host, visual) = cx.add_window_view(|_, _| Host {
        active: 0,
        scroll_handle: ScrollHandle::new(),
    });
    visual.refresh().unwrap();
    let (tab0, tab2) = visual.read_entity(&host, |h, _| {
        (
            h.scroll_handle.bounds_for_item(0).unwrap(),
            h.scroll_handle.bounds_for_item(2).unwrap(),
        )
    });
    assert!(tab0.size.width > px(0.0) && tab0.size.height > px(0.0));
    assert!(tab2.origin.x > tab0.origin.x);

    host.update(visual, |h, cx| {
        h.active = 2;
        cx.notify();
    });
    visual.refresh().unwrap();
    for ms in [60, 500] {
        visual.executor().advance_clock(Duration::from_millis(ms));
        visual.refresh().unwrap();
    }
}
