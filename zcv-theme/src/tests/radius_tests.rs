use gpui::{AbsoluteLength, TestAppContext, px};

use crate::{apply_theme, radius, scale, shadow};

fn default_px(length: AbsoluteLength) -> f32 {
    f32::from(length.to_pixels(px(scale::DEFAULT_UI_SIZE)))
}

#[test]
fn window_anchor_and_three_tier_derivation_match_even_pixel_grid() {
    let canvas = radius::inner(radius::WINDOW, scale::S6);
    let inner = radius::inner(canvas, scale::S4);
    let micro = radius::inner(inner, scale::S2);

    assert!((default_px(radius::WINDOW) - 16.0).abs() < 0.001);
    assert!((default_px(canvas) - 10.0).abs() < 0.001);
    assert!((default_px(inner) - 6.0).abs() < 0.001);
    assert!((default_px(micro) - 4.0).abs() < 0.001);
}

#[test]
fn radius_scales_with_rem_size() {
    let canvas = radius::inner(radius::WINDOW, scale::S6);
    let doubled = f32::from(canvas.to_pixels(px(scale::DEFAULT_UI_SIZE * 2.0)));
    assert!((doubled - 20.0).abs() < 0.001);
}

#[test]
fn inner_derives_concentric_radius_and_clamps_to_min() {
    let canvas = radius::inner(radius::WINDOW, scale::S6);
    let inner = radius::inner(canvas, scale::S4);

    assert!((default_px(radius::inner(canvas, scale::S4)) - 6.0).abs() < 0.001);
    assert!((default_px(radius::inner(inner, scale::S8)) - 2.0).abs() < 0.001);
}

#[gpui::test]
fn shadows_adapt_opacity_to_theme_appearance(cx: &mut TestAppContext) {
    let (dark_alpha, light_alpha) = cx.update(|cx| {
        apply_theme("dark", cx);
        let dark = shadow::medium(cx)[0].color.a;
        apply_theme("light", cx);
        let light = shadow::medium(cx)[0].color.a;
        (dark, light)
    });
    assert!(
        dark_alpha > light_alpha,
        "深色主题阴影透明度 ({dark_alpha}) 应高于浅色主题 ({light_alpha})"
    );
}
