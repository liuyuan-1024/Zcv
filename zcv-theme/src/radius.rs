//! 圆角刻度与双向同心圆角推导：随窗口 UI 字号缩放。
//!
//! 与 [`scale`] 共享同一份设计基准字号（[`DEFAULT_UI_SIZE`]），在默认 14px UI 字号下对齐 2px 偶步进整像素，避免 GPUI 内置 `rounded_*` 的非整像素偏差。

use gpui::{AbsoluteLength, DefiniteLength, Pixels, Rems, Window};

use crate::scale::DEFAULT_UI_SIZE;

/// 按「默认字号下的像素值」定义圆角半径。
pub const fn radius(pixels_at_default: f32) -> AbsoluteLength {
    AbsoluteLength::Rems(Rems(pixels_at_default / DEFAULT_UI_SIZE))
}

/// 0px 骨架直角：编辑区、分屏、停靠面板、顶栏/底栏本身、贴边全宽列表行。
pub const R0: AbsoluteLength = AbsoluteLength::Rems(Rems(0.0));
/// 2px 微型原子圆角：Checkbox、快捷键键帽、微型徽章、输入框内嵌紧凑按钮。
pub const R2: AbsoluteLength = radius(2.0);
/// 4px 标准内层控件圆角：Button（Compact/Medium）、圆角 ListItem、顶栏/底栏边缘项。
pub const R4: AbsoluteLength = radius(4.0);
/// 6px 大控件与紧凑嵌套容器圆角：Button（Loose）、Stepper、InputShell、Tooltip。
pub const R6: AbsoluteLength = radius(6.0);
/// 8px 紧凑浮层容器圆角：ContextMenu、DropdownMenu、PopoverHost。
pub const R8: AbsoluteLength = radius(8.0);
/// 10px 中大浮层容器圆角：QuickAccess 面板、紧凑 Toast、设置页分组卡片。
pub const R10: AbsoluteLength = radius(10.0);
/// 12px 模态卡片上限圆角：Confirm 对话框、宽松 Toast。
pub const R12: AbsoluteLength = radius(12.0);
/// 胶囊 / 正圆圆角：Switch 轨道与滑块、拖拽圆点、滚动条滑块。
pub const FULL: AbsoluteLength = AbsoluteLength::Rems(Rems(9999.0));

/// 系统窗口四角的基准圆角，供顶栏/底栏反推贴边控件圆角。
pub const WINDOW_CORNER: AbsoluteLength = R10;
/// 嵌套容器外圆角上限（12px），避免大留白弹窗在编辑器中显得过度圆润。
pub const MAX_CONTAINER: AbsoluteLength = R12;
/// 嵌套内层控件圆角下限（2px）。
pub const MIN_INNER: AbsoluteLength = R2;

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

/// 由内推外：`R_outer = min(R_inner + padding, MAX_CONTAINER)`。
///
/// 适用于浮层、弹窗、输入框、Stepper、分组卡片等自包含容器。
pub const fn outer(inner: AbsoluteLength, padding: DefiniteLength) -> AbsoluteLength {
    let sum = rems_from_absolute(inner) + rems_from_definite(padding);
    let max = rems_from_absolute(MAX_CONTAINER);
    let clamped = if sum > max { max } else { sum };
    AbsoluteLength::Rems(Rems(clamped))
}

/// 由外推内：`R_inner = max(R_outer - padding, MIN_INNER)`。
///
/// 适用于外框圆角固定的容器（如贴合系统窗口四角的顶栏、底栏）。
pub const fn inner(outer: AbsoluteLength, padding: DefiniteLength) -> AbsoluteLength {
    let diff = rems_from_absolute(outer) - rems_from_definite(padding);
    let min = rems_from_absolute(MIN_INNER);
    let clamped = if diff < min { min } else { diff };
    AbsoluteLength::Rems(Rems(clamped))
}

/// 把圆角长度按给定 rem 尺寸解析为像素。
pub fn to_pixels_at(length: AbsoluteLength, rem_size: Pixels) -> Pixels {
    length.to_pixels(rem_size)
}

/// 把圆角长度解析为当前窗口下的像素值。
pub fn to_pixels(length: AbsoluteLength, window: &Window) -> Pixels {
    to_pixels_at(length, window.rem_size())
}
