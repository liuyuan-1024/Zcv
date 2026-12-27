//! `Clickable` —— 为自定义内容和交互控件提供统一鼠标交互与热区的轻量容器。
//!
//! 适用于内容布局不属于标准图文按钮、但仍需要悬停提示或鼠标操作的场景。

use std::rc::Rc;

use gpui::{
    AbsoluteLength, Action, AnyElement, App, BoxShadow, ClickEvent, CursorStyle, DefiniteLength,
    Div, ElementId, FocusHandle, IntoElement, MouseButton, MouseUpEvent, ParentElement, Pixels,
    RenderOnce, Rgba, Stateful, Window, div, prelude::*, px,
};
use zcv_theme::{color, scale, typography};

use crate::{INNER_RADIUS, MICRO_RADIUS, MouseInteraction, TooltipSpec, register_focus_stop};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// 按按钮样式计算悬停与按下背景：
/// `Ghost` 透明底直接叠加半透明色；`Solid` 已有 `element_background` 实底，需预混合避免替换时抹掉按钮底色。
fn interactive_backgrounds(style: ButtonStyle, colors: &color::ThemeColors) -> (Rgba, Rgba) {
    match style {
        ButtonStyle::Ghost => (colors.element_hover, colors.element_active),
        ButtonStyle::Solid => {
            let base = colors.element_background;
            // 完全不透明的覆盖色也应保留主题底色的透明度。
            let blend = |overlay| base.blend(overlay).alpha(base.a);
            (blend(colors.element_hover), blend(colors.element_active))
        }
        ButtonStyle::Accent => {
            let hover = colors.accent_hover;
            let active = hover.blend(colors.element_active).alpha(hover.a);
            (hover, active)
        }
    }
}

fn cursor_for_state(disabled: bool, has_click_handler: bool) -> Option<CursorStyle> {
    if disabled {
        Some(CursorStyle::OperationNotAllowed)
    } else if has_click_handler {
        Some(CursorStyle::PointingHand)
    } else {
        None
    }
}

/// 按钮视觉样式。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    /// 幽灵样式：悬停才显示背景，用于工具栏/状态栏等高频轻量操作。
    Ghost,
    /// 实心样式：常驻边框与背景，用于次要实体按钮。
    Solid,
    /// 主操作强调样式：使用主题强调色填充，用于主 CTA（提交、确认、初始化等）。
    Accent,
}

/// 按钮尺寸：按空间层级显式指定高度、内边距与同心圆角（不提供隐式默认值）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonSize {
    /// L2 框内微按钮：无额外纵向内边距（与 UI 行高同高），用于输入框内嵌微按钮（如搜索选项开关）。
    Inline,
    /// 紧凑控件：高约 22px（`ui_line + S2×2`），圆角 `INNER_RADIUS`（6px），用于工具栏图标按钮、侧边栏头部按钮与文件头按钮。
    Compact,
    /// L1 常规图文控件：高约 26px（`ui_line + S4×2`），与 `Tab`、`InputShell` 同高同圆角（`INNER_RADIUS`）。
    Medium,
    /// L1 宽松主操作按钮：大内边距，用于主 CTA（提交、确认、初始化等）。
    Loose,
}

impl ButtonSize {
    /// 内边距（纵向基准）：框内 0px，紧凑 scale::S2，中等 scale::S4，宽松 scale::S6。
    pub(crate) fn padding(self) -> DefiniteLength {
        match self {
            ButtonSize::Inline => scale::structural(0.0),
            ButtonSize::Compact => scale::S2,
            ButtonSize::Medium => scale::S4,
            ButtonSize::Loose => scale::S6,
        }
    }

    /// 非纯图标按钮的水平内边距：略大于垂直内边距，使文字按钮横向更舒展。
    pub(crate) fn horizontal_padding(self) -> DefiniteLength {
        match self {
            ButtonSize::Inline | ButtonSize::Compact => scale::S4,
            ButtonSize::Medium => scale::S8,
            ButtonSize::Loose => scale::S10,
        }
    }

    /// 按当前窗口的 UI 行高计算整体按钮高度。
    pub(crate) fn height_at(self, ui_line: Pixels, window: &Window) -> Pixels {
        ui_line + scale::to_pixels(self.padding(), window) * 2.0
    }

    /// 计算该档位对应的正方形控件尺寸（与图标按钮、复选框、折叠按钮、`IconFrame` 同源）。
    pub(crate) fn square_size(self, window: &Window, cx: &App) -> Pixels {
        self.height_at(typography::ui_line_at(window.rem_size(), cx), window)
    }

    /// 按钮档位对应的圆角半径（严格绑定三阶同心常量）。
    pub const fn corner_radius(self) -> AbsoluteLength {
        match self {
            ButtonSize::Inline => MICRO_RADIUS,
            ButtonSize::Compact | ButtonSize::Medium | ButtonSize::Loose => INNER_RADIUS,
        }
    }
}

type RightClickHandler = Rc<dyn Fn(&MouseUpEvent, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlexSizing {
    Fixed,
    Grow,
    Shrink,
}

/// 自定义内容的鼠标交互容器。
#[derive(IntoElement)]
pub struct Clickable {
    id: ElementId,
    flex_sizing: FlexSizing,
    padding_x: DefiniteLength,
    padding_y: DefiniteLength,
    corner_radius: AbsoluteLength,
    style: ButtonStyle,
    hover_fill: bool,
    disabled: bool,
    tooltip: TooltipSpec,
    on_click: Option<ClickHandler>,
    on_right_click: Option<RightClickHandler>,
    children: Vec<AnyElement>,
}

impl Clickable {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            flex_sizing: FlexSizing::Fixed,
            padding_x: ButtonSize::Compact.horizontal_padding(),
            padding_y: ButtonSize::Compact.padding(),
            corner_radius: ButtonSize::Compact.corner_radius(),
            style: ButtonStyle::Ghost,
            hover_fill: true,
            disabled: false,
            tooltip: TooltipSpec::default(),
            on_click: None,
            on_right_click: None,
            children: Vec::new(),
        }
    }

    /// 仅作为透明交互热区使用，不绘制外层悬停/按下背景块（用于 Checkbox、Switch 等自带实体图形的控件）。
    /// 关闭默认悬停背景填充：用于仅承接右键菜单或 tooltip、由外层行统一提供悬停态的容器。
    pub fn without_hover_fill(mut self) -> Self {
        self.hover_fill = false;
        self
    }

    /// 显式指定圆角半径（供 `Button` 覆盖档位默认圆角）。
    pub(crate) fn corner_radius(mut self, corner_radius: AbsoluteLength) -> Self {
        self.corner_radius = corner_radius;
        self
    }

    /// 使容器占用弹性布局的剩余空间。
    pub fn flex_grow(mut self) -> Self {
        self.flex_sizing = FlexSizing::Grow;
        self
    }

    /// 允许容器在空间不足时按内容收缩，同时保持短内容不主动拉宽。
    pub fn flex_shrink(mut self) -> Self {
        self.flex_sizing = FlexSizing::Shrink;
        self
    }

    pub fn padding(mut self, padding: impl Into<DefiniteLength>) -> Self {
        let padding = padding.into();
        self.padding_x = padding;
        self.padding_y = padding;
        self
    }

    /// 设置悬停提示。
    pub fn tooltip(mut self, tooltip: TooltipSpec) -> Self {
        self.tooltip = tooltip;
        self
    }

    /// 更新悬停提示文本行，同时保留已绑定的快捷键动作。
    pub(crate) fn tooltip_lines<I, S>(mut self, lines: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.tooltip = self.tooltip.with_lines(lines);
        self
    }

    pub(crate) fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    pub(crate) fn button_style(&self) -> ButtonStyle {
        self.style
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// 绑定关联动作并在点击时派发给当前焦点链；同时自动挂载默认标题与实时快捷键提示。
    pub fn on_action(mut self, action: impl Action + 'static) -> Self {
        let action: Rc<dyn Action> = Rc::new(action);
        self.tooltip = self.tooltip.with_action(action.clone());
        self.on_click = Some(Rc::new(move |_, window, cx| {
            window.dispatch_action(action.boxed_clone(), cx);
        }));
        self
    }

    /// 绑定关联动作并在点击时精准派发给指定焦点目标（不改变当前焦点）；同时自动挂载默认标题与实时快捷键提示。
    pub fn on_action_in(mut self, focus: &FocusHandle, action: impl Action + 'static) -> Self {
        let action: Rc<dyn Action> = Rc::new(action);
        let focus = focus.clone();
        self.tooltip = self.tooltip.with_action(action.clone());
        self.on_click = Some(Rc::new(move |_, window, cx| {
            focus.dispatch_action(action.as_ref(), window, cx);
        }));
        self
    }

    /// 绑定关联动作与自定义点击回调；同时自动挂载默认标题与实时快捷键提示。
    pub fn on_action_click(
        mut self,
        action: impl Action + 'static,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let action: Rc<dyn Action> = Rc::new(action);
        self.tooltip = self.tooltip.with_action(action);
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// 设置左键点击回调。
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    /// 设置右键点击回调。
    pub fn on_right_click(
        mut self,
        handler: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_right_click = Some(Rc::new(handler));
        self
    }
}

impl ParentElement for Clickable {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl Clickable {
    /// 底层元素标识，供键盘焦点状态持久化复用。
    pub(crate) fn id(&self) -> ElementId {
        self.id.clone()
    }

    /// 紧凑热区只决定尺寸和对齐。行内控件与父行共享悬停，点击由各自的事件处理器隔离。
    pub(crate) fn render_compact_target(self, window: &Window, cx: &App) -> Stateful<Div> {
        let hit_size = ButtonSize::Compact.square_size(window, cx);
        self.padding(Pixels::ZERO)
            .render_root(cx)
            .size(hit_size)
            .flex()
            .items_center()
            .justify_center()
    }

    pub(crate) fn render_root(self, cx: &App) -> Stateful<Div> {
        let interactive = self.on_click.is_some() || self.on_right_click.is_some();
        let colors = color::current(cx);
        let mut element = div()
            .id(self.id)
            .rounded(self.corner_radius)
            .px(self.padding_x)
            .py(self.padding_y);
        element = match self.flex_sizing {
            FlexSizing::Fixed => element.flex_none(),
            FlexSizing::Grow => element.flex_1().min_w_0(),
            FlexSizing::Shrink => element.flex_shrink(1.0).min_w_0().max_w_full(),
        };

        match self.style {
            ButtonStyle::Ghost => {}
            ButtonStyle::Solid => {
                element = element
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.element_background);
            }
            ButtonStyle::Accent => {
                element = if self.disabled {
                    element
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.element_background)
                } else {
                    element.bg(colors.accent)
                };
            }
        }

        if let Some(cursor) = cursor_for_state(self.disabled, interactive) {
            element = element.cursor(cursor);
        }
        if !self.disabled && self.hover_fill && (interactive || self.tooltip.has_content(cx)) {
            let (hover, active) = interactive_backgrounds(self.style, colors);
            element = element.hover(move |style| style.bg(hover));
            if interactive {
                element = element.active(move |style| style.bg(active));
            }
        }
        if self.disabled {
            element = element.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        } else if let Some(on_click) = self.on_click {
            element = element.on_action_click(move |event, window, cx| on_click(event, window, cx));
        }
        if let Some(on_right_click) = self.on_right_click.filter(|_| !self.disabled) {
            element =
                element
                    .on_context_press(|_, _, _| {})
                    .on_aux_click(move |event, window, cx| {
                        if let ClickEvent::Mouse(click) = event
                            && event.is_right_click()
                        {
                            cx.stop_propagation();
                            on_right_click(&click.up, window, cx);
                        }
                    });
        }
        if let Some(build) = self.tooltip.build(cx) {
            element = element.tooltip(build);
        }

        element.children(self.children)
    }
}

impl RenderOnce for Clickable {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.render_root(cx)
    }
}

pub(crate) fn attach_keyboard_focus(
    focus: &FocusHandle,
    element: Stateful<Div>,
    ring: Rgba,
) -> Stateful<Div> {
    register_focus_stop(focus);
    element
        .track_focus(focus)
        .tab_index(0)
        .focus_visible(move |style| {
            // ButtonStyle::Solid 自带 1px border，会遮挡同宽的 inset shadow；同时覆盖 border_color 确保实体与幽灵按钮均有清晰聚焦框。
            style.border_color(ring).shadow(vec![
                BoxShadow::new(Pixels::ZERO, Pixels::ZERO, ring.into())
                    .spread_radius(px(1.0))
                    .inset(),
            ])
        })
}

pub(crate) fn keyboard_focus(
    id: ElementId,
    element: Stateful<Div>,
    ring: Rgba,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let focus = window
        .use_keyed_state((id, "keyboard-focus"), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        })
        .read(cx)
        .clone();
    attach_keyboard_focus(&focus, element, ring)
}

#[cfg(test)]
#[path = "tests/clickable_tests.rs"]
mod tests;
