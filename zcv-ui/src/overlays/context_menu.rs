//! `ContextMenu` —— 通用菜单面板。
//!
//! 承载菜单项呈现、键盘导航与确认派发，不决定浮层挂载方式：
//! 菜单部署由 ContextMenuHost 管理。
//! 菜单外观（背景、边框、勾选列、尾部说明列）由本组件统一提供。

use std::{cell::Cell, rc::Rc};

use gpui::{
    Action, App, AvailableSpace, Bounds, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    Focusable, Pixels, Point, ScrollHandle, SharedString, Subscription, Window, canvas, div, point,
    prelude::*, px, size,
};
use zcv_actions::menu::{
    Cancel, CloseSubmenu, Confirm, OpenSubmenu, SelectFirst, SelectLast, SelectNext, SelectPrevious,
};
use zcv_theme::{color, scale};

use crate::{Divider, ListItem, Scrollbar, Shortcut, Surface, SvgIcon, row_height};

/// 菜单项确认回调；参数为菜单打开时的焦点上下文。
type EntryHandler = Rc<dyn Fn(Option<&FocusHandle>, &mut Window, &mut App)>;

/// 菜单项：分隔线或可选中的条目。
#[derive(Clone)]
pub enum ContextMenuItem {
    Separator,
    Entry(ContextMenuEntry),
}

/// 可选中的菜单项。
///
/// `handler` 的第一个参数是菜单打开时的焦点上下文：
/// 确认前先把焦点归还给该上下文，保证 action 在打开菜单前的焦点链上派发。
#[derive(Clone)]
pub struct ContextMenuEntry {
    label: SharedString,
    end_slot_text: Option<SharedString>,
    checked: bool,
    disabled: bool,
    behavior: EntryBehavior,
}

#[derive(Clone)]
enum EntryBehavior {
    Invoke(EntryHandler),
    Submenu(Rc<[ContextMenuItem]>),
}

impl ContextMenuEntry {
    /// 空操作条目；实际行为通过 `handler` 或 `action` 提供。
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            end_slot_text: None,
            checked: false,
            disabled: false,
            behavior: EntryBehavior::Invoke(Rc::new(|_, _, _| {})),
        }
    }

    /// 执行指定 action 的条目；确认时先归还焦点上下文再派发。
    pub fn action(label: impl Into<SharedString>, action: Box<dyn Action>) -> Self {
        Self::new(label).handler(
            move |context: Option<&FocusHandle>, window: &mut Window, cx: &mut App| {
                if let Some(context) = context {
                    window.focus(context, cx);
                }
                window.dispatch_action(action.boxed_clone(), cx);
            },
        )
    }

    pub fn submenu(label: impl Into<SharedString>, items: Vec<ContextMenuItem>) -> Self {
        Self {
            behavior: EntryBehavior::Submenu(items.into()),
            ..Self::new(label)
        }
    }

    /// 勾选态：菜单含勾选项时统一预留勾选列。
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// 禁用态：不可选中、不可确认，渲染置灰。
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn handler(
        mut self,
        handler: impl Fn(Option<&FocusHandle>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.behavior = EntryBehavior::Invoke(Rc::new(handler));
        self
    }

    /// 行尾说明文本（如快捷键）；没有时不占位。
    pub fn end_slot_text(mut self, text: impl Into<SharedString>) -> Self {
        self.end_slot_text = Some(text.into());
        self
    }
}

impl From<ContextMenuEntry> for ContextMenuItem {
    fn from(entry: ContextMenuEntry) -> Self {
        Self::Entry(entry)
    }
}

/// 通用菜单面板。
pub struct ContextMenu {
    root: MenuPanel,
    submenu: Option<MenuPanel>,
    focus_handle: FocusHandle,
    action_context: Option<FocusHandle>,
    _on_blur_subscription: Subscription,
}

struct MenuPanel {
    items: Vec<ContextMenuItem>,
    selected_index: Option<usize>,
    scroll_handle: ScrollHandle,
    scrollbar: Scrollbar<ScrollHandle>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl MenuPanel {
    fn new(items: Vec<ContextMenuItem>) -> Self {
        let scroll_handle = ScrollHandle::new();
        Self {
            items,
            selected_index: None,
            scrollbar: Scrollbar::vertical(scroll_handle.clone()),
            scroll_handle,
            bounds: Rc::default(),
        }
    }

    fn select(&mut self, index: usize) {
        self.selected_index = Some(index);
        self.scroll_handle.scroll_to_item(index);
    }
}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<DismissEvent> for ContextMenu {}

impl FluentBuilder for ContextMenu {}

impl ContextMenu {
    /// 菜单建议宽度：内容不足时保持体面宽度；由浮层挂载方消费（窗口收缩在浮层原语）。
    pub const SUGGESTED_WIDTH: Pixels = px(200.0);

    /// 构建菜单面板实体。
    pub fn build(
        window: &mut Window,
        cx: &mut App,
        build: impl FnOnce(Self, &mut Window, &mut Context<Self>) -> Self,
    ) -> Entity<Self> {
        cx.new(|cx| Self::new(window, cx, build))
    }

    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        build: impl FnOnce(Self, &mut Window, &mut Context<Self>) -> Self,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        // 焦点离开菜单（如点击窗口其他区域）即关闭。
        let _on_blur_subscription = cx.on_blur(&focus_handle, window, |this, window, cx| {
            this.cancel(&Cancel, window, cx);
        });
        build(
            Self {
                root: MenuPanel::new(Vec::new()),
                submenu: None,
                focus_handle,
                action_context: None,
                _on_blur_subscription,
            },
            window,
            cx,
        )
    }

    /// 记录菜单打开时的焦点上下文；
    /// 确认 action 条目前先归还焦点，使 action 在打开菜单前的焦点链上派发。
    pub fn context(mut self, focus: FocusHandle) -> Self {
        self.action_context = Some(focus);
        self
    }

    pub fn separator(mut self) -> Self {
        self.root.items.push(ContextMenuItem::Separator);
        self
    }

    pub fn entry(mut self, entry: ContextMenuEntry) -> Self {
        self.root.items.push(ContextMenuItem::Entry(entry));
        self
    }

    fn is_selectable(item: &ContextMenuItem) -> bool {
        matches!(item, ContextMenuItem::Entry(entry) if !entry.disabled)
    }

    // 两个面板共用一个焦点和关闭会话。鼠标与键盘都操作当前展开的面板。
    fn active(&self) -> &MenuPanel {
        self.submenu.as_ref().unwrap_or(&self.root)
    }

    pub(super) fn submenu_contains(&self, position: Point<Pixels>) -> bool {
        self.submenu
            .as_ref()
            .is_some_and(|panel| panel.bounds.get().contains(&position))
    }

    fn open_submenu(&mut self, _: &OpenSubmenu, _: &mut Window, cx: &mut Context<Self>) {
        if self.submenu.is_some() {
            return;
        }
        let Some(ix) = self.root.selected_index else {
            return;
        };
        if let ContextMenuItem::Entry(ContextMenuEntry {
            behavior: EntryBehavior::Submenu(items),
            ..
        }) = &self.root.items[ix]
        {
            let mut panel = MenuPanel::new(items.to_vec());
            if let Some(index) = panel.items.iter().position(Self::is_selectable) {
                panel.select(index);
            }
            self.submenu = Some(panel);
            cx.notify();
        }
    }

    fn close_submenu(&mut self, _: &CloseSubmenu, _: &mut Window, cx: &mut Context<Self>) {
        if self.submenu.take().is_some() {
            cx.notify();
        }
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.active();
        let Some(ix) = panel.selected_index else {
            cx.emit(DismissEvent);
            return;
        };
        if let ContextMenuItem::Entry(entry) = &panel.items[ix] {
            match &entry.behavior {
                EntryBehavior::Submenu(_) => self.open_submenu(&OpenSubmenu, window, cx),
                EntryBehavior::Invoke(handler) => {
                    handler(self.action_context.as_ref(), window, cx);
                    cx.emit(DismissEvent);
                }
            }
        }
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active().items.iter().position(Self::is_selectable) {
            self.select_index(ix, cx);
        }
    }

    /// 初始高亮已勾选的可用项，否则高亮第一项，并将其滚入可见区域。
    pub fn select_checked_or_first(mut self) -> Self {
        if let Some(index) = self.root.items.iter()
            .position(|item| matches!(item, ContextMenuItem::Entry(entry) if entry.checked && !entry.disabled))
            .or_else(|| self.root.items.iter().position(Self::is_selectable)) {
            self.root.select(index);
        }
        self
    }

    fn handle_select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active().items.iter().rposition(Self::is_selectable) {
            self.select_index(ix, cx);
        }
    }

    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active().selected_index
            && let Some(next) = self
                .active()
                .items
                .iter()
                .enumerate()
                .skip(ix + 1)
                .find(|(_, item)| Self::is_selectable(item))
                .map(|(ix, _)| ix)
        {
            self.select_index(next, cx);
            return;
        }
        self.select_first(&SelectFirst, window, cx);
    }

    fn select_previous(&mut self, _: &SelectPrevious, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active().selected_index
            && let Some(previous) = self
                .active()
                .items
                .iter()
                .enumerate()
                .take(ix)
                .rev()
                .find(|(_, item)| Self::is_selectable(item))
                .map(|(ix, _)| ix)
        {
            self.select_index(previous, cx);
            return;
        }
        self.handle_select_last(&SelectLast, window, cx);
    }

    fn select_index(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.active().selected_index != Some(ix) {
            self.submenu.as_mut().unwrap_or(&mut self.root).select(ix);
            cx.notify();
        }
    }

    fn point_at(&mut self, child: bool, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !child && self.root.selected_index != Some(ix) {
            self.close_submenu(&CloseSubmenu, window, cx);
        }
        if child || self.submenu.is_none() {
            self.select_index(ix, cx);
            if !child {
                self.open_submenu(&OpenSubmenu, window, cx);
            }
        }
    }

    /// 单个菜单项的行内容：名称靠左、行尾说明贴行尾。
    fn render_entry(
        &self,
        child: bool,
        ix: usize,
        entry: &ContextMenuEntry,
        has_toggles: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let prefix = if child { "submenu" } else { "context-menu" };
        let selected = if child { self.active() } else { &self.root }.selected_index == Some(ix);
        let colors = *color::current(cx);
        let ContextMenuEntry {
            label,
            end_slot_text,
            checked,
            disabled,
            ..
        } = entry;

        let row = ListItem::new(("context-menu-item", ix))
            .rounded()
            .disabled(*disabled)
            .toggle_state(selected)
            .when(has_toggles, |row| {
                row.start_slot(
                    div()
                        .debug_selector(move || format!("{prefix}-check-{ix}"))
                        // 未勾选的项用不可见占位保持同列对齐。
                        .when(!*checked, |slot| slot.invisible())
                        .child(SvgIcon::new("icons/check.svg").color(if *disabled {
                            colors.text_disabled
                        } else {
                            colors.icon_accent
                        })),
                )
            })
            .child(
                div()
                    .debug_selector(move || format!("{prefix}-label-{ix}"))
                    .min_w_0()
                    .text_ellipsis()
                    .child(label.clone()),
            )
            .when(matches!(entry.behavior, EntryBehavior::Submenu(_)), |row| {
                row.end_slot(SvgIcon::new("icons/chevron_right.svg"))
            })
            .when_some(end_slot_text.clone(), |row, text| {
                row.end_slot(
                    Shortcut::new(text)
                        .disabled(*disabled)
                        .debug_selector(format!("{prefix}-shortcut-{ix}")),
                )
            });

        div()
            .id(("context-menu-row", ix))
            .debug_selector(move || format!("{prefix}-item-{ix}"))
            .when(!*disabled, |row| {
                row.on_mouse_move(cx.listener(move |this, _, window, cx| {
                    this.point_at(child, ix, window, cx);
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.point_at(child, ix, window, cx);
                    if child || this.submenu.is_none() {
                        this.confirm(&Confirm, window, cx);
                    }
                }))
            })
            .relative()
            .child(row)
            .when(!child && selected, |row| {
                row.children(self.submenu.as_ref().map(|panel| {
                    let content = self.render_panel(panel, true, window, cx);
                    let bounds = panel.bounds.clone();
                    canvas(
                        move |trigger, window, cx| {
                            let margin = scale::to_pixels(scale::S6, window);
                            let viewport = window.viewport_size();
                            let mut element = div()
                                .min_w(
                                    Self::SUGGESTED_WIDTH
                                        .min((viewport.width - margin * 2.).max(Pixels::ZERO)),
                                )
                                .occlude()
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .debug_selector(|| "submenu-panel".into())
                                .child(content)
                                .into_any_element();
                            let size = element.layout_as_root(
                                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                                window,
                                cx,
                            );
                            let right = viewport.width - margin - size.width;
                            let x = if trigger.right() <= right {
                                trigger.right()
                            } else {
                                (trigger.left() - size.width).max(margin)
                            };
                            let y = trigger
                                .top()
                                .min(viewport.height - margin - size.height)
                                .max(margin);
                            bounds.set(Bounds::new(point(x, y), size));
                            window.defer_draw(element, point(x, y), 2, None);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                }))
            })
    }

    fn render_panel(
        &self,
        panel: &MenuPanel,
        child: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        // 勾选列只在菜单确实含勾选项时占用，普通菜单项不预留缩进。
        let has_toggles = panel
            .items
            .iter()
            .any(|item| matches!(item, ContextMenuItem::Entry(entry) if entry.checked));
        let viewport = window.viewport_size();
        let outer_padding = scale::to_pixels(scale::S4, window) * 2.0 + px(2.0);
        // 长菜单保留窗口上下文；边框和内边距也计入高度预算。
        let max_height = (row_height(window, cx) * 18.0)
            .min(viewport.height * 0.75 - outer_padding)
            .max(Pixels::ZERO);

        let mut rows = div()
            .id("context-menu-rows")
            // test cfg 下注册 debug bounds，供面板布局断言使用。
            .debug_selector(|| "context-menu-rows".into())
            .max_h(max_height)
            .min_h_0()
            .track_scroll(&panel.scroll_handle)
            .overflow_y_scroll();

        for (ix, item) in panel.items.iter().enumerate() {
            match item {
                ContextMenuItem::Separator => {
                    rows = rows.child(
                        div()
                            .my(scale::S4)
                            .mx(scale::S8)
                            .child(Divider::horizontal(cx)),
                    );
                }
                ContextMenuItem::Entry(entry) => {
                    rows = rows.child(self.render_entry(child, ix, entry, has_toggles, window, cx));
                }
            }
        }

        Surface::floating(cx)
            .nested(ListItem::CORNER_RADIUS, scale::S4)
            .id("context-menu")
            .relative()
            .debug_selector(|| "context-menu".into())
            .max_h(max_height + outer_padding)
            .max_w((viewport.width - scale::to_pixels(scale::S12, window)).max(Pixels::ZERO))
            .flex()
            .flex_col()
            .min_h_0()
            .occlude()
            .when(!child, |surface| {
                surface
                    .track_focus(&self.focus_handle)
                    .key_context("menu")
                    .on_action(cx.listener(Self::select_first))
                    .on_action(cx.listener(Self::handle_select_last))
                    .on_action(cx.listener(Self::select_next))
                    .on_action(cx.listener(Self::select_previous))
                    .on_action(cx.listener(Self::confirm))
                    .on_action(cx.listener(Self::cancel))
                    .on_action(cx.listener(Self::open_submenu))
                    .on_action(cx.listener(Self::close_submenu))
            })
            .child(rows)
            .child(
                panel
                    .scrollbar
                    .overlay()
                    .debug_selector(|| "context-menu-scrollbar".into()),
            )
            .into_any_element()
    }
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_panel(&self.root, false, window, cx)
    }
}

#[cfg(test)]
#[path = "tests/context_menu_tests.rs"]
mod tests;
