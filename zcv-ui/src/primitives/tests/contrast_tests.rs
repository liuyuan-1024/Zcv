use super::*;

#[test]
fn adequate_contrast_keeps_the_original_text_color() {
    let foreground = Hsla::black();
    let background = Hsla::white();
    assert!(apca_contrast(foreground, background).abs() >= 45.0);
    assert_eq!(
        ensure_minimum_contrast(foreground, background, 45.0),
        foreground
    );
}

#[test]
fn low_contrast_adjusts_text_and_zero_disables_adjustment() {
    let foreground = Hsla {
        h: 0.58,
        s: 0.4,
        l: 0.4,
        a: 1.0,
    };
    let background = Hsla {
        h: 0.58,
        s: 0.4,
        l: 0.42,
        a: 1.0,
    };
    assert_eq!(
        ensure_minimum_contrast(foreground, background, 0.0),
        foreground
    );
    let adjusted = ensure_minimum_contrast(foreground, background, 45.0);
    assert_ne!(adjusted, foreground);
    assert!(apca_contrast(adjusted, background).abs() >= 45.0);
    assert_eq!(adjusted.h, foreground.h);
}

#[test]
fn perceptual_mid_light_background_darkens_foreground() {
    // 线性亮度 Y 约为 0.45（低于 0.5，但 APCA 黑字对比度上限远高于白字），应向深色拉大对比度而非提亮至纯白。
    let background = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.72,
        a: 1.0,
    };
    let foreground = Hsla {
        h: 0.58,
        s: 0.35,
        l: 0.65,
        a: 1.0,
    };
    let adjusted = ensure_minimum_contrast(foreground, background, 45.0);
    assert!(
        adjusted.l < foreground.l,
        "中浅背景上的低对比度前景应向深色调整：{adjusted:?} vs {foreground:?}"
    );
    assert!(apca_contrast(adjusted, background).abs() >= 45.0);
}
