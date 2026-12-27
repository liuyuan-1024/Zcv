//! 工作区区域组合与跨 Dock 尺寸约束；不持有面板展示状态的副本。

use gpui::{Bounds, Context, Div, Pixels, Point, Window, div, prelude::*};
use zcv_theme::scale;
use zcv_ui::{OUTER_INSET, Surface};

use super::Workspace;
use crate::dock::{self, DockPosition};

impl Workspace {
    pub(super) fn render_body(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let left_open = self.left_dock.read(cx).is_open();
        let right_open = self.right_dock.read(cx).is_open();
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
            Surface::canvas_secondary(cx)
                .debug_selector(|| "workspace-maximized-panel".into())
                .key_context(panel.persistent_name())
                .flex_1()
                .min_h_0()
                .w_full()
                .child(panel.to_any())
        });
        let center_column = div()
            .flex_1()
            .flex()
            .flex_col()
            .size_full()
            .min_w(scale::S16)
            .when(!left_open, |this| this.pl(OUTER_INSET))
            .when(!right_open, |this| this.pr(OUTER_INSET))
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let requested = match position {
            DockPosition::Left => cursor.x - bounds.left(),
            DockPosition::Right => bounds.right() - cursor.x,
            DockPosition::Bottom => bounds.bottom() - cursor.y,
        };
        self.resize_dock(position, Some(requested), bounds, window, cx);
    }

    pub(super) fn reset_dock_size(
        &mut self,
        position: DockPosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.resize_dock(position, None, window.bounds(), window, cx);
    }

    fn resize_dock(
        &mut self,
        position: DockPosition,
        requested: Option<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let size = requested.map(|size| position.constrain(size, bounds.size, window));
        self.dock(position)
            .clone()
            .update(cx, |dock, cx| dock.set_size(size, cx));
        let opposite = match position {
            DockPosition::Left => Some(self.right_dock.clone()),
            DockPosition::Right => Some(self.left_dock.clone()),
            DockPosition::Bottom => None,
        };
        if let Some(opposite) = opposite {
            let minimum = dock::min_size(window);
            let width = self
                .dock(position)
                .clone()
                .update(cx, |dock, cx| dock.size(window, cx));
            let maximum = (bounds.size.width - width - minimum).max(minimum);
            opposite.update(cx, |dock, cx| {
                if dock.size(window, cx) > maximum {
                    dock.set_size(Some(maximum), cx);
                }
            });
        }
    }
}
