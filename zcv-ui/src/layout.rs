//! 面板 2D 光学边缘对齐与两档垂直高度原语。
//!
//! 垂直高度全仓统一收敛为两档（均基于窗口 UI 行高派生，随字号缩放）：
//! - [`bar_height`]（`ui_line + S16`，默认约 `36px`）：所有横向结构栏（`TabBar`、`StatusBar`、`Toolbar`、面板首行与底栏）；
//! - [`row_height`]（`ui_line + S6`，默认约 `26px`）：所有密集滚动列表与树行（`TreeRowFrame`、单行 `ListItem`）。
//!
//! 面板四边留白共享唯一视觉基准线 [`content_inset`]（默认 `10px`），按贴边元素形态自动派生：
//! - 纯内容（文字、只读区块、文件树根图形）距容器边界 [`content_inset`]（默认 `10px`）；
//! - 紧凑交互控件（`Button`、`Checkbox`、`TreeDisclosure`、`IconFrame`）外盒距容器水平或垂直边界 [`control_inset`]（默认 `6px`）；
//! - 树与列表容器顶/底距面板边界 [`tree_vertical_inset`]（默认 `4px`），使首/末行图标边缘距顶/底与距左边界保持 1:1 光学等宽。

use gpui::{App, DefiniteLength, Div, Pixels, Window, div, prelude::*};
use zcv_theme::{scale, typography};

use crate::ButtonSize;

/// 面板内容与图标图形的统一视觉边缘基准线（默认 14px 字号下为 10px）。
const PANEL_CONTENT_INSET: DefiniteLength = scale::S10;

/// 横向结构栏的统一高度（`TabBar`、`StatusBar`、`Toolbar`、面板首行与底栏共用）。
///
/// 保证左右停靠面板与中间编辑区的横向分隔线自然对齐，且随 UI 字号等比缩放。
pub fn bar_height(window: &Window, cx: &App) -> Pixels {
    typography::ui_line_at(window.rem_size(), cx) + scale::to_pixels(scale::S16, window)
}

/// 密集列表与树行的统一单行高度（`TreeRowFrame` 与单行 `ListItem` 共用）。
pub fn row_height(window: &Window, cx: &App) -> Pixels {
    typography::ui_line_at(window.rem_size(), cx) + scale::to_pixels(scale::S6, window)
}

/// 纯内容（文字、只读区块、文件树根图形）距容器边界的留白。
pub fn content_inset(window: &Window) -> Pixels {
    scale::to_pixels(PANEL_CONTENT_INSET, window)
}

/// 紧凑交互控件（按钮、复选框、折叠钮、`IconFrame`）外盒距容器边界的留白（水平与垂直通用）。
///
/// 由 [`content_inset`] 减去紧凑控件热区的单侧透明留白自动派生，
/// 保证控件内部图形边缘与纯内容严格落在同一基准线上。
pub fn control_inset(window: &Window, cx: &App) -> Pixels {
    let optical_inset = (ButtonSize::Compact.square_size(window, cx) - window.rem_size()) / 2.0;
    (content_inset(window) - optical_inset).max(Pixels::ZERO)
}

/// 树或列表容器顶部/底部距面板边界的留白。
///
/// 由 [`content_inset`] 减去树行内图标的单侧垂直居中留白自动派生，
/// 保证首/末行图标距面板顶/底与距左边界保持 1:1 光学等宽。
pub fn tree_vertical_inset(window: &Window, cx: &App) -> Pixels {
    let row_icon_inset = (row_height(window, cx) - window.rem_size()) / 2.0;
    (content_inset(window) - row_icon_inset).max(Pixels::ZERO)
}

/// 创建承载交互控件与 [`crate::IconFrame`] 的横向栏容器。
///
/// 仅负责水平内边距（[`control_inset`]），不额外叠加垂直留白；
/// 垂直高度与首尾留白由 [`bar_height`] 或外层面板统一承担，避免多层叠加。
pub fn control_bar(window: &Window, cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_none()
        .items_center()
        .px(control_inset(window, cx))
}
