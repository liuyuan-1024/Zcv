//! 底部终端面板：内嵌 `PaneGroup`，支持多终端标签、分屏布局与跨区拖拽。
//!
//! 面板复用工作区的 `Pane` / `PaneGroup` 管线：
//! - Pane 级操作（如 `+` 新建终端）归属各自的分屏；
//! - 面板级操作（如底栏最大化/还原）动态锚定在当前活跃 Pane 的标签栏末端。

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{
    AnyView, App, Axis, Bounds, Context, Entity, EntityId, EventEmitter, FocusHandle, IntoElement,
    Pixels, Render, Subscription, Task, WeakEntity, Window, div, prelude::*,
};
use serde::{Deserialize, Serialize};
use zcv_actions::{NewTerminal, SplitDown, SplitRight};
use zcv_project::Project;
use zcv_theme::scale;
use zcv_ui::{Button, ButtonSize, OUTER_INSET, ToastKind};
use zcv_workspace::{
    DockPosition, ItemHandle, Pane, PaneAxis, PaneEvent, PaneGroup, PaneGroupNode, PaneSplitState,
    PaneSurface, Panel, PanelEvent, SerializedItemProvider, SplitDirection, Workspace,
    register_serialized_item_provider,
};

use crate::{TerminalBuilder, TerminalView};
use zcv_i18n::{fmt, key, t};

/// 终端标签写入工作区布局时的持久化类型标识（供跨区拖入中心区后恢复）。
pub(crate) const TERMINAL_ITEM_KIND: &str = "terminal";

/// 终端会话快照：重建 PTY 所需的最小信息。
#[derive(Debug, Serialize, Deserialize)]
struct SerializedTerminal {
    /// 会话保存时的工作目录。
    cwd: Option<PathBuf>,
}

/// 分屏轴方向的可持久化表示。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum SerializedTerminalAxis {
    Horizontal,
    Vertical,
}

impl From<Axis> for SerializedTerminalAxis {
    fn from(axis: Axis) -> Self {
        match axis {
            Axis::Horizontal => Self::Horizontal,
            Axis::Vertical => Self::Vertical,
        }
    }
}

impl From<SerializedTerminalAxis> for Axis {
    fn from(axis: SerializedTerminalAxis) -> Self {
        match axis {
            SerializedTerminalAxis::Horizontal => Self::Horizontal,
            SerializedTerminalAxis::Vertical => Self::Vertical,
        }
    }
}

/// 终端面板分屏树的持久化快照。
#[derive(Debug, Serialize, Deserialize)]
enum SerializedTerminalGroup {
    Pane {
        items: Vec<SerializedTerminal>,
        active_item: Option<usize>,
    },
    Axis {
        axis: SerializedTerminalAxis,
        members: Vec<SerializedTerminalGroup>,
        flexes: Vec<f32>,
    },
}

/// 基于指定工作目录创建终端实体与视图。
fn spawn_terminal_view(cwd: Option<PathBuf>, cx: &mut App) -> anyhow::Result<Entity<TerminalView>> {
    let terminal = TerminalBuilder::new().set_cwd(cwd).build(cx)?;
    let terminal = cx.new(|cx| terminal.activate(cx));
    Ok(cx.new(|cx| TerminalView::new(terminal, cx)))
}

struct TerminalItemProvider;

impl SerializedItemProvider for TerminalItemProvider {
    fn kind(&self) -> &'static str {
        TERMINAL_ITEM_KIND
    }

    fn restore(
        &self,
        state: serde_json::Value,
        project: Entity<Project>,
        _window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>> {
        let result = serde_json::from_value::<SerializedTerminal>(state)
            .map_err(|error| anyhow::anyhow!("终端标签状态无效：{error}"))
            .and_then(|snapshot| {
                let cwd = snapshot
                    .cwd
                    .or_else(|| project_terminal_cwd(project.read(cx)));
                let view = spawn_terminal_view(cwd, cx)?;
                Ok(Box::new(view) as Box<dyn ItemHandle>)
            });
        Task::ready(result)
    }
}

type ContentHeight = dyn Fn(&mut Window, &mut App) -> Pixels;

struct TerminalPanel {
    default_content_height: Box<ContentHeight>,
    project: Entity<Project>,
    workspace: WeakEntity<Workspace>,
    pane_group: PaneGroup,
    active_pane: Entity<Pane>,
    pane_subscriptions: HashMap<EntityId, Vec<Subscription>>,
    panel_controls: Option<AnyView>,
    controls_pane: Option<EntityId>,
    focus: FocusHandle,
}

impl EventEmitter<PanelEvent> for TerminalPanel {}

/// 安装终端面板、新建命令及跨区标签恢复工厂，共用面板自己的创建与错误处理流程。
pub fn install(
    workspace: &mut Workspace,
    default_content_height: impl Fn(&mut Window, &mut App) -> Pixels + 'static,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    register_serialized_item_provider(TerminalItemProvider, cx);
    let project = workspace.project().clone();
    let owner = cx.weak_entity();
    let panel = cx.new(|cx| TerminalPanel::new(project, owner, default_content_height, window, cx));
    let command_panel = panel.clone();
    workspace.register_action(move |workspace, _: &NewTerminal, window, cx| {
        if command_panel.update(cx, |panel, cx| panel.new_terminal(window, cx)) {
            workspace.open_panel("terminal", window, cx);
        }
    });
    workspace.register_panel(panel, DockPosition::Bottom, window, cx);
}

impl TerminalPanel {
    fn new(
        project: Entity<Project>,
        workspace: WeakEntity<Workspace>,
        default_content_height: impl Fn(&mut Window, &mut App) -> Pixels + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let initial_pane = cx.new(|cx| Pane::new(project.clone(), cx));
        let mut panel = TerminalPanel {
            default_content_height: Box::new(default_content_height),
            project,
            workspace,
            pane_group: PaneGroup::new(initial_pane.clone()),
            active_pane: initial_pane.clone(),
            pane_subscriptions: HashMap::new(),
            panel_controls: None,
            controls_pane: None,
            focus,
        };
        panel.configure_pane(&initial_pane, window, cx);
        panel.sync_controls_and_split_states(cx);
        panel
    }

    /// 创建一个已配置终端面板表面、Pane 级 `+` 按钮及事件订阅的新子 Pane。
    fn create_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Pane> {
        let pane = cx.new(|cx| Pane::new(self.project.clone(), cx));
        self.configure_pane(&pane, window, cx);
        pane
    }

    fn configure_pane(&mut self, pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        let panel_weak = cx.weak_entity();
        let pane_weak = pane.downgrade();
        let pane_id = pane.entity_id();
        pane.update(cx, |pane, _| {
            pane.use_panel_surface();
            pane.set_tab_bar_trailing(move |cx: &App| {
                let panel_weak = panel_weak.clone();
                let pane_weak = pane_weak.clone();
                div()
                    .debug_selector(move || format!("terminal-new-{pane_id}"))
                    .child(
                        Button::icon(
                            ("terminal-new-terminal", pane_id),
                            "icons/plus.svg",
                            ButtonSize::Compact,
                        )
                        .label(t(cx, key::terminal::NEW_TERMINAL))
                        .on_click(move |_, window, cx| {
                            let _ = panel_weak.update(cx, |panel, cx| {
                                if let Some(target) = pane_weak.upgrade() {
                                    panel.new_terminal_in_pane(target, window, cx);
                                }
                            });
                        }),
                    )
                    .into_any_element()
            });
        });

        let event_sub = cx.subscribe_in(pane, window, |panel, pane, event, window, cx| {
            panel.handle_pane_event(pane, event, window, cx);
        });
        let pane_focus = pane.read(cx).focus_handle();
        let pane_for_focus = pane.clone();
        let focus_sub = cx.on_focus_in(&pane_focus, window, move |panel, _, cx| {
            panel.set_active_pane(pane_for_focus.clone(), cx);
        });
        self.pane_subscriptions
            .insert(pane_id, vec![event_sub, focus_sub]);
    }

    fn handle_pane_event(
        &mut self,
        pane: &Entity<Pane>,
        event: &PaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PaneEvent::AddItem { .. } | PaneEvent::ItemsChanged => {
                cx.emit(PanelEvent::StateChanged);
            }
            PaneEvent::ActivateItem { .. } => {
                self.set_active_pane(pane.clone(), cx);
                cx.emit(PanelEvent::StateChanged);
            }
            PaneEvent::RemovedItem { .. } => {
                if pane.read(cx).is_empty() {
                    if self.pane_group.pane_count() > 1 {
                        self.remove_pane(pane, window, cx);
                    } else {
                        cx.emit(PanelEvent::Close);
                    }
                }
                cx.emit(PanelEvent::StateChanged);
            }
            PaneEvent::ItemError { message } => self.report_error(message.clone(), cx),
            PaneEvent::SplitRequested { item_id, direction } => {
                self.split_pane(pane.clone(), *item_id, *direction, window, cx);
            }
            PaneEvent::MoveItemToPane {
                from_pane,
                item_id,
                target_index,
            } => {
                self.move_item_to_pane(
                    from_pane.clone(),
                    *item_id,
                    pane.clone(),
                    *target_index,
                    window,
                    cx,
                );
            }
            PaneEvent::DropItemToSplit {
                from_pane,
                item_id,
                direction,
            } => {
                self.drop_item_to_split(
                    from_pane.clone(),
                    *item_id,
                    pane.clone(),
                    *direction,
                    window,
                    cx,
                );
            }
            PaneEvent::ReopenClosedTab
            | PaneEvent::CloseSaveNeedsAttention { .. }
            | PaneEvent::CloseUnsavedTab { .. } => {}
        }
    }

    fn set_active_pane(&mut self, pane: Entity<Pane>, cx: &mut Context<Self>) {
        if self.active_pane == pane || !self.pane_group.contains(&pane) {
            return;
        }
        self.active_pane = pane;
        self.sync_controls_and_split_states(cx);
        cx.notify();
    }

    /// 同步所有子 Pane 的分屏视觉角色，并将面板级控件动态锚定在当前活跃 Pane 的末端。
    fn sync_controls_and_split_states(&mut self, cx: &mut Context<Self>) {
        let panes = self.pane_group.panes();
        let multi = panes.len() > 1;
        let active_id = self.active_pane.entity_id();
        let controls_changed = self.controls_pane != Some(active_id);

        for pane in panes {
            let pane_id = pane.entity_id();
            let state = if !multi {
                PaneSplitState::Single
            } else if pane_id == active_id {
                PaneSplitState::Active
            } else {
                PaneSplitState::Inactive
            };
            pane.update(cx, |pane, cx| {
                pane.set_split_state(state, cx);
                if controls_changed && self.panel_controls.is_some() {
                    if pane_id == active_id {
                        pane.set_tab_bar_controls(self.panel_controls.clone(), cx);
                    } else if self.controls_pane == Some(pane_id) {
                        pane.set_tab_bar_controls(None, cx);
                    }
                }
            });
        }
        if self.panel_controls.is_some() {
            self.controls_pane = Some(active_id);
        }
    }

    /// 在当前活跃分屏中创建终端：工作目录取所属 Project 的当前根，shell 取用户设置。
    fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let target = self.active_pane.clone();
        self.new_terminal_in_pane(target, window, cx)
    }

    /// 在指定分屏中创建终端并聚焦；供各分屏的 `+` 按钮直接调用。
    fn new_terminal_in_pane(
        &mut self,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.pane_group.contains(&pane) {
            return false;
        }
        let cwd = self
            .pane_terminal_cwd(&pane, cx)
            .or_else(|| project_terminal_cwd(self.project.read(cx)));
        match self.new_terminal_with_cwd_in_pane(&pane, cwd, window, cx) {
            Ok(focus) => {
                self.set_active_pane(pane, cx);
                window.focus(&focus, cx);
                true
            }
            Err(error) => {
                self.report_error(
                    fmt::terminal::create_failed(cx, format_args!("{error:#}")),
                    cx,
                );
                false
            }
        }
    }

    /// 以指定工作目录在目标分屏中创建终端（恢复会话时沿用保存的 cwd）。
    fn new_terminal_with_cwd_in_pane(
        &mut self,
        pane: &Entity<Pane>,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<FocusHandle> {
        let view = spawn_terminal_view(cwd, cx)?;
        let focus = pane.update(cx, |pane, cx| {
            pane.open_item(Box::new(view), false, window, cx)
        });
        Ok(focus)
    }

    /// 在 `target_pane` 指定方向创建新分屏并放入 `item`，随后切换活跃分屏与焦点。
    fn open_in_new_split(
        &mut self,
        target_pane: &Entity<Pane>,
        direction: SplitDirection,
        item: Box<dyn ItemHandle>,
        is_transient: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let new_pane = self.create_pane(window, cx);
        self.pane_group.split(target_pane, &new_pane, direction);
        let focus = new_pane.update(cx, |pane, cx| {
            pane.open_item(item, is_transient, window, cx)
        });
        self.active_pane = new_pane.clone();
        self.sync_controls_and_split_states(cx);
        window.focus(&focus, cx);
        cx.emit(PanelEvent::StateChanged);
        cx.notify();
        new_pane
    }

    /// 取指定分屏当前活动终端的工作目录（新建分屏或新建终端时沿用上下文）。
    fn pane_terminal_cwd(&self, pane: &Entity<Pane>, cx: &App) -> Option<PathBuf> {
        let active = pane.read(cx).active_item()?;
        let view = active.act_as::<TerminalView>(cx)?;
        view.read(cx)
            .terminal
            .read(cx)
            .working_directory()
            .map(Path::to_path_buf)
    }

    /// 向目标方向拆分终端分屏：
    /// - 右键指定标签且该分屏有多个标签时，将该标签拆入新分屏；
    /// - 快捷键分屏或仅剩单个标签时，在目标方向创建新分屏并启动新终端。
    fn split_pane(
        &mut self,
        source_pane: Entity<Pane>,
        item_id: Option<EntityId>,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Pane>> {
        if !self.pane_group.contains(&source_pane) {
            return None;
        }
        let (item, is_transient) = if let Some(item_id) = item_id
            && source_pane.read(cx).tabs().count() > 1
        {
            source_pane.update(cx, |pane, cx| pane.take_item(item_id, window, cx))?
        } else {
            let cwd = self
                .pane_terminal_cwd(&source_pane, cx)
                .or_else(|| project_terminal_cwd(self.project.read(cx)));
            match spawn_terminal_view(cwd, cx) {
                Ok(view) => (Box::new(view) as Box<dyn ItemHandle>, false),
                Err(error) => {
                    self.report_error(
                        fmt::terminal::create_failed(cx, format_args!("{error:#}")),
                        cx,
                    );
                    return None;
                }
            }
        };
        Some(self.open_in_new_split(&source_pane, direction, item, is_transient, window, cx))
    }

    /// 跨 Pane 移动标签页到终端面板内目标分屏（支持从中心编辑区跨区拖入）。
    fn move_item_to_pane(
        &mut self,
        from_pane: Entity<Pane>,
        item_id: EntityId,
        to_pane: Entity<Pane>,
        target_index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from_pane == to_pane || !self.pane_group.contains(&to_pane) {
            return;
        }
        let Some((item, is_transient)) =
            from_pane.update(cx, |pane, cx| pane.take_item(item_id, window, cx))
        else {
            return;
        };
        let focus = to_pane.update(cx, |pane, cx| {
            pane.insert_item(item, target_index, is_transient, window, cx)
        });
        if self.pane_group.contains(&from_pane)
            && from_pane.read(cx).is_empty()
            && self.pane_group.pane_count() > 1
        {
            self.remove_pane(&from_pane, window, cx);
        }
        self.active_pane = to_pane;
        self.sync_controls_and_split_states(cx);
        window.focus(&focus, cx);
        cx.emit(PanelEvent::StateChanged);
        cx.notify();
    }

    /// 将任意 Pane 中的标签页拖放到终端面板目标分屏的边缘方向创建新分屏。
    fn drop_item_to_split(
        &mut self,
        from_pane: Entity<Pane>,
        item_id: EntityId,
        target_pane: Entity<Pane>,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.pane_group.contains(&target_pane) {
            return;
        }
        if from_pane == target_pane && from_pane.read(cx).tabs().count() <= 1 {
            return;
        }
        let Some((item, is_transient)) =
            from_pane.update(cx, |pane, cx| pane.take_item(item_id, window, cx))
        else {
            return;
        };
        self.open_in_new_split(&target_pane, direction, item, is_transient, window, cx);
        if self.pane_group.contains(&from_pane)
            && from_pane.read(cx).is_empty()
            && self.pane_group.pane_count() > 1
        {
            self.remove_pane(&from_pane, window, cx);
        }
    }

    /// 移除空分屏并自动迁移活跃焦点与最右上角面板级控件。
    fn remove_pane(&mut self, pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane_group.pane_count() <= 1 || !self.pane_group.contains(pane) {
            return;
        }
        let panes_before = self.pane_group.panes();
        let removed_ix = panes_before.iter().position(|p| p == pane).unwrap_or(0);
        if !self.pane_group.remove(pane) {
            return;
        }
        let pane_id = pane.entity_id();
        self.pane_subscriptions.remove(&pane_id);
        if self.controls_pane == Some(pane_id) {
            pane.update(cx, |pane, cx| pane.set_tab_bar_controls(None, cx));
            self.controls_pane = None;
        }

        let was_active = self.active_pane == *pane;
        if was_active {
            let remaining = self.pane_group.panes();
            let fallback_ix = removed_ix.saturating_sub(1).min(remaining.len() - 1);
            let next = remaining[fallback_ix].clone();
            self.active_pane = next.clone();
            let focus = next
                .read(cx)
                .active_item()
                .map(|item| item.item_focus_handle(cx))
                .unwrap_or_else(|| next.read(cx).focus_handle());
            window.focus(&focus, cx);
        }
        self.sync_controls_and_split_states(cx);
        cx.notify();
    }

    fn report_error(&self, message: String, cx: &mut Context<Self>) {
        let workspace = self.workspace.clone();
        // 面板可能由 Workspace 命令或 Dock 激活回调调用，须等当前实体借用结束后展示。
        cx.defer(move |cx| {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.show_toast(
                        ToastKind::Error,
                        message,
                        vec![],
                        Some(Duration::from_secs(5)),
                        cx,
                    );
                })
                .ok();
        });
    }

    fn serialize_node(node: &PaneGroupNode, cx: &App) -> SerializedTerminalGroup {
        match node {
            PaneGroupNode::Pane(pane) => {
                let pane = pane.read(cx);
                let active_id = pane.active_item().map(|item| item.item_id());
                let mut items = Vec::new();
                let mut active_item = None;
                for item in pane.tabs() {
                    let Some(view) = item.act_as::<TerminalView>(cx) else {
                        continue;
                    };
                    if Some(item.item_id()) == active_id {
                        active_item = Some(items.len());
                    }
                    let cwd = view
                        .read(cx)
                        .terminal
                        .read(cx)
                        .working_directory()
                        .map(Path::to_path_buf);
                    items.push(SerializedTerminal { cwd });
                }
                SerializedTerminalGroup::Pane { items, active_item }
            }
            PaneGroupNode::Axis(axis) => SerializedTerminalGroup::Axis {
                axis: axis.axis().into(),
                members: axis
                    .members()
                    .iter()
                    .map(|member| Self::serialize_node(member, cx))
                    .collect(),
                flexes: axis.flexes(),
            },
        }
    }

    fn build_restored_node(
        &mut self,
        group: SerializedTerminalGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
        restored: &mut bool,
        failures: &mut usize,
        first_error: &mut Option<anyhow::Error>,
    ) -> PaneGroupNode {
        match group {
            SerializedTerminalGroup::Pane { items, active_item } => {
                let pane = self.create_pane(window, cx);
                let mut restored_ids = Vec::new();
                for item in items {
                    match self.new_terminal_with_cwd_in_pane(&pane, item.cwd, window, cx) {
                        Ok(_) => {
                            *restored = true;
                            if let Some(id) = pane.read(cx).active_item().map(|i| i.item_id()) {
                                restored_ids.push(id);
                            }
                        }
                        Err(error) => {
                            *failures += 1;
                            first_error.get_or_insert(error);
                        }
                    }
                }
                if let Some(active_ix) = active_item
                    && let Some(&target_id) = restored_ids.get(active_ix)
                {
                    pane.update(cx, |pane, cx| pane.activate_tab(target_id, window, cx));
                }
                PaneGroupNode::Pane(pane)
            }
            SerializedTerminalGroup::Axis {
                axis,
                members,
                flexes,
            } => {
                let nodes: Vec<PaneGroupNode> = members
                    .into_iter()
                    .map(|member| {
                        self.build_restored_node(
                            member,
                            window,
                            cx,
                            restored,
                            failures,
                            first_error,
                        )
                    })
                    .collect();
                if nodes.is_empty() {
                    PaneGroupNode::Pane(self.create_pane(window, cx))
                } else if nodes.len() == 1 {
                    nodes.into_iter().next().unwrap()
                } else {
                    PaneGroupNode::Axis(PaneAxis::load(
                        axis.into(),
                        nodes,
                        (!flexes.is_empty()).then_some(flexes),
                    ))
                }
            }
        }
    }
}

fn project_terminal_cwd(project: &Project) -> Option<PathBuf> {
    // 多根工作区以主根（首个根）作为终端默认工作目录。
    project.main_root().map(Path::to_path_buf)
}

#[cfg(all(test, unix))]
#[path = "tests/panel.rs"]
mod tests;

impl Panel for TerminalPanel {
    fn default_size(&self, window: &mut Window, cx: &mut App) -> Pixels {
        // 底部 Dock 在终端卡片上方留有 OUTER_INSET 呼吸通道，各自吸附到设备像素以避免分数缩放下 1px 偏移。
        let card_height = (self.default_content_height)(window, cx);
        let gap = window.pixel_snap(scale::to_pixels(OUTER_INSET, window));
        window.pixel_snap(card_height) + gap
    }

    fn renders_own_surface(&self) -> bool {
        true
    }

    fn leaf_bounds(&self, _cx: &App) -> Vec<Bounds<Pixels>> {
        self.pane_group.leaf_bounds()
    }

    fn set_panel_controls(&mut self, controls: AnyView, cx: &mut Context<Self>) {
        self.panel_controls = Some(controls);
        self.controls_pane = None;
        self.sync_controls_and_split_states(cx);
    }

    fn icon() -> &'static str {
        "icons/terminal.svg"
    }

    fn label(cx: &App) -> &'static str {
        t(cx, key::terminal::PANEL_LABEL)
    }

    fn persistent_name() -> &'static str {
        "terminal"
    }

    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }

    fn activation_focus_handle(&self, cx: &App) -> FocusHandle {
        let pane = self.active_pane.read(cx);
        pane.active_item()
            .map(|item| item.item_focus_handle(cx))
            .unwrap_or_else(|| pane.focus_handle())
    }

    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if active
            && self
                .pane_group
                .panes()
                .iter()
                .all(|p| p.read(cx).is_empty())
        {
            self.new_terminal(window, cx);
        }
    }

    /// 序列化终端分屏树与各分屏的会话工作目录。
    fn serialized_state(&self, cx: &App) -> Option<serde_json::Value> {
        let group = Self::serialize_node(&self.pane_group.root, cx);
        serde_json::to_value(&group).ok()
    }

    /// 恢复终端分屏树：按保存的布局与顺序重建 PTY（shell 会话为新进程，沿用保存的工作目录）。
    fn restore_state(
        &mut self,
        state: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let group = serde_json::from_value::<SerializedTerminalGroup>(state)
            .map_err(|error| anyhow::anyhow!("终端会话状态无效：{error}"))?;
        let was_empty = matches!(
            &group,
            SerializedTerminalGroup::Pane { items, .. } if items.is_empty()
        );
        let old_panes = self.pane_group.panes();
        let mut restored = false;
        let mut failures = 0;
        let mut first_error = None;
        let next_root = self.build_restored_node(
            group,
            window,
            cx,
            &mut restored,
            &mut failures,
            &mut first_error,
        );
        if restored || was_empty {
            for old in old_panes {
                let id = old.entity_id();
                self.pane_subscriptions.remove(&id);
                if self.controls_pane == Some(id) {
                    old.update(cx, |pane, cx| pane.set_tab_bar_controls(None, cx));
                    self.controls_pane = None;
                }
                let tab_ids: Vec<EntityId> = old.read(cx).tabs().map(|i| i.item_id()).collect();
                old.update(cx, |pane, cx| {
                    for tab_id in tab_ids {
                        pane.remove_tab(tab_id, window, cx);
                    }
                });
            }
            self.pane_group = PaneGroup::with_root(next_root);
            // 清理因单个分屏恢复全部失败而残留的空分屏（至少保留 1 个根 Pane）。
            for pane in self.pane_group.panes().into_iter().rev() {
                if pane.read(cx).is_empty() && self.pane_group.pane_count() > 1 {
                    let id = pane.entity_id();
                    self.pane_group.remove(&pane);
                    self.pane_subscriptions.remove(&id);
                }
            }
            self.active_pane = self.pane_group.panes()[0].clone();
            self.sync_controls_and_split_states(cx);
            cx.notify();
        } else {
            // 恢复完全失败时丢弃新建的空 Pane 订阅，保留原会话。
            for pane in PaneGroup::with_root(next_root).panes() {
                self.pane_subscriptions.remove(&pane.entity_id());
            }
        }
        if let Some(error) = first_error {
            return Err(error.context(format!("恢复 {failures} 个终端会话失败")));
        }
        Ok(())
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let group = self.pane_group.render_with(
            "terminal-pane-group",
            PaneSurface::Panel,
            self.workspace.clone(),
            window,
            cx,
        );
        div()
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|panel, _: &SplitRight, window, cx| {
                let pane = panel.active_pane.clone();
                panel.split_pane(pane, None, SplitDirection::Right, window, cx);
            }))
            .on_action(cx.listener(|panel, _: &SplitDown, window, cx| {
                let pane = panel.active_pane.clone();
                panel.split_pane(pane, None, SplitDirection::Down, window, cx);
            }))
            .child(group)
    }
}
