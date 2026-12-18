//! 浮层语义阴影：按当前主题深浅外观提供克制的层次感。
//!
//! 阴影参数随主题外观（深色 / 浅色）调整透明度，避免各组件零散调用 GPUI 原生 `.shadow_*()`。

use gpui::{App, BoxShadow, Global, Hsla, WindowAppearance, hsla, point, px};

use crate::theme_data::ThemeData;

/// 当前主题外观的 gpui global 载体，用于阴影强度分级。
struct ThemeAppearanceGlobal(WindowAppearance);

impl Global for ThemeAppearanceGlobal {}

/// 切换主题时同步外观，供阴影分级读取。
pub(crate) fn set_theme(theme: &ThemeData, cx: &mut App) {
    cx.set_global(ThemeAppearanceGlobal(theme.appearance));
}

fn is_dark(cx: &App) -> bool {
    let appearance = cx
        .try_global::<ThemeAppearanceGlobal>()
        .map(|global| global.0)
        .unwrap_or_else(|| super::first_theme().appearance);
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

fn shadow_layer(alpha: f32, offset_y: f32, blur: f32) -> BoxShadow {
    BoxShadow {
        color: hsla(0.0, 0.0, 0.0, alpha),
        offset: point(px(0.0), px(offset_y)),
        blur_radius: px(blur),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// 深色浮层顶部内高光：在极暗底面上仅靠纯黑外阴影难以拉开 Z 轴层次，辅以 1px 微白内缘增强立体感。
fn dark_rim_highlight() -> BoxShadow {
    BoxShadow {
        color: hsla(0.0, 0.0, 1.0, 0.06),
        offset: point(px(0.0), px(1.0)),
        blur_radius: px(0.0),
        spread_radius: px(0.0),
        inset: true,
    }
}

fn floating_shadows(
    cx: &App,
    dark_alphas: (f32, f32),
    light_alphas: (f32, f32),
    primary_geom: (f32, f32),
    ambient_geom: (f32, f32),
) -> Vec<BoxShadow> {
    let dark = is_dark(cx);
    let (primary, ambient) = if dark { dark_alphas } else { light_alphas };
    let mut layers = vec![
        shadow_layer(primary, primary_geom.0, primary_geom.1),
        shadow_layer(ambient, ambient_geom.0, ambient_geom.1),
    ];
    if dark {
        layers.push(dark_rim_highlight());
    }
    layers
}

/// 面板与内容区边界的极轻渐变过渡起始色：贴近边线处最深，向外柔和淡出。
pub fn edge_fade_color(cx: &App) -> Hsla {
    let alpha = if is_dark(cx) { 0.16 } else { 0.05 };
    hsla(0.0, 0.0, 0.0, alpha)
}

/// 轻阴影：用于 Tooltip 等轻提示浮层。
pub fn light(cx: &App) -> Vec<BoxShadow> {
    floating_shadows(cx, (0.34, 0.18), (0.12, 0.06), (2.0, 6.0), (1.0, 2.0))
}

/// 中阴影：用于右键菜单、下拉菜单、Popover 等交互浮层。
pub fn medium(cx: &App) -> Vec<BoxShadow> {
    floating_shadows(cx, (0.44, 0.22), (0.16, 0.07), (6.0, 16.0), (2.0, 4.0))
}

/// 重阴影：用于 QuickAccess 命令面板、Confirm 模态框、Toast 通知等高优先级浮层。
pub fn heavy(cx: &App) -> Vec<BoxShadow> {
    floating_shadows(cx, (0.56, 0.26), (0.20, 0.09), (12.0, 28.0), (4.0, 8.0))
}
