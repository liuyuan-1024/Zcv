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
    Action, AnyView, App, AsyncApp, Context, Div, DragMoveEvent, Entity, EntityId, FocusHandle,
    Focusable, Render, SharedString, Stateful, Subscription, Task, WeakEntity, Window, div,
    prelude::*,
};
use zcv_actions::{
    DecreaseContentZoom, DecreaseUiZoom, FocusOrHidePanel, IncreaseContentZoom, IncreaseUiZoom,
    MinimizeWindow, QuitWindow, ResetContentZoom, ResetUiZoom, Save, ToggleBottomDock,
    ToggleLeftDock, ToggleMaximizeWindow,
};
use zcv_path::AbsolutePathBuf;
use zcv_project::{
    FileSaveConflictPolicy, FileWatcherError, FileWatcherOperation, Project, ProjectEvent,
};
use zcv_settings::{AutosaveSetting, SettingsStore};
use zcv_theme::{color, typography, typography::Typography};
use zcv_ui::{ToastAction, ToastId, ToastKind, ToastLayer};

use crate::{
    ItemHandle, OpenPathCallback, WindowZoom, ZoomChange, ZoomTarget,
    dock::{Dock, DockEvent, DockPosition, DockStructure, DraggedDock, render_body},
    item_provider::{open_file_item, serialized_item_provider_for_kind},
    layout_state::{self, PanelState, SerializedPane, SerializedPaneItem, WorkspaceLayout},
    pane::{Pane, PaneEvent},
    panel::{Panel, PanelEvent, PanelHandle},
    status_bar::StatusBar,
    window_bounds,
};

#[path = "lifecycle.rs"]
pub(super) mod lifecycle;

const LAYOUT_SAVE_THROTTLE: Duration = Duration::from_millis(200);
const WINDOW_BOUNDS_SAVE_THROTTLE: Duration = Duration::from_millis(100);

type WorkspaceAction = Box<dyn Fn(Stateful<Div>, &mut Context<Workspace>) -> Stateful<Div>>;

enum OpenRequest {
    Paths {
        paths: Vec<PathBuf>,
        focus: bool,
        navigation: Option<ItemNavigation>,
    },
    Item(Box<dyn ItemHandle>),
}

enum ItemNavigation {
    ByteRange(Range<usize>),
    LineColumn { line: usize, column: usize },
}

pub struct Workspace {
    restoration: Shared<Task<()>>,
    restoring: bool,
    pending_opens: Vec<OpenRequest>,
    preparing_to_close: bool,
    close_task: Option<Task<()>>,
    focus: FocusHandle,
    pane: Entity<Pane>,
    status_bar: Entity<StatusBar>,
    toast_layer: Entity<ToastLayer>,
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
    /// 宿主装配的订阅（git/settings/面板等）。
    _subscriptions: Vec<Subscription>,
    /// 经 register_action 注册的 action handler（render 时挂到根节点，焦点链全局可达）。
    /// 组件创建时注册自己的命令 handler。
    workspace_actions: Vec<WorkspaceAction>,
    layout_path: PathBuf,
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
    /// 项目由调用方装配，工作区只负责承载其布局与界面状态。
    pub fn new_with_project(
        project: Entity<Project>,
        window_zoom: WindowZoom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let roots: Vec<PathBuf> = project.read(cx).roots().map(Path::to_path_buf).collect();
        let layout_path = layout_state::path_for_workspace(&roots);
        Self::build(
            project,
            layout_path,
            window_bounds::window_bounds_path(),
            window_zoom,
            window,
            cx,
        )
    }

    fn build(
        project: Entity<Project>,
        layout_path: PathBuf,
        window_bounds_path: PathBuf,
        window_zoom: WindowZoom,
        window: &mut Window,
        cx: &mut Context<Self>,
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
        let workspace = cx.weak_entity();
        let open_path: OpenPathCallback = Rc::new(move |path, window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.open_path(path, true, window, cx)
                })
                .ok();
        });
        pane.update(cx, |pane, _| pane.set_open_path(open_path));
        let restored_layout = layout_state::load(&layout_path).unwrap_or_default();
        let restored_pane = restored_layout.pane;
        let restored_panels = restored_layout.panels;
        // 标签变化时节流保存布局（订阅带 window：调度保存需要 window）。
        let pane_for_layout = pane.clone();
        let layout_subscription =
            cx.subscribe_in(&pane_for_layout, window, |this, _, event, window, cx| {
                if let PaneEvent::ItemError { message } = event {
                    this.show_toast(
                        ToastKind::Error,
                        message.clone(),
                        vec![],
                        Some(Duration::from_secs(5)),
                        cx,
                    );
                }
                match *event {
                    PaneEvent::AddItem { item_id } => {
                        this.observe_autosave_item(item_id, window, cx)
                    }
                    PaneEvent::RemovedItem { item_id } => this.remove_autosave_item(item_id),
                    _ => {}
                }
                if let PaneEvent::RemovedItem { item_id } = event
                    && let Some(id) = this.conflict_toasts.remove(item_id)
                {
                    this.dismiss_toast(id, cx);
                }
                if matches!(
                    event,
                    PaneEvent::AddItem { .. }
                        | PaneEvent::ActivateItem { .. }
                        | PaneEvent::RemovedItem { .. }
                ) {
                    this.schedule_layout_save(window, cx);
                }
            });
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
        left_dock.update(cx, |d, _| d.set_sibling(right_dock.downgrade()));
        right_dock.update(cx, |d, _| d.set_sibling(left_dock.downgrade()));

        // dock 开合变化时节流保存布局（覆盖所有打开/折叠路径）。
        let dock_layout_subscriptions: Vec<Subscription> = [&left_dock, &right_dock, &bottom_dock]
            .iter()
            .map(|dock| {
                cx.subscribe_in(dock, window, |this, _, _: &DockEvent, window, cx| {
                    this.schedule_layout_save(window, cx);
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
        cx.subscribe_in(&project, window, |this, _, event, window, cx| {
            this.report_project_error(event, cx);
            if let ProjectEvent::PathsDeleted { paths } = event {
                for path in paths {
                    this.pane
                        .update(cx, |pane, cx| pane.remove_path(path, window, cx));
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
        let autosave_focus = [
            pane.read(cx).focus_handle(),
            left_dock.read(cx).focus_handle(cx),
            right_dock.read(cx).focus_handle(cx),
            bottom_dock.read(cx).focus_handle(cx),
        ]
        .map(|focus| {
            cx.on_focus_in(&focus, window, |this, window, cx| {
                this.defer_autosave_focus(window, cx);
            })
        });
        let status_bar = cx.new(|cx| StatusBar::new(pane.clone(), cx));
        let toast_layer = cx.new(|_| ToastLayer::default());

        let restoration = cx
            .spawn_in(window, async move |workspace, cx| {
                let Ok(task) = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.restore_panels(&restored_panels, window, cx);
                    workspace.restore_pane(&restored_pane, window, cx)
                }) else {
                    return;
                };
                task.await;
                let _ = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.restoring = false;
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
            .shared();

        let mut workspace = Self {
            restoration,
            restoring: true,
            pending_opens: Vec::new(),
            preparing_to_close: false,
            close_task: None,
            focus,
            pane,
            status_bar,
            toast_layer,
            conflict_toasts: HashMap::new(),
            project,
            autosave_focus_subscriptions: HashMap::new(),
            pending_focus_saves: HashSet::new(),
            autosave_error_toasts: HashMap::new(),
            left_dock,
            right_dock,
            bottom_dock,
            top_bar: None,
            _subscriptions: iter::once(layout_subscription)
                .chain(dock_layout_subscriptions)
                .chain(iter::once(focus_lost_subscription))
                .chain(iter::once(window_bounds_subscription))
                .chain([
                    autosave_activation,
                    autosave_failures,
                    autosave_settings,
                    typography_settings,
                ])
                .chain(autosave_focus)
                .collect(),
            workspace_actions: Vec::new(),
            layout_path,
            window_bounds_path,
            _layout_save_task: None,
            _window_bounds_save_task: None,
            window_zoom,
            typography,
            zoom_toast: None,
        };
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

    /// 关闭指定提示，不影响同一工作区中的其他提示。
    pub(crate) fn dismiss_toast(&self, id: ToastId, cx: &mut App) {
        self.toast_layer.update(cx, |toast, cx| toast.hide(id, cx));
    }

    // ═══ 访问器与宿主注入 ═════════════════════════════════════════

    pub fn pane(&self) -> &Entity<Pane> {
        &self.pane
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

    /// 节流调度一次布局保存（宿主装配层响应面板事件时调用）。
    fn schedule_layout_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.restoring || self._layout_save_task.is_some() {
            return;
        }
        self._layout_save_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(LAYOUT_SAVE_THROTTLE).await;
            this.update_in(cx, |this, _window, cx| {
                this._layout_save_task.take();
                let layout = this.capture_layout(cx);
                if let Err(error) = layout_state::save(&this.layout_path, &layout) {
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

    /// 同步提交当前布局；关闭准备流程统一处理提交失败。
    fn flush_layout(&mut self, cx: &App) -> anyhow::Result<()> {
        self._layout_save_task.take();
        layout_state::save(&self.layout_path, &self.capture_layout(cx))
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
            pane: self.pane.read(cx).serialized(cx),
            panels,
        }
    }

    /// 注册面板：类型擦除后加入对应 Dock，并接线面板生命周期事件。
    ///
    /// `Close` 折叠所属 Dock；`StateChanged` 触发工作区布局保存。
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
        dock.update(cx, |dock, cx| dock.add_panel(handle, window, cx));
        cx.notify();
    }

    /// 注入顶栏视图。
    pub fn set_top_bar(&mut self, view: AnyView, cx: &mut Context<Self>) {
        self.top_bar = Some(view);
        cx.notify();
    }

    /// 注入配置参考与用户配置的路径提供者。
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

    // ═══ 文件打开 ═════════════════════════════════════════════════

    /// 恢复固定标签：保留源码/预览类型、保存顺序与激活位置；临时标签从不进入布局。
    fn restore_pane(
        &mut self,
        state: &SerializedPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        let project = self.project.clone();
        let pane = self.pane.clone();
        let items = state.items.clone();
        let mut file_tasks = Vec::new();
        let mut custom_tasks = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let Some(serialized_path) = item.path().map(Path::to_path_buf) else {
                let SerializedPaneItem::Custom { kind, state } = item else {
                    continue;
                };
                let Some(provider) = serialized_item_provider_for_kind(kind, cx) else {
                    continue;
                };
                custom_tasks.push((
                    index,
                    provider.restore(state.clone(), project.clone(), window, cx),
                ));
                continue;
            };
            if file_tasks.iter().any(
                |(path, _): &(PathBuf, Task<anyhow::Result<Box<dyn ItemHandle>>>)| {
                    path == &serialized_path
                },
            ) {
                continue;
            }
            let path = AbsolutePathBuf::canonicalize(&serialized_path)
                .ok()
                .map(AbsolutePathBuf::into_path_buf);
            let Some(path) = path else {
                continue;
            };
            file_tasks.push((serialized_path, open_file_item(path, project.clone(), cx)));
        }
        let active_index = state.active_item;
        cx.spawn_in(window, async move |_workspace, cx| {
            let mut file_items = Vec::new();
            for (path, task) in file_tasks {
                if let Ok(item) = task.await {
                    file_items.push((path, item));
                }
            }

            let mut restored_items = iter::repeat_with(|| None)
                .take(items.len())
                .collect::<Vec<Option<Box<dyn ItemHandle>>>>();
            for (index, task) in custom_tasks {
                if let Ok(item) = task.await {
                    restored_items[index] = Some(item);
                }
            }

            let mut restored = vec![None; items.len()];
            for (index, serialized_item) in items.iter().enumerate() {
                let item = match serialized_item {
                    SerializedPaneItem::File(_) | SerializedPaneItem::Preview(_) => file_items
                        .iter()
                        .find(|(path, _)| {
                            serialized_item
                                .path()
                                .is_some_and(|item_path| path == item_path)
                        })
                        .map(|(_, item)| item.boxed_clone()),
                    SerializedPaneItem::Custom { .. } => restored_items[index]
                        .as_ref()
                        .map(|item| item.boxed_clone()),
                };
                let Some(item) = item else {
                    continue;
                };
                restored[index] = _workspace
                    .update_in(cx, |_workspace, window, cx| {
                        pane.update(cx, |pane, cx| match serialized_item {
                            SerializedPaneItem::File(_) | SerializedPaneItem::Custom { .. } => {
                                pane.open_item(item, false, window, cx);
                                pane.active_item().map(ItemHandle::item_id)
                            }
                            SerializedPaneItem::Preview(_) => pane
                                .open_persistent_preview(item, window, cx)
                                .and_then(|_| pane.active_item().map(ItemHandle::item_id)),
                        })
                    })
                    .ok()
                    .flatten();
            }

            if let Some(item_id) = active_index
                .and_then(|index| restored.get(index))
                .and_then(|item_id| *item_id)
            {
                _workspace
                    .update_in(cx, |_workspace, window, cx| {
                        pane.update(cx, |pane, cx| {
                            pane.activate_tab(item_id, window, cx);
                        });
                    })
                    .ok();
            }
        })
    }

    /// 按持久化标识向各面板分发自持状态（找不到对应面板时跳过）。
    fn restore_panels(
        &mut self,
        states: &[PanelState],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let all_panels: Vec<Arc<dyn PanelHandle>> =
            [&self.left_dock, &self.right_dock, &self.bottom_dock]
                .iter()
                .flat_map(|dock| dock.read(cx).panels().iter().cloned())
                .collect();
        for state in states {
            if let Some(panel) = all_panels
                .iter()
                .find(|p| p.persistent_name() == state.name)
            {
                panel.restore_state(state.data.clone(), window, cx);
            }
        }
    }

    /// 从文件树打开文件：单击立即创建临时标签，双击由调用方以固定标签再次打开。
    pub fn open_path(
        &mut self,
        path: PathBuf,
        focus_opened_item: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_paths_now(vec![path], focus_opened_item, None, window, cx);
    }

    /// 按传入顺序打开多个本地文件。
    pub fn open_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_paths_now(paths, true, None, window, cx);
    }

    /// 打开文件并把文本 Item 定位到指定 UTF-8 字节范围。
    pub fn open_path_at(
        &mut self,
        path: PathBuf,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_paths_now(
            vec![path],
            true,
            Some(ItemNavigation::ByteRange(range)),
            window,
            cx,
        );
    }

    /// 打开文件并定位到 0-indexed 逻辑行列（列按 Unicode scalar value 计数）。
    pub fn open_path_at_line_column(
        &mut self,
        path: PathBuf,
        line: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_paths_now(
            vec![path],
            true,
            Some(ItemNavigation::LineColumn { line, column }),
            window,
            cx,
        );
    }

    /// 打开一个已经构造完成的工作区 Item。
    pub fn open_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_open_request(OpenRequest::Item(item), window, cx);
    }

    fn submit_open_request(
        &mut self,
        request: OpenRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.restoring {
            self.pending_opens.push(request);
        } else {
            self.execute_open_request(request, window, cx);
        }
    }

    fn execute_open_request(
        &mut self,
        request: OpenRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match request {
            OpenRequest::Paths {
                paths,
                focus,
                navigation,
            } => self.execute_open_paths(paths, focus, navigation, window, cx),
            OpenRequest::Item(item) => {
                let focus = self
                    .pane
                    .update(cx, |pane, cx| pane.open_item(item, false, window, cx));
                window.focus(&focus, cx);
            }
        }
    }

    /// 已完成点击判定后的实际文件打开流程：经 ItemProvider 注册表创建 Item。
    /// 单文件与顺序打开的多个文件共用同一条 Provider、Pane 和错误处理管线。
    fn open_paths_now(
        &mut self,
        paths: Vec<PathBuf>,
        focus: bool,
        navigation: Option<ItemNavigation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_open_request(
            OpenRequest::Paths {
                paths,
                focus,
                navigation,
            },
            window,
            cx,
        );
    }

    fn execute_open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        focus_opened_item: bool,
        navigation: Option<ItemNavigation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let multiple = paths.len() > 1;
        let mut tasks = Vec::new();
        for path in paths {
            let path = match AbsolutePathBuf::canonicalize(&path) {
                Ok(p) => p.into_path_buf(),
                Err(error) => {
                    self.show_toast(
                        ToastKind::Error,
                        format!("打开文件失败：{}：{error:#}", path.display()),
                        vec![],
                        Some(Duration::from_secs(5)),
                        cx,
                    );
                    continue;
                }
            };
            let task = open_file_item(path.clone(), self.project.clone(), cx);
            tasks.push((path, task));
        }
        let pane = self.pane.clone();
        cx.spawn_in(window, async move |workspace, cx| {
            let mut navigation = navigation;
            for (path, task) in tasks {
                let item = match task.await {
                    Ok(item) => item,
                    Err(error) => {
                        workspace
                            .update_in(cx, |workspace, _window, cx| {
                                workspace.show_toast(
                                    ToastKind::Error,
                                    format!("打开文件失败：{}：{error:#}", path.display()),
                                    vec![],
                                    Some(Duration::from_secs(5)),
                                    cx,
                                );
                            })
                            .ok();
                        continue;
                    }
                };
                workspace
                    .update_in(cx, |_workspace, window, cx| {
                        let navigation = navigation.take();
                        let focus = pane.update(cx, |pane, cx| {
                            let focus =
                                pane.open_item(item, !focus_opened_item && !multiple, window, cx);
                            // `open_item` 可能复用已经打开的同路径标签。
                            // 导航必须作用于 Pane 最终激活的 Item，而不是可能被丢弃的新建候选 Item。
                            if let Some(navigation) = navigation
                                && let Some(active_item) = pane.active_item()
                            {
                                match navigation {
                                    ItemNavigation::ByteRange(range) => {
                                        active_item.navigate_to_byte_range(range, cx);
                                    }
                                    ItemNavigation::LineColumn { line, column } => {
                                        active_item.navigate_to_line_column(line, column, cx);
                                    }
                                }
                            }
                            focus
                        });
                        if focus_opened_item {
                            window.focus(&focus, cx);
                        }
                        window.refresh();
                    })
                    .ok();
            }
        })
        .detach();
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
                    Ok(()) => {}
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
        let pane = self.pane.read(cx);
        if let Some(item) = pane.active_item() {
            item.item_focus_handle(cx)
        } else {
            pane.focus_handle()
        }
    }

    pub(crate) fn focus_center_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    fn handle_quit(&mut self, _: &QuitWindow, window: &mut Window, cx: &mut Context<Self>) {
        self.request_quit(window, cx);
    }

    pub(crate) fn toggle_maximize(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        window.zoom_window();
    }

    fn handle_toggle_maximize(
        &mut self,
        _: &ToggleMaximizeWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_maximize(window, cx);
    }

    fn observe_autosave_item(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self
            .pane
            .read(cx)
            .tabs()
            .iter()
            .find(|item| item.item_id() == id)
        else {
            return;
        };
        let focus = item.item_focus_handle(cx);
        let entered = cx.on_focus_in(&focus, window, |workspace, window, cx| {
            workspace.defer_autosave_focus(window, cx);
        });
        let left = cx.on_focus_out(&focus, window, move |workspace, _, window, cx| {
            if SettingsStore::autosave(cx) == AutosaveSetting::OnFocusChange {
                workspace.pending_focus_saves.insert(id);
                workspace.defer_autosave_focus(window, cx);
            }
        });
        self.autosave_focus_subscriptions
            .insert(id, [entered, left]);
    }

    fn remove_autosave_item(&mut self, id: EntityId) {
        self.autosave_focus_subscriptions.remove(&id);
        self.pending_focus_saves.remove(&id);
    }

    fn defer_autosave_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let workspace = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    workspace.flush_autosave_focus(window, cx)
                })
                .ok();
        });
    }

    fn flush_autosave_focus(&mut self, window: &Window, cx: &mut Context<Self>) {
        if SettingsStore::autosave(cx) != AutosaveSetting::OnFocusChange {
            self.pending_focus_saves.clear();
            return;
        }
        if self.pending_focus_saves.is_empty() {
            return;
        }
        let pane = self.pane.read(cx);
        let focused_item = window
            .is_window_active()
            .then(|| self.focused_pane_item(window, cx))
            .flatten();
        let in_dock = [&self.left_dock, &self.right_dock, &self.bottom_dock]
            .iter()
            .any(|dock| dock.read(cx).focus_handle(cx).contains_focused(window, cx));
        if window.is_window_active()
            && focused_item.is_none()
            && !pane.focus_handle().is_focused(window)
            && !in_dock
        {
            return;
        }
        let mut visited: HashSet<_> = focused_item
            .into_iter()
            .flat_map(|item| item.file_buffers(cx))
            .map(|(source, _)| source.entity_id())
            .collect();
        let blurred_items = mem::take(&mut self.pending_focus_saves);
        let buffers = pane
            .tabs()
            .iter()
            .filter(|item| blurred_items.contains(&item.item_id()))
            .flat_map(|item| item.file_buffers(cx))
            .filter(|(buffer, _)| visited.insert(buffer.entity_id()))
            .collect();
        self.project
            .update(cx, |project, cx| project.autosave_file_buffers(buffers, cx));
    }

    fn focused_pane_item<'a>(&self, window: &Window, cx: &'a App) -> Option<&'a dyn ItemHandle> {
        self.pane
            .read(cx)
            .tabs()
            .iter()
            .find(|item| item.item_focus_handle(cx).contains_focused(window, cx))
            .map(Box::as_ref)
    }

    fn autosave_window_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() {
            return;
        }
        match SettingsStore::autosave(cx) {
            AutosaveSetting::OnWindowChange => {
                self.project
                    .update(cx, |project, cx| project.autosave_open_buffers(cx));
            }
            AutosaveSetting::OnFocusChange => {
                if let Some(id) = self.focused_pane_item(window, cx).map(ItemHandle::item_id) {
                    self.pending_focus_saves.insert(id);
                }
                self.flush_autosave_focus(window, cx);
            }
            _ => {}
        }
    }

    fn report_autosave_failure(&mut self, event: &ProjectEvent, cx: &mut Context<Self>) {
        let ProjectEvent::AutosaveFailed {
            buffer_id,
            path,
            conflict,
            error,
        } = event
        else {
            return;
        };
        if *conflict {
            let item = self
                .pane
                .read(cx)
                .tabs()
                .iter()
                .find(|item| item.can_save(cx) && item.conflicted_file_paths(cx).contains(path))
                .map(|item| item.boxed_clone());
            if let Some(item) = item {
                self.show_save_conflict(item.as_ref(), cx);
                return;
            }
        }
        self.autosave_error_toasts
            .retain(|_, id| self.toast_layer.read(cx).contains(*id));
        if !self.autosave_error_toasts.contains_key(buffer_id) {
            let id = self.show_toast(
                ToastKind::Error,
                format!("自动保存失败：{}：{error}", path.display()),
                vec![],
                Some(Duration::from_secs(8)),
                cx,
            );
            self.autosave_error_toasts.insert(*buffer_id, id);
        }
    }

    fn handle_save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        let pane = self.pane.clone();
        let Some(item) = pane.read(cx).active_item().map(ItemHandle::boxed_clone) else {
            return;
        };
        if !item.can_save(cx) {
            return;
        }
        if !self.show_save_conflict(item.as_ref(), cx) {
            self.save_item(item, FileSaveConflictPolicy::Reject, window, cx);
        }
    }

    fn show_save_conflict(&mut self, item: &dyn ItemHandle, cx: &mut Context<Self>) -> bool {
        let conflicted_paths = item.conflicted_file_paths(cx);
        if !conflicted_paths.is_empty() {
            if let Some(id) = self.conflict_toasts.get(&item.item_id()).copied()
                && self.toast_layer.read(cx).contains(id)
            {
                return true;
            }
            let message = if conflicted_paths.len() == 1 {
                format!(
                    "文件已在磁盘上改动：{}。覆盖将保存编辑器内容；还原将放弃未保存编辑。",
                    conflicted_paths[0].display()
                )
            } else {
                format!(
                    "有 {} 个文件已在磁盘上改动。覆盖将保存编辑器内容；还原将放弃这些文件的未保存编辑。",
                    conflicted_paths.len()
                )
            };
            let workspace = cx.entity().downgrade();
            let overwrite_item = item.boxed_clone();
            let overwrite = ToastAction::new("覆盖", move |window, cx| {
                if let Some(workspace) = workspace.upgrade() {
                    workspace.update(cx, |workspace, cx| {
                        workspace.save_item(
                            overwrite_item.boxed_clone(),
                            FileSaveConflictPolicy::Overwrite,
                            window,
                            cx,
                        );
                    });
                }
            });
            let workspace = cx.entity().downgrade();
            let restore_item = item.boxed_clone();
            let restore = ToastAction::new("还原", move |window, cx| {
                if let Some(workspace) = workspace.upgrade() {
                    workspace.update(cx, |workspace, cx| {
                        workspace.restore_item(restore_item.boxed_clone(), window, cx);
                    });
                }
            });
            let id = self.show_toast(
                ToastKind::Warning,
                message,
                vec![overwrite, restore],
                None,
                cx,
            );
            self.conflict_toasts.insert(item.item_id(), id);
            return true;
        }
        false
    }

    fn save_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        conflict_policy: FileSaveConflictPolicy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .pane
            .read(cx)
            .tabs()
            .iter()
            .any(|tab| tab.item_id() == item.item_id())
        {
            return;
        }
        let task = item.save(self.project.clone(), conflict_policy, window, cx);
        self.report_file_task(task, "保存文件失败", cx);
    }

    fn restore_item(
        &mut self,
        item: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self
            .pane
            .read(cx)
            .tabs()
            .iter()
            .any(|tab| tab.item_id() == item.item_id())
        {
            return;
        }
        let task = item.reload_conflicted_files(self.project.clone(), window, cx);
        self.report_file_task(task, "还原文件失败", cx);
    }

    fn report_file_task(
        &mut self,
        task: Task<anyhow::Result<()>>,
        title: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(move |this: WeakEntity<Self>, asynccx: &mut AsyncApp| {
            let mut cx = asynccx.clone();
            async move {
                if let Err(error) = task.await
                    && let Some(this) = this.upgrade()
                {
                    this.update(&mut cx, |workspace, cx| {
                        workspace.show_toast(
                            ToastKind::Error,
                            format!("{title}：{error:#}"),
                            vec![],
                            Some(Duration::from_secs(5)),
                            cx,
                        );
                    });
                }
            }
        })
        .detach();
    }
}

// ═══ 渲染 ═════════════════════════════════════════════════════════

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = self.pane.clone();

        let left_dock = self.left_dock.clone();
        let right_dock = self.right_dock.clone();
        let bottom_dock = self.bottom_dock.clone();

        let left_dock_entity = self.left_dock.clone();
        let right_dock_entity = self.right_dock.clone();
        let bottom_dock_entity = self.bottom_dock.clone();

        let top_bar = self.top_bar.as_ref();
        let typography = self.typography;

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
            render_body(&pane, left_dock, right_dock, bottom_dock),
            &self.toast_layer,
            cx,
        ))
        .on_action(cx.listener(Self::handle_quit))
        .on_action(|_: &MinimizeWindow, window, _| window.minimize_window())
        .on_action(cx.listener(Self::handle_toggle_maximize))
        .on_action(cx.listener(Self::handle_save))
        .on_action(cx.listener(|this, _: &ToggleLeftDock, window, cx| {
            this.toggle_dock(DockPosition::Left, window, cx)
        }))
        .on_action(cx.listener(|this, _: &ToggleBottomDock, window, cx| {
            this.toggle_dock(DockPosition::Bottom, window, cx)
        }))
        .on_action(cx.listener(Self::handle_panel_keyboard_action))
        .on_drag_move(move |event: &DragMoveEvent<DraggedDock>, window, cx| {
            let area = event.drag(cx).0;
            let dock = match area {
                DockPosition::Left => &left_dock_entity,
                DockPosition::Right => &right_dock_entity,
                DockPosition::Bottom => &bottom_dock_entity,
            };
            dock.update(cx, |dock, cx| {
                dock.resize_to(event.event.position, event.bounds, window, cx);
            });
            window.refresh();
        })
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
#[path = "test/workspace_state_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "test/file_items_tests.rs"]
mod file_items_tests;
