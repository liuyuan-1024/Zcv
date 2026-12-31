//! Pane —— 单个编辑区 Pane 的 Entity。
//!
//! 持有自己的 FocusHandle、tabs、激活状态。
//! 渲染标签栏和编辑器内容，处理键盘事件。
//! Pane 通过 [`ItemHandle`] trait 统操作标签页，不依赖具体视图类型。

use std::{
    collections::{HashSet, VecDeque},
    mem,
    ops::Deref,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

use anyhow::Context as _;

use gpui::{
    AnyElement, AnyView, App, Bounds, Context, DragMoveEvent, Entity, EntityId, EventEmitter,
    FocusHandle, IntoElement, Pixels, Point, Render, ScrollHandle, StyleRefinement, Subscription,
    Task, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use zcv_actions::{CloseTab, NextTab, PrevTab, ReopenClosedTab};
use zcv_project::Project;
use zcv_settings::{AutosaveSetting, SettingsStore};
use zcv_theme::{FileIcons, color};
use zcv_ui::{
    Button, ButtonSize, ContextMenu, ContextMenuEntry, ContextMenuHost, MouseInteraction, Surface,
    SvgIcon, Tab, TabBar, bar_actions,
};

use crate::{
    DefaultPage, ItemEvent, ItemHandle, PaneToolbar, ResolvedFilePath, SplitDirection,
    append_path_menu_entries,
    layout_state::{SerializedPane, SerializedPaneItem},
    workspace_state::saving::{SaveIntent, SaveOutcome, save_item},
};
use zcv_i18n::{key, t};

/// Pane 在所属分屏容器中的视觉角色，用于多屏降噪与焦点感知。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaneSplitState {
    /// 单个 Pane 未分屏：Pane 级按钮常显，标签栏不降噪。
    #[default]
    Single,
    /// 多分屏中的当前活跃 Pane：Pane 级按钮常显，标签栏高亮。
    Active,
    /// 多分屏中的非活跃 Pane：标签栏降噪，Pane 级按钮默认隐藏、Hover 时淡入；面板级按钮始终常显。
    Inactive,
}

// ═══ Pane 事件 ════════════════════════════════════════════════════════

/// Pane 对外发出的标签页事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneEvent {
    /// 新标签页添加。
    AddItem {
        item_id: EntityId,
    },
    /// 活动标签页切换。
    ActivateItem {
        item_id: EntityId,
        previous_item_id: Option<EntityId>,
    },
    /// 标签顺序或临时身份发生变化。
    ItemsChanged,
    /// 标签页被关闭。
    RemovedItem {
        item_id: EntityId,
    },
    ReopenClosedTab,
    /// 请求以指定标签（或当前活动标签）向目标方向分屏。
    SplitRequested {
        item_id: Option<EntityId>,
        direction: SplitDirection,
    },
    /// 跨 Pane 拖拽标签到当前 Pane 的标签栏或内容区。
    MoveItemToPane {
        from_pane: Entity<Pane>,
        item_id: EntityId,
        target_index: Option<usize>,
    },
    /// 拖拽标签到当前 Pane 的边缘热区触发分屏。
    DropItemToSplit {
        from_pane: Entity<Pane>,
        item_id: EntityId,
        direction: SplitDirection,
    },
    ItemError {
        message: String,
    },
    /// 关闭标签页时自动保存未完成，需提示用户保留或放弃编辑。
    CloseSaveNeedsAttention {
        item_id: EntityId,
    },
    /// 自动保存关闭时尝试关闭未保存的标签页，需由宿主弹出保存/放弃/取消确认。
    CloseUnsavedTab {
        item_id: EntityId,
    },
}

impl EventEmitter<PaneEvent> for Pane {}

const TAB_HOVER_GROUP: &str = "pane.tab";

// ═══ DraggedTab —— 拖拽载荷 + 幽灵视图 ═════════════════════════════

/// 拖拽过程中传递的数据，同时也是拖拽时跟随鼠标的幽灵视图。
/// 支持同 Pane 重排、跨 Pane 移动，以及拖到内容区边缘触发分屏。
#[derive(Clone)]
struct DraggedTab {
    pane: Entity<Pane>,
    item_id: EntityId,
    ix: usize,
    is_active: bool,
}

impl Render for DraggedTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, item) = self
            .pane
            .read(cx)
            .tabs
            .get(self.ix)
            .map(|item| (item.tab_content_text(cx), Some(item.boxed_clone())))
            .unwrap_or_default();
        let is_transient = self.pane.read(cx).is_transient_item(self.item_id);
        Surface::floating(cx)
            .border_color(color::current(cx).accent.opacity(0.6))
            .control_shell()
            .child(
                Tab::new("")
                    .selected(self.is_active)
                    .italic(is_transient)
                    .start_slot(item_icon(item.as_deref(), cx))
                    .end_slot(tab_end_button(
                        &self.pane,
                        self.item_id,
                        item.as_deref().is_some_and(|item| item.is_dirty(cx)),
                        item.as_deref()
                            .is_some_and(|item| is_preview_item(item, cx)),
                        window,
                        cx,
                    ))
                    .child(title),
            )
    }
}

// ═══ Pane 实体 ══════════════════════════════════════════════════

type TabBarTrailing = Rc<dyn Fn(&App) -> AnyElement>;

const MAX_CLOSED_TABS: usize = 1024;

#[derive(Default)]
struct ClosedTabs {
    entries: VecDeque<ClosedTab>,
    reopening: Option<ClosedTab>,
}

struct ClosedTab {
    closed_at: Instant,
    item: SerializedPaneItem,
}

/// 订阅只在 Item 属于当前标签集合期间生效。
struct TabEntry {
    item: Box<dyn ItemHandle>,
    _subscription: Subscription,
}

impl Deref for TabEntry {
    type Target = Box<dyn ItemHandle>;

    fn deref(&self) -> &Self::Target {
        &self.item
    }
}

/// 单个编辑区 Pane。
pub struct Pane {
    project: Entity<Project>,
    focus: FocusHandle,
    tabs: Vec<TabEntry>,
    active: Option<EntityId>,
    /// 按激活时间从旧到新排列的标签历史（末尾为最近激活）。
    activation_history: Vec<EntityId>,
    /// 由工作区为中心分屏启用，面板标签使用自己的生命周期。
    closed_tabs: Option<ClosedTabs>,
    /// 同一打开操作关联的临时标签；编辑或显式固定时整体提升。
    transient_items: HashSet<EntityId>,
    scroll_handle: ScrollHandle,
    /// 面板注入的标签栏右侧插槽构建器；每次渲染时构建元素并交给 TabBar。
    tab_bar_trailing: Option<TabBarTrailing>,
    /// 宿主提供的标签栏控件，与功能模块自有操作组合显示。
    tab_bar_controls: Option<AnyView>,
    /// 顶部工具区；工具项由装配层注册，Pane 只负责随活动项同步。
    pane_toolbar: Entity<PaneToolbar>,
    /// 标签页右键菜单宿主。
    context_menu: ContextMenuHost,
    /// 拖拽标签经过内容区边缘热区时的分屏落点预览方向。
    drag_split_direction: Option<SplitDirection>,
    /// 停靠面板内嵌的 Pane 使用 `panel_background`，使活动标签与面板内容区无缝衔接。
    panel_surface: bool,
    /// 在所属分屏容器中的活跃角色（由宿主同步）。
    split_state: PaneSplitState,
    /// 指针是否悬停在本 Pane 的标签栏上（多屏非活跃时用于淡入 Pane 级按钮）。
    tab_bar_hovered: bool,
}

impl Pane {
    pub fn new(project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        Self {
            project,
            context_menu: ContextMenuHost::new(focus.clone(), cx.entity_id()),
            focus,
            tabs: Vec::new(),
            active: None,
            activation_history: Vec::new(),
            closed_tabs: None,
            transient_items: HashSet::new(),
            scroll_handle: ScrollHandle::new(),
            tab_bar_trailing: None,
            tab_bar_controls: None,
            pane_toolbar: cx.new(|_| PaneToolbar::new()),
            drag_split_direction: None,
            panel_surface: false,
            split_state: PaneSplitState::Single,
            tab_bar_hovered: false,
        }
    }

    /// 标记此 Pane 承载停靠面板内容，背景与活动标签统一使用 `panel_background`。
    pub fn use_panel_surface(&mut self) {
        self.panel_surface = true;
    }

    /// 更新当前 Pane 在分屏容器中的视觉角色（单屏 / 多屏活跃 / 多屏非活跃）。
    pub fn set_split_state(&mut self, state: PaneSplitState, cx: &mut Context<Self>) {
        if self.split_state != state {
            self.split_state = state;
            cx.notify();
        }
    }

    pub fn split_state(&self) -> PaneSplitState {
        self.split_state
    }

    pub(crate) fn enable_closed_tabs(&mut self) {
        self.closed_tabs = Some(ClosedTabs::default());
    }

    pub(crate) fn transfer_closed_tabs_to(
        &mut self,
        target: &Entity<Self>,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = self.closed_tabs.take() else {
            return;
        };
        target.update(cx, |target, cx| {
            let Some(target_history) = &mut target.closed_tabs else {
                return;
            };
            // 来源分屏销毁时，进行中的恢复也失去打开目标，应随历史移交。
            target_history.entries.extend(history.entries);
            target_history.entries.extend(history.reopening);
            target_history
                .entries
                .make_contiguous()
                .sort_by_key(|entry| entry.closed_at);
            let excess = target_history.entries.len().saturating_sub(MAX_CLOSED_TABS);
            target_history.entries.drain(..excess);
            cx.notify();
        });
    }

    pub(crate) fn begin_reopen_closed_tab(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<SerializedPaneItem> {
        let history = self.closed_tabs.as_mut()?;
        if history.reopening.is_some() {
            return None;
        }
        let entry = history.entries.pop_back()?;
        let item = entry.item.clone();
        history.reopening = Some(entry);
        cx.notify();
        Some(item)
    }

    pub(crate) fn finish_reopen_closed_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(history) = &mut self.closed_tabs {
            history.reopening = None;
            cx.notify();
        }
    }

    /// 设置标签栏右侧功能插槽构建器，渲染时转发给 TabBar 的尾部插槽（不随标签滚动）。
    pub fn set_tab_bar_trailing<F>(&mut self, build: F)
    where
        F: Fn(&App) -> AnyElement + 'static,
    {
        self.tab_bar_trailing = Some(Rc::new(build));
    }

    /// 设置或移除宿主挂载的面板级标签栏控件（如底栏最大化/还原按钮）。
    pub fn set_tab_bar_controls(&mut self, controls: Option<AnyView>, cx: &mut Context<Self>) {
        self.tab_bar_controls = controls;
        cx.notify();
    }

    /// 序列化固定标签；临时源码与临时预览不持久化。
    pub(crate) fn serialized(&self, cx: &App) -> SerializedPane {
        let mut items = Vec::new();
        let mut active_item = None;
        for item in &self.tabs {
            if self.is_transient_item(item.item_id()) {
                continue;
            }
            let serialized_item = item.serialized_pane_item(cx);
            if let Some(serialized_item) = serialized_item {
                if self.active == Some(item.item_id()) {
                    active_item = Some(items.len());
                }
                items.push(serialized_item);
            }
        }
        SerializedPane { items, active_item }
    }

    /// 滚动到指定索引的标签到可视区域。
    fn scroll_to_tab(&self, ix: usize) {
        self.scroll_handle.scroll_to_item(ix);
    }

    pub(crate) fn add_item_at(
        &mut self,
        item: Box<dyn ItemHandle>,
        destination_index: Option<usize>,
        transient: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        let item_id = item.item_id();
        if transient {
            if item.is_dirty(cx) {
                self.transient_items.clear();
            } else {
                self.transient_items.insert(item_id);
            }
        }
        // 订阅 Item 事件：编辑提升临时标签、标题刷新、资源删除关闭标签。
        let pane = cx.entity().downgrade();
        let window_handle = window.window_handle();
        let subscription = item.subscribe_to_item_events(
            cx,
            Box::new(move |event, cx| {
                let Some(pane) = pane.upgrade() else {
                    return;
                };
                if matches!(event, ItemEvent::Close) {
                    cx.defer(move |cx| {
                        let _ = window_handle.update(cx, |_, window, cx| {
                            pane.update(cx, |pane, cx| pane.remove_tab(item_id, window, cx));
                        });
                    });
                    return;
                }
                pane.update(cx, |pane, cx| match event {
                    ItemEvent::Edit => pane.promote_transient_tab(item_id, cx),
                    ItemEvent::Error(message) => cx.emit(PaneEvent::ItemError { message }),
                    ItemEvent::UpdateTab => {
                        if pane.is_transient_item(item_id)
                            && pane
                                .tabs()
                                .find(|item| item.item_id() == item_id)
                                .is_some_and(|item| item.is_dirty(cx))
                        {
                            pane.promote_transient_tab(item_id, cx);
                        }
                        cx.notify();
                    }
                    ItemEvent::PathChanged | ItemEvent::UpdateBreadcrumbs => cx.notify(),
                    ItemEvent::ScrollChanged | ItemEvent::Close => {}
                });
            }),
        );

        let index = destination_index
            .unwrap_or(self.tabs.len())
            .min(self.tabs.len());
        self.tabs.insert(
            index,
            TabEntry {
                item,
                _subscription: subscription,
            },
        );
        cx.emit(PaneEvent::AddItem { item_id });
        self.activate_item_at(index, window, cx)
    }

    /// 加入已构造的 Item；内容选择和文件复用由调用方决定。
    pub fn open_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        transient: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        let item_id = item.item_id();
        if let Some(index) = self.index_for_item(item_id) {
            if !transient {
                self.promote_transient_tab(item_id, cx);
            }
            return self.activate_item_at(index, window, cx);
        }
        let index = self.take_replaceable_transient(window, cx);
        self.add_item_at(item, index, transient, window, cx)
    }

    /// 移除可安全替换的临时标签并返回其位置；脏标签会先提升为固定标签。
    fn take_replaceable_transient(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self
            .tabs
            .iter()
            .any(|item| self.is_transient_item(item.item_id()) && item.is_dirty(cx))
        {
            self.transient_items.clear();
            cx.emit(PaneEvent::ItemsChanged);
            cx.notify();
            return None;
        }
        let insertion_index = self
            .tabs
            .iter()
            .position(|item| self.is_transient_item(item.item_id()));
        let transient = mem::take(&mut self.transient_items);
        let closing: Vec<_> = self
            .tabs()
            .map(ItemHandle::item_id)
            .filter(|id| transient.contains(id))
            .collect();
        for item_id in closing {
            self.remove_tab(item_id, window, cx);
        }
        insertion_index
    }

    pub(crate) fn promote_transient_tab(&mut self, item_id: EntityId, cx: &mut Context<Self>) {
        if self.is_transient_item(item_id) {
            self.transient_items.clear();
            cx.emit(PaneEvent::ItemsChanged);
        }
        cx.notify();
    }

    pub(crate) fn index_for_item(&self, item_id: EntityId) -> Option<usize> {
        self.tabs.iter().position(|item| item.item_id() == item_id)
    }

    pub(crate) fn activate_item_at(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        let item_id = self.tabs[index].item_id();
        let focus = self.tabs[index].item_focus_handle(cx);
        let previous_item_id = self.active.replace(item_id);
        self.activation_history.retain(|&id| id != item_id);
        self.activation_history.push(item_id);
        self.scroll_to_tab(index);
        self.update_pane_toolbar(window, cx);
        if previous_item_id != Some(item_id) {
            cx.emit(PaneEvent::ActivateItem {
                item_id,
                previous_item_id,
            });
        }
        cx.notify();
        focus
    }

    pub(crate) fn is_transient_item(&self, item_id: EntityId) -> bool {
        self.transient_items.contains(&item_id)
    }

    /// 当前打开的所有标签（供宿主按具体 Item 类型操作）。
    pub fn tabs(&self) -> impl ExactSizeIterator<Item = &dyn ItemHandle> {
        self.tabs.iter().map(|entry| entry.item.as_ref())
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// 焦点句柄。
    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// 顶部工具区；装配层通过它注册工具项。
    pub fn toolbar(&self) -> &Entity<PaneToolbar> {
        &self.pane_toolbar
    }

    /// 激活指定 tab，并滚入视图。
    pub fn activate_tab(&mut self, item_id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.index_for_item(item_id) {
            self.activate_item_at(index, window, cx);
        }
    }

    /// 按方向切换到相邻 tab，并滚入视图。
    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.tabs.len();
        if len == 0 {
            return;
        }
        let pos = self
            .active
            .and_then(|id| self.tabs.iter().position(|item| item.item_id() == id));
        let target = match pos {
            Some(i) if forward => (i + 1) % len,
            Some(0) => len - 1,
            Some(i) => i - 1,
            None => 0,
        };
        self.activate_item_at(target, window, cx);
    }

    /// 发起用户关闭操作；交互入口统一拥有任务与失败反馈。
    fn request_close_tab(
        &mut self,
        item_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_close_tabs(vec![item_id], window, cx);
    }

    /// 依次关闭除目标标签外的其余标签页。
    fn request_close_other_tabs(
        &mut self,
        keep_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self
            .tabs
            .iter()
            .map(|tab| tab.item_id())
            .filter(|id| *id != keep_id)
            .collect();
        self.request_close_tabs(targets, window, cx);
    }

    /// 依次关闭目标标签左侧的全部标签页。
    fn request_close_tabs_to_left(
        &mut self,
        item_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.index_for_item(item_id) else {
            return;
        };
        let targets = self.tabs.iter().take(ix).map(|tab| tab.item_id()).collect();
        self.request_close_tabs(targets, window, cx);
    }

    /// 依次关闭目标标签右侧的全部标签页。
    fn request_close_tabs_to_right(
        &mut self,
        item_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.index_for_item(item_id) else {
            return;
        };
        let targets = self
            .tabs
            .iter()
            .skip(ix + 1)
            .map(|tab| tab.item_id())
            .collect();
        self.request_close_tabs(targets, window, cx);
    }

    /// 按顺序关闭一组标签页，保证自动保存确认弹窗逐一呈现而不会并发重叠。
    fn request_close_tabs(
        &mut self,
        item_ids: Vec<EntityId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if item_ids.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |pane, cx| {
            for item_id in item_ids {
                let close = match pane
                    .update_in(cx, |pane, window, cx| pane.close_tab(item_id, window, cx))
                {
                    Ok(task) => task,
                    Err(_) => break,
                };
                if let Err(error) = close.await {
                    let _ = pane.update(cx, |_, cx| {
                        cx.emit(PaneEvent::ItemError {
                            message: zcv_i18n::fmt::workspace::close_tab_failed(
                                cx,
                                format_args!("{error:#}"),
                            ),
                        })
                    });
                }
            }
        })
        .detach();
    }

    fn deploy_tab_context_menu(
        &mut self,
        item_id: EntityId,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.index_for_item(item_id) else {
            return;
        };
        let tab_count = self.tabs.len();
        let has_others = tab_count > 1;
        let has_left = ix > 0;
        let has_right = ix + 1 < tab_count;
        let path_target = self.tabs[ix]
            .item_path(cx)
            .and_then(|path| ResolvedFilePath::from_project(&path, self.project.read(cx)));
        let weak = cx.weak_entity();

        let menu = ContextMenu::build(window, cx, move |menu, _, cx| {
            let split_entry = |label, direction| {
                let weak = weak.clone();
                ContextMenuEntry::new(label).handler(move |_, _, cx| {
                    let _ = weak.update(cx, |_, cx| {
                        cx.emit(PaneEvent::SplitRequested {
                            item_id: Some(item_id),
                            direction,
                        });
                    });
                })
            };
            let close_entry =
                |label,
                 enabled: bool,
                 action: fn(&mut Pane, EntityId, &mut Window, &mut Context<Pane>)| {
                    let weak = weak.clone();
                    ContextMenuEntry::new(label)
                        .disabled(!enabled)
                        .handler(move |_, window, cx| {
                            let _ = weak.update(cx, |pane, cx| action(pane, item_id, window, cx));
                        })
                };
            let close_weak = weak.clone();
            let mut menu = menu
                .entry(split_entry(
                    t(cx, key::workspace::SPLIT_RIGHT),
                    SplitDirection::Right,
                ))
                .entry(split_entry(
                    t(cx, key::workspace::SPLIT_DOWN),
                    SplitDirection::Down,
                ))
                .separator()
                .entry(ContextMenuEntry::action_handler(
                    t(cx, key::workspace::CLOSE_TAB),
                    CloseTab,
                    move |_, window, cx| {
                        let _ = close_weak.update(cx, |pane, cx| {
                            pane.request_close_tab(item_id, window, cx);
                        });
                    },
                ))
                .entry(close_entry(
                    t(cx, key::workspace::CLOSE_OTHER_TABS),
                    has_others,
                    Pane::request_close_other_tabs,
                ))
                .entry(close_entry(
                    t(cx, key::workspace::CLOSE_TABS_LEFT),
                    has_left,
                    Pane::request_close_tabs_to_left,
                ))
                .entry(close_entry(
                    t(cx, key::workspace::CLOSE_TABS_RIGHT),
                    has_right,
                    Pane::request_close_tabs_to_right,
                ));

            if let Some(target) = path_target {
                menu = append_path_menu_entries(menu.separator(), target, cx);
            }
            menu
        });

        self.context_menu.deploy_at_position(
            menu,
            position,
            |view| &mut view.context_menu,
            window,
            cx,
        );
    }

    /// 按自动保存策略关闭标签；窗口或实体生命周期失效时返回错误。
    fn close_tab(
        &mut self,
        item_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let Some(item) = self
            .tabs
            .iter()
            .find(|item| item.item_id() == item_id)
            .map(|item| item.boxed_clone())
        else {
            return Task::ready(Ok(()));
        };
        cx.spawn_in(window, async move |pane, cx| {
            let save = pane
                .update_in(cx, |pane, window, cx| {
                    pane.index_for_item(item_id)?;
                    if pane.source_is_retained(item.as_ref(), cx) {
                        pane.finish_close_tab(item_id, window, cx);
                        return None;
                    }
                    if item.is_dirty(cx) && SettingsStore::autosave(cx) == AutosaveSetting::Off {
                        pane.activate_tab(item_id, window, cx);
                        cx.emit(PaneEvent::CloseUnsavedTab { item_id });
                        return None;
                    }
                    Some(save_item(
                        item.as_ref(),
                        pane.project.clone(),
                        SaveIntent::Automatic,
                        window,
                        cx,
                    ))
                })
                .context("无法在标签所属窗口准备关闭")?;
            let Some(save) = save else {
                return Ok(());
            };
            match save.await? {
                SaveOutcome::Completed => {
                    pane.update_in(cx, |pane, window, cx| {
                        pane.finish_close_tab(item_id, window, cx)
                    })
                    .context("无法在标签所属窗口完成关闭")?;
                }
                SaveOutcome::NeedsAttention => {
                    pane.update_in(cx, |pane, window, cx| {
                        if pane.index_for_item(item_id).is_some() {
                            pane.activate_tab(item_id, window, cx);
                            cx.emit(PaneEvent::CloseSaveNeedsAttention { item_id });
                        }
                    })
                    .context("无法在标签所属窗口提示保存未完成")?;
                }
            }
            Ok(())
        })
    }

    pub(crate) fn discard_and_close_tab(
        &mut self,
        item_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.index_for_item(item_id).is_some() {
            self.finish_close_tab(item_id, window, cx);
        }
    }

    /// 移除一个展示视图不应要求保存其他视图仍承载的源文档。
    fn source_is_retained(&self, item: &dyn ItemHandle, cx: &App) -> bool {
        let dirty_sources: Vec<_> = item
            .file_buffers(cx)
            .into_iter()
            .filter(|(buffer, _)| buffer.read(cx).is_dirty())
            .map(|(buffer, _)| buffer.entity_id())
            .collect();
        if dirty_sources.is_empty() {
            return false;
        }
        let retained: HashSet<_> = self
            .tabs()
            .filter(|other| other.item_id() != item.item_id() && other.can_save(cx))
            .flat_map(|other| other.file_buffers(cx))
            .map(|(buffer, _)| buffer.entity_id())
            .collect();
        dirty_sources.iter().all(|id| retained.contains(id))
    }

    fn finish_close_tab(&mut self, item_id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(history) = &mut self.closed_tabs
            && let Some(entry) = self.tabs.iter().find(|entry| entry.item_id() == item_id)
            && let Some(descriptor) = entry.serialized_pane_item(cx)
        {
            if history.entries.len() == MAX_CLOSED_TABS {
                history.entries.pop_front();
            }
            history.entries.push_back(ClosedTab {
                closed_at: Instant::now(),
                item: descriptor,
            });
        }
        self.remove_tab(item_id, window, cx);
    }

    /// 直接移除标签、释放资源并通知宿主。会话替换等程序操作可直接调用。
    pub fn remove_tab(&mut self, item_id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pos) = self.tabs.iter().position(|item| item.item_id() == item_id) else {
            return;
        };
        // 后台移除也会走这里，只有当前焦点属于该 Pane 才归还焦点。
        let had_focus = self.has_focus(window, cx);
        self.transient_items.remove(&item_id);
        self.activation_history.retain(|&id| id != item_id);
        if let Err(error) = self.tabs[pos].close(cx) {
            cx.emit(PaneEvent::ItemError {
                message: format!("{error:#}"),
            });
        }
        self.tabs.remove(pos);
        if self.active == Some(item_id) {
            if !self.tabs.is_empty() {
                self.activate_item_at(pos.min(self.tabs.len() - 1), window, cx);
            } else {
                self.active = None;
                self.update_pane_toolbar(window, cx);
            }
        }
        // 焦点归还：聚焦新激活 item；全部关闭后回落到 Pane 自身句柄（tab 栏容器 track_focus 挂载，焦点链与 Pane 快捷键保持有效）。
        if had_focus {
            let focus = self
                .active_item()
                .map(|item| item.item_focus_handle(cx))
                .unwrap_or_else(|| self.focus.clone());
            window.focus(&focus, cx);
        }
        cx.emit(PaneEvent::RemovedItem { item_id });
        cx.notify();
    }

    /// Pane 自身或其当前 item 是否持有焦点（决定关闭后是否归还焦点）。
    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
            || self
                .active_item()
                .is_some_and(|item| item.item_focus_handle(cx).contains_focused(window, cx))
    }

    /// 按 ID 查找本 Pane 中的标签句柄。
    pub(crate) fn item_for_id(&self, item_id: EntityId) -> Option<&dyn ItemHandle> {
        self.tabs
            .iter()
            .find(|item| item.item_id() == item_id)
            .map(|item| item.as_ref())
    }

    /// 将标签页从本 Pane 移出（不销毁 Item），用于跨 Pane 移动或不支持克隆时的分屏。
    pub fn take_item(
        &mut self,
        item_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Box<dyn ItemHandle>, bool)> {
        let pos = self
            .tabs
            .iter()
            .position(|item| item.item_id() == item_id)?;
        let was_transient = self.transient_items.remove(&item_id);
        self.activation_history.retain(|&id| id != item_id);
        let entry = self.tabs.remove(pos);
        if self.active == Some(item_id) {
            if !self.tabs.is_empty() {
                self.activate_item_at(pos.min(self.tabs.len() - 1), window, cx);
            } else {
                self.active = None;
                self.update_pane_toolbar(window, cx);
            }
        }
        cx.emit(PaneEvent::RemovedItem { item_id });
        cx.notify();
        Some((entry.item, was_transient))
    }

    /// 跨 Pane 接收移入的标签页：若已存在同 ID 标签则直接激活，否则插入指定位置。
    pub fn insert_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        target_index: Option<usize>,
        transient: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        let item_id = item.item_id();
        if let Some(index) = self.index_for_item(item_id) {
            if !transient {
                self.promote_transient_tab(item_id, cx);
            }
            return self.activate_item_at(index, window, cx);
        }
        self.add_item_at(item, target_index, transient, window, cx)
    }

    /// 当前活动标签的 ItemHandle。
    pub fn active_item(&self) -> Option<&dyn ItemHandle> {
        let item_id = self.active?;
        self.tabs
            .iter()
            .find(|item| item.item_id() == item_id)
            .map(|item| item.as_ref())
    }

    /// 活动编辑器的路径（如果有）。
    pub fn active_path(&self, cx: &App) -> Option<PathBuf> {
        self.active_item()?.active_path(cx)
    }

    /// 按最近访问顺序返回已打开标签的文件路径。
    ///
    /// 当前活动文件排在末尾，使最近离开的文件位于首位，方便 `QuickAccess` 两键秒切。
    pub(crate) fn recent_file_paths(&self, cx: &App) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        let mut active_path = None;
        for &item_id in self.activation_history.iter().rev() {
            let Some(tab) = self.tabs.iter().find(|tab| tab.item_id() == item_id) else {
                continue;
            };
            let Some(path) = tab.active_path(cx) else {
                continue;
            };
            if self.active == Some(item_id) {
                active_path = Some(path);
            } else if !paths.contains(&path) {
                paths.push(path);
            }
        }
        if let Some(path) = active_path
            && !paths.contains(&path)
        {
            paths.push(path);
        }
        paths
    }

    fn focus_active_item(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = self.active_item() {
            window.focus(&item.item_focus_handle(cx), cx);
        }
    }

    /// 把当前活动 Item 同步给工具区，让每个工具项重新选择位置与显隐。
    fn update_pane_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_item = self.active_item().map(|item| item.boxed_clone());
        self.pane_toolbar.update(cx, |pane_toolbar, cx| {
            pane_toolbar.set_active_item(active_item.as_deref(), window, cx);
        });
    }
}

// ═══ 拖拽重排序 ═══════════════════════════════════════════════════

impl Pane {
    /// 在同 Pane 内移动标签页从 `from_ix` 到 `to_ix`（`to_ix` 是最终数组位置）。
    fn move_tab(&mut self, from_ix: usize, to_ix: usize) {
        if from_ix == to_ix {
            return;
        }
        let tab = self.tabs.remove(from_ix);
        self.tabs.insert(to_ix.min(self.tabs.len()), tab);
    }

    /// 处理标签拖拽放置：同 Pane 内重排，跨 Pane 时通知 Workspace 转移标签。
    fn handle_tab_drop(
        &mut self,
        dragged: &DraggedTab,
        target_ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drag_split_direction = None;
        if dragged.pane != cx.entity() {
            cx.emit(PaneEvent::MoveItemToPane {
                from_pane: dragged.pane.clone(),
                item_id: dragged.item_id,
                target_index: Some(target_ix),
            });
            return;
        }
        self.move_tab(dragged.ix, target_ix);
        self.activate_tab(dragged.item_id, window, cx);
        cx.emit(PaneEvent::ItemsChanged);
        cx.notify();
    }

    fn handle_content_drag_move(
        &mut self,
        event: &DragMoveEvent<DraggedTab>,
        cx: &mut Context<Self>,
    ) {
        let dragged = event.drag(cx);
        let can_split = dragged.pane != cx.entity() || self.tabs.len() > 1;
        let next = if can_split && event.bounds.contains(&event.event.position) {
            edge_split_direction(event.event.position, event.bounds)
        } else {
            None
        };
        if self.drag_split_direction != next {
            self.drag_split_direction = next;
            cx.notify();
        }
    }

    fn handle_content_drop(&mut self, dragged: &DraggedTab, cx: &mut Context<Self>) {
        let direction = self.drag_split_direction.take();
        if let Some(direction) = direction {
            cx.emit(PaneEvent::DropItemToSplit {
                from_pane: dragged.pane.clone(),
                item_id: dragged.item_id,
                direction,
            });
        } else if dragged.pane != cx.entity() {
            cx.emit(PaneEvent::MoveItemToPane {
                from_pane: dragged.pane.clone(),
                item_id: dragged.item_id,
                target_index: None,
            });
        }
        cx.notify();
    }
}

/// 根据鼠标在内容区中的相对位置判断是否落入边缘分屏热区（边缘 25% 区域）。
fn edge_split_direction(position: Point<Pixels>, bounds: Bounds<Pixels>) -> Option<SplitDirection> {
    let width = bounds.size.width;
    let height = bounds.size.height;
    if width <= Pixels::ZERO || height <= Pixels::ZERO {
        return None;
    }
    let rx = (position.x - bounds.left()) / width;
    let ry = (position.y - bounds.top()) / height;
    const EDGE: f32 = 0.25;
    if rx < EDGE {
        Some(SplitDirection::Left)
    } else if rx > 1.0 - EDGE {
        Some(SplitDirection::Right)
    } else if ry < EDGE {
        Some(SplitDirection::Up)
    } else if ry > 1.0 - EDGE {
        Some(SplitDirection::Down)
    } else {
        None
    }
}

// ═══ Action handler ═════════════════════════════════════════════

impl Pane {
    fn handle_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item_id) = self.active {
            self.request_close_tab(item_id, window, cx);
        }
    }

    fn handle_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tab(true, window, cx);
        self.focus_active_item(window, cx);
    }

    fn handle_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tab(false, window, cx);
        self.focus_active_item(window, cx);
    }
}

// ═══ Render ═════════════════════════════════════════════════════

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 无标签拖拽进行时清空残留的分屏预览。
        let drag_split_direction = if cx.has_active_drag() {
            self.drag_split_direction
        } else {
            self.drag_split_direction = None;
            None
        };
        let active_item_id = self.active;
        let transient_items = &self.transient_items;
        let active_item = self.active_item();
        let pane_entity = cx.entity();
        let pane_id = pane_entity.entity_id();
        let trailing = self.tab_bar_trailing.clone();
        let show_tab_bar =
            active_item_id.is_some() || trailing.is_some() || self.tab_bar_controls.is_some();
        let reopen_button = show_tab_bar
            .then(|| {
                self.closed_tabs.as_ref().map(|history| {
                    div()
                        .debug_selector(move || format!("reopen-closed-tab-{pane_id}"))
                        .child(
                            Button::icon(
                                "reopen-closed-tab",
                                "icons/history_rerun.svg",
                                ButtonSize::Compact,
                            )
                            .disabled(history.reopening.is_some() || history.entries.is_empty())
                            .on_action_click(
                                ReopenClosedTab,
                                cx.listener(|_, _, _, cx| cx.emit(PaneEvent::ReopenClosedTab)),
                            ),
                        )
                })
            })
            .flatten();
        let is_inactive_split = self.split_state == PaneSplitState::Inactive;
        let pane_actions_dimmed = is_inactive_split && !self.tab_bar_hovered;
        let pane_focus = self.focus.clone();

        div()
            .relative()
            .track_focus(&self.focus)
            .key_context("Pane")
            .tab_index(0)
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .size_full()
            .on_primary_press(move |_, window, cx| {
                if !pane_focus.contains_focused(window, cx) {
                    window.focus(&pane_focus, cx);
                }
            })
            .on_action(cx.listener(Self::handle_close_tab))
            .on_action(cx.listener(Self::handle_next_tab))
            .on_action(cx.listener(Self::handle_prev_tab))
            .when(show_tab_bar, |pane| {
                pane.child(
                    div()
                        .id(("tab-bar-hover", pane_id))
                        .flex_shrink_0()
                        .on_hover(cx.listener(|pane, &hovered, _, cx| {
                            if pane.tab_bar_hovered != hovered {
                                pane.tab_bar_hovered = hovered;
                                cx.notify();
                            }
                        }))
                        .child(render_tab_bar(
                            TabBarRenderParams {
                                tabs: &self.tabs,
                                active_item_id,
                                transient_items,
                                pane_entity: pane_entity.clone(),
                                scroll_handle: &self.scroll_handle,
                                trailing,
                                reopen_button,
                                tab_bar_controls: self.tab_bar_controls.clone(),
                                panel_surface: self.panel_surface,
                                is_inactive_split,
                                pane_actions_dimmed,
                            },
                            window,
                            cx,
                        )),
                )
            })
            .child(self.pane_toolbar.clone())
            .child(
                div()
                    .id(("pane-content", pane_entity.entity_id()))
                    .relative()
                    .flex_1()
                    .flex()
                    .overflow_hidden()
                    .child(render_content(active_item_id, active_item, cx))
                    .on_drag_move(
                        cx.listener(|pane, event: &DragMoveEvent<DraggedTab>, _, cx| {
                            pane.handle_content_drag_move(event, cx);
                        }),
                    )
                    .on_drop(cx.listener(|pane, dragged: &DraggedTab, _, cx| {
                        pane.handle_content_drop(dragged, cx);
                    })),
            )
            // 分屏落点预览挂载在 Pane 画布顶层，使圆角与主画布 CANVAS_RADIUS 严格贴合。
            .children(drag_split_direction.map(|dir| render_split_drop_overlay(dir, cx)))
            .children(self.context_menu.render_right_click(window))
    }
}

// ═══ 私有渲染辅助函数 ═════════════════════════════════════════

// ── Tab Bar ──────────────────────────────────────────────────────────

/// 标签栏：一组标签的容器 + 末尾放置目标 + 右侧功能插槽。
struct TabBarRenderParams<'a> {
    tabs: &'a [TabEntry],
    active_item_id: Option<EntityId>,
    transient_items: &'a HashSet<EntityId>,
    pane_entity: Entity<Pane>,
    scroll_handle: &'a ScrollHandle,
    trailing: Option<TabBarTrailing>,
    reopen_button: Option<gpui::Div>,
    tab_bar_controls: Option<AnyView>,
    panel_surface: bool,
    is_inactive_split: bool,
    pane_actions_dimmed: bool,
}

fn render_tab_bar(params: TabBarRenderParams<'_>, window: &Window, cx: &App) -> impl IntoElement {
    let children: Vec<AnyElement> = params
        .tabs
        .iter()
        .enumerate()
        .map(|(ix, item)| render_tab(item.as_ref(), ix, &params, window, cx).into_any_element())
        .chain(std::iter::once(
            render_tab_bar_drop_target(&params.pane_entity, params.tabs.len()).into_any_element(),
        ))
        .collect();

    let pane_id = params.pane_entity.entity_id();
    let active_tab = params.active_item_id.and_then(|active_id| {
        params
            .tabs
            .iter()
            .position(|item| item.item_id() == active_id)
            .map(|ix| (ix, active_id.as_u64()))
    });
    let colors = color::current(cx);
    let fade_bg = if params.panel_surface {
        colors.canvas_secondary
    } else {
        colors.canvas
    };
    let mut tab_bar = TabBar::new()
        .track_scroll(params.scroll_handle)
        .active_tab(active_tab)
        .fade_bg(fade_bg)
        .drag_auto_scroll::<DraggedTab>(move |cx| cx.notify(pane_id));
    let has_pane_actions = params.trailing.is_some() || params.reopen_button.is_some();
    let has_panel_controls = params.tab_bar_controls.is_some();
    if has_pane_actions || has_panel_controls {
        let pane_actions = has_pane_actions.then(|| {
            bar_actions()
                .when(params.pane_actions_dimmed, |actions| actions.opacity(0.0))
                .children(params.reopen_button)
                .children(params.trailing.map(|trailing| trailing(cx)))
        });
        tab_bar = tab_bar.with_trailing(
            bar_actions()
                .children(pane_actions)
                .children(params.tab_bar_controls),
        );
    }

    let tab_bar = tab_bar.render(cx, window, children);

    div()
        .id("tab-bar-area")
        .debug_selector(|| "tab-bar-area".into())
        .flex_shrink_0()
        .child(tab_bar)
}

/// 单个标签：文件图标 + 文件名 + 关闭按钮，支持拖拽重排序。
fn render_tab(
    item: &dyn ItemHandle,
    ix: usize,
    params: &TabBarRenderParams<'_>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let item_id = item.item_id();
    let is_active = Some(item_id) == params.active_item_id;
    let is_transient = params.transient_items.contains(&item_id);
    let pane_entity = &params.pane_entity;
    let activate_entity = pane_entity.clone();
    let context_menu_entity = pane_entity.clone();
    let close_entity = pane_entity.clone();

    let tab = Tab::new(("tab", item_id))
        .selected(is_active)
        .managed_indicator()
        .italic(is_transient);

    let tab = tab
        .start_slot(item_icon(Some(item), cx))
        .end_slot(tab_end_button(
            &close_entity,
            item_id,
            item.is_dirty(cx),
            is_preview_item(item, cx),
            window,
            cx,
        ))
        .child(item.tab_content_text(cx))
        .group(TAB_HOVER_GROUP)
        .on_primary_press(move |event, window, cx| {
            let focus = activate_entity.update(cx, |pane, cx| {
                pane.activate_tab(item_id, window, cx);
                if event.click_count >= 2 {
                    pane.promote_transient_tab(item_id, cx);
                }
                pane.active_item().map(|item| item.item_focus_handle(cx))
            });
            if let Some(focus) = focus {
                window.focus(&focus, cx);
            }
        })
        .on_context_press(move |event, window, cx| {
            context_menu_entity.update(cx, |pane, cx| {
                pane.deploy_tab_context_menu(item_id, event.position, window, cx);
            });
        })
        .on_drag(
            DraggedTab {
                pane: pane_entity.clone(),
                item_id,
                ix,
                is_active,
            },
            |tab, _, _, cx| cx.new(|_| tab.clone()),
        )
        .drag_over::<DraggedTab>({
            let pane = pane_entity.clone();
            move |tab: StyleRefinement, dragged: &DraggedTab, _, cx| {
                if dragged.pane != pane || ix != dragged.ix {
                    apply_tab_drop_style(tab, cx)
                } else {
                    tab
                }
            }
        })
        .on_drop({
            let pane = pane_entity.clone();
            move |dragged: &DraggedTab, window, cx| {
                pane.update(cx, |this, cx| {
                    this.handle_tab_drop(dragged, ix, window, cx);
                });
            }
        });

    div()
        .flex_shrink_0()
        .when(params.is_inactive_split, |wrapper| wrapper.opacity(0.75))
        .child(tab)
}

/// 标签栏落点高亮：主题强调色底纹 + 左侧 2px 插入指示线，明确标示松手后的插入位置。
fn apply_tab_drop_style(style: StyleRefinement, cx: &App) -> StyleRefinement {
    let accent = color::current(cx).accent;
    style
        .bg(accent.opacity(0.16))
        .border_l_2()
        .border_color(accent)
}

/// 标签栏末尾的放置目标：铺满右侧空白区域，悬停时显示与标签等高的左侧插入线与向右淡出的强调色光晕。
fn render_tab_bar_drop_target(pane_entity: &Entity<Pane>, tab_count: usize) -> impl IntoElement {
    let pane_for_hover = pane_entity.clone();
    let pane_for_drop = pane_entity.clone();
    div()
        .id("tab-bar-drop-target")
        .debug_selector(|| "tab-bar-drop-target".into())
        .flex_1()
        .h_full()
        .min_w(zcv_theme::scale::S16)
        .my(zcv_ui::INNER_INSET)
        .rounded(zcv_ui::INNER_RADIUS)
        .drag_over::<DraggedTab>(move |style: StyleRefinement, dragged: &DraggedTab, _, cx| {
            if dragged.pane != pane_for_hover || dragged.ix + 1 < tab_count {
                let accent = color::current(cx).accent;
                style.border_l_2().border_color(accent).bg(linear_gradient(
                    90.0,
                    linear_color_stop(accent.opacity(0.18), 0.0),
                    linear_color_stop(accent.opacity(0.0), 0.35),
                ))
            } else {
                style
            }
        })
        .on_drop(move |dragged: &DraggedTab, window, cx| {
            pane_for_drop.update(cx, |this, cx| {
                this.handle_tab_drop(dragged, tab_count, window, cx);
            });
        })
}

fn item_icon(item: Option<&dyn ItemHandle>, cx: &App) -> impl IntoElement {
    // Item 自定义图标优先（终端等无文件路径的 Item 提供自己的图标）。
    if let Some(icon) = item.and_then(|item| item.tab_icon(cx)) {
        return SvgIcon::new(icon);
    }
    let path = item.and_then(|item| item.item_path(cx));
    let icon = match path {
        Some(path) if path.is_dir() => FileIcons::get_folder_icon(false, &path),
        Some(path) => FileIcons::get_icon(&path),
        None => FileIcons::get_icon(Path::new("")),
    };
    SvgIcon::new(icon)
}

fn is_preview_item(item: &dyn ItemHandle, cx: &App) -> bool {
    item.as_preview_item(cx).is_some()
}

/// 标签关闭按钮。
fn close_button(
    pane_entity: &Entity<Pane>,
    item_id: EntityId,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let entity = pane_entity.clone();
    Tab::action_button(("tab-close", item_id), "icons/close.svg", window, cx)
        .label(t(cx, key::common::CLOSE))
        .on_action_click(
            CloseTab,
            move |_: &gpui::ClickEvent, window, cx: &mut App| {
                entity.update(cx, |pane, cx| pane.request_close_tab(item_id, window, cx));
            },
        )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabEndState {
    Close,
    Dirty,
    Preview,
}

fn tab_end_state(is_dirty: bool, is_preview: bool) -> TabEndState {
    if is_dirty {
        TabEndState::Dirty
    } else if is_preview {
        TabEndState::Preview
    } else {
        TabEndState::Close
    }
}

/// 标签尾部状态槽：未保存优先显示圆点，预览其次显示眼睛；悬停后都切换为关闭按钮，无脏无预览时关闭按钮常显。
///
/// 三种状态共用同一槽结构（图标位 + 关闭按钮位），高度恒为图标尺寸：
/// 状态切换（圆点/眼睛 ↔ 关闭叉）只改透明度，不改变槽位高度，tab 高度稳定不抖动。
fn tab_end_button(
    pane_entity: &Entity<Pane>,
    item_id: EntityId,
    is_dirty: bool,
    is_preview: bool,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let ui_size = window.rem_size();
    let state = tab_end_state(is_dirty, is_preview);
    let is_close = state == TabEndState::Close;
    let indicator = match state {
        TabEndState::Close => None,
        TabEndState::Dirty => Some((
            ("tab-dirty", item_id),
            "icons/circle.svg",
            color::current(cx).icon_accent,
        )),
        TabEndState::Preview => Some((
            ("tab-preview", item_id),
            "icons/eye.svg",
            color::current(cx).icon_muted,
        )),
    };
    div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .child(
            // 指示器覆盖层：脏/预览态显示，hover 时让位给关闭按钮。
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(if is_close { 0.0 } else { 1.0 })
                .group_hover(TAB_HOVER_GROUP, move |style| {
                    if is_close { style } else { style.opacity(0.0) }
                })
                .child(
                    indicator
                        .map(|(id, icon, icon_color)| {
                            SvgIcon::new(icon)
                                .id(id)
                                .color(icon_color)
                                .into_any_element()
                        })
                        .unwrap_or_else(|| div().size(ui_size).into_any_element()),
                ),
        )
        .child(
            // 关闭按钮保持在正常布局流中，作为尾部槽位的尺寸来源。
            // Close 态常显；脏/预览态 hover 时浮现，但隐藏时仍保留占位。
            div()
                .flex()
                .items_center()
                .justify_center()
                .opacity(if is_close { 1.0 } else { 0.0 })
                .group_hover(TAB_HOVER_GROUP, move |style| {
                    if is_close { style } else { style.opacity(1.0) }
                })
                .child(close_button(pane_entity, item_id, window, cx)),
        )
        .into_any_element()
}

/// 拖拽标签到内容区四边热区时的半透明分屏落点预览：沿用 L0 画布圆角（`panel_shell`）与 1.5px 强调色描边，与主画布外角贴合。
fn render_split_drop_overlay(direction: SplitDirection, cx: &App) -> AnyElement {
    let accent = color::current(cx).accent;
    let overlay = Surface::inline(cx)
        .bg(accent.opacity(0.16))
        .border_color(accent.opacity(0.85))
        .panel_shell()
        .border(px(1.5))
        .absolute();
    match direction {
        SplitDirection::Left => overlay.top_0().bottom_0().left_0().w(gpui::relative(0.5)),
        SplitDirection::Right => overlay.top_0().bottom_0().right_0().w(gpui::relative(0.5)),
        SplitDirection::Up => overlay.top_0().left_0().right_0().h(gpui::relative(0.5)),
        SplitDirection::Down => overlay.bottom_0().left_0().right_0().h(gpui::relative(0.5)),
    }
    .into_any_element()
}

// ── Editor Content ────────────────────────────────────────────────────

/// 渲染 Pane 内容区；没有活动项时呈现共用的默认内容。
fn render_content(
    active_item_id: Option<EntityId>,
    active_item: Option<&dyn ItemHandle>,
    cx: &App,
) -> impl IntoElement {
    if active_item_id.is_none() {
        return div()
            .flex_1()
            .child(DefaultPage::empty())
            .into_any_element();
    }
    let Some(item) = active_item else {
        return zcv_ui::centered_empty_state(cx)
            .flex_1()
            .child(t(cx, key::workspace::VIEW_CLOSED))
            .into_any_element();
    };

    div()
        .flex_1()
        .flex()
        .overflow_hidden()
        .child(item.to_any_view())
        .into_any_element()
}

#[cfg(test)]
#[path = "tests/pane_tests.rs"]
mod tests;
