//! 声明式 `1px` 发丝分隔线原语：统一区分「结构骨架线」与「面板内弱分割线」。

use gpui::{
    App, Axis, Deferred, Div, ElementId, Pixels, Rgba, SharedString, Stateful, deferred, div,
    linear_color_stop, linear_gradient, prelude::*, px, transparent_black,
};
use zcv_theme::{color, fixed, shadow};

/// 分隔线语义强度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DividerTone {
    /// 结构骨架分隔线（`colors.border`）：窗口、面板、标签栏与停靠容器边界。
    Structural,
    /// 面板内弱分隔线（`colors.border_variant`）：区块间、工具栏底线与按钮组间。
    Subtle,
}

impl DividerTone {
    /// 读取当前主题下该强度对应的边线颜色。
    pub fn color(self, cx: &App) -> Rgba {
        let colors = color::current(cx);
        match self {
            Self::Structural => colors.border,
            Self::Subtle => colors.border_variant,
        }
    }
}

/// 声明式 `1px` 发丝分隔线原语。
pub struct Divider;

impl Divider {
    /// 全应用统一的可拖拽分隔线热区尺寸（居中覆盖在 `1px` 分隔线两侧）。
    pub const RESIZE_HITBOX: Pixels = px(6.0);

    /// 结构栏与滚动内容区边界的极轻渐变过渡高度。
    const EDGE_FADE_HEIGHT: Pixels = px(6.0);

    /// 水平结构分隔线（全宽 × `1px`，`colors.border`）：用于浮层内部（`elevated_surface` 底色上）与结构边界分隔。
    pub fn horizontal(cx: &App) -> Div {
        div()
            .w_full()
            .h(fixed::HAIRLINE)
            .flex_shrink_0()
            .bg(DividerTone::Structural.color(cx))
    }

    /// 水平弱分隔线（全宽 × `1px`，`colors.border_variant`）：用于面板与编辑区内部区块分隔。
    pub fn horizontal_subtle(cx: &App) -> Div {
        div()
            .w_full()
            .h(fixed::HAIRLINE)
            .flex_shrink_0()
            .bg(DividerTone::Subtle.color(cx))
    }

    /// 垂直弱分隔线（`1px` × 交叉轴自适应高度，`colors.border_variant`）：用于按钮组间与行内弱分隔。
    pub fn vertical_subtle(cx: &App) -> Div {
        div()
            .w(fixed::HAIRLINE)
            .self_stretch()
            .flex_shrink_0()
            .bg(DividerTone::Subtle.color(cx))
    }

    /// 不占布局高度的底部覆盖发丝线（用于 `TitleBar` / `TabBar` 等结构栏）。
    pub fn bottom_overlay(cx: &App) -> Div {
        div()
            .absolute()
            .inset_0()
            .border_b_1()
            .border_color(DividerTone::Structural.color(cx))
    }

    /// 不占布局高度的底部覆盖弱发丝线。
    pub fn bottom_overlay_subtle(cx: &App) -> Div {
        div()
            .absolute()
            .inset_0()
            .border_b_1()
            .border_color(DividerTone::Subtle.color(cx))
    }

    /// 贴在容器底边外侧、向下淡出的极轻渐变过渡（用于面包屑工具栏下方柔和滚动裁切边缘）。
    pub fn bottom_fade(cx: &App) -> Deferred {
        Self::edge_fade(180.0, false, cx)
    }

    /// 贴在容器顶边外侧、向上淡出的极轻渐变过渡（用于底部停靠面板与底栏上方建立层次）。
    pub fn top_fade(cx: &App) -> Deferred {
        Self::edge_fade(0.0, true, cx)
    }

    fn edge_fade(angle_deg: f32, above_top: bool, cx: &App) -> Deferred {
        let fade = div()
            .absolute()
            .left_0()
            .right_0()
            .h(Self::EDGE_FADE_HEIGHT)
            .bg(linear_gradient(
                angle_deg,
                linear_color_stop(shadow::edge_fade_color(cx), 0.0),
                linear_color_stop(transparent_black(), 1.0),
            ));
        deferred(if above_top {
            fade.bottom_full()
        } else {
            fade.top_full()
        })
    }

    /// 按语义强度返回对应边线色，供容器直接绘制单边 `border_*_1()` 使用。
    pub fn color(tone: DividerTone, cx: &App) -> Rgba {
        tone.color(cx)
    }

    /// 可拖拽分隔线颜色：常态 `colors.border`，hover 或拖拽中统一高亮为 `colors.accent`。
    pub fn resize_color(active: bool, cx: &App) -> Rgba {
        let colors = color::current(cx);
        if active { colors.accent } else { colors.border }
    }

    /// 完整的可拖拽分隔线热区原语（`6px` 居中热区 + 对应缩放光标 + `1px` 高亮指示线）。
    ///
    /// 仅在手柄内完成双击时复位，拖拽与内容尺寸由容器管理。
    /// 常态指示线透明以透出容器自身的 `1px` 边界线；hover 或 `active` 为 true 时亮起 `colors.accent`。
    pub fn resize_handle(
        id: impl Into<ElementId>,
        axis: Axis,
        active: bool,
        on_reset: impl Fn(&mut App) + 'static,
        cx: &App,
    ) -> Stateful<Div> {
        let id = id.into();
        let group = SharedString::from(format!("resize-handle-{id:?}"));
        let accent = color::current(cx).accent;
        let (handle, line) = match axis {
            Axis::Vertical => (
                div()
                    .id(id)
                    .w(Self::RESIZE_HITBOX)
                    .h_full()
                    .cursor_col_resize(),
                div().w(fixed::HAIRLINE).h_full(),
            ),
            Axis::Horizontal => (
                div()
                    .id(id)
                    .h(Self::RESIZE_HITBOX)
                    .w_full()
                    .cursor_row_resize(),
                div().h(fixed::HAIRLINE).w_full(),
            ),
        };
        handle
            .occlude()
            .on_click(move |event, _, cx| {
                cx.stop_propagation();
                if event.click_count() >= 2 {
                    on_reset(cx);
                }
            })
            .group(group.clone())
            .absolute()
            .flex()
            .items_center()
            .justify_center()
            .child(
                line.when(active, |this| this.bg(accent))
                    .group_hover(group, move |style| style.bg(accent)),
            )
    }
}

#[cfg(test)]
#[path = "tests/divider_tests.rs"]
mod tests;
