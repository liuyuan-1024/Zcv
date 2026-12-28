use std::time::{Duration, Instant};

use gpui::{Context, Render, ScrollHandle, TestAppContext, Window, div, prelude::*, px};

use super::{Tab, TabBar, TabIndicatorState, advance_indicator};

#[test]
fn tab_indicator_snaps_on_first_selection_and_slides_with_gpui_spring() {
    let mut state = TabIndicatorState::default();
    let t0 = Instant::now();

    // 首次选中直接落位，不触发动画。
    let (pos, animating) =
        advance_indicator(&mut state, Some(1), Some((px(4.0), px(80.0))), t0, false);
    assert_eq!(pos, Some((px(4.0), px(80.0))));
    assert!(!animating);

    // 切换到第二个标签：起始帧从旧位置出发并请求动画帧。
    let (start_pos, animating) =
        advance_indicator(&mut state, Some(2), Some((px(88.0), px(120.0))), t0, false);
    assert_eq!(start_pos, Some((px(4.0), px(80.0))));
    assert!(animating);

    // 过渡中点：弹簧平滑推进位置与宽度并带有正向速度。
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
    assert!(state.x.velocity > 0.0);
    assert!(animating);

    // 足够长时间后弹簧收敛到目标位置并停止请求帧。
    let end_time = mid_time + Duration::from_millis(500);
    let (end_pos, animating) = advance_indicator(
        &mut state,
        Some(2),
        Some((px(88.0), px(120.0))),
        end_time,
        false,
    );
    assert_eq!(end_pos, Some((px(88.0), px(120.0))));
    assert!(!animating);
}

#[test]
fn tab_indicator_preserves_position_and_velocity_when_redirected_mid_flight() {
    let mut state = TabIndicatorState::default();
    let t0 = Instant::now();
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
    let mid_pos = mid_pos.expect("中点应有当前位置");
    let mid_velocity = state.x.velocity;
    assert!(mid_velocity > 0.0);

    // 动画中途切往第三个标签：保留当前位置与速度，不回弹重启。
    let (redirect_start, animating) = advance_indicator(
        &mut state,
        Some(3),
        Some((px(200.0), px(140.0))),
        mid_time,
        false,
    );
    assert_eq!(redirect_start, Some(mid_pos));
    assert_eq!(state.x.velocity, mid_velocity);
    assert!(animating);
}

#[test]
fn tab_indicator_snaps_on_same_tab_resize_and_reduce_motion() {
    let mut state = TabIndicatorState::default();
    let t0 = Instant::now();
    advance_indicator(&mut state, Some(1), Some((px(10.0), px(80.0))), t0, false);

    // 同一标签重排或宽度变化不触发新动画。
    let (pos, animating) =
        advance_indicator(&mut state, Some(1), Some((px(50.0), px(96.0))), t0, false);
    assert_eq!(pos, Some((px(50.0), px(96.0))));
    assert!(!animating);

    // 开启 reduce_motion 时切换标签直接瞬移。
    let (pos, animating) =
        advance_indicator(&mut state, Some(2), Some((px(160.0), px(90.0))), t0, true);
    assert_eq!(pos, Some((px(160.0), px(90.0))));
    assert!(!animating);
}

struct TabBarAnimationHost {
    active: usize,
    scroll_handle: ScrollHandle,
}

impl Render for TabBarAnimationHost {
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

#[gpui::test]
fn tab_bar_renders_and_switches_active_tab_cleanly(cx: &mut TestAppContext) {
    let (host, visual) = cx.add_window_view(|_, _| TabBarAnimationHost {
        active: 0,
        scroll_handle: ScrollHandle::new(),
    });
    visual.refresh().unwrap();
    let (tab0, tab2) = visual.read_entity(&host, |host, _| {
        (
            host.scroll_handle
                .bounds_for_item(0)
                .expect("ScrollHandle 应记录第 0 个标签的布局边界"),
            host.scroll_handle
                .bounds_for_item(2)
                .expect("ScrollHandle 应记录第 2 个标签的布局边界"),
        )
    });
    assert!(tab0.size.width > px(0.0) && tab0.size.height > px(0.0));
    assert!(tab2.origin.x > tab0.origin.x);

    visual.update(|_, cx| {
        host.update(cx, |host, cx| {
            host.active = 2;
            cx.notify();
        });
    });
    visual.refresh().unwrap();
    visual.executor().advance_clock(Duration::from_millis(60));
    visual.refresh().unwrap();
    visual.executor().advance_clock(Duration::from_millis(500));
    visual.refresh().unwrap();
}
