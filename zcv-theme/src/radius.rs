//! 同心圆角根锚点与向内推导原语：随窗口 UI 字号缩放。
//!
//! 与 [`scale`] 共享同一份设计基准字号（[`DEFAULT_UI_SIZE`]），在默认 14px UI 字号下对齐 2px 偶步进整像素。
//! 具体业务圆角层级（画布 `10px` / 一级控件 `6px` / 嵌套微控件 `4px`）统一由 `zcv-ui` 基于 [`WINDOW`] 经 [`inner`] 逐层派生，这里不暴露无语义的物理圆角刻度。

use gpui::{AbsoluteLength, DefiniteLength, Rems};

use crate::scale::DEFAULT_UI_SIZE;

const fn radius(pixels_at_default: f32) -> AbsoluteLength {
    AbsoluteLength::Rems(Rems(pixels_at_default / DEFAULT_UI_SIZE))
}

/// 胶囊 / 正圆圆角：仅用于语义为正圆或药丸的原子控件（`Switch` 轨道与滑块、圆形徽标）。
pub const FULL: AbsoluteLength = AbsoluteLength::Rems(Rems(9999.0));

/// 窗口四角基准圆角（唯一同心圆角根锚点，14px 字号下为 16px）。
///
/// 全应用画布、顶底栏外圈控件、标签、侧边栏选中条均由该锚点经 [`inner`] 逐层派生。
pub const WINDOW: AbsoluteLength = radius(16.0);

/// 向内推导的最小可用圆角下限（14px 字号下为 2px）。
const MIN_INNER: AbsoluteLength = radius(2.0);

const fn rems_from_absolute(length: AbsoluteLength) -> f32 {
    match length {
        AbsoluteLength::Rems(Rems(value)) => value,
        AbsoluteLength::Pixels(_) => {
            panic!("zcv_theme::radius 仅支持基于 rem 的圆角刻度")
        }
    }
}

const fn rems_from_definite(length: DefiniteLength) -> f32 {
    match length {
        DefiniteLength::Absolute(absolute) => rems_from_absolute(absolute),
        DefiniteLength::Fraction(_) => {
            panic!("zcv_theme::radius 仅支持基于 rem 的结构间距刻度")
        }
    }
}

/// 由外推内：`R_inner = max(R_outer - padding, 2px)`。
///
/// 适用于外框圆角固定的容器（如贴合系统窗口四角的顶栏、底栏与逐层同心画布）。
pub const fn inner(outer: AbsoluteLength, padding: DefiniteLength) -> AbsoluteLength {
    let diff = rems_from_absolute(outer) - rems_from_definite(padding);
    let min = rems_from_absolute(MIN_INNER);
    let clamped = if diff < min { min } else { diff };
    AbsoluteLength::Rems(Rems(clamped))
}
