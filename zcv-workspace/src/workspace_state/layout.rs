//! 工作区区域组合与跨 Dock 尺寸约束；不持有面板展示状态的副本。

use gpui::{Bounds, Context, Div, Pixels, Point, Window, div, prelude::*};
use zcv_theme::scale;

use super::Workspace;
use crate::dock::{self, DockPosition};

impl Workspace {
    pub(super) fn render_body(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let maximized = self.maximized_panel(cx);
        let center_element = self.center.render(cx.weak_entity(), window, cx);
        let center = div()
            .debug_selector(|| "workspace-center-pane".into())
            .overflow_hidden()
            .when_else(
                maximized.is_some(),
                |frame| frame.h(Pixels::ZERO).flex_shrink_0(),
                |frame| frame.flex_1().min_h(scale::S16),
            )
            .child(center_element);
        let expanded = maximized.map(|panel| {
            div()
                .debug_selector(|| "workspace-maximized-panel".into())
                .key_context(panel.persistent_name())
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(panel.to_any())
        });
        let center_column = div()
            .flex_1()
            .flex()
            .flex_col()
            .size_full()
            .min_w(scale::S16)
            .overflow_hidden()
            .relative()
            // 中心 Pane 保留焦点子树，明确的中心导航仍由 Workspace 揭示。
            .child(center)
            .child(
                div()
                    .when(expanded.is_some(), |frame| {
                        frame.h(Pixels::ZERO).overflow_hidden()
                    })
                    .child(self.bottom_dock.clone()),
            )
            .children(expanded);
        div()
            .flex_1()
            .flex()
            .flex_row()
            .size_full()
            .overflow_hidden()
            .relative()
            .child(self.left_dock.clone())
            .child(center_column)
            .child(self.right_dock.clone())
    }

    pub(super) fn resize_dock_to(
        &mut self,
        position: DockPosition,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let requested = match position {
            DockPosition::Left => cursor.x - bounds.left(),
            DockPosition::Right => bounds.right() - cursor.x,
            DockPosition::Bottom => bounds.bottom() - cursor.y,
        };
        self.resize_dock(position, requested, bounds, window, cx);
    }

    pub(super) fn reset_dock_size(
        &mut self,
        position: DockPosition,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_dock(
            position,
            position.default_size(),
            window.bounds(),
            window,
            cx,
        );
    }

    fn resize_dock(
        &mut self,
        position: DockPosition,
        requested: Pixels,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let minimum = dock::min_size(window);
        let maximum = match position {
            DockPosition::Left | DockPosition::Right => bounds.size.width - minimum * 2.,
            DockPosition::Bottom => bounds.size.height - minimum,
        }
        .max(minimum);
        let size = requested.clamp(minimum, maximum);
        self.dock(position)
            .clone()
            .update(cx, |dock, cx| dock.set_size(size, cx));
        let opposite = match position {
            DockPosition::Left => Some(self.right_dock.clone()),
            DockPosition::Right => Some(self.left_dock.clone()),
            DockPosition::Bottom => None,
        };
        if let Some(opposite) = opposite {
            let maximum = (bounds.size.width - size - minimum).max(minimum);
            if opposite.read(cx).size() > maximum {
                opposite.update(cx, |dock, cx| dock.set_size(maximum, cx));
            }
        }
    }
}
