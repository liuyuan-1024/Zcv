//! 锚定浮层呈现原语：定位、窗口收缩与点击外部关闭。
//!
//! 会话（互斥与焦点归还）由 PopoverHost 承担，内容外观由各内容组件自带；
//! 这里只负责把内容挂到窗口浮层层。

use gpui::{
    Anchor, AnyElement, App, AvailableSpace, Bounds, Div, MouseButton, MouseDownEvent, Pixels,
    Point, Window, anchored, canvas, deferred, div, point, prelude::*, px, size,
};
use zcv_theme::scale;

/// 点击浮层外部时的关闭回调。
type DismissHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

/// 侧向浮层布局完成后的回调。
type LayoutHandler = Box<dyn Fn(OverlayPlacement, &mut Window, &mut App)>;

/// 侧向浮层相对触发器的展开方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverlaySide {
    Right,
    Left,
}

/// 侧向浮层的实际布局结果，供触发方同步命中区域、鼠标保护与离屏生命周期。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OverlayPlacement {
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) trigger_bounds: Bounds<Pixels>,
    pub(crate) side: OverlaySide,
    pub(crate) trigger_visible: bool,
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
    pub(crate) fn priority(mut self, priority: usize) -> Self {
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
    pub(crate) fn on_layout(
        mut self,
        handler: impl Fn(OverlayPlacement, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_layout = Some(Box::new(handler));
        self
    }

    /// 延迟绘制并拦截面板内的点击，宽度收缩在窗口内。
    pub fn child(self, content: impl IntoElement) -> Div {
        self.child_inner(content.into_any_element())
    }

    fn child_inner(self, content: AnyElement) -> Div {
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
                let popup = TriggerOverlay {
                    panel,
                    on_dismiss: self.on_dismiss,
                    mode,
                    priority: self.priority,
                    margin,
                    available_width,
                    suggested_width: self.min_width,
                };
                return overlay.child(
                    canvas(
                        move |trigger, window, cx| popup.defer(trigger, window, cx),
                        |_, _, _, _| {},
                    )
                    .size_full(),
                );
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
    panel: Div,
    on_dismiss: Option<DismissHandler>,
    mode: TriggerMode,
    priority: usize,
    margin: Pixels,
    available_width: Pixels,
    suggested_width: Option<Pixels>,
}

impl TriggerOverlay {
    fn defer(self, trigger: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let viewport = window.viewport_size();
        let margin = self.margin;
        let panel = self.panel.flex().flex_col();
        let panel = match self.on_dismiss {
            Some(on_dismiss) => panel.on_mouse_down_out(move |event, window, cx| {
                // 触发器属于浮层的逻辑归属域；点击触发器交由其自身点击逻辑完成开合切换。
                if !trigger.contains(&event.position) {
                    on_dismiss(event, window, cx);
                }
            }),
            None => panel,
        };

        // GPUI 按窗口边界判断是否翻转。
        // 将安全边距计入测量，抵消触发器一侧的留白。
        let (anchor, panel, on_layout) = match self.mode {
            TriggerMode::Vertical => {
                let gap = scale::to_pixels(scale::S4, window);
                let room = trigger.top().max(viewport.height - trigger.bottom());
                let width = trigger
                    .size
                    .width
                    .max(self.suggested_width.unwrap_or_default());
                let panel = panel
                    .min_w(width.min(self.available_width))
                    .max_h((room - margin - gap).max(Pixels::ZERO));
                let anchor = anchored()
                    .attach(trigger, Anchor::BottomLeft)
                    .offset(point(-margin, gap - margin));
                (anchor, panel, None)
            }
            TriggerMode::Side { on_layout } => {
                let clip = window.content_mask().bounds;
                if !trigger.intersects(&clip) {
                    if let Some(on_layout) = on_layout {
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

                let right = viewport.width - margin - trigger.right();
                let left = trigger.left() - margin;
                let preferred = self.suggested_width.unwrap_or(px(160.0));
                // 两侧都过窄时允许覆盖父菜单，保持子菜单可操作。
                let width = if right >= preferred {
                    right
                } else if right.max(left) >= preferred.min(px(160.0)) {
                    right.max(left)
                } else {
                    self.available_width
                };
                let panel = panel
                    .min_w(self.suggested_width.unwrap_or_default().min(width))
                    .max_w(width)
                    .max_h((viewport.height - margin * 2.0).max(Pixels::ZERO));
                let anchor = anchored().attach(trigger, Anchor::TopRight).offset(point(
                    -margin,
                    clip.top().max(trigger.top()) - trigger.top() - margin,
                ));
                (anchor, panel, on_layout)
            }
        };
        let frame = div()
            .p(margin)
            .child(panel)
            .when_some(on_layout, |frame, report| {
                frame.on_children_prepainted(move |children, window, cx| {
                    let bounds = children[0];
                    let side = if bounds.center().x < trigger.center().x {
                        OverlaySide::Left
                    } else {
                        OverlaySide::Right
                    };
                    report(
                        OverlayPlacement {
                            bounds,
                            trigger_bounds: trigger,
                            side,
                            trigger_visible: true,
                        },
                        window,
                        cx,
                    );
                })
            });
        let mut popup = anchor.child(frame).into_any_element();
        popup.layout_as_root(
            size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
            window,
            cx,
        );
        // Anchored 会将相对位移取整，保留触发器的亚像素原点以对齐高分屏上的边缘。
        window.defer_draw(
            popup,
            trigger.origin - point(margin, margin),
            self.priority,
            None,
        );
    }
}

#[cfg(test)]
#[path = "tests/overlay_tests.rs"]
mod tests;
