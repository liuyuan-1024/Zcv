//! `ContextMenu` —— 通用菜单面板。
//!
//! 承载菜单项呈现、键盘导航、鼠标移动保护与确认派发，不决定浮层挂载方式：
//! 菜单部署由 ContextMenuHost 管理，子菜单侧向定位由 Overlay 统一承担。
//! 菜单外观（背景、边框、勾选列、尾部说明列）由本组件统一提供。

use std::{cell::Cell, rc::Rc};

use gpui::{
    Action, AnyElement, App, Context, DismissEvent, Entity, EntityId, EventEmitter, FocusHandle,
    Focusable, MouseMoveEvent, Pixels, Point, ScrollHandle, SharedString, Subscription, Window,
    div, prelude::*, px,
};
use zcv_actions::menu::{
    Cancel, CloseSubmenu, Confirm, OpenSubmenu, SelectFirst, SelectLast, SelectNext, SelectPrevious,
};
use zcv_theme::{color, scale};

use crate::{
    Divider, ListItem, MICRO_INSET, MouseInteraction, OverlayAnchor, OverlayPlacement, OverlaySide,
    Scrollbar, Shortcut, Surface, SvgIcon, overlay, row_height,
};

/// 菜单项确认回调；参数为菜单打开时的焦点上下文。
type EntryHandler = Rc<dyn Fn(Option<&FocusHandle>, &mut Window, &mut App)>;

/// 子菜单允许包含的条目；类型系统保证不支持三级及以上嵌套。
#[derive(Clone)]
pub enum SubmenuItem {
    Separator,
    Info(SharedString),
    Entry(ContextMenuEntry),
}

impl SubmenuItem {
    fn is_selectable(&self) -> bool {
        matches!(self, Self::Entry(entry) if !entry.disabled)
    }

    fn is_checked(&self) -> bool {
        matches!(self, Self::Entry(entry) if entry.checked)
    }
}

impl From<ContextMenuEntry> for SubmenuItem {
    fn from(entry: ContextMenuEntry) -> Self {
        Self::Entry(entry)
    }
}

/// 根菜单中的子菜单分类条目。
#[derive(Clone)]
pub struct ContextMenuSubmenu {
    label: SharedString,
    disabled: bool,
    items: Rc<[SubmenuItem]>,
}

impl ContextMenuSubmenu {
    pub fn new(label: impl Into<SharedString>, items: Vec<SubmenuItem>) -> Self {
        Self {
            label: label.into(),
            disabled: false,
            items: items.into(),
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// 根菜单条目：叶子条目（分隔线、只读信息、可执行命令）或二级子菜单分类。
#[derive(Clone)]
pub(crate) enum ContextMenuItem {
    Leaf(SubmenuItem),
    Submenu(ContextMenuSubmenu),
}

impl ContextMenuItem {
    fn is_selectable(&self) -> bool {
        match self {
            Self::Leaf(item) => item.is_selectable(),
            Self::Submenu(submenu) => !submenu.disabled,
        }
    }

    fn is_checked(&self) -> bool {
        matches!(self, Self::Leaf(item) if item.is_checked())
    }
}

impl From<SubmenuItem> for ContextMenuItem {
    fn from(item: SubmenuItem) -> Self {
        Self::Leaf(item)
    }
}

impl From<ContextMenuEntry> for ContextMenuItem {
    fn from(entry: ContextMenuEntry) -> Self {
        Self::Leaf(SubmenuItem::Entry(entry))
    }
}

impl From<ContextMenuSubmenu> for ContextMenuItem {
    fn from(submenu: ContextMenuSubmenu) -> Self {
        Self::Submenu(submenu)
    }
}

/// 可选中的叶子菜单命令。
///
/// `handler` 的第一个参数是菜单打开时的焦点上下文：
/// 确认前先把焦点归还给该上下文，保证 action 在打开菜单前的焦点链上派发。
#[derive(Clone)]
pub struct ContextMenuEntry {
    label: SharedString,
    end_slot_text: Option<SharedString>,
    shortcut_action: Option<Rc<dyn Action>>,
    checked: bool,
    disabled: bool,
    handler: EntryHandler,
}

impl ContextMenuEntry {
    /// 空操作条目；实际行为通过 `handler` 或 `action` 提供。
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            end_slot_text: None,
            shortcut_action: None,
            checked: false,
            disabled: false,
            handler: Rc::new(|_, _, _| {}),
        }
    }

    /// 执行指定 action 的条目；自动显示当前快捷键，确认时先归还焦点上下文再派发。
    pub fn action(label: impl Into<SharedString>, action: impl Action + 'static) -> Self {
        Self::boxed_action(label, Box::new(action))
    }

    /// 执行已类型擦除的 action 条目；自动显示当前快捷键，确认时先归还焦点上下文再派发。
    pub(crate) fn boxed_action(label: impl Into<SharedString>, action: Box<dyn Action>) -> Self {
        let action: Rc<dyn Action> = Rc::from(action);
        let dispatch_action = action.clone();
        let mut entry = Self::new(label).handler(
            move |context: Option<&FocusHandle>, window: &mut Window, cx: &mut App| {
                if let Some(context) = context {
                    window.focus(context, cx);
                }
                window.dispatch_action(dispatch_action.boxed_clone(), cx);
            },
        );
        entry.shortcut_action = Some(action);
        entry
    }

    /// 绑定关联动作与自定义回调的条目；自动显示当前快捷键，点击时直接执行回调。
    pub fn action_handler(
        label: impl Into<SharedString>,
        action: impl Action + 'static,
        handler: impl Fn(Option<&FocusHandle>, &mut Window, &mut App) + 'static,
    ) -> Self {
        let mut entry = Self::new(label).handler(handler);
        entry.shortcut_action = Some(Rc::new(action));
        entry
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
        self.handler = Rc::new(handler);
        self
    }

    /// 行尾说明文本（如快捷键）；没有时不占位。
    pub fn end_slot_text(mut self, text: impl Into<SharedString>) -> Self {
        self.end_slot_text = Some(text.into());
        self
    }
}

/// 通用菜单面板。
pub struct ContextMenu {
    root: RootMenuPanel,
    submenu: Option<SubmenuPanel>,
    focus_handle: FocusHandle,
    action_context: Option<FocusHandle>,
    _on_blur_subscription: Subscription,
}

struct ActivePanelQuery {
    selected: Option<usize>,
    len: usize,
    is_selectable: fn(&ContextMenu, usize) -> bool,
}

struct PanelState {
    selected_index: Option<usize>,
    scroll_handle: ScrollHandle,
    scrollbar: Scrollbar<ScrollHandle>,
}

impl PanelState {
    fn new(owner: EntityId) -> Self {
        let scroll_handle = ScrollHandle::new();
        Self {
            selected_index: None,
            scrollbar: Scrollbar::vertical(scroll_handle.clone(), owner),
            scroll_handle,
        }
    }

    fn select(&mut self, index: usize) {
        self.selected_index = Some(index);
        self.scroll_handle.scroll_to_item(index);
    }
}

struct RootMenuPanel {
    items: Vec<ContextMenuItem>,
    state: PanelState,
}

impl RootMenuPanel {
    fn new(owner: EntityId) -> Self {
        Self {
            items: Vec::new(),
            state: PanelState::new(owner),
        }
    }
}

#[derive(Default)]
struct SubmenuPointerGuard {
    last_position: Option<Point<Pixels>>,
}

impl SubmenuPointerGuard {
    /// 判断鼠标是否正从父菜单斜向移动到已打开的子菜单。
    ///
    /// 仅当鼠标向子菜单近侧边界前进，且落入由上一次位置到子菜单上下边界（含安全边距）
    /// 张成的保护走廊内时返回 true，避免经过相邻分类时误关闭子菜单。
    fn should_protect(
        &mut self,
        current: Point<Pixels>,
        placement: Option<OverlayPlacement>,
        pad: Pixels,
    ) -> bool {
        let Some(placement) = placement else {
            return false;
        };
        if !placement.trigger_visible
            || placement.bounds.size.width <= Pixels::ZERO
            || placement.bounds.size.height <= Pixels::ZERO
        {
            return false;
        }
        let Some(prev) = self.last_position else {
            return false;
        };
        let bounds = placement.bounds;
        let near_x = match placement.side {
            OverlaySide::Right => bounds.left(),
            OverlaySide::Left => bounds.right(),
        };
        let (dx, total_dx) = match placement.side {
            OverlaySide::Right if current.x > prev.x && current.x <= near_x && near_x > prev.x => {
                (current.x - prev.x, near_x - prev.x)
            }
            OverlaySide::Left if current.x < prev.x && current.x >= near_x && prev.x > near_x => {
                (prev.x - current.x, prev.x - near_x)
            }
            _ => return false,
        };
        let t = f32::from(dx) / f32::from(total_dx);
        let min_y = prev.y + (bounds.top() - pad - prev.y) * t;
        let max_y = prev.y + (bounds.bottom() + pad - prev.y) * t;
        if current.y >= min_y && current.y <= max_y {
            self.last_position = Some(current);
            true
        } else {
            false
        }
    }
}

struct SubmenuPanel {
    trigger_index: usize,
    items: Rc<[SubmenuItem]>,
    state: PanelState,
    placement: Rc<Cell<Option<OverlayPlacement>>>,
    pointer_guard: SubmenuPointerGuard,
}

impl SubmenuPanel {
    fn new(
        trigger_index: usize,
        items: Rc<[SubmenuItem]>,
        pointer_position: Option<Point<Pixels>>,
        owner: EntityId,
    ) -> Self {
        let mut submenu = Self {
            trigger_index,
            items,
            state: PanelState::new(owner),
            placement: Rc::default(),
            pointer_guard: SubmenuPointerGuard {
                last_position: pointer_position,
            },
        };
        if let Some(index) = submenu.items.iter().position(SubmenuItem::is_selectable) {
            submenu.state.select(index);
        }
        submenu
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
    pub(crate) const SUGGESTED_WIDTH: Pixels = px(200.0);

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
        let owner = cx.entity_id();
        build(
            Self {
                root: RootMenuPanel::new(owner),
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
        self.root
            .items
            .push(ContextMenuItem::Leaf(SubmenuItem::Separator));
        self
    }

    pub fn info(mut self, label: impl Into<SharedString>) -> Self {
        self.root
            .items
            .push(ContextMenuItem::Leaf(SubmenuItem::Info(label.into())));
        self
    }

    pub fn entry(mut self, entry: ContextMenuEntry) -> Self {
        self.root
            .items
            .push(ContextMenuItem::Leaf(SubmenuItem::Entry(entry)));
        self
    }

    pub fn submenu(mut self, submenu: ContextMenuSubmenu) -> Self {
        self.root.items.push(ContextMenuItem::Submenu(submenu));
        self
    }

    /// 初始高亮已勾选的可用项，否则高亮第一项，并将其滚入可见区域。
    pub fn select_checked_or_first(mut self) -> Self {
        if let Some(index) = self
            .root
            .items
            .iter()
            .position(|item| item.is_checked() && item.is_selectable())
            .or_else(|| {
                self.root
                    .items
                    .iter()
                    .position(ContextMenuItem::is_selectable)
            })
        {
            self.root.state.select(index);
        }
        self
    }

    pub(super) fn submenu_contains(&self, position: Point<Pixels>) -> bool {
        self.submenu
            .as_ref()
            .and_then(|submenu| submenu.placement.get())
            .is_some_and(|placement| {
                placement.trigger_visible && placement.bounds.contains(&position)
            })
    }

    fn open_submenu_at(
        &mut self,
        ix: usize,
        pointer_position: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        if self.submenu.as_ref().is_some_and(|s| s.trigger_index == ix) {
            return;
        }
        if let Some(ContextMenuItem::Submenu(submenu)) = self.root.items.get(ix)
            && !submenu.disabled
        {
            self.submenu = Some(SubmenuPanel::new(
                ix,
                Rc::clone(&submenu.items),
                pointer_position,
                cx.entity_id(),
            ));
            cx.notify();
        }
    }

    fn close_submenu_if_hidden(&mut self, trigger_index: usize, cx: &mut Context<Self>) {
        if self
            .submenu
            .as_ref()
            .is_some_and(|submenu| submenu.trigger_index == trigger_index)
        {
            self.submenu = None;
            cx.notify();
        }
    }

    fn open_submenu(&mut self, _: &OpenSubmenu, _: &mut Window, cx: &mut Context<Self>) {
        if self.submenu.is_some() {
            return;
        }
        let Some(ix) = self.root.state.selected_index else {
            return;
        };
        self.open_submenu_at(ix, None, cx);
    }

    fn close_submenu(&mut self, _: &CloseSubmenu, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(submenu) = self.submenu.take() {
            self.root.state.select(submenu.trigger_index);
            cx.notify();
        }
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(submenu) = &self.submenu {
            let Some(ix) = submenu.state.selected_index else {
                cx.emit(DismissEvent);
                return;
            };
            if let Some(SubmenuItem::Entry(entry)) = submenu.items.get(ix)
                && !entry.disabled
            {
                (entry.handler)(self.action_context.as_ref(), window, cx);
                cx.emit(DismissEvent);
            }
            return;
        }

        let Some(ix) = self.root.state.selected_index else {
            cx.emit(DismissEvent);
            return;
        };
        match self.root.items.get(ix) {
            Some(ContextMenuItem::Submenu(submenu)) if !submenu.disabled => {
                self.open_submenu(&OpenSubmenu, window, cx);
            }
            Some(ContextMenuItem::Leaf(SubmenuItem::Entry(entry))) if !entry.disabled => {
                (entry.handler)(self.action_context.as_ref(), window, cx);
                cx.emit(DismissEvent);
            }
            _ => {}
        }
    }

    fn cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        self.submenu = None;
        cx.emit(DismissEvent);
    }

    fn active_panel_query(&self) -> ActivePanelQuery {
        match &self.submenu {
            Some(submenu) => ActivePanelQuery {
                selected: submenu.state.selected_index,
                len: submenu.items.len(),
                is_selectable: |this, ix| {
                    this.submenu
                        .as_ref()
                        .is_some_and(|s| s.items[ix].is_selectable())
                },
            },
            None => ActivePanelQuery {
                selected: self.root.state.selected_index,
                len: self.root.items.len(),
                is_selectable: |this, ix| this.root.items[ix].is_selectable(),
            },
        }
    }

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        let query = self.active_panel_query();
        if let Some(ix) = (0..query.len).find(|&ix| (query.is_selectable)(self, ix)) {
            self.select_active_index(ix, cx);
        }
    }

    fn handle_select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        let query = self.active_panel_query();
        if let Some(ix) = (0..query.len)
            .rev()
            .find(|&ix| (query.is_selectable)(self, ix))
        {
            self.select_active_index(ix, cx);
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let query = self.active_panel_query();
        let next = query
            .selected
            .and_then(|ix| (ix + 1..query.len).find(|&i| (query.is_selectable)(self, i)))
            .or_else(|| (0..query.len).find(|&i| (query.is_selectable)(self, i)));
        if let Some(ix) = next {
            self.select_active_index(ix, cx);
        }
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        let query = self.active_panel_query();
        let prev = query
            .selected
            .and_then(|ix| (0..ix).rev().find(|&i| (query.is_selectable)(self, i)))
            .or_else(|| {
                (0..query.len)
                    .rev()
                    .find(|&i| (query.is_selectable)(self, i))
            });
        if let Some(ix) = prev {
            self.select_active_index(ix, cx);
        }
    }

    fn select_active_index(&mut self, ix: usize, cx: &mut Context<Self>) {
        let state = match &mut self.submenu {
            Some(submenu) => &mut submenu.state,
            None => &mut self.root.state,
        };
        if state.selected_index != Some(ix) {
            state.select(ix);
            cx.notify();
        }
    }

    fn point_at_root(
        &mut self,
        ix: usize,
        position: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(submenu) = &mut self.submenu {
            if submenu.trigger_index == ix {
                submenu.pointer_guard.last_position = Some(position);
                return;
            }
            let pad = scale::to_pixels(scale::S8, window);
            let placement = submenu.placement.get();
            if submenu
                .pointer_guard
                .should_protect(position, placement, pad)
            {
                return;
            }
            self.submenu = None;
            cx.notify();
        }
        if self.root.state.selected_index != Some(ix) {
            self.root.state.select(ix);
            cx.notify();
        }
        self.open_submenu_at(ix, Some(position), cx);
    }

    fn point_at_submenu(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(submenu) = &mut self.submenu
            && submenu.state.selected_index != Some(ix)
        {
            submenu.state.select(ix);
            cx.notify();
        }
    }

    fn click_root(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.submenu.as_ref().is_some_and(|s| s.trigger_index != ix) {
            self.submenu = None;
            cx.notify();
        }
        if self.root.state.selected_index != Some(ix) {
            self.root.state.select(ix);
            cx.notify();
        }
        match self.root.items.get(ix) {
            Some(ContextMenuItem::Submenu(_)) => self.open_submenu_at(ix, None, cx),
            Some(ContextMenuItem::Leaf(SubmenuItem::Entry(_))) => {
                self.confirm(&Confirm, window, cx)
            }
            _ => {}
        }
    }

    fn render_entry_row(
        &self,
        prefix: &'static str,
        ix: usize,
        entry: &ContextMenuEntry,
        selected: bool,
        has_toggles: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = *color::current(cx);
        let ContextMenuEntry {
            label,
            end_slot_text,
            shortcut_action,
            checked,
            disabled,
            ..
        } = entry;
        let end_slot = end_slot_text.clone().or_else(|| {
            shortcut_action
                .as_deref()
                .and_then(|action| zcv_keymap::display_shortcut(action, cx))
                .map(SharedString::from)
        });

        ListItem::new((prefix, ix))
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
            .when_some(end_slot, |row, text| {
                row.end_slot(
                    Shortcut::new(text)
                        .disabled(*disabled)
                        .debug_selector(format!("{prefix}-shortcut-{ix}")),
                )
            })
    }

    fn render_info_row(
        &self,
        prefix: &'static str,
        ix: usize,
        label: &SharedString,
        has_toggles: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = *color::current(cx);
        ListItem::new((prefix, ix))
            .disabled(true)
            .when(has_toggles, |row| {
                row.start_slot(
                    div()
                        .invisible()
                        .child(SvgIcon::new("icons/check.svg").color(colors.text_disabled)),
                )
            })
            .child(
                div()
                    .debug_selector(move || format!("{prefix}-info-{ix}"))
                    .min_w_0()
                    .text_ellipsis()
                    .text_color(colors.text_muted)
                    .child(label.clone()),
            )
    }

    fn render_leaf_row(
        &self,
        is_submenu: bool,
        ix: usize,
        item: &SubmenuItem,
        selected: bool,
        has_toggles: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let prefix = if is_submenu {
            "submenu"
        } else {
            "context-menu"
        };
        let row_id = if is_submenu {
            "submenu-row"
        } else {
            "context-menu-row"
        };
        match item {
            SubmenuItem::Separator => div()
                .my(scale::S4)
                .mx(scale::S8)
                .child(Divider::horizontal(cx))
                .into_any_element(),
            SubmenuItem::Info(label) => div()
                .id((row_id, ix))
                .debug_selector(move || format!("{prefix}-item-{ix}"))
                .child(self.render_info_row(prefix, ix, label, has_toggles, cx))
                .into_any_element(),
            SubmenuItem::Entry(entry) => {
                let row = self.render_entry_row(prefix, ix, entry, selected, has_toggles, cx);
                div()
                    .id((row_id, ix))
                    .debug_selector(move || format!("{prefix}-item-{ix}"))
                    .when(!entry.disabled, |row| {
                        row.on_mouse_move(cx.listener(
                            move |this, event: &MouseMoveEvent, window, cx| {
                                if is_submenu {
                                    this.point_at_submenu(ix, cx);
                                } else {
                                    this.point_at_root(ix, event.position, window, cx);
                                }
                            },
                        ))
                        .on_action_click(cx.listener(
                            move |this, _, window, cx| {
                                if is_submenu {
                                    this.point_at_submenu(ix, cx);
                                    this.confirm(&Confirm, window, cx);
                                } else {
                                    this.click_root(ix, window, cx);
                                }
                            },
                        ))
                    })
                    .child(row)
                    .into_any_element()
            }
        }
    }

    fn render_root_row(
        &self,
        ix: usize,
        item: &ContextMenuItem,
        has_toggles: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        match item {
            ContextMenuItem::Leaf(leaf) => self.render_leaf_row(
                false,
                ix,
                leaf,
                self.root.state.selected_index == Some(ix),
                has_toggles,
                cx,
            ),
            ContextMenuItem::Submenu(submenu) => {
                let selected = self.root.state.selected_index == Some(ix);
                let open_for_this = self
                    .submenu
                    .as_ref()
                    .filter(|open| open.trigger_index == ix);
                let row = ListItem::new(("context-menu-submenu", ix))
                    .disabled(submenu.disabled)
                    .toggle_state(selected || open_for_this.is_some())
                    .when(has_toggles, |row| {
                        row.start_slot(div().invisible().child(SvgIcon::new("icons/check.svg")))
                    })
                    .child(
                        div()
                            .debug_selector(move || format!("context-menu-label-{ix}"))
                            .min_w_0()
                            .text_ellipsis()
                            .child(submenu.label.clone()),
                    )
                    .end_slot(SvgIcon::new("icons/chevron_right.svg"));

                div()
                    .id(("context-menu-row", ix))
                    .debug_selector(move || format!("context-menu-item-{ix}"))
                    .when(!submenu.disabled, |row| {
                        row.on_mouse_move(cx.listener(
                            move |this, event: &MouseMoveEvent, window, cx| {
                                this.point_at_root(ix, event.position, window, cx);
                            },
                        ))
                        .on_action_click(cx.listener(
                            move |this, _, window, cx| {
                                this.click_root(ix, window, cx);
                            },
                        ))
                    })
                    .relative()
                    .child(row)
                    .when_some(open_for_this, |row, open| {
                        let placement_cell = open.placement.clone();
                        let menu_entity = cx.entity().downgrade();
                        let trigger_index = open.trigger_index;
                        let content = self.render_submenu_panel(open, window, cx);
                        row.child(
                            overlay(window)
                                .anchor(OverlayAnchor::AtTriggerSide)
                                .min_width(Self::SUGGESTED_WIDTH)
                                .priority(2)
                                .on_layout(move |placement, window, cx| {
                                    placement_cell.set(Some(placement));
                                    if !placement.trigger_visible {
                                        let menu_entity = menu_entity.clone();
                                        window.defer(cx, move |_, cx| {
                                            let _ = menu_entity.update(cx, |this, cx| {
                                                this.close_submenu_if_hidden(trigger_index, cx);
                                            });
                                        });
                                    }
                                })
                                .child(
                                    div()
                                        .debug_selector(|| "submenu-panel".into())
                                        .child(content),
                                ),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn panel_chrome(
        &self,
        state: &PanelState,
        rows: impl IntoIterator<Item = AnyElement>,
        child: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        self.panel_chrome_inner(state, &mut rows.into_iter(), child, window, cx)
    }

    fn panel_chrome_inner(
        &self,
        state: &PanelState,
        rows: &mut dyn Iterator<Item = AnyElement>,
        child: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let viewport = window.viewport_size();
        let outer_padding = scale::to_pixels(scale::S4, window) * 2.0 + px(2.0);
        // 长菜单保留窗口上下文；边框和内边距也计入高度预算。
        let max_height = (row_height(window, cx) * 18.0)
            .min(viewport.height * 0.75 - outer_padding)
            .max(Pixels::ZERO);

        let scrollable = state.scroll_handle.max_offset().y > Pixels::ZERO;
        let rows_container = div()
            .id(if child {
                "submenu-rows"
            } else {
                "context-menu-rows"
            })
            .debug_selector(move || {
                if child {
                    "submenu-rows".into()
                } else {
                    "context-menu-rows".into()
                }
            })
            .max_h(max_height)
            .min_h_0()
            .when(scrollable, |el| el.pr(MICRO_INSET))
            .track_scroll(&state.scroll_handle)
            .overflow_y_scroll()
            .children(rows);

        Surface::floating(cx)
            .panel_box()
            .id(if child {
                "submenu-surface"
            } else {
                "context-menu"
            })
            .relative()
            .when(!child, |surface| {
                surface.debug_selector(|| "context-menu".into())
            })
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
            .child(rows_container)
            .child(
                state
                    .scrollbar
                    .overlay()
                    .debug_selector(|| "context-menu-scrollbar".into()),
            )
            .into_any_element()
    }

    fn render_submenu_panel(
        &self,
        panel: &SubmenuPanel,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let has_toggles = panel.items.iter().any(SubmenuItem::is_checked);
        let rows = panel.items.iter().enumerate().map(|(ix, item)| {
            self.render_leaf_row(
                true,
                ix,
                item,
                panel.state.selected_index == Some(ix),
                has_toggles,
                cx,
            )
        });
        self.panel_chrome(&panel.state, rows, true, window, cx)
    }
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_toggles = self.root.items.iter().any(ContextMenuItem::is_checked);
        let rows = self
            .root
            .items
            .iter()
            .enumerate()
            .map(|(ix, item)| self.render_root_row(ix, item, has_toggles, window, cx));
        self.panel_chrome(&self.root.state, rows, false, window, cx)
    }
}

#[cfg(test)]
#[path = "tests/context_menu_tests.rs"]
mod tests;
