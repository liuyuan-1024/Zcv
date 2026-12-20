//! Workspace —— 工作区实体：Pane/Dock/StatusBar 的装配与命令分发。
//!
//! Workspace 管理工作区的根状态、布局和工作区级命令；
//! 应用装配层注入面板和顶栏，工作区与各能力域分别持有自己的订阅。

use std::{
    collections::{HashMap, HashSet},
    io, iter, mem,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use futures::{FutureExt as _, future::Shared};

use gpui::{
    Action, AnyView, App, Context, Div, DragMoveEvent, Entity, EntityId, EventEmitter, FocusHandle,
    Focusable, Render, SharedString, Stateful, Subscription, Task, WeakFocusHandle, Window,
    WindowHandle, div, prelude::*,
};
use zcv_actions::{
    ActivateNextPane, ActivatePaneDown, ActivatePaneLeft, ActivatePaneRight, ActivatePaneUp,
    ActivatePrevPane, Cancel, CloseWindow, CopyPath, CopyRelativePath, DecreaseContentZoom,
    DecreaseUiZoom, FocusOrHidePanel, IncreaseContentZoom, IncreaseUiZoom, MinimizeWindow,
    ReopenClosedTab, ResetContentZoom, ResetPaneSizes, ResetUiZoom, SplitDown, SplitLeft,
    SplitRight, SplitUp, ToggleBottomDock, ToggleLeftDock, ToggleMaximizeWindow,
};
use zcv_project::{
    FileSaveConflictPolicy, FileWatcherError, FileWatcherOperation, Project, ProjectEvent,
};
use zcv_settings::{AutosaveSetting, SettingsStore};
use zcv_theme::{color, typography, typography::Typography};
use zcv_ui::{ConfirmAnswer, ConfirmOverlay, ToastAction, ToastId, ToastKind, ToastLayer};

use crate::{
    ItemHandle, WindowZoom, ZoomChange, ZoomTarget,
    dock::{Dock, DockEvent, DockPosition, DockStructure, DraggedDock},
    layout_state::{self, PanelState, SerializedPaneGroup, WorkspaceLayout},
    pane::{Pane, PaneEvent},
    pane_group::{PaneAxis, PaneGroup, PaneGroupNode, SplitDirection},
    panel::{Panel, PanelControls, PanelEvent, PanelHandle},
    recent_projects::{self, ProjectEntry},
    status_bar::StatusBar,
    window_bounds,
};

/// 向应用提交有序项目根集合和目标窗口；返回任务覆盖关闭准备、替换及错误反馈。
/// 调用不会同步访问目标工作区，调用方负责持有任务或分离执行。
pub type ProjectOpener = Rc<dyn Fn(Vec<PathBuf>, WindowHandle<Workspace>, &mut App) -> Task<()>>;

mod layout;
mod opening;

pub(super) mod saving;

mod restoration;

pub(super) mod lifecycle;

const LAYOUT_SAVE_THROTTLE: Duration = Duration::from_millis(200);
const WINDOW_BOUNDS_SAVE_THROTTLE: Duration = Duration::from_millis(100);

type WorkspaceAction = Box<dyn Fn(Stateful<Div>, &mut Context<Workspace>) -> Stateful<Div>>;
type PaneInitializer = Rc<dyn Fn(&Entity<Pane>, &mut Window, &mut Context<Workspace>)>;

/// 工作区对外发出的多 Pane 与活动项事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceEvent {
    PaneAdded(Entity<Pane>),
    PaneRemoved(EntityId),
    ActivePaneChanged { pane: Entity<Pane> },
    ActiveItemChanged { pane: Entity<Pane> },
}

impl EventEmitter<WorkspaceEvent> for Workspace {}

/// 打开文件时的窗口交互策略；焦点与临时标签互不推导。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenOptions {
    pub focus: bool,
    pub transient: bool,
}

impl OpenOptions {
    /// 文件单击留在浏览面板并允许临时标签，连续点击则聚焦打开的文件并固定标签。
    pub fn from_file_click(click_count: usize) -> Self {
        let is_preview = click_count == 1;
        Self {
            focus: !is_preview,
            transient: is_preview,
        }
    }
}

enum OpenRequest {
    Paths {
        paths: Vec<PathBuf>,
        options: OpenOptions,
        navigation: Option<ItemNavigation>,
    },
    Item(Box<dyn ItemHandle>),
}

enum ItemNavigation {
    ByteRange(Range<usize>),
    LineColumn { line: usize, column: usize },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum LayoutCommit {
    Written,
    Preserved,
}

enum Restoration {
    Assembling,
    Running(Shared<Task<()>>),
    Complete { protected_layout: Option<PathBuf> },
}

struct ConfirmButtons {
    confirm: SharedString,
    skip: Option<SharedString>,
    cancel: SharedString,
}

struct PendingConfirm {
    sequence: usize,
    message: SharedString,
    detail: Option<SharedString>,
    buttons: ConfirmButtons,
    focus: FocusHandle,
    previous_focus: Option<WeakFocusHandle>,
    answer_tx: futures::channel::oneshot::Sender<ConfirmAnswer>,
}

pub struct Workspace {
    restoration: Restoration,
    pending_opens: Vec<OpenRequest>,
    preparing_to_close: bool,
    close_task: Option<Task<()>>,
    focus: FocusHandle,
    center: PaneGroup,
    active_pane: Entity<Pane>,
    pane_subscriptions: HashMap<EntityId, Vec<Subscription>>,
    pane_initializers: Vec<PaneInitializer>,
    status_bar: Entity<StatusBar>,
    toast_layer: Entity<ToastLayer>,
    pending_confirm: Option<PendingConfirm>,
    next_confirm_sequence: usize,
    conflict_toasts: HashMap<EntityId, ToastId>,
    project: Entity<Project>,
    autosave_focus_subscriptions: HashMap<EntityId, [Subscription; 2]>,
    pending_focus_saves: HashSet<EntityId>,
    autosave_error_toasts: HashMap<EntityId, ToastId>,
    left_dock: Entity<Dock>,
    right_dock: Entity<Dock>,
    bottom_dock: Entity<Dock>,
    /// 顶栏视图，由宿主注入。
    top_bar: Option<AnyView>,
    /// 宿主注入的项目切换回调，供顶栏与空态首页共用。
    project_opener: Option<ProjectOpener>,
    /// 最近项目列表的内存缓存，避免首页渲染逐帧读盘。
    recent_projects: Vec<ProjectEntry>,
    /// 宿主装配的订阅（git/settings/面板等）。
    _subscriptions: Vec<Subscription>,
    /// 经 register_action 注册的 action handler（render 时挂到根节点，焦点链全局可达）。
    /// 组件创建时注册自己的命令 handler。
    workspace_actions: Vec<WorkspaceAction>,
    layout_directory: PathBuf,
    window_bounds_path: PathBuf,
    _layout_save_task: Option<Task<()>>,
    _window_bounds_save_task: Option<Task<()>>,
    /// 当前窗口的缩放权威；排版快照从设置与比例派生。
    window_zoom: WindowZoom,
    typography: Typography,
    zoom_toast: Option<ToastId>,
}

impl Workspace {
    /// 登记宿主装配的订阅（git/settings/面板等）。
    pub fn add_subscription(&mut self, sub: Subscription) {
        self._subscriptions.push(sub);
    }

    /// 使用已有项目创建工作区。
    ///
    /// 项目由调用方创建；装配闭包注册窗口级组件，闭包返回后才启动布局恢复。
    pub fn new_with_project(
        project: Entity<Project>,
        window_zoom: WindowZoom,
        window: &mut Window,
        cx: &mut Context<Self>,
        assemble: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Self {
        Self::build(
            project,
            layout_state::directory(cx),
            window_bounds::window_bounds_path(cx),
            window_zoom,
            window,
            cx,
            assemble,
        )
    }

    fn build(
        project: Entity<Project>,
        layout_directory: PathBuf,
        window_bounds_path: PathBuf,
        window_zoom: WindowZoom,
        window: &mut Window,
        cx: &mut Context<Self>,
        assemble: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Self {
        let focus = cx.focus_handle();
        let focus_lost_subscription = cx.on_focus_lost(window, |workspace, window, cx| {
            let target = window
                .focus_lost_restore_target(cx)
                .unwrap_or_else(|| workspace.center_pane_focus_handle(cx));
            window.focus(&target, cx);
        });

        let typography = Self::project_typography(window_zoom, window, cx);
        let typography_settings =
            cx.observe_global_in::<SettingsStore>(window, |workspace, window, cx| {
                workspace.sync_typography(window, cx);
            });

        let pane = cx.new(|cx| Pane::new(project.clone(), cx));
        let roots = project
            .read(cx)
            .roots()
            .map(Path::to_path_buf)
            .collect::<Vec<_>>();
        let layout_path = layout_state::path_in(&layout_directory, &roots);
        let (restored_layout, load_errors) = match layout_state::load(&layout_path) {
            Ok(Some(layout)) => (layout, Vec::new()),
            Ok(None) => (WorkspaceLayout::default(), Vec::new()),
            Err(error) => (WorkspaceLayout::default(), vec![format!("{error:#}")]),
        };
        let restored_center = restored_layout.center;
        let restored_panels = restored_layout.panels;
        // 三个空 Dock；面板由宿主经 register_panel 注册。
        let left_dock = cx.new(|cx| {
            Dock::new(
                DockPosition::Left,
                Vec::new(),
                DockPosition::Left.default_size(),
                Some(restored_layout.docks.left.clone()),
                window,
                cx,
            )
        });
        let right_dock = cx.new(|cx| {
            Dock::new(
                DockPosition::Right,
                Vec::new(),
                DockPosition::Right.default_size(),
                Some(restored_layout.docks.right.clone()),
                window,
                cx,
            )
        });
        let bottom_dock = cx.new(|cx| {
            Dock::new(
                DockPosition::Bottom,
                Vec::new(),
                DockPosition::Bottom.default_size(),
                Some(restored_layout.docks.bottom.clone()),
                window,
                cx,
            )
        });

        // dock 开合变化时节流保存布局（覆盖所有打开/折叠路径）。
        let dock_layout_subscriptions: Vec<Subscription> = [&left_dock, &right_dock, &bottom_dock]
            .iter()
            .map(|dock| {
                cx.subscribe_in(dock, window, |this, dock, event: &DockEvent, window, cx| {
                    match event {
                        DockEvent::OpenChanged | DockEvent::SizeChanged => {
                            this.schedule_layout_save(window, cx)
                        }
                        DockEvent::ResetSizeRequested => {
                            this.reset_dock_size(dock.read(cx).position(), window, cx)
                        }
                    }
                    cx.notify();
                })
            })
            .collect();

        // 窗口管理器异步应用最大化、还原和拖动结果；
        // 只在实际边界变化后保存。
        let window_bounds_subscription = cx.observe_window_bounds(window, |this, window, cx| {
            if !window.is_window_active() {
                return;
            }
            this.schedule_window_bounds_save(window, cx);
        });

        let autosave_activation =
            cx.observe_window_activation(window, Self::autosave_window_activation);
        let mut recorded_roots = roots;
        cx.subscribe_in(&project, window, move |this, project, event, window, cx| {
            this.report_project_error(event, cx);
            if matches!(
                event,
                ProjectEvent::WorktreeAdded { .. }
                    | ProjectEvent::WorktreeRemoved { .. }
                    | ProjectEvent::WorktreeRootChanged { .. }
            ) {
                let roots = project
                    .read(cx)
                    .roots()
                    .map(Path::to_path_buf)
                    .collect::<Vec<_>>();
                if roots != recorded_roots {
                    match crate::recent_projects::replace_recent_project(
                        &recorded_roots,
                        &roots,
                        cx,
                    ) {
                        Ok(()) => recorded_roots = roots,
                        Err(error) => {
                            this.show_toast(
                                ToastKind::Error,
                                format!("更新最近项目失败：{error:#}"),
                                vec![],
                                Some(Duration::from_secs(5)),
                                cx,
                            );
                        }
                    }
                }
                this.recent_projects = recent_projects::load_recent_projects(cx);
                this.schedule_layout_save(window, cx);
                this.schedule_window_bounds_save(window, cx);
            }

            if let ProjectEvent::PathsDeleted { paths } = event {
                for pane in this.center.panes() {
                    pane.update(cx, |pane, cx| {
                        for path in paths {
                            pane.remove_path(path, window, cx);
                        }
                    });
                }
            }
        })
        .detach();
        let autosave_failures = cx.subscribe(&project, |this, _, event, cx| {
            this.report_autosave_failure(event, cx);
        });
        let autosave_settings = cx.observe_global::<SettingsStore>(|this, cx| {
            if SettingsStore::autosave(cx) != AutosaveSetting::OnFocusChange {
                this.pending_focus_saves.clear();
            }
        });
        let status_bar = cx.new(|cx| StatusBar::new(pane.clone(), cx));
        let toast_layer = cx.new(|_| ToastLayer::default());

        let mut workspace = Self {
            restoration: Restoration::Assembling,
            pending_opens: Vec::new(),
            preparing_to_close: false,
            close_task: None,
            focus,
            center: PaneGroup::new(pane.clone()),
            active_pane: pane.clone(),
            pane_subscriptions: HashMap::new(),
            pane_initializers: Vec::new(),
            status_bar,
            toast_layer,
            pending_confirm: None,
            next_confirm_sequence: 0,
            conflict_toasts: HashMap::new(),
            project,
            autosave_focus_subscriptions: HashMap::new(),
            pending_focus_saves: HashSet::new(),
            autosave_error_toasts: HashMap::new(),
            left_dock,
            right_dock,
            bottom_dock,
            top_bar: None,
            project_opener: None,
            recent_projects: recent_projects::load_recent_projects(cx),
            _subscriptions: dock_layout_subscriptions
                .into_iter()
                .chain(iter::once(focus_lost_subscription))
                .chain(iter::once(window_bounds_subscription))
                .chain([
                    autosave_activation,
                    autosave_failures,
                    autosave_settings,
                    typography_settings,
                ])
                .collect(),
            workspace_actions: Vec::new(),
            layout_directory,
            window_bounds_path,
            _layout_save_task: None,
            _window_bounds_save_task: None,
            window_zoom,
            typography,
            zoom_toast: None,
        };
        workspace.attach_pane(&pane, window, cx);
        workspace.register_action(|workspace, _: &IncreaseContentZoom, window, cx| {
            workspace.change_zoom(ZoomTarget::Content, ZoomChange::Increase, window, cx);
        });
        workspace.register_action(|workspace, _: &DecreaseContentZoom, window, cx| {
            workspace.change_zoom(ZoomTarget::Content, ZoomChange::Decrease, window, cx);
        });
        workspace.register_action(|workspace, _: &ResetContentZoom, window, cx| {
            workspace.change_zoom(ZoomTarget::Content, ZoomChange::Reset, window, cx);
        });
        workspace.register_action(|workspace, _: &IncreaseUiZoom, window, cx| {
            workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Increase, window, cx);
        });
        workspace.register_action(|workspace, _: &DecreaseUiZoom, window, cx| {
            workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Decrease, window, cx);
        });
        workspace.register_action(|workspace, _: &ResetUiZoom, window, cx| {
            workspace.change_zoom(ZoomTarget::Ui, ZoomChange::Reset, window, cx);
        });
        workspace.register_action(|workspace, _: &zcv_actions::TogglePreview, window, cx| {
            workspace.toggle_preview(window, cx);
        });
        workspace.register_action(|workspace, _: &ReopenClosedTab, window, cx| {
            workspace.reopen_closed_tab(workspace.active_pane.clone(), window, cx);
        });
        workspace.register_action(|workspace, _: &SplitRight, window, cx| {
            let pane = workspace.active_pane.clone();
            workspace.split_pane(pane, SplitDirection::Right, window, cx);
        });
        workspace.register_action(|workspace, _: &SplitDown, window, cx| {
            let pane = workspace.active_pane.clone();
            workspace.split_pane(pane, SplitDirection::Down, window, cx);
        });
        workspace.register_action(|workspace, _: &SplitLeft, window, cx| {
            let pane = workspace.active_pane.clone();
            workspace.split_pane(pane, SplitDirection::Left, window, cx);
        });
        workspace.register_action(|workspace, _: &SplitUp, window, cx| {
            let pane = workspace.active_pane.clone();
            workspace.split_pane(pane, SplitDirection::Up, window, cx);
        });
        workspace.register_action(|workspace, _: &ActivatePaneLeft, window, cx| {
            workspace.activate_pane_in_direction(SplitDirection::Left, window, cx);
        });
        workspace.register_action(|workspace, _: &ActivatePaneRight, window, cx| {
            workspace.activate_pane_in_direction(SplitDirection::Right, window, cx);
        });
        workspace.register_action(|workspace, _: &ActivatePaneUp, window, cx| {
            workspace.activate_pane_in_direction(SplitDirection::Up, window, cx);
        });
        workspace.register_action(|workspace, _: &ActivatePaneDown, window, cx| {
            workspace.activate_pane_in_direction(SplitDirection::Down, window, cx);
        });
        workspace.register_action(|workspace, _: &ActivateNextPane, window, cx| {
            workspace.activate_next_pane(1, window, cx);
        });
        workspace.register_action(|workspace, _: &ActivatePrevPane, window, cx| {
            workspace.activate_next_pane(-1, window, cx);
        });
        workspace.register_action(|workspace, _: &ResetPaneSizes, window, cx| {
            workspace.reset_pane_sizes(window, cx);
        });
        assemble(&mut workspace, window, cx);
        workspace.restoration = Restoration::Running(
            cx.spawn_in(window, async move |workspace, cx| {
                let Ok((task, panel_errors)) = workspace.update_in(cx, |workspace, window, cx| {
                    let errors = workspace.restore_panels(&restored_panels, window, cx);
                    (
                        workspace.restore_center(&restored_center, window, cx),
                        errors,
                    )
                }) else {
                    return;
                };
                let mut errors = load_errors;
                errors.extend(panel_errors);
                errors.extend(task.await);
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.finish_restoration(layout_path, errors, cx);
                    for request in mem::take(&mut workspace.pending_opens) {
                        workspace.execute_open_request(request, window, cx);
                    }
                    let weak = cx.weak_entity();
                    window.defer(cx, move |window, cx| {
                        let _ = weak.update(cx, |workspace, cx| {
                            workspace.schedule_layout_save(window, cx)
                        });
                    });
                });
            })
            .shared(),
        );

        for error in workspace
            .project
            .update(cx, |project, _| project.take_pending_file_watcher_errors())
        {
            workspace.report_file_watcher_error(&error, cx);
        }
        workspace
    }

    fn report_file_watcher_error(&self, error: &FileWatcherError, cx: &mut Context<Self>) {
        let operation = match error.operation {
            FileWatcherOperation::Add => "监听项目路径",
            FileWatcherOperation::Remove => "停止监听项目路径",
        };
        self.show_toast(
            ToastKind::Error,
            format!(
                "{operation}失败（{}）：{}",
                error.path.display(),
                error.error
            ),
            vec![],
            Some(Duration::from_secs(8)),
            cx,
        );
    }

    fn report_project_error(&self, event: &ProjectEvent, cx: &mut Context<Self>) {
        match event {
            ProjectEvent::FileWatcherError(error) => self.report_file_watcher_error(error, cx),
            ProjectEvent::DirectoryScanFailed { path, error } => {
                self.show_toast(
                    ToastKind::Error,
                    format!("读取项目目录失败（{}）：{error}", path.display()),
                    vec![],
                    Some(Duration::from_secs(8)),
                    cx,
                );
            }
            _ => {}
        }
    }

    /// 展示一条工作区提示；调用方提供所需的操作按钮和消失时长。
    /// 宿主（装配层）经它呈现 Git 操作等工作区反馈。
    pub fn show_toast(
        &self,
        kind: ToastKind,
        message: impl Into<SharedString>,
        actions: Vec<ToastAction>,
        dismiss_after: Option<Duration>,
        cx: &mut App,
    ) -> ToastId {
        self.toast_layer.update(cx, |toast, cx| {
            toast.show(kind, message, actions, dismiss_after, cx)
        })
    }

    /// 在工作区根层展示两键应用内确认浮层（确认 / 取消），替代阻塞式系统对话框。
    pub fn confirm_action(
        &mut self,
        message: impl Into<SharedString>,
        detail: Option<String>,
        confirm_label: impl Into<SharedString>,
        cancel_label: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> futures::channel::oneshot::Receiver<ConfirmAnswer> {
        self.request_confirm(
            message,
            detail,
            ConfirmButtons {
                confirm: confirm_label.into(),
                skip: None,
                cancel: cancel_label.into(),
            },
            window,
            cx,
        )
    }

    /// 在工作区根层展示应用内确认浮层，返回异步答案通道。
    fn request_confirm(
        &mut self,
        message: impl Into<SharedString>,
        detail: Option<String>,
        buttons: ConfirmButtons,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> futures::channel::oneshot::Receiver<ConfirmAnswer> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let previous_focus = self
            .pending_confirm
            .take()
            .and_then(|pending| pending.previous_focus)
            .or_else(|| window.focused(cx).map(|focus| focus.downgrade()));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let sequence = self.next_confirm_sequence;
        self.next_confirm_sequence = self.next_confirm_sequence.wrapping_add(1);
        self.pending_confirm = Some(PendingConfirm {
            sequence,
            message: message.into(),
            detail: detail.map(SharedString::from),
            buttons,
            focus,
            previous_focus,
            answer_tx: tx,
        });
        cx.notify();
        rx
    }

    fn resolve_confirm(
        &mut self,
        answer: ConfirmAnswer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pending) = self.pending_confirm.take() {
            if let Some(previous) = pending.previous_focus.and_then(|focus| focus.upgrade()) {
                window.focus(&previous, cx);
            }
            let _ = pending.answer_tx.send(answer);
            cx.notify();
        }
    }

    /// 关闭指定提示，不影响同一工作区中的其他提示。
    pub(crate) fn dismiss_toast(&self, id: ToastId, cx: &mut App) {
        self.toast_layer.update(cx, |toast, cx| toast.hide(id, cx));
    }

    // ═══ 访问器与宿主注入 ═════════════════════════════════════════

    /// 当前活跃的中心 Pane（单一权威）。
    pub fn active_pane(&self) -> &Entity<Pane> {
        &self.active_pane
    }

    /// 中心布局树中的所有 Pane（按树遍历顺序）。
    pub fn panes(&self) -> Vec<Entity<Pane>> {
        self.center.panes()
    }

    pub fn is_active_pane(&self, pane: &Entity<Pane>) -> bool {
        self.active_pane == *pane
    }

    pub fn pane_count(&self) -> usize {
        self.center.pane_count()
    }

    /// 注册 Pane 装配回调：立即对当前已有 Pane 执行，并在后续分屏创建新 Pane 时自动执行。
    pub fn on_pane_added(
        &mut self,
        initializer: impl Fn(&Entity<Pane>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initializer: PaneInitializer = Rc::new(initializer);
        for pane in self.center.panes() {
            initializer(&pane, window, cx);
        }
        self.pane_initializers.push(initializer);
    }

    /// 创建一个新 Pane 并挂载所有工作区级订阅与装配回调。
    pub(crate) fn create_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        let project = self.project.clone();
        let pane = cx.new(|cx| Pane::new(project, cx));
        self.attach_pane(&pane, window, cx);
        let initializers = self.pane_initializers.clone();
        for initializer in initializers {
            initializer(&pane, window, cx);
        }
        cx.emit(WorkspaceEvent::PaneAdded(pane.clone()));
        pane
    }

    fn attach_pane(&mut self, pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        pane.update(cx, |pane, _| pane.enable_closed_tabs());
        let pane_id = pane.entity_id();
        let pane_event_subscription =
            cx.subscribe_in(pane, window, |this, pane, event, window, cx| {
                this.handle_pane_event(pane, event, window, cx);
            });
        let pane_for_focus = pane.clone();
        let focus_subscription = cx.on_focus_in(
            &pane.read(cx).focus_handle(),
            window,
            move |workspace, window, cx| {
                workspace.set_active_pane(pane_for_focus.clone(), cx);
                workspace.reveal_center_pane(window, cx);
                workspace.defer_autosave_focus(window, cx);
            },
        );
        self.pane_subscriptions
            .insert(pane_id, vec![pane_event_subscription, focus_subscription]);
    }

    fn handle_pane_event(
        &mut self,
        pane: &Entity<Pane>,
        event: &PaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PaneEvent::ItemError { message } => {
                self.show_toast(
                    ToastKind::Error,
                    message.clone(),
                    vec![],
                    Some(Duration::from_secs(5)),
                    cx,
                );
            }
            PaneEvent::CloseSaveNeedsAttention { item_id } => {
                let item_id = *item_id;
                let pane = pane.downgrade();
                self.show_toast(
                    ToastKind::Warning,
                    "自动保存未完成，已保留标签页。处理保存问题后可再次关闭，或直接放弃未保存编辑。",
                    vec![ToastAction::new("放弃编辑并关闭", move |window, cx| {
                        let _ = pane.update(cx, |pane, cx| {
                            pane.discard_and_close_tab(item_id, window, cx);
                        });
                    })],
                    Some(Duration::from_secs(10)),
                    cx,
                );
            }
            PaneEvent::AddItem { item_id } => {
                self.observe_autosave_item(pane, *item_id, window, cx);
                if self.active_pane == *pane {
                    cx.emit(WorkspaceEvent::ActiveItemChanged { pane: pane.clone() });
                }
                self.schedule_layout_save(window, cx);
            }
            PaneEvent::ActivateItem { .. } => {
                if self.active_pane == *pane {
                    cx.emit(WorkspaceEvent::ActiveItemChanged { pane: pane.clone() });
                }
                self.schedule_layout_save(window, cx);
            }
            PaneEvent::ItemsChanged => {
                self.schedule_layout_save(window, cx);
            }
            PaneEvent::RemovedItem { item_id } => {
                self.remove_autosave_item(*item_id);
                if let Some(id) = self.conflict_toasts.remove(item_id) {
                    self.dismiss_toast(id, cx);
                }
                if pane.read(cx).is_empty() && self.center.pane_count() > 1 {
                    self.remove_pane(pane, window, cx);
                } else if self.active_pane == *pane {
                    cx.emit(WorkspaceEvent::ActiveItemChanged { pane: pane.clone() });
                }
                self.schedule_layout_save(window, cx);
            }
            PaneEvent::ReopenClosedTab => self.reopen_closed_tab(pane.clone(), window, cx),
            PaneEvent::SplitRequested { item_id, direction } => {
                if let Some(item_id) = item_id {
                    self.split_pane_with_item(pane.clone(), *item_id, *direction, true, window, cx);
                } else {
                    self.split_pane(pane.clone(), *direction, window, cx);
                }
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
        }
    }

    /// 切换活跃 Pane 权威状态，并同步通知状态栏与订阅方。
    pub(crate) fn set_active_pane(&mut self, pane: Entity<Pane>, cx: &mut Context<Self>) {
        if self.active_pane == pane || !self.center.contains(&pane) {
            return;
        }
        let previous = mem::replace(&mut self.active_pane, pane.clone());
        self.status_bar
            .update(cx, |bar, cx| bar.set_active_pane(pane.clone(), cx));
        // 触发新旧两个 Pane 重绘，更新活跃/非活跃标签视觉层次。
        previous.update(cx, |_, cx| cx.notify());
        pane.update(cx, |_, cx| cx.notify());
        cx.emit(WorkspaceEvent::ActivePaneChanged { pane: pane.clone() });
        cx.emit(WorkspaceEvent::ActiveItemChanged { pane });
        cx.notify();
    }

    /// 激活指定 Pane 并将键盘焦点移入该 Pane 的活动标签或根焦点。
    pub fn activate_pane(
        &mut self,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.center.contains(&pane) {
            return;
        }
        self.set_active_pane(pane.clone(), cx);
        let focus = self.pane_focus_handle(&pane, cx);
        window.focus(&focus, cx);
    }

    /// 按空间方向切换到相邻 Pane。
    pub fn activate_pane_in_direction(
        &mut self,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self
            .center
            .find_pane_in_direction(&self.active_pane, direction)
        {
            self.activate_pane(target, window, cx);
        }
    }

    /// 按树序循环切换活跃 Pane（`delta = 1` 下一个，`-1` 上一个）。
    pub fn activate_next_pane(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panes = self.center.panes();
        if panes.len() <= 1 {
            return;
        }
        let current = panes
            .iter()
            .position(|pane| *pane == self.active_pane)
            .unwrap_or(0);
        let next = (current as isize + delta).rem_euclid(panes.len() as isize) as usize;
        self.activate_pane(panes[next].clone(), window, cx);
    }

    /// 向指定方向拆分当前 Pane：优先克隆活动标签（`clone_on_split`），不支持克隆时移动原标签。
    pub fn split_pane(
        &mut self,
        pane: Entity<Pane>,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Pane>> {
        let active_item_id = pane.read(cx).active_item().map(|item| item.item_id());
        if let Some(item_id) = active_item_id {
            self.split_pane_with_item(pane, item_id, direction, true, window, cx)
        } else {
            let new_pane = self.create_pane(window, cx);
            self.center.split(&pane, &new_pane, direction);
            self.activate_pane(new_pane.clone(), window, cx);
            self.schedule_layout_save(window, cx);
            Some(new_pane)
        }
    }

    /// 以指定标签页为内容在目标方向拆分 `source_pane`。
    /// `prefer_clone` 为 true 时优先调用 `clone_on_split`，否则直接移动该标签页。
    pub fn split_pane_with_item(
        &mut self,
        source_pane: Entity<Pane>,
        item_id: EntityId,
        direction: SplitDirection,
        prefer_clone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<Pane>> {
        if !self.center.contains(&source_pane) {
            return None;
        }
        let cloned = if prefer_clone {
            source_pane
                .read(cx)
                .item_for_id(item_id)
                .map(|item| item.boxed_clone())
                .and_then(|item| item.clone_on_split(window, cx))
        } else {
            None
        };

        let (item, is_transient) = if let Some(cloned) = cloned {
            (cloned, false)
        } else {
            // 原 Pane 只有这一个标签时，无法“移出到空分屏再保留两个分屏”，直接无操作。
            if source_pane.read(cx).tabs().count() <= 1 {
                return None;
            }
            source_pane.update(cx, |pane, cx| pane.take_item(item_id, window, cx))?
        };

        let new_pane = self.create_pane(window, cx);
        self.center.split(&source_pane, &new_pane, direction);
        let focus = new_pane.update(cx, |pane, cx| {
            pane.open_item(item, is_transient, window, cx)
        });
        self.set_active_pane(new_pane.clone(), cx);
        window.focus(&focus, cx);
        self.schedule_layout_save(window, cx);
        Some(new_pane)
    }

    /// 将任意 Pane 中的标签页拖放到 `target_pane` 的边缘方向创建新分屏。
    pub fn drop_item_to_split(
        &mut self,
        from_pane: Entity<Pane>,
        item_id: EntityId,
        target_pane: Entity<Pane>,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.center.contains(&from_pane) || !self.center.contains(&target_pane) {
            return;
        }
        // 同 Pane 内只有单个标签页时，拖到自身边缘拆分没有意义。
        if from_pane == target_pane && from_pane.read(cx).tabs().count() <= 1 {
            return;
        }
        let Some((item, is_transient)) =
            from_pane.update(cx, |pane, cx| pane.take_item(item_id, window, cx))
        else {
            return;
        };
        let new_pane = self.create_pane(window, cx);
        self.center.split(&target_pane, &new_pane, direction);
        let focus = new_pane.update(cx, |pane, cx| {
            pane.open_item(item, is_transient, window, cx)
        });
        // 如果原 Pane 因移出最后一个标签变空，先安全移除。
        if from_pane.read(cx).is_empty() && self.center.pane_count() > 1 {
            self.remove_pane(&from_pane, window, cx);
        }
        self.set_active_pane(new_pane, cx);
        window.focus(&focus, cx);
        self.schedule_layout_save(window, cx);
    }

    /// 跨 Pane 移动标签页到目标 Pane（可选指定插入下标）。
    pub fn move_item_to_pane(
        &mut self,
        from_pane: Entity<Pane>,
        item_id: EntityId,
        to_pane: Entity<Pane>,
        target_index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from_pane == to_pane
            || !self.center.contains(&from_pane)
            || !self.center.contains(&to_pane)
        {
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
        if from_pane.read(cx).is_empty() && self.center.pane_count() > 1 {
            self.remove_pane(&from_pane, window, cx);
        }
        self.set_active_pane(to_pane, cx);
        window.focus(&focus, cx);
        self.schedule_layout_save(window, cx);
    }

    /// 查找指定方向的相邻 Pane；若不存在则在当前 Pane 该方向新建一个分屏。
    pub(crate) fn find_or_create_adjacent_pane(
        &mut self,
        from_pane: &Entity<Pane>,
        direction: SplitDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Pane> {
        if let Some(adjacent) = self.center.find_pane_in_direction(from_pane, direction) {
            return adjacent;
        }
        // 在无布局几何信息的测试环境中，若同轴已有其他分屏也尽量复用非当前 Pane。
        let panes = self.center.panes();
        if panes.len() > 1 {
            let current_ix = panes.iter().position(|pane| pane == from_pane).unwrap_or(0);
            let candidate_ix = if direction.increasing() {
                (current_ix + 1).min(panes.len() - 1)
            } else {
                current_ix.saturating_sub(1)
            };
            if candidate_ix != current_ix {
                return panes[candidate_ix].clone();
            }
        }
        let new_pane = self.create_pane(window, cx);
        self.center.split(from_pane, &new_pane, direction);
        self.schedule_layout_save(window, cx);
        new_pane
    }

    /// 移除空分屏，将关闭历史移交给移除后活动的分屏。
    fn remove_pane(&mut self, pane: &Entity<Pane>, window: &mut Window, cx: &mut Context<Self>) {
        if self.center.pane_count() <= 1 || !self.center.contains(pane) {
            return;
        }
        let panes_before = self.center.panes();
        let removed_ix = panes_before.iter().position(|p| p == pane).unwrap_or(0);
        if !self.center.remove(pane) {
            return;
        }
        let pane_id = pane.entity_id();
        self.pane_subscriptions.remove(&pane_id);
        cx.emit(WorkspaceEvent::PaneRemoved(pane_id));

        let was_active = self.active_pane == *pane;
        let next = if was_active {
            let remaining = self.center.panes();
            let fallback_ix = removed_ix.saturating_sub(1).min(remaining.len() - 1);
            remaining[fallback_ix].clone()
        } else {
            self.active_pane.clone()
        };
        pane.update(cx, |pane, cx| pane.transfer_closed_tabs_to(&next, cx));
        if was_active {
            self.activate_pane(next, window, cx);
        } else {
            cx.notify();
        }
        self.schedule_layout_save(window, cx);
    }

    pub fn reset_pane_sizes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.center.reset_pane_sizes();
        self.schedule_layout_save(window, cx);
        window.refresh();
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn dock(&self, position: DockPosition) -> &Entity<Dock> {
        match position {
            DockPosition::Left => &self.left_dock,
            DockPosition::Right => &self.right_dock,
            DockPosition::Bottom => &self.bottom_dock,
        }
    }

    pub fn project(&self) -> &Entity<Project> {
        &self.project
    }

    /// 当前工作区实际使用的排版快照。
    pub fn typography(&self) -> Typography {
        self.typography
    }

    pub fn window_zoom(&self) -> WindowZoom {
        self.window_zoom
    }

    pub fn change_zoom(
        &mut self,
        target: ZoomTarget,
        change: ZoomChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.window_zoom;
        self.window_zoom.change(target, change);
        if self.window_zoom != previous {
            self.sync_typography(window, cx);
            if let Some(id) = self.zoom_toast.take() {
                self.dismiss_toast(id, cx);
            }
            let title = match target {
                ZoomTarget::Ui => "界面缩放",
                ZoomTarget::Content => "内容缩放",
            };
            self.zoom_toast = Some(self.show_toast(
                ToastKind::Info,
                format!("{title}：{}%", self.window_zoom.percent(target)),
                Vec::new(),
                Some(Duration::from_secs(2)),
                cx,
            ));
        }
    }

    fn project_typography(zoom: WindowZoom, window: &mut Window, cx: &App) -> Typography {
        let settings = SettingsStore::get(cx);
        let typography = Typography::new(
            cx,
            settings.content_font_size * zoom.factor(ZoomTarget::Content),
            settings.ui_font_size * zoom.factor(ZoomTarget::Ui),
            settings.content_line_height,
        );
        window.set_rem_size(typography.ui_size());
        typography
    }

    fn sync_typography(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.typography = Self::project_typography(self.window_zoom, window, cx);
        window.refresh();
        cx.notify();
    }

    pub fn status_bar(&self) -> &Entity<StatusBar> {
        &self.status_bar
    }

    /// 捕获三个 Dock 的当前布局状态。
    fn capture_dock_state(&self, cx: &App) -> DockStructure {
        DockStructure {
            left: self.left_dock.read(cx).capture_state(),
            right: self.right_dock.read(cx).capture_state(),
            bottom: self.bottom_dock.read(cx).capture_state(),
        }
    }

    /// 节流调度一次布局保存（宿主装配层响应面板事件或分屏拖拽时调用）。
    pub(crate) fn schedule_layout_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.layout_writes_allowed(cx) || self._layout_save_task.is_some() {
            return;
        }
        self._layout_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(LAYOUT_SAVE_THROTTLE).await;
            this.update_in(cx, |this, _window, cx| {
                this._layout_save_task.take();
                if !this.layout_writes_allowed(cx) {
                    return;
                }
                let layout = this.capture_layout(cx);
                if let Err(error) = layout_state::save(&this.layout_path(cx), &layout) {
                    log::warn!(
                        "保存工作区布局失败；错误类别={:?}",
                        error.chain().find_map(|cause| cause
                            .downcast_ref::<io::Error>()
                            .map(|error| error.kind()))
                    );
                }
            })
            .ok();
        }));
    }

    fn schedule_window_bounds_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self._window_bounds_save_task.is_some() {
            return;
        }

        self._window_bounds_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(WINDOW_BOUNDS_SAVE_THROTTLE)
                .await;
            this.update_in(cx, |this, window, cx| {
                this._window_bounds_save_task.take();
                let roots: Vec<PathBuf> = this
                    .project
                    .read(cx)
                    .roots()
                    .map(Path::to_path_buf)
                    .collect();
                if let Err(error) =
                    window_bounds::save_window_bounds(&this.window_bounds_path, &roots, window, cx)
                {
                    log::warn!(
                        "保存窗口边界失败；错误类别={:?}",
                        error.chain().find_map(|cause| cause
                            .downcast_ref::<io::Error>()
                            .map(|error| error.kind()))
                    );
                }
            })
            .ok();
        }));
    }

    fn layout_path(&self, cx: &App) -> PathBuf {
        let roots = self
            .project
            .read(cx)
            .roots()
            .map(Path::to_path_buf)
            .collect::<Vec<_>>();
        layout_state::path_in(&self.layout_directory, &roots)
    }

    /// 同步提交当前布局；关闭准备流程统一处理提交失败。
    fn flush_layout(&mut self, cx: &App) -> anyhow::Result<LayoutCommit> {
        self._layout_save_task.take();
        if !self.layout_writes_allowed(cx) {
            return Ok(LayoutCommit::Preserved);
        }
        layout_state::save(&self.layout_path(cx), &self.capture_layout(cx))?;
        Ok(LayoutCommit::Written)
    }

    /// 捕获完整布局快照：dock 状态 + 中心 Pane 标签 + 各面板自持状态。
    fn capture_layout(&self, cx: &App) -> WorkspaceLayout {
        let panels = [&self.left_dock, &self.right_dock, &self.bottom_dock]
            .iter()
            .flat_map(|dock| dock.read(cx).panels())
            .filter_map(|panel| {
                panel.serialized_state(cx).map(|data| PanelState {
                    name: panel.persistent_name().to_string(),
                    data,
                })
            })
            .collect();
        WorkspaceLayout {
            version: layout_state::LAYOUT_VERSION,
            docks: self.capture_dock_state(cx),
            center: serialize_member(&self.center.root, cx),
            panels,
        }
    }

    /// 注册面板：类型擦除后加入对应 Dock，并接线面板生命周期事件。
    ///
    /// `Close` 隐藏所属 Dock，`StateChanged` 保存布局；宿主为面板组合布局控件。
    /// 接线随注册一起完成，任何注册路径都不会遗漏事件处理。
    pub fn register_panel<P: Panel>(
        &mut self,
        entity: Entity<P>,
        position: DockPosition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dock = self.dock(position).clone();
        let panel_index = dock.read(cx).panel_count();
        let handle: Arc<dyn PanelHandle> = Arc::new(entity.clone());
        let subscription = cx.subscribe_in(
            &entity,
            window,
            move |workspace, _, event: &PanelEvent, window, cx| match event {
                PanelEvent::Close => {
                    let dock = workspace.dock(position).clone();
                    if dock.read(cx).is_panel_active(panel_index) {
                        workspace.hide_dock(dock, window, cx);
                    }
                }
                PanelEvent::StateChanged => workspace.schedule_layout_save(window, cx),
            },
        );
        self._subscriptions.push(subscription);
        let panel_focus = cx.on_focus_in(
            &entity.read(cx).focus_handle(cx),
            window,
            |workspace, window, cx| {
                workspace.defer_autosave_focus(window, cx);
            },
        );
        self._subscriptions.push(panel_focus);
        if position == DockPosition::Bottom
            && let Some(maximization) = entity.read(cx).maximization(cx)
        {
            let presentation = cx.observe(&maximization, |_, _, cx| cx.notify());
            self._subscriptions.push(presentation);
            if let Some(pane) = entity.read(cx).pane(cx) {
                let owner = cx.weak_entity();
                let controls = cx.new(|cx| PanelControls::new(owner, &entity, maximization, cx));
                pane.update(cx, |pane, cx| {
                    pane.set_tab_bar_controls(controls.into(), cx)
                });
            }
        }
        dock.update(cx, |dock, cx| dock.add_panel(handle, window, cx));
        cx.notify();
    }

    /// 注入顶栏视图。
    pub fn set_top_bar(&mut self, view: AnyView, cx: &mut Context<Self>) {
        self.top_bar = Some(view);
        cx.notify();
    }

    /// 注入项目切换回调，供空态首页等工作区内部入口复用。
    pub fn set_project_opener(&mut self, opener: ProjectOpener) {
        self.project_opener = Some(opener);
    }

    pub(crate) fn recent_projects(&self) -> &[ProjectEntry] {
        &self.recent_projects
    }

    /// 在当前窗口根 Workspace 上弹出 5 秒错误提示；窗口无 Workspace 时返回 `false`。
    pub fn show_error_toast_in_window(
        message: impl Into<SharedString>,
        window: &Window,
        cx: &mut App,
    ) -> bool {
        let Some(workspace) = window.root::<Self>().flatten() else {
            return false;
        };
        let message = message.into();
        workspace.update(cx, |workspace, cx| {
            workspace.show_toast(
                ToastKind::Error,
                message,
                vec![],
                Some(std::time::Duration::from_secs(5)),
                cx,
            );
        });
        true
    }

    /// 通过注入的项目切换回调打开指定路径集。
    pub(crate) fn open_project_paths(
        workspace: &Entity<Self>,
        paths: Vec<PathBuf>,
        window: &Window,
        cx: &mut App,
    ) {
        if let Some(opener) = workspace.read(cx).project_opener.clone() {
            recent_projects::open_project_with(&opener, paths, window, cx);
        }
    }

    /// 注册 action handler 到 Workspace 根节点（焦点链顶端，快捷键全局可达）。
    ///
    /// 不在主焦点链上的组件（如顶栏选择器）创建时把命令 handler 注册到工作区，由工作区统一派发。
    pub fn register_action<A: Action>(
        &mut self,
        callback: impl Fn(&mut Self, &A, &mut Window, &mut Context<Self>) + 'static,
    ) -> &mut Self {
        let callback = Arc::new(callback);
        self.workspace_actions.push(Box::new(move |div, cx| {
            let callback = callback.clone();
            div.on_action(cx.listener(move |workspace, event, window, cx| {
                (callback)(workspace, event, window, cx)
            }))
        }));
        self
    }

    // ═══ 文件与路径操作 ═══════════════════════════════════════════

    /// 将文件或目录交给系统回收站，完成后关闭对应标签页。
    ///
    /// 只负责「移到回收站」：是否真正回收、回收站已满时如何处置，交由系统（Shell）自行决定。
    /// 删除在后台执行（`Project::trash_path` 返回任务），避免 Shell 模态框在 UI 线程重入 gpui。
    /// 删除成功由项目事件通知工作区关闭标签；本入口负责操作失败的反馈。
    pub fn trash_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        let created = self
            .project
            .update(cx, |project, cx| project.trash_path(&path, cx));
        match created {
            Ok(task) => {
                cx.spawn_in(window, async move |this, cx| match task.await {
                    Ok(_) => {}
                    Err(error) => {
                        let message = format!("删除失败：{error:#}");
                        let _ = this.update(cx, |workspace, cx| {
                            workspace.show_toast(
                                ToastKind::Error,
                                message,
                                vec![],
                                Some(Duration::from_secs(8)),
                                cx,
                            );
                        });
                    }
                })
                .detach();
            }
            Err(error) => {
                self.show_toast(
                    ToastKind::Error,
                    format!("删除失败：{error:#}"),
                    vec![],
                    Some(Duration::from_secs(8)),
                    cx,
                );
            }
        }
    }

    // ═══ 命令分发 ═════════════════════════════════════════════════

    /// 聚焦回编辑区。
    fn center_pane_focus_handle(&self, cx: &App) -> FocusHandle {
        self.pane_focus_handle(&self.active_pane, cx)
    }

    fn pane_focus_handle(&self, pane: &Entity<Pane>, cx: &App) -> FocusHandle {
        let pane = pane.read(cx);
        if let Some(item) = pane.active_item() {
            item.item_focus_handle(cx)
        } else {
            pane.focus_handle()
        }
    }

    fn reveal_center_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.maximized_panel(cx).is_some() {
            self.bottom_dock
                .update(cx, |dock, cx| dock.set_open(false, window, cx));
            cx.notify();
        }
    }

    fn maximized_panel(&self, cx: &App) -> Option<Arc<dyn PanelHandle>> {
        let panel = self.bottom_dock.read(cx).visible_panel()?;
        let maximization = panel.maximization(cx)?;
        maximization.read(cx).is_maximized().then(|| panel.clone())
    }

    pub(crate) fn toggle_panel_maximized(
        &mut self,
        panel_id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dock = self.bottom_dock.clone();
        let index = dock
            .read(cx)
            .panels()
            .iter()
            .position(|panel| panel.panel_id() == panel_id)
            .expect("放大目标必须是已注册的底部面板");
        let maximization = dock.read(cx).panels()[index]
            .maximization(cx)
            .expect("目标面板必须提供放大能力");
        maximization.update(cx, |state, cx| state.toggle(cx));
        self.show_panel(dock, index, window, cx);
    }

    pub(crate) fn focus_center_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_center_pane(window, cx);
        let focus = self.center_pane_focus_handle(cx);
        window.focus(&focus, cx);
    }

    fn find_panel(&self, persistent_name: &str, cx: &App) -> Option<(Entity<Dock>, usize)> {
        [&self.left_dock, &self.bottom_dock, &self.right_dock]
            .into_iter()
            .find_map(|dock| {
                dock.read(cx)
                    .panel_index_for_persistent_name(persistent_name)
                    .map(|panel_index| (dock.clone(), panel_index))
            })
    }

    fn show_panel(
        &mut self,
        dock: Entity<Dock>,
        panel_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        dock.update(cx, |dock, cx| {
            dock.activate_panel(panel_index, window, cx);
            dock.set_open(true, window, cx);
            let focus = dock
                .panel_activation_focus_handle(panel_index, cx)
                .expect("活动面板必须提供激活焦点目标");
            window.focus(&focus, cx);
        });
        window.refresh();
    }

    fn hide_dock(&mut self, dock: Entity<Dock>, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = dock.read(cx).has_focus(window, cx);
        dock.update(cx, |dock, cx| dock.set_open(false, window, cx));
        if had_focus {
            self.focus_center_pane(window, cx);
        }
        window.refresh();
    }

    /// Panel 键盘命令：已聚焦时关闭；可见未聚焦时聚焦；隐藏时显示并聚焦。
    fn handle_panel_keyboard_action(
        &mut self,
        action: &FocusOrHidePanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((dock, panel_index)) = self.find_panel(&action.panel, cx) else {
            return;
        };
        let focus = dock
            .read(cx)
            .panel_focus_handle(panel_index, cx)
            .expect("已注册面板必须提供焦点根");

        if focus.contains_focused(window, cx) {
            self.hide_dock(dock, window, cx);
        } else {
            self.show_panel(dock, panel_index, window, cx);
        }
    }

    /// 处理面板按钮的鼠标意图：只切换指定 Panel 的可见性。
    pub(crate) fn toggle_panel_visibility_from_button(
        &mut self,
        position: DockPosition,
        panel_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dock = match position {
            DockPosition::Left => self.left_dock.clone(),
            DockPosition::Bottom => self.bottom_dock.clone(),
            DockPosition::Right => self.right_dock.clone(),
        };
        if dock.read(cx).is_panel_active(panel_index) {
            self.hide_dock(dock, window, cx);
        } else {
            self.show_panel(dock, panel_index, window, cx);
        }
    }

    /// 打开指定面板并聚焦其激活目标。
    pub fn open_panel(
        &mut self,
        persistent_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((dock, panel_index)) = self.find_panel(persistent_name, cx) else {
            return false;
        };
        self.show_panel(dock, panel_index, window, cx);
        true
    }

    fn toggle_dock(&mut self, position: DockPosition, window: &mut Window, cx: &mut Context<Self>) {
        let dock = match position {
            DockPosition::Left => self.left_dock.clone(),
            DockPosition::Bottom => self.bottom_dock.clone(),
            DockPosition::Right => self.right_dock.clone(),
        };
        if dock.read(cx).is_open() {
            self.hide_dock(dock, window, cx);
        } else if let Some(panel_index) = dock.read(cx).active_panel_index() {
            self.show_panel(dock, panel_index, window, cx);
        }
    }

    fn handle_copy_path(&mut self, _: &CopyPath, _: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_pane.read(cx).active_path(cx) else {
            return;
        };
        if let Some(resolved) = crate::ResolvedFilePath::from_project(&path, self.project.read(cx))
        {
            crate::copy_path_to_clipboard(&resolved.absolute, cx);
        }
    }

    fn handle_copy_relative_path(
        &mut self,
        _: &CopyRelativePath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.active_pane.read(cx).active_path(cx) else {
            return;
        };
        if let Some(relative) = crate::ResolvedFilePath::from_project(&path, self.project.read(cx))
            .and_then(|resolved| resolved.relative)
        {
            crate::copy_path_to_clipboard(&relative, cx);
        }
    }
}

fn serialize_member(member: &PaneGroupNode, cx: &App) -> SerializedPaneGroup {
    match member {
        PaneGroupNode::Pane(pane) => SerializedPaneGroup::Pane(pane.read(cx).serialized(cx)),
        PaneGroupNode::Axis(PaneAxis {
            axis,
            members,
            flexes,
            ..
        }) => SerializedPaneGroup::Axis {
            axis: (*axis).into(),
            members: members
                .iter()
                .map(|child| serialize_member(child, cx))
                .collect(),
            flexes: flexes.lock().expect("PaneAxis flexes 锁中毒").clone(),
        },
    }
}

// ═══ 渲染 ═════════════════════════════════════════════════════════

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top_bar = self.top_bar.as_ref();
        let typography = self.typography;
        let body = self.render_body(window, cx);

        let mut root = div()
            .id("app-view")
            // UI 字号经当前工作区的 window rem 基准设置；
            // 字体在此设置，行高为当前工作区的 UI 墨迹高度：
            // 行盒 ⊇ 墨迹恒成立，overflow_hidden 容器不裁剪墨迹；
            // padding 自墨迹盒边缘起算，同值全局视觉一致；
            // 全树（含挂载在根下的 toast）继承，子元素不再重复设置（需要其他行高时显式覆盖）。
            .font(typography::ui_font())
            .line_height(typography.ui_line())
            .track_focus(&self.focus)
            .key_context("Workspace")
            .size_full()
            .relative();
        for action in &self.workspace_actions {
            root = action(root, cx);
        }
        root.child(render_frame(
            top_bar,
            &self.status_bar,
            body,
            &self.toast_layer,
            cx,
        ))
        .when_some(self.pending_confirm.as_ref(), |element, confirm| {
            let workspace = cx.weak_entity();
            let mut overlay = ConfirmOverlay::new(
                ("workspace-confirm", confirm.sequence),
                confirm.message.clone(),
            )
            .confirm_label(confirm.buttons.confirm.clone())
            .cancel_label(confirm.buttons.cancel.clone())
            .focus_handle(confirm.focus.clone())
            .on_answer(Rc::new(move |answer, window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.resolve_confirm(answer, window, cx);
                });
            }));
            overlay = match confirm.buttons.skip.clone() {
                Some(skip_label) => overlay.skip_label(skip_label),
                None => overlay.without_skip(),
            };
            if let Some(detail) = confirm.detail.clone() {
                overlay = overlay.detail(detail);
            }
            element.child(overlay)
        })
        .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
            this.close_window(window, cx);
        }))
        .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
        .on_action(|_: &ToggleMaximizeWindow, window, _| window.zoom_window())
        .on_action(cx.listener(Self::handle_save))
        .on_action(cx.listener(Self::handle_copy_path))
        .on_action(cx.listener(Self::handle_copy_relative_path))
        .on_action(cx.listener(|this, _: &ToggleLeftDock, window, cx| {
            this.toggle_dock(DockPosition::Left, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ToggleBottomDock, window, cx| {
            this.toggle_dock(DockPosition::Bottom, window, cx)
        }))
        .on_action(cx.listener(Self::handle_panel_keyboard_action))
        .on_action(cx.listener(|this, _: &Cancel, window, cx| {
            if this
                .dock(DockPosition::Left)
                .read(cx)
                .focus_handle(cx)
                .contains_focused(window, cx)
            {
                this.focus_center_pane(window, cx);
            } else {
                cx.propagate();
            }
        }))
        .on_drag_move(cx.listener(
            |workspace, event: &DragMoveEvent<DraggedDock>, window, cx| {
                workspace.resize_dock_to(
                    event.drag(cx).0,
                    event.event.position,
                    event.bounds,
                    window,
                    cx,
                );
                window.refresh();
            },
        ))
    }
}

/// 工作台顶层框架组装。
fn render_frame(
    top_bar: Option<&AnyView>,
    status_bar: &Entity<StatusBar>,
    body: Div,
    toast_layer: &Entity<ToastLayer>,
    cx: &App,
) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .overflow_hidden()
        .bg(color::current(cx).surface_background)
        .text_color(color::current(cx).text)
        .child(
            top_bar
                .map(|view| view.clone().into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
        )
        // Toast 只覆盖主工作区，以主工作区底边为基准，始终位于状态栏上方。
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(body)
                .child(toast_layer.clone()),
        )
        .child(status_bar.clone())
}

#[cfg(test)]
#[path = "workspace_state/tests/support.rs"]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "workspace_state/tests/mod.rs"]
mod tests;
