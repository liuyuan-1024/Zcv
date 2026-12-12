//! 圆角刻度与双向同心圆角推导：随窗口 UI 字号缩放。
//!
//! 与 [`scale`] 共享同一份设计基准字号（[`DEFAULT_UI_SIZE`]），在默认 14px UI 字号下对齐 2px 偶步进整像素，避免 GPUI 内置 `rounded_*` 的非整像素偏差。

use gpui::{AbsoluteLength, DefiniteLength, Rems};

use crate::scale::DEFAULT_UI_SIZE;

const fn radius(pixels_at_default: f32) -> AbsoluteLength {
    AbsoluteLength::Rems(Rems(pixels_at_default / DEFAULT_UI_SIZE))
}

/// 2px 微型原子圆角：Checkbox、树选中框、输入框内嵌紧凑按钮。
pub const R2: AbsoluteLength = radius(2.0);
/// 4px 标准内层控件圆角：Button（Compact/Medium）、圆角 ListItem、顶栏/底栏边缘项。
pub const R4: AbsoluteLength = radius(4.0);
/// 6px 大控件与紧凑容器圆角：Button（Loose）、Stepper、InputShell、Tooltip。
pub const R6: AbsoluteLength = radius(6.0);
/// 8px 紧凑浮层容器圆角：ContextMenu、DropdownMenu、PopoverHost。
pub const R8: AbsoluteLength = radius(8.0);
/// 胶囊 / 正圆圆角：Switch 轨道与滑块、拖拽数量徽标。
pub const FULL: AbsoluteLength = AbsoluteLength::Rems(Rems(9999.0));

/// 系统窗口四角的基准圆角（10px），供顶栏/底栏反推贴边控件圆角。
pub const WINDOW_CORNER: AbsoluteLength = radius(10.0);

const MAX_CONTAINER: AbsoluteLength = radius(12.0);
const MIN_INNER: AbsoluteLength = R2;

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

/// 由内推外：`R_outer = min(R_inner + padding, 12px)`。
///
/// 适用于浮层、弹窗、输入框、Stepper、分组卡片等自包含容器。
pub const fn outer(inner: AbsoluteLength, padding: DefiniteLength) -> AbsoluteLength {
    let sum = rems_from_absolute(inner) + rems_from_definite(padding);
    let max = rems_from_absolute(MAX_CONTAINER);
    let clamped = if sum > max { max } else { sum };
    AbsoluteLength::Rems(Rems(clamped))
}

/// 由外推内：`R_inner = max(R_outer - padding, 2px)`。
///
/// 适用于外框圆角固定的容器（如贴合系统窗口四角的顶栏、底栏）。
pub const fn inner(outer: AbsoluteLength, padding: DefiniteLength) -> AbsoluteLength {
    let diff = rems_from_absolute(outer) - rems_from_definite(padding);
    let min = rems_from_absolute(MIN_INNER);
    let clamped = if diff < min { min } else { diff };
    AbsoluteLength::Rems(Rems(clamped))
}
