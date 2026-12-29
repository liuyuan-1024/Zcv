use gpui::{Bounds, point, px, size};

use super::*;

fn viewport(scroll_y: f32) -> CursorViewport {
    CursorViewport {
        text_bounds: Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0))),
        scroll: point(px(0.0), px(scroll_y)),
        line_height: px(20.0),
        em_advance: px(8.0),
    }
}

fn bounds(x: f32, y: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(2.0), px(20.0)))
}

fn step(
    anim: &mut CursorAnimation,
    offset: usize,
    x: f32,
    y: f32,
    scroll_y: f32,
    now: Instant,
) -> Option<Bounds<Pixels>> {
    anim.update(
        MultiBufferOffset::new(offset),
        bounds(x, y),
        viewport(scroll_y),
        now,
    )
}

#[test]
fn initial_snap_and_move_lengths() {
    let now = Instant::now();
    let mut anim = CursorAnimation::default();
    assert!(step(&mut anim, 0, 0.0, 0.0, 0.0, now).is_none());

    // 单格水平移动：短时长、从旧位置起步并在过渡中推进。
    let start = step(&mut anim, 10, 8.0, 0.0, 0.0, now).expect("移动开始时应绘制旧位置");
    assert_eq!(
        (f32::from(start.left()), f32::from(start.top())),
        (0.0, 0.0)
    );
    assert!((anim.animation_length - SHORT_ANIMATION_LENGTH_SECONDS).abs() < f32::EPSILON);

    let middle = step(
        &mut anim,
        10,
        8.0,
        0.0,
        0.0,
        now + Duration::from_millis(16),
    )
    .expect("过渡中应继续绘制动画光标");
    assert!(f32::from(middle.left()) > 0.0 && f32::from(middle.left()) < 8.0);

    // 纵向跨行移动：长时长。
    let mut vert = CursorAnimation::default();
    step(&mut vert, 0, 0.0, 0.0, 0.0, now);
    step(&mut vert, 10, 0.0, 20.0, 0.0, now);
    assert!((vert.animation_length - ANIMATION_LENGTH_SECONDS).abs() < f32::EPSILON);
}

#[test]
fn cursor_trajectory_is_stable_across_frame_intervals() {
    let start = Instant::now();
    let target = Bounds::new(point(px(80.), px(40.)), size(px(10.), px(28.)));
    for interval_ms in [8, 16, 32] {
        let mut anim = CursorAnimation::default();
        step(&mut anim, 0, 0., 0., 0., start);
        let mut drawn = None;
        for frame in 0..=32 / interval_ms {
            drawn = anim.update(
                MultiBufferOffset::new(1),
                target,
                viewport(0.),
                start + Duration::from_millis(frame * interval_ms),
            );
        }
        let rect = drawn.expect("长跳变在 32 ms 时仍应绘制动画");
        for (actual, expected) in [
            (rect.left(), 21.84555),
            (rect.top(), 10.92278),
            (rect.size.width, 4.18456),
            (rect.size.height, 22.18456),
        ] {
            assert!(
                (f32::from(actual) - expected).abs() < 0.001,
                "帧间隔 {interval_ms} ms，实际 {actual:?}，预期 {expected}"
            );
        }
    }
}

#[test]
fn retarget_preserves_momentum_and_long_move_resets_velocity() {
    let now = Instant::now();
    let mut anim = CursorAnimation::default();
    step(&mut anim, 0, 0.0, 0.0, 0.0, now);
    step(&mut anim, 1, 8.0, 0.0, 0.0, now);
    let halfway = now + Duration::from_millis(16);
    step(&mut anim, 1, 8.0, 0.0, 0.0, halfway);
    let velocity = anim.springs[0].velocity;
    assert_ne!(velocity, 0.0, "半途应已有速度");

    // 同一时刻短移动重定向：保留弹簧速度。
    step(&mut anim, 2, 16.0, 0.0, 0.0, halfway);
    assert_eq!(anim.springs[0].velocity, velocity);
    let drawn = step(
        &mut anim,
        2,
        16.0,
        0.0,
        0.0,
        halfway + Duration::from_millis(16),
    )
    .unwrap();
    assert!((f32::from(drawn.left()) - 8.72696).abs() < 0.001);

    // 跨行长跳变：收敛后起步清零速度。
    let mut long = CursorAnimation::default();
    step(&mut long, 0, 0.0, 0.0, 0.0, now);
    step(&mut long, 1, 8.0, 0.0, 0.0, now);
    for frame in 1..10 {
        step(
            &mut long,
            1,
            8.0,
            0.0,
            0.0,
            now + Duration::from_millis(frame * 16),
        );
    }
    assert!(!long.active, "短移动应已收敛");
    step(
        &mut long,
        2,
        8.0,
        20.0,
        0.0,
        now + Duration::from_millis(200),
    );
    assert_eq!(long.springs[0].velocity, 0.0);
    assert_eq!(long.springs[1].velocity, 0.0);
}

#[test]
fn continuous_short_input_does_not_accumulate_lag() {
    let start = Instant::now();
    let interval = Duration::from_millis(30);
    let frame = Duration::from_micros(16_667);
    let mut anim = CursorAnimation::default();
    step(&mut anim, 0, 0.0, 0.0, 0.0, start);

    let (mut offset, mut next_key, mut time, mut max_lag) =
        (0usize, start + interval, start, 0.0f32);
    let end = start + interval * 20;
    while time <= end {
        if time >= next_key && offset < 20 {
            offset += 1;
            next_key += interval;
        }
        let target_x = offset as f32 * 8.0;
        step(&mut anim, offset, target_x, 0.0, 0.0, time);
        let drawn_x = f32::from(anim.current.unwrap().left());
        max_lag = max_lag.max((target_x - drawn_x).max(0.0));
        time += frame;
    }

    assert!(max_lag <= 8.0 + 0.01, "峰值滞后应不超过一格：{max_lag}");
    let mut settle = time;
    for _ in 0..20 {
        settle += frame;
        step(&mut anim, offset, offset as f32 * 8.0, 0.0, 0.0, settle);
    }
    assert!(!anim.active, "停止输入后应收敛");
    assert_eq!(f32::from(anim.current.unwrap().left()), offset as f32 * 8.0);
}

#[test]
fn scrolling_snapping_invalid_geometry_and_clear() {
    let now = Instant::now();

    // 1. 滚动平移活动光标而不重启。
    let mut anim = CursorAnimation::default();
    step(&mut anim, 0, 0.0, 0.0, 0.0, now);
    step(&mut anim, 1, 8.0, 0.0, 0.0, now);
    let t1 = now + Duration::from_millis(16);
    let before = step(&mut anim, 1, 8.0, 0.0, 0.0, t1).unwrap();
    let after = step(&mut anim, 1, 8.0, -20.0, 20.0, t1).unwrap();
    assert_eq!(after.left(), before.left());
    assert_eq!(after.top(), before.top() - px(20.0));

    // 2. 光标偏移未变时几何变化直接吸附。
    let mut snap = CursorAnimation::default();
    step(&mut snap, 0, 0.0, 0.0, 0.0, now);
    assert!(step(&mut snap, 0, 10.0, 0.0, 0.0, now).is_none());
    assert!(!snap.active);

    // 3. 布局尺寸变化时即使动画进行中也直接吸附。
    let mut resized = CursorAnimation::default();
    step(&mut resized, 0, 0.0, 0.0, 0.0, now);
    step(&mut resized, 1, 8.0, 0.0, 0.0, now);
    let shrunk = CursorViewport {
        text_bounds: Bounds::new(point(px(0.0), px(0.0)), size(px(700.0), px(600.0))),
        ..viewport(0.0)
    };
    assert!(
        resized
            .update(MultiBufferOffset::new(1), bounds(8.0, 0.0), shrunk, t1)
            .is_none()
    );
    assert!(!resized.active);

    // 4. 非法零宽几何清空动画；clear 遗忘全部状态。
    let mut invalid = CursorAnimation::default();
    step(&mut invalid, 0, 0.0, 0.0, 0.0, now);
    let zero_width = Bounds::new(point(px(0.0), px(0.0)), size(px(0.0), px(20.0)));
    assert!(
        invalid
            .update(MultiBufferOffset::new(0), zero_width, viewport(0.0), now)
            .is_none()
    );
    assert!(invalid.target.is_none() && invalid.current.is_none());

    let mut cleared = CursorAnimation::default();
    step(&mut cleared, 0, 0.0, 0.0, 0.0, now);
    step(&mut cleared, 1, 8.0, 0.0, 0.0, now);
    cleared.clear();
    assert!(cleared.target.is_none() && cleared.current.is_none() && !cleared.active);
}
