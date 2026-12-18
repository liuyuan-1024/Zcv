//! 面板 2D 光学边缘对齐、派生栏高与声明式 [`Bar`] 容器原语。
//!
//! 垂直高度全仓统一收敛为两档，均由真实子控件高度与语义呼吸留白派生（随 UI 字号等比缩放）：
//! - [`bar_height`]（`InputShell::single_line_height + S4 * 2`，默认约 `34px`）：主结构栏与底栏（`TabBar`、`Tab`、单行 `PaneToolbar` 主行、大纲搜索栏、版本控制仓库头/统计行/上次提交栏与 `StatusBar`）；
//! - [`row_height`]（`ui_line + S6`，默认约 `26px`）：密集滚动列表与树行（`TreeRowFrame`、单行 `ListItem`）。
//!
//! 面板四边留白共享唯一视觉基准线 [`content_inset`]（默认 `10px`），按贴边元素形态自动派生：
//! - 纯内容（文字、只读区块、文件树根图形）距容器边界 [`content_inset`]（默认 `10px`）；
//! - 紧凑交互控件（`Button`、`Checkbox`、`TreeDisclosure`、`IconFrame`）外盒距容器水平或垂直边界 [`control_inset`]（默认 `6px`）；
//! - 树与列表容器顶/底距面板边界 [`tree_vertical_inset`]（默认 `4px`），使首/末行图标边缘距顶/底与距左边界保持 1:1 光学等宽。

use gpui::{App, DefiniteLength, Div, Pixels, Window, div, prelude::*, px};
use zcv_theme::{color, scale, typography};

use crate::{ButtonSize, containers::input_shell::InputShell};

/// 面板内容与图标图形的统一视觉边缘基准线（默认 14px 字号下为 10px）。
const PANEL_CONTENT_INSET: DefiniteLength = scale::S10;

/// 地平线主栏容纳单行 `InputShell` 时的单侧纵向呼吸留白（默认 14px 字号下为 4px）。
const HEADER_BAR_BREATHING: DefiniteLength = scale::S4;

/// 需要跨区域地平线对齐的固定结构栏高度（`TabBar`、`Tab`、单行 `PaneToolbar` 主行、面板首行与底栏共用）。
///
/// 直接由 [`InputShell::single_line_height`] 与对称呼吸留白 [`HEADER_BAR_BREATHING`] 派生并取整像素，
/// 从架构上保证任何容纳单行输入框的地平线栏在所有字号下都具备清晰整像素与充足上下呼吸。
pub fn bar_height(window: &Window, cx: &App) -> Pixels {
    px(f32::from(
        InputShell::single_line_height(window, cx)
            + scale::to_pixels(HEADER_BAR_BREATHING, window) * 2.0,
    )
    .round())
}

/// 密集列表与树行的统一单行高度（`TreeRowFrame` 与单行 `ListItem` 共用）。
pub fn row_height(window: &Window, cx: &App) -> Pixels {
    px(f32::from(
        typography::ui_line_at(window.rem_size(), cx) + scale::to_pixels(scale::S6, window),
    )
    .round())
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

/// 面板与容器的统一居中空状态外壳（占位色、水平垂直居中、文本居中）。
pub fn centered_empty_state(cx: &App) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_center()
        .text_color(color::current(cx).text_placeholder)
}

/// 声明式横向栏容器原语：统一承载栏高语义、水平光学边距（[`control_inset`]）与横向 flex 布局。
///
/// 调用方只需按语义选择栏形态，不再重复拼装高度、水平边距与 flex 属性。
pub struct Bar;

impl Bar {
    /// 栏内相邻动作按钮或工具项的统一水平间距（默认 14px 字号下为 6px）。
    pub const ACTION_GAP: DefiniteLength = scale::S6;

    /// 栏内操作按钮组容器：统一横向居中排列与相邻按钮间距（[`Self::ACTION_GAP`]）。
    ///
    /// 用于 `TabBar` 尾部操作、`PaneToolbar` 右侧工具组以及单工具项内的多按钮组合，保证全应用所有结构栏的按钮间距一致。
    pub fn actions() -> Div {
        div().flex().items_center().gap(Self::ACTION_GAP)
    }

    /// 固定高度的地平线主栏（[`bar_height`]）：用于不换行的单行面板栏与底栏。
    pub fn header(window: &Window, cx: &App) -> Div {
        Self::base(window, cx).h(bar_height(window, cx))
    }

    /// 最小高度为 [`bar_height`] 的可折行地平线主栏：用于窄宽度下允许换行的面板头部与统计行。
    pub fn header_flexible(window: &Window, cx: &App) -> Div {
        Self::base(window, cx).min_h(bar_height(window, cx))
    }

    fn base(window: &Window, cx: &App) -> Div {
        div()
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .px(control_inset(window, cx))
    }
}
