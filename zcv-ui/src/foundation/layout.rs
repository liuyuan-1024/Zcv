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

use gpui::{AbsoluteLength, App, DefiniteLength, Div, Pixels, Window, div, prelude::*, px};
use zcv_theme::{color, fixed, radius, scale, typography};

/// L0 外盒轨道间距：画布通道、顶底栏边距、侧边栏树行外盒内缩与外圈栏边距共用（默认 14px 字号下为 6px）。
pub const OUTER_INSET: DefiniteLength = scale::S6;

/// L0 悬浮画布与浮层外框的统一圆角：由窗口锚点减去 [`OUTER_INSET`] 派生（默认 10px）。
pub(crate) const CANVAS_RADIUS: AbsoluteLength = radius::inner(radius::WINDOW, OUTER_INSET);

/// L1 画布/浮层内一级控件的轨道间距：`TabBar`、`Toast` 与画布内栏边距共用（默认 4px）。
pub(crate) const INNER_INSET: DefiniteLength = scale::S4;

/// L1 画布/浮层内一级控件的统一圆角（Tab、画布内按钮、输入框、列表项、树行）：由 [`CANVAS_RADIUS`] 减去 [`INNER_INSET`] 派生（默认 6px）。
pub(crate) const INNER_RADIUS: AbsoluteLength = radius::inner(CANVAS_RADIUS, INNER_INSET);

/// L2 框内/行内嵌套微控件的轨道间距（默认 2px）。
pub(crate) const MICRO_INSET: DefiniteLength = scale::S2;

/// L2 框内/行内嵌套微控件的统一圆角（输入框内开关、复选框、Tab 关闭钮）：由 [`INNER_RADIUS`] 减去 [`MICRO_INSET`] 派生（默认 4px）。
pub(crate) const MICRO_RADIUS: AbsoluteLength = radius::inner(INNER_RADIUS, MICRO_INSET);

/// 紧凑控件基准高度（`ui_line + MICRO_INSET * 2`，默认约 `22px`）：
/// `ButtonSize::Compact` 与光学内缩计算共享此唯一数据源。
pub(crate) fn compact_control_height(window: &Window, cx: &App) -> Pixels {
    typography::ui_line_at(window.rem_size(), cx) + scale::to_pixels(MICRO_INSET, window) * 2.0
}

/// 单行输入框外壳总高度（`ui_line + MICRO_INSET * 2 + HAIRLINE * 2`，默认约 `26px`）：
/// `InputShell` 与地平线主栏 [`bar_height`] 共享此唯一数据源。
pub(crate) fn single_line_input_height(window: &Window, cx: &App) -> Pixels {
    compact_control_height(window, cx) + fixed::HAIRLINE * 2.0
}

/// 需要跨区域地平线对齐的固定结构栏高度（`TabBar`、`Tab`、单行 `PaneToolbar` 主行、面板首行与底栏共用）。
///
/// 在组合其他区域的高度前吸附到设备像素，避免分数缩放时相邻区域各自取整。
pub fn bar_height(window: &Window, cx: &App) -> Pixels {
    window.pixel_snap(
        single_line_input_height(window, cx) + scale::to_pixels(INNER_INSET, window) * 2.0,
    )
}

/// 密集列表与树行的统一单行高度（`TreeRowFrame` 与单行 `ListItem` 共用）。
pub fn row_height(window: &Window, cx: &App) -> Pixels {
    px(f32::from(
        typography::ui_line_at(window.rem_size(), cx) + scale::to_pixels(scale::S6, window),
    )
    .round())
}

fn compact_optical_inset(window: &Window, cx: &App) -> Pixels {
    (compact_control_height(window, cx) - window.rem_size()) / 2.0
}

/// 紧凑交互控件（按钮、复选框、折叠钮、`IconFrame`）外盒距容器边界的留白（同 [`OUTER_INSET`]）。
pub fn control_inset(window: &Window, _cx: &App) -> Pixels {
    scale::to_pixels(OUTER_INSET, window)
}

/// 纯内容（文字、只读区块、文件树根图形）距容器边界的留白。
///
/// 由 [`OUTER_INSET`] 加上紧凑交互控件的单侧透明留白正向派生，
/// 保证在任意字号与缩放下，控件内部图形边缘与纯内容严格落在同一基准线上。
pub fn content_inset(window: &Window, cx: &App) -> Pixels {
    scale::to_pixels(OUTER_INSET, window) + compact_optical_inset(window, cx)
}

/// 树或列表容器顶部/底部距面板边界的留白。
///
/// 由 [`content_inset`] 减去树行内图标的单侧垂直居中留白自动派生，
/// 保证首/末行图标距面板顶/底与距左边界保持 1:1 光学等宽。
pub fn tree_vertical_inset(window: &Window, cx: &App) -> Pixels {
    let row_icon_inset = (row_height(window, cx) - window.rem_size()) / 2.0;
    (content_inset(window, cx) - row_icon_inset).max(Pixels::ZERO)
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
    /// 栏内相邻动作按钮或工具项的统一水平间距（同 [`INNER_INSET`]，默认 14px 字号下为 4px）。
    pub const ACTION_GAP: DefiniteLength = INNER_INSET;

    /// 栏内操作按钮组容器：统一横向居中排列与相邻按钮间距（[`Self::ACTION_GAP`]）。
    ///
    /// 用于 `TabBar` 尾部操作、`PaneToolbar` 右侧工具组以及单工具项内的多按钮组合，保证全应用所有结构栏的按钮间距一致。
    pub fn actions() -> Div {
        div().flex().items_center().gap(Self::ACTION_GAP)
    }

    /// 固定高度的 L0 底座地平线主栏（[`bar_height`]，`px(OUTER_INSET)`）：用于底栏等外圈底座栏。
    pub fn header(window: &Window, cx: &App) -> Div {
        Self::base(OUTER_INSET).h(bar_height(window, cx))
    }

    /// 最小高度为 [`bar_height`] 的可折行 L0 底座地平线主栏：用于无边框侧边栏头部与统计行。
    pub fn header_flexible(window: &Window, cx: &App) -> Div {
        Self::base(OUTER_INSET).min_h(bar_height(window, cx))
    }

    /// 固定高度的 L1 画布内地平线主栏（[`bar_height`]，`px(INNER_INSET)`）：用于画布/卡片内部栏，与 `TabBar` 对齐。
    pub fn canvas_header(window: &Window, cx: &App) -> Div {
        Self::base(INNER_INSET).h(bar_height(window, cx))
    }

    fn base(inset: DefiniteLength) -> Div {
        div().w_full().flex().flex_none().items_center().px(inset)
    }
}
