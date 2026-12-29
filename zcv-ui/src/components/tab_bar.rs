//! Tab 与 TabBar —— 标签页与标签栏容器组件。
//!
//! `Tab` 是纯视觉标签项组件，通过 builder 设置图标、关闭按钮、选中状态，调用方通过 [`InteractiveElement`] 挂载交互事件；
//! `TabBar` 负责横向滚动标签区与右侧固定功能插槽（不随标签滚动）。

use std::panic::Location;

use gpui::{
    AnyElement, App, BorderStyle, Bounds, ContentMask, Corners, Div, Edges, Element, ElementId,
    GlobalElementId, InspectorElementId, InteractiveElement, IntoElement, LayoutId, ParentElement,
    Pixels, RenderOnce, Rgba, ScrollHandle, SpringConfig, SpringState, Stateful,
    StatefulInteractiveElement, Window, div, point, prelude::*, px, quad, rgba, size,
};
use zcv_theme::{color, fixed, scale};

use crate::{
    Button, ButtonSize, Divider, INNER_INSET, INNER_RADIUS, MICRO_INSET, OUTER_INSET, bar_height,
    content_inset,
};

/// 选中标签胶囊滑动的临界阻尼弹簧参数（近似无过冲、约 180ms 收敛）。
const TAB_INDICATOR_SPRING: SpringConfig = SpringConfig::new(500.0, 44.0, 1.0);
/// 胶囊位置与宽度的收敛像素阈值。
const TAB_INDICATOR_EPSILON: f32 = 0.5;

/// 标签页组件。
#[derive(IntoElement)]
pub struct Tab {
    div: Stateful<Div>,
    selected: bool,
    managed_indicator: bool,
    italic: bool,
    start_slot: Option<AnyElement>,
    end_slot: Option<AnyElement>,
    children: Vec<AnyElement>,
}

impl Tab {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            div: div().id(id),
            selected: false,
            managed_indicator: false,
            italic: false,
            start_slot: None,
            end_slot: None,
            children: Vec::new(),
        }
    }

    /// 设置选中状态。
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 由外层 [`TabBar`] 统一绘制滑动选中胶囊（标签自身不重复绘制选中背景与边框）。
    pub fn managed_indicator(mut self) -> Self {
        self.managed_indicator = true;
        self
    }

    /// 设置标签正文是否使用斜体；起止槽位中的图标不受影响。
    pub fn italic(mut self, italic: bool) -> Self {
        self.italic = italic;
        self
    }

    /// 起始槽位（文件图标）。
    pub fn start_slot(mut self, element: impl IntoElement) -> Self {
        self.start_slot = Some(element.into_any_element());
        self
    }

    /// 结束槽位（关闭按钮 / 脏指示器）。
    pub fn end_slot(mut self, element: impl IntoElement) -> Self {
        self.end_slot = Some(element.into_any_element());
        self
    }

    /// 标签右侧内嵌动作按钮（如关闭按钮）：与 `Stepper`、`InputShell` 一致，上/下/右三边相对内边框保持 `MICRO_INSET`（`2px`）清晰留白，圆角为 `MICRO_RADIUS`（`4px`）。
    pub fn action_button(
        id: impl Into<ElementId>,
        icon: &'static str,
        window: &Window,
        cx: &App,
    ) -> Button {
        let button_size = (bar_height(window, cx)
            - scale::to_pixels(INNER_INSET, window) * 2.0
            - fixed::HAIRLINE * 2.0
            - scale::to_pixels(MICRO_INSET, window) * 2.0)
            .max(Pixels::ZERO);
        Button::icon(id, icon, ButtonSize::Inline).inline_height(button_size)
    }
}

impl InteractiveElement for Tab {
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        self.div.interactivity()
    }
}

impl StatefulInteractiveElement for Tab {}

impl ParentElement for Tab {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements)
    }
}

impl RenderOnce for Tab {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = *color::current(cx);
        let text_color = if self.selected {
            colors.text
        } else {
            colors.text_muted
        };
        let show_own_indicator = self.selected && !self.managed_indicator;
        let bg = if show_own_indicator {
            colors.element_hover
        } else {
            rgba(0)
        };
        let hover_bg = colors.element_hover;

        let tab_height = bar_height(window, cx) - scale::to_pixels(INNER_INSET, window) * 2.0;
        // TabBar 外侧已有 INNER_INSET 水平留白且 Tab 带 1px 描边，扣除后首个 Tab 图标与下方内容严格落在 content_inset 光学基准线上。
        let left_padding =
            (content_inset(window, cx) - scale::to_pixels(INNER_INSET, window) - fixed::HAIRLINE)
                .max(Pixels::ZERO);
        let right_padding = if self.end_slot.is_some() {
            scale::to_pixels(MICRO_INSET, window)
        } else {
            scale::to_pixels(scale::S8, window)
        };
        let tab = self
            .div
            .flex()
            .flex_row()
            .items_center()
            .gap(scale::S6)
            .pl(left_padding)
            .pr(right_padding)
            .h(tab_height)
            .rounded(INNER_RADIUS)
            .border_1()
            .border_color(if show_own_indicator {
                colors.border
            } else {
                rgba(0)
            })
            .cursor_pointer()
            .text_color(text_color)
            .bg(bg)
            .when(!self.selected, |tab| {
                tab.hover(move |style| style.bg(hover_bg))
            })
            .children(self.start_slot);
        let tab = if self.italic {
            tab.child(
                div()
                    .text_color(text_color)
                    .italic()
                    .children(self.children),
            )
        } else {
            // 普通标签保持原来的直接子元素结构，避免新增容器改变文字颜色继承。
            tab.children(self.children)
        };
        tab.children(self.end_slot)
    }
}

type DragAutoScrollHook = Box<dyn FnOnce(Div, ScrollHandle) -> Div>;

/// 标签栏容器，标签渲染由调用方提供子元素。
pub struct TabBar {
    scroll_handle: Option<ScrollHandle>,
    active_tab: Option<(usize, u64)>,
    fade_bg: Option<Rgba>,
    trailing: Option<AnyElement>,
    drag_auto_scroll: Option<DragAutoScrollHook>,
}

impl TabBar {
    pub fn new() -> Self {
        Self {
            scroll_handle: None,
            active_tab: None,
            fade_bg: None,
            trailing: None,
            drag_auto_scroll: None,
        }
    }

    /// 关联 ScrollHandle，使标签栏可程序化滚动。
    pub fn track_scroll(mut self, handle: &ScrollHandle) -> Self {
        self.scroll_handle = Some(handle.clone());
        self
    }

    /// 拖拽指定载荷进入标签滚动视口左右边缘（不含右侧按钮组）时自动横向滚动。
    pub fn drag_auto_scroll<T: 'static>(mut self, on_scroll: impl Fn(&mut App) + 'static) -> Self {
        self.drag_auto_scroll = Some(Box::new(move |viewport: Div, handle: ScrollHandle| {
            viewport.on_drag_move::<T>(move |event, _, cx| {
                if !event.bounds.contains(&event.event.position) {
                    return;
                }
                let margin = px(30.0);
                let mouse_x = event.event.position.x;
                let mut offset = handle.offset();
                let next_x = if mouse_x < event.bounds.left() + margin {
                    (offset.x + px(8.0)).min(px(0.0))
                } else if mouse_x > event.bounds.right() - margin {
                    let max_x = handle.max_offset().x;
                    (offset.x - px(8.0)).max(-max_x)
                } else {
                    return;
                };
                if next_x != offset.x {
                    offset.x = next_x;
                    handle.set_offset(offset);
                    on_scroll(cx);
                }
            })
        }));
        self
    }

    /// 指定当前选中标签在子元素列表中的索引与稳定身份，启用切换时的胶囊滑动过渡动画。
    pub fn active_tab(mut self, active: Option<(usize, u64)>) -> Self {
        self.active_tab = active;
        self
    }

    /// 设置标签横向溢出时边缘渐隐遮罩的目标背景色（默认使用 `colors.canvas`）。
    pub fn fade_bg(mut self, color: Rgba) -> Self {
        self.fade_bg = Some(color);
        self
    }

    /// 设置右侧功能插槽的构建器（不随标签滚动）。
    pub fn with_trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    /// 渲染标签及固定尾部插槽。
    pub fn render(
        self,
        cx: &App,
        window: &Window,
        children: impl IntoIterator<Item = AnyElement>,
    ) -> impl gpui::IntoElement {
        self.render_inner(cx, window, &mut children.into_iter())
    }

    fn render_inner(
        self,
        cx: &App,
        window: &Window,
        children: &mut dyn Iterator<Item = AnyElement>,
    ) -> Div {
        let trailing = self.trailing;
        let active_tab = self.active_tab;
        let fade_bg = self.fade_bg.unwrap_or_else(|| color::current(cx).canvas);
        let scroll_handle = self.scroll_handle.unwrap_or_default();

        let scroll_area = div()
            .id("tab-bar-scroll")
            .h_full()
            .flex()
            .flex_row()
            .items_center()
            .flex_grow(1.0)
            .px(INNER_INSET)
            .gap(scale::S2)
            .overflow_x_scroll()
            .track_scroll(&scroll_handle)
            .children(children)
            .into_any_element();

        let outer = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .relative()
            .h(bar_height(window, cx));

        let mut viewport = div()
            .relative()
            .flex_1()
            .h_full()
            .overflow_x_hidden()
            .child(TabBarScrollHost {
                scroll_area,
                scroll_handle: scroll_handle.clone(),
                active_tab,
                fade_bg,
            });
        if let Some(hook) = self.drag_auto_scroll {
            viewport = hook(viewport, scroll_handle);
        }

        let mut bar = outer.child(viewport);
        if let Some(trailing) = trailing {
            bar = bar.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .pl(INNER_INSET)
                    .pr(OUTER_INSET)
                    .child(trailing),
            );
        }
        bar
    }
}

impl Default for TabBar {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Default)]
struct TabIndicatorState {
    active_key: Option<u64>,
    x: SpringState,
    width: SpringState,
    animating: bool,
    updated_at: Option<std::time::Instant>,
}

/// 通过 GPUI 原生 [`SpringConfig::step`] 推进选中胶囊过渡状态；
/// 返回当前帧内容坐标 `(x, width)` 以及是否需要继续请求下一动画帧。
fn advance_indicator(
    state: &mut TabIndicatorState,
    active_key: Option<u64>,
    target: Option<(Pixels, Pixels)>,
    now: std::time::Instant,
    reduce_motion: bool,
) -> (Option<(Pixels, Pixels)>, bool) {
    let (Some(key), Some((target_x, target_w))) = (active_key, target) else {
        *state = TabIndicatorState::default();
        return (None, false);
    };
    let (tx, tw) = (f32::from(target_x), f32::from(target_w));

    let switched = state.active_key.is_some_and(|prev| prev != key);
    if state.active_key.is_none() || reduce_motion || (!switched && !state.animating) {
        state.active_key = Some(key);
        state.x = SpringState {
            position: tx,
            velocity: 0.0,
        };
        state.width = SpringState {
            position: tw,
            velocity: 0.0,
        };
        state.animating = false;
        state.updated_at = Some(now);
        return (Some((target_x, target_w)), false);
    }

    if switched {
        state.active_key = Some(key);
        state.animating = true;
        state.updated_at = Some(now);
    }

    let dt = state.updated_at.map_or(0.0, |prev| {
        now.saturating_duration_since(prev).as_secs_f32()
    });
    state.updated_at = Some(now);
    if dt > 0.0 {
        state.x = TAB_INDICATOR_SPRING.step(state.x, tx, dt);
        state.width = TAB_INDICATOR_SPRING.step(state.width, tw, dt);
    }

    let settled = TAB_INDICATOR_SPRING.is_settled(state.x, tx, TAB_INDICATOR_EPSILON)
        && TAB_INDICATOR_SPRING.is_settled(state.width, tw, TAB_INDICATOR_EPSILON);
    if settled {
        state.x = SpringState {
            position: tx,
            velocity: 0.0,
        };
        state.width = SpringState {
            position: tw,
            velocity: 0.0,
        };
        state.animating = false;
        (Some((target_x, target_w)), false)
    } else {
        (Some((px(state.x.position), px(state.width.position))), true)
    }
}

/// 包裹 `tab-bar-scroll`：保持标签直接作为滚动区子元素以支持 `scroll_to_item`，
/// 同时在所有标签下方绘制平滑滑动的选中胶囊、在标签上方按需绘制左右溢出渐隐遮罩。
struct TabBarScrollHost {
    scroll_area: AnyElement,
    scroll_handle: ScrollHandle,
    active_tab: Option<(usize, u64)>,
    fade_bg: Rgba,
}

impl Element for TabBarScrollHost {
    type RequestLayoutState = ();
    type PrepaintState = Option<Bounds<Pixels>>;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::Name("tab-bar-scroll-host".into()))
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (self.scroll_area.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.scroll_area.prepaint(window, cx);
        let active_bounds = self
            .active_tab
            .and_then(|(index, _)| self.scroll_handle.bounds_for_item(index));
        let scroll_offset_x = self.scroll_handle.offset().x;
        // `ScrollHandle::bounds_for_item` 返回未加滚动偏移的原始布局坐标，直接减去容器左边缘即内容坐标。
        let target = active_bounds
            .map(|tab_bounds| (tab_bounds.origin.x - bounds.origin.x, tab_bounds.size.width));
        let now = cx.background_executor().now();
        let reduce_motion = cx.reduce_motion();
        let (indicator, animating) = window.with_element_state(
            id.expect("TabBarScrollHost 必须提供固定 ElementId"),
            |state: Option<TabIndicatorState>, _window| {
                let mut state = state.unwrap_or_default();
                let result = advance_indicator(
                    &mut state,
                    self.active_tab.map(|(_, key)| key),
                    target,
                    now,
                    reduce_motion,
                );
                (result, state)
            },
        );
        if animating {
            window.request_animation_frame();
        }
        let (Some((x, width)), Some(tab_bounds)) = (indicator, active_bounds) else {
            return None;
        };
        Some(Bounds::new(
            point(bounds.origin.x + scroll_offset_x + x, tab_bounds.origin.y),
            size(width, tab_bounds.size.height),
        ))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(indicator_bounds) = *prepaint {
            let colors = *color::current(cx);
            let radius = INNER_RADIUS.to_pixels(window.rem_size());
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                window.paint_quad(quad(
                    indicator_bounds,
                    Corners::all(radius),
                    colors.element_hover,
                    Edges::all(fixed::HAIRLINE),
                    colors.border,
                    BorderStyle::Solid,
                ));
            });
        }
        self.scroll_area.paint(window, cx);
        Divider::paint_horizontal_scroll_fades(bounds, &self.scroll_handle, self.fade_bg, window);
    }
}

#[cfg(test)]
#[path = "tests/tab_bar_tests.rs"]
mod tests;
