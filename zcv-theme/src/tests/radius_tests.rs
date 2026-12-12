use gpui::{AbsoluteLength, TestAppContext, WindowAppearance, px};

use crate::{apply_theme, radius, scale, shadow};

fn default_px(length: AbsoluteLength) -> f32 {
    f32::from(radius::to_pixels_at(length, px(scale::DEFAULT_UI_SIZE)))
}

#[test]
fn radius_tokens_match_even_pixel_grid_at_default_size() {
    assert!((default_px(radius::R0) - 0.0).abs() < 0.001);
    assert!((default_px(radius::R2) - 2.0).abs() < 0.001);
    assert!((default_px(radius::R4) - 4.0).abs() < 0.001);
    assert!((default_px(radius::R6) - 6.0).abs() < 0.001);
    assert!((default_px(radius::R8) - 8.0).abs() < 0.001);
    assert!((default_px(radius::R10) - 10.0).abs() < 0.001);
    assert!((default_px(radius::R12) - 12.0).abs() < 0.001);
}

#[test]
fn radius_scales_with_rem_size() {
    let doubled = f32::from(radius::to_pixels_at(
        radius::R6,
        px(scale::DEFAULT_UI_SIZE * 2.0),
    ));
    assert!((doubled - 12.0).abs() < 0.001);
}

#[test]
fn outer_derives_concentric_radius_and_clamps_to_max() {
    assert!((default_px(radius::outer(radius::R4, scale::S2)) - 6.0).abs() < 0.001);
    assert!((default_px(radius::outer(radius::R4, scale::S4)) - 8.0).abs() < 0.001);
    assert!((default_px(radius::outer(radius::R4, scale::S6)) - 10.0).abs() < 0.001);
    assert!((default_px(radius::outer(radius::R6, scale::S10)) - 12.0).abs() < 0.001);
    assert!((default_px(radius::outer(radius::R6, scale::S12)) - 12.0).abs() < 0.001);
}

#[test]
fn inner_derives_concentric_radius_and_clamps_to_min() {
    assert!((default_px(radius::inner(radius::WINDOW_CORNER, scale::S6)) - 4.0).abs() < 0.001);
    assert!((default_px(radius::inner(radius::R8, scale::S4)) - 4.0).abs() < 0.001);
    assert!((default_px(radius::inner(radius::R6, scale::S8)) - 2.0).abs() < 0.001);
}

#[gpui::test]
fn shadows_adapt_opacity_to_theme_appearance(cx: &mut TestAppContext) {
    let (dark_alpha, light_alpha) = cx.update(|cx| {
        apply_theme(Some("dark"), cx, WindowAppearance::Dark);
        let dark = shadow::medium(cx)[0].color.a;
        apply_theme(Some("light"), cx, WindowAppearance::Light);
        let light = shadow::medium(cx)[0].color.a;
        (dark, light)
    });
    assert!(
        dark_alpha > light_alpha,
        "深色主题阴影透明度 ({dark_alpha}) 应高于浅色主题 ({light_alpha})"
    );
}
