//! 锚定浮层呈现原语：定位、窗口收缩与点击外部关闭。
//!
//! 会话（互斥与焦点归还）由 PopoverHost 承担，内容外观由各内容组件自带；
//! 这里只负责把内容挂到窗口浮层层。

use core::panic::Location;
use gpui::{
    Anchor, App, AvailableSpace, Bounds, Div, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, MouseButton, MouseDownEvent, Pixels, Point, Style, Window,
    anchored, deferred, div, point, prelude::*, px, relative, size,
};
use zcv_theme::scale;

/// 点击浮层外部时的关闭回调。
type DismissHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// 侧向浮层布局完成后的回调。
type LayoutHandler = Box<dyn Fn(OverlayPlacement, &mut Window, &mut App)>;

/// 侧向浮层相对触发器的展开方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlaySide {
    Right,
    Left,
}

/// 侧向浮层的实际布局结果，供触发方同步命中区域、鼠标保护与离屏生命周期。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayPlacement {
    pub bounds: Bounds<Pixels>,
    pub trigger_bounds: Bounds<Pixels>,
    pub side: OverlaySide,
    pub trigger_visible: bool,
}

/// 浮层锚定方式。
#[derive(Clone, Copy)]
pub enum OverlayAnchor {
    /// 相对挂载点定位（如触发器旁或顶栏输入框下缘）。
    AtLocalPosition(Point<Pixels>),
    /// 出现在窗口坐标（如右键光标处）。
    AtPosition(Point<Pixels>),
    /// 挂在相对定位的触发器容器内。下方空间不足时在上方展开。
    AtTrigger,
    /// 挂在相对定位的触发器行内，优先向右展开；右侧空间不足时按实际可用空间选择方向与约束。
    AtTriggerSide,
}

/// 锚定浮层挂载器；由 overlay 构造。
pub struct Overlay<'a> {
    window: &'a Window,
    anchor: OverlayAnchor,
    min_width: Option<Pixels>,
    priority: usize,
    on_dismiss: Option<DismissHandler>,
    on_layout: Option<LayoutHandler>,
}

/// 构造锚定浮层挂载器。
pub fn overlay(window: &Window) -> Overlay<'_> {
    Overlay {
        window,
        anchor: OverlayAnchor::AtLocalPosition(point(Pixels::ZERO, Pixels::ZERO)),
        min_width: None,
        priority: 1,
        on_dismiss: None,
        on_layout: None,
    }
}

impl Overlay<'_> {
    pub fn anchor(mut self, anchor: OverlayAnchor) -> Self {
        self.anchor = anchor;
        self
    }

    /// 建议宽度：内容不足时保持体面宽度，窗口不够宽时收缩到窗口内。
    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = Some(width);
        self
    }

    /// 延迟绘制层级优先级（默认为 1；子菜单等嵌套浮层可设为 2）。
    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }

    /// 点击浮层外部时触发关闭，且事件穿透到下层让目标一次点击直达。
    pub fn on_dismiss(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Box::new(handler));
        self
    }

    /// 侧向浮层完成预绘制布局后回调实际位置与可见状态。
    pub fn on_layout(
        mut self,
        handler: impl Fn(OverlayPlacement, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_layout = Some(Box::new(handler));
        self
    }

    /// 延迟绘制并拦截面板内的点击，宽度收缩在窗口内。
    pub fn child(self, content: impl IntoElement) -> Div {
        let window = self.window;
        let margin = scale::to_pixels(scale::S6, window);
        let viewport = window.viewport_size();
        // 窗口过窄时建议宽度让位于窗口边界。
        let available_width = (viewport.width - margin * 2.0).max(Pixels::ZERO);

        let mut panel = div()
            .occlude()
            // 浮层内的点击不落到下层。
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .debug_selector(|| "overlay-panel".into())
            .max_w(available_width)
            .child(content);

        let overlay = div().when(
            matches!(
                self.anchor,
                OverlayAnchor::AtTrigger
                    | OverlayAnchor::AtTriggerSide
                    | OverlayAnchor::AtPosition(_)
            ),
            |overlay| overlay.absolute().inset_0(),
        );
        let anchored_panel = || anchored().snap_to_window_with_margin(margin);
        let anchored_panel = match self.anchor {
            OverlayAnchor::AtTrigger | OverlayAnchor::AtTriggerSide => {
                let mode = match self.anchor {
                    OverlayAnchor::AtTrigger => TriggerMode::Vertical,
                    OverlayAnchor::AtTriggerSide => TriggerMode::Side {
                        on_layout: self.on_layout,
                    },
                    _ => unreachable!(),
                };
                return overlay.child(TriggerOverlay {
                    panel: Some(panel),
                    on_dismiss: self.on_dismiss,
                    mode,
                    priority: self.priority,
                    margin,
                    available_width,
                    suggested_width: self.min_width,
                });
            }
            OverlayAnchor::AtLocalPosition(position) => anchored_panel()
                .anchor(Anchor::TopLeft)
                .position(position)
                .position_mode(gpui::AnchoredPositionMode::Local),
            OverlayAnchor::AtPosition(position) => anchored_panel().position(position),
        };
        if let Some(on_dismiss) = self.on_dismiss {
            panel = panel.on_mouse_down_out(on_dismiss);
        }
        let panel = panel.when_some(self.min_width, |panel, width| {
            panel.min_w(width.min(available_width))
        });
        overlay.child(deferred(anchored_panel.child(panel)).with_priority(self.priority))
    }
}

enum TriggerMode {
    Vertical,
    Side { on_layout: Option<LayoutHandler> },
}

/// 在预绘制时使用触发器的实际位置（包含滚动容器偏移与裁剪区域）。
struct TriggerOverlay {
    panel: Option<Div>,
    on_dismiss: Option<DismissHandler>,
    mode: TriggerMode,
    priority: usize,
    margin: Pixels,
    available_width: Pixels,
    suggested_width: Option<Pixels>,
}

impl Element for TriggerOverlay {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: size(relative(1.0).into(), relative(1.0).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        trigger: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let viewport = window.viewport_size();
        let panel = self.panel.take().expect("浮层只能在一帧内挂载一次");
        let on_dismiss = self.on_dismiss.take();
        let attach_dismiss = |panel: Div| match on_dismiss {
            Some(on_dismiss) => panel.on_mouse_down_out(move |event, window, cx| {
                // 触发器属于浮层的逻辑归属域；点击触发器交由其自身点击逻辑完成开合切换。
                if !trigger.contains(&event.position) {
                    on_dismiss(event, window, cx);
                }
            }),
            None => panel,
        };

        match &mut self.mode {
            TriggerMode::Vertical => {
                let gap = scale::to_pixels(scale::S4, window);
                let below = trigger.bottom() + gap;
                let above = trigger.top() - gap;
                let room_below = viewport.height - self.margin - below;
                let room_above = above - self.margin;
                let max_height = room_below.max(room_above).max(Pixels::ZERO);
                let min_width = trigger
                    .size
                    .width
                    .max(self.suggested_width.unwrap_or(Pixels::ZERO))
                    .min(self.available_width);
                let mut panel = attach_dismiss(panel)
                    .min_w(min_width)
                    .max_h(max_height)
                    .flex()
                    .flex_col()
                    .into_any_element();
                let panel_size = panel.layout_as_root(
                    size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                    window,
                    cx,
                );
                let right_limit = viewport.width - panel_size.width - self.margin;
                let x = trigger.left().min(right_limit).max(self.margin);
                let y = if panel_size.height <= room_below || room_below >= room_above {
                    below
                } else {
                    above - panel_size.height
                };
                window.defer_draw(panel, point(x, y), self.priority, None);
            }
            TriggerMode::Side { on_layout } => {
                let clip = window.content_mask().bounds;
                if trigger.bottom() <= clip.top()
                    || trigger.top() >= clip.bottom()
                    || trigger.right() <= clip.left()
                    || trigger.left() >= clip.right()
                {
                    if let Some(on_layout) = on_layout.take() {
                        on_layout(
                            OverlayPlacement {
                                bounds: Bounds::default(),
                                trigger_bounds: trigger,
                                side: OverlaySide::Right,
                                trigger_visible: false,
                            },
                            window,
                            cx,
                        );
                    }
                    return;
                }

                let max_height = (viewport.height - self.margin * 2.0).max(Pixels::ZERO);
                let room_right = (viewport.width - self.margin - trigger.right()).max(Pixels::ZERO);
                let room_left = (trigger.left() - self.margin).max(Pixels::ZERO);
                let min_usable = self
                    .suggested_width
                    .unwrap_or(px(160.0))
                    .min(px(160.0))
                    .min(self.available_width);
                let preferred_width = self.suggested_width.unwrap_or(min_usable);

                let (side, side_max_width) = if room_right >= preferred_width {
                    (OverlaySide::Right, room_right)
                } else if room_left >= preferred_width {
                    (OverlaySide::Left, room_left)
                } else if room_right >= room_left && room_right >= min_usable {
                    (OverlaySide::Right, room_right)
                } else if room_left >= min_usable {
                    (OverlaySide::Left, room_left)
                } else {
                    let side = if room_right >= room_left {
                        OverlaySide::Right
                    } else {
                        OverlaySide::Left
                    };
                    (side, self.available_width)
                };

                let mut panel = attach_dismiss(panel)
                    .min_w(
                        self.suggested_width
                            .unwrap_or(Pixels::ZERO)
                            .min(side_max_width),
                    )
                    .max_w(side_max_width)
                    .max_h(max_height)
                    .flex()
                    .flex_col()
                    .into_any_element();
                let panel_size = panel.layout_as_root(
                    size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                    window,
                    cx,
                );
                let max_x = (viewport.width - self.margin - panel_size.width).max(self.margin);
                let x = match side {
                    OverlaySide::Right => trigger.right().min(max_x).max(self.margin),
                    OverlaySide::Left => (trigger.left() - panel_size.width)
                        .max(self.margin)
                        .min(max_x),
                };
                let max_y = (viewport.height - self.margin - panel_size.height).max(self.margin);
                let y = trigger.top().max(clip.top()).min(max_y).max(self.margin);
                let bounds = Bounds::new(point(x, y), panel_size);

                if let Some(on_layout) = on_layout.take() {
                    on_layout(
                        OverlayPlacement {
                            bounds,
                            trigger_bounds: trigger,
                            side,
                            trigger_visible: true,
                        },
                        window,
                        cx,
                    );
                }

                window.defer_draw(panel, point(x, y), self.priority, None);
            }
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

#[cfg(test)]
#[path = "tests/overlay_tests.rs"]
mod tests;
