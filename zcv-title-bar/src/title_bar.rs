//! 窗口标题栏框架和平台窗口控制。

mod platform;

use gpui::{
    AbsoluteLength, App, DefiniteLength, Div, ElementId, Pixels, Stateful, Window,
    WindowControlArea, div, prelude::*,
};
use zcv_theme::{color, radius, scale, typography};

use platform::WindowControls;

/// 每个窗口持有自己的标题栏，内容由该窗口提供。
#[derive(Default)]
pub struct TitleBar {
    controls: WindowControls,
}

impl TitleBar {
    const PADDING: DefiniteLength = scale::S6;
    /// 顶栏贴边控件的同心圆角：`WINDOW_CORNER - PADDING`。
    pub const ITEM_RADIUS: AbsoluteLength = radius::inner(radius::WINDOW_CORNER, Self::PADDING);

    /// 顶栏总高度（含底部分隔线），作为依赖标题栏底线对齐的浮层（如快速访问）的单一高度数据源。
    pub fn height(window: &Window, cx: &App) -> Pixels {
        typography::ui_line_at(window.rem_size(), cx)
            + scale::to_pixels(scale::S12, window)
            + scale::to_pixels(scale::S8, window)
    }

    fn frame(
        &mut self,
        id: impl Into<ElementId>,
        height: Pixels,
        body: Div,
        window: &Window,
        cx: &App,
    ) -> Stateful<Div> {
        self.controls.align(window, height);
        let colors = color::current(cx);

        platform::top_bar_interaction(
            div()
                .id(id)
                .window_control_area(WindowControlArea::Drag)
                .relative()
                .flex()
                .items_center()
                .w_full()
                .h(height)
                .bg(colors.title_bar_background)
                .text_color(colors.text),
        )
        .child(body.flex().items_center().flex_1().min_w_0().h_full())
        .child(
            div()
                .absolute()
                .inset_0()
                .border_b_1()
                .border_color(colors.border),
        )
    }

    pub fn render(
        &mut self,
        id: impl Into<ElementId>,
        content: Div,
        window: &Window,
        cx: &App,
    ) -> Stateful<Div> {
        let height = Self::height(window, cx);
        let body = div()
            .child(
                content
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .py(Self::PADDING)
                    .pr(Self::PADDING)
                    .pl(platform::leading_inset(window, height))
                    .gap(scale::S6),
            )
            .when_some(platform::trailing(window, cx), |bar, controls| {
                bar.child(controls)
            });
        self.frame(id, height, body, window, cx)
    }

    /// 渲染左、中、右三栏标题栏：两侧吸收平台窗口控件留白并等比伸展，
    /// 空间充裕时中间控件严格落在窗口水平中轴，空间不足时两侧退让至最小内容宽度，不留多余空白。
    pub fn render_centered(
        &mut self,
        id: impl Into<ElementId>,
        leading: impl IntoElement,
        center: impl IntoElement,
        trailing: impl IntoElement,
        window: &Window,
        cx: &App,
    ) -> Stateful<Div> {
        let height = Self::height(window, cx);
        let body = div()
            .gap(scale::S6)
            .child(
                div().flex_1().flex().items_center().justify_start().child(
                    div()
                        .flex()
                        .items_center()
                        .pl(platform::leading_inset(window, height))
                        .py(Self::PADDING)
                        .child(leading),
                ),
            )
            .child(center)
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .py(Self::PADDING)
                            .pr(Self::PADDING)
                            .child(trailing),
                    )
                    .when_some(platform::trailing(window, cx), |bar, controls| {
                        bar.child(controls)
                    }),
            );
        self.frame(id, height, body, window, cx)
    }
}

#[cfg(test)]
#[path = "tests/title_bar_tests.rs"]
mod tests;
