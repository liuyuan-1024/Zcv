//! ProjectTreePanel —— 项目文件树 Entity 组件。
//!
//! 持有 `Rc<RefCell<TreeState>>` 管理展开/选中状态和缓存行模型。
//! 目录条目快照由 `Project` 的 Worktree 持有，面板只从快照派生可见行、渲染与键盘导航。
//! 多选（shift/cmd 点击、shift 方向键）、复制/剪切/粘贴与拖拽移动共用同一套净化与冲突确认管线。
//! 模块划分：本文件承载实体与行模型管理；
//! 渲染见 render.rs，键盘动作见 actions.rs，名称编辑见 editing.rs，剪贴板与传输执行见 execute.rs，拖拽/传输纯逻辑见 drag.rs / transfer.rs。

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gpui::{
    App, Bounds, Context, DragMoveEvent, Entity, EventEmitter, ExternalPaths, FileDropEvent,
    FocusHandle, KeyContext, MouseButton, MouseExitEvent, Pixels, Point, ScrollStrategy, Task,
    WeakEntity, Window, div, point, prelude::*, px, relative,
};
use zcv_actions::TreeActivate;
use zcv_editor::Editor;
use zcv_git::FileStatus;
use zcv_path::{AbsolutePathBuf, normalize_for_comparison};
use zcv_project::{
    GitStoreEvent, Project, ProjectEvent, WorktreeEntry, longest_matching_prefix, translate_path,
};
use zcv_theme::{color, fixed, scale};
use zcv_ui::{
    AUTOSCROLL_INTERVAL, ConfirmOverlay, ContextMenuHost, Text, ToastKind, TreeState,
    UniformListScroll, content_inset,
};
use zcv_workspace::{DockPosition, OpenOptions, Panel, PanelEvent, Workspace};

mod actions;
mod context_menu;
mod drag;
mod editing;
mod execute;
mod item;
mod render;
mod transfer;
mod undo;

use drag::{DragSession, TreeDrag};
use editing::EditState;
use item::ProjectTreeRow;
use render::{ProjectTreeRenderContext, render_blank_area, render_empty_state, render_list};
use transfer::{ConflictSession, TreeClipboard};
use undo::UndoManager;

// ── Entity ──────────────────────────────────────────────────────────

/// 边缘滚动按面板高度的 15% / 5% 分区，避免窄边缘区在高面板上难以触发。
fn drag_scroll_step(position: Point<Pixels>, bounds: Bounds<Pixels>) -> Pixels {
    if bounds.size.height <= Pixels::ZERO || !bounds.contains(&position) {
        return Pixels::ZERO;
    }
    let fraction = (position.y - bounds.origin.y) / bounds.size.height;
    if fraction <= 0.05 {
        px(8.)
    } else if fraction <= 0.15 {
        px(5.)
    } else if fraction >= 0.95 {
        px(-8.)
    } else if fraction >= 0.85 {
        px(-5.)
    } else {
        Pixels::ZERO
    }
}

fn can_scroll(y: Pixels, max: Pixels, step: Pixels) -> bool {
    // 列表布局会把偏移量限制在实际内容高度，可能与滚动句柄的上限相差不足一像素。
    (step < Pixels::ZERO && y + max >= px(1.)) || (step > Pixels::ZERO && y < Pixels::ZERO)
}

enum RevealTarget {
    Path(AbsolutePathBuf),
    NewEntry,
}

struct ProjectTreePanel {
    pub focus: FocusHandle,
    /// 当前项目根目录路径；无 worktree 的空工作区为 None（面板显示空态）。
    roots: Vec<AbsolutePathBuf>,
    /// 行模型与 git 状态查询（worktree 快照层由 Project 持有）。
    project: Entity<Project>,
    state: Rc<RefCell<TreeState<AbsolutePathBuf, ProjectTreeRow>>>,
    /// 当前活动文件（编辑器焦点所在文件），与选中行相互独立。
    active_path: Option<AbsolutePathBuf>,
    scroll: UniformListScroll,
    entry_name_editor: Entity<Editor>,
    name_edit_focus_subscription: Option<gpui::Subscription>,
    edit_state: Option<EditState>,
    workspace: WeakEntity<Workspace>,
    /// 项目树复制／剪切状态；系统剪贴板中的外部文件路径由粘贴入口直接读取。
    clipboard: Option<TreeClipboard>,
    /// 进行中的冲突确认会话（浮层数据源；存在时阻塞其他命令）。
    conflict: Option<ConflictSession>,
    /// 复制进度（已完成数, 总数)：进度条数据源，None 时不渲染。
    active_transfer: Option<(usize, usize)>,
    /// 右键菜单的浮层宿主：统一管理菜单实例、坐标、互斥与焦点归还。
    context_menu: ContextMenuHost,
    /// 行重建代次：每次派发自增，apply_rebuild 校验一致才应用（过期结果丢弃）。
    rebuild_generation: u64,
    /// 进行中的行重建任务：新派发覆盖旧任务（Task drop 即取消）。
    pending_rebuild: Option<Task<()>>,
    awaiting_scan: bool,
    /// Git 状态重算代次：状态事件连续到达时只接受最新快照结果。
    status_refresh_generation: u64,
    /// 后台计算当前行模型 Git 状态的任务。
    pending_status_refresh: Option<Task<()>>,
    /// 待定 reveal：目标进入显示行后滚动到可见；异步重建期间保留意图。
    pending_reveal: Option<RevealTarget>,
    /// 拖拽多选载荷是选中集按可见行序派生的快照；行模型替换或选中集变化时重建。
    drag_marked: Rc<[AbsolutePathBuf]>,
    drag_marked_generation: Option<u64>,
    /// 树内拖拽会话拥有悬停计时与临时展开投影。
    drag_session: Option<DragSession>,
    /// 拖拽悬停在面板边缘期间持续滚动；内部与外部拖拽共用。
    drag_scroll_task: Option<Task<()>>,
    /// 当前指针位置决定的每帧滚动量；拖拽移动只更新此值，不重建任务。
    drag_scroll_step: Pixels,
    /// 文件操作撤销／重做管理器，生命周期随面板结束。
    undo_manager: UndoManager,
}

/// 安装项目树与活动文件跟随订阅，订阅随面板销毁结束。
pub fn install(
    workspace: &mut Workspace,
    position: DockPosition,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let workspace_entity = cx.entity();
    let project = workspace.project().clone();
    let owner = cx.weak_entity();
    let tree = cx.new(|cx| ProjectTreePanel::new(project, owner, cx));
    let initial_path = workspace.active_pane().read(cx).active_path(cx);
    tree.update(cx, |tree, cx| {
        cx.subscribe(
            &workspace_entity,
            |tree, _workspace, event: &zcv_workspace::WorkspaceEvent, cx| match event {
                zcv_workspace::WorkspaceEvent::ActivePaneChanged { pane }
                | zcv_workspace::WorkspaceEvent::ActiveItemChanged { pane } => {
                    let path = pane.read(cx).active_path(cx);
                    tree.reveal_active_path(path, cx);
                }
                zcv_workspace::WorkspaceEvent::PaneAdded(_)
                | zcv_workspace::WorkspaceEvent::PaneRemoved(_) => {}
            },
        )
        .detach();
        tree.reveal_active_path(initial_path, cx);
    });
    workspace.register_panel(tree, position, window, cx);
}

impl ProjectTreePanel {
    fn new(
        project: Entity<Project>,
        workspace: WeakEntity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let context_menu = ContextMenuHost::new(focus.clone(), cx.entity_id());
        // 复用 Project 持有的唯一语言注册表，编辑内嵌输入框不自建。
        let language_registry = project.read(cx).language_registry();
        let entry_name_editor = cx.new(move |cx| Editor::single_line(language_registry, cx));
        cx.observe(&entry_name_editor, |_, _, cx| cx.notify())
            .detach();
        // 项目根集合从 Project 派生：无 worktree 时为空态，面板同样注册。
        let mut state = TreeState::new(|row: &ProjectTreeRow| Some(row.path.clone()));
        let roots: Vec<AbsolutePathBuf> = project
            .read(cx)
            .roots()
            .map(|root| AbsolutePathBuf::new(root.to_path_buf()).expect("项目根必须是绝对路径"))
            .collect();
        for root in &roots {
            state.expand(root.clone());
        }
        // 仅状态/仓库集合变化才影响行颜色；
        // Head、JobsUpdated、ActiveRepositoryChanged 等事件与树颜色无关，订阅它们会在 job 频繁启停时制造无意义重绘。
        let git_store = project.read(cx).git_store();
        cx.subscribe(&git_store, |tree, _, event, cx| {
            if matches!(event, GitStoreEvent::Statuses | GitStoreEvent::Repositories) {
                tree.refresh_git_statuses(cx);
            }
        })
        .detach();
        cx.subscribe(&project, |tree, _, event, cx| match event {
            ProjectEvent::PathChanged { from, to } => tree.apply_rename(from, to, cx),
            ProjectEvent::WorktreeAdded { .. }
            | ProjectEvent::WorktreeRemoved { .. }
            | ProjectEvent::WorktreeRootChanged { .. } => tree.worktree_set_changed(cx),
            ProjectEvent::EntriesChanged => tree.rebuild_rows(cx),
            ProjectEvent::WorktreeScanCompleted if tree.awaiting_scan => tree.rebuild_rows(cx),
            _ => {}
        })
        .detach();
        let undo_manager = UndoManager::new(cx.weak_entity(), project.downgrade(), cx);
        let mut this = Self {
            focus,
            roots,
            project,
            state: Rc::new(RefCell::new(state)),
            active_path: None,
            scroll: UniformListScroll::new(cx.entity_id()),
            entry_name_editor,
            name_edit_focus_subscription: None,
            edit_state: None,
            workspace,
            clipboard: None,
            conflict: None,
            active_transfer: None,
            context_menu,
            rebuild_generation: 0,
            pending_rebuild: None,
            awaiting_scan: false,
            status_refresh_generation: 0,
            pending_status_refresh: None,
            pending_reveal: None,
            drag_marked: Vec::new().into(),
            drag_marked_generation: None,
            drag_session: None,
            drag_scroll_task: None,
            drag_scroll_step: Pixels::ZERO,
            undo_manager,
        };
        this.rebuild_rows(cx);
        this
    }

    /// 重建可见行：请求加载展开目录，再从 Project 快照派生行；过期结果由代次校验丢弃。
    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        self.rebuild_generation += 1;
        let generation = self.rebuild_generation;
        if self.roots.is_empty() {
            // 无 worktree 的空态：行模型为空，无需后台收集。
            self.pending_rebuild = None;
            self.awaiting_scan = false;
            self.state.borrow_mut().replace_rows(Vec::new());
            return;
        }
        let expanded = self.visible_expanded();
        self.project.update(cx, |project, cx| {
            project.request_expanded_directories(expanded.clone(), cx);
        });
        if !self.project.read(cx).expanded_directories_loaded(&expanded) {
            self.pending_rebuild = None;
            self.awaiting_scan = true;
            return;
        }
        self.awaiting_scan = false;
        self.pending_rebuild = Some(cx.spawn(async move |this, cx| {
            // 在 UI 线程读取 Worktree 条目与不可变 Git 状态快照，后台同帧合并避免无状态中间帧。
            let Ok((entries, status_snapshot)) = this.update(cx, |panel, cx| {
                let project = panel.project.read(cx);
                let entries = project.visible_worktree_entries(&expanded);
                let status_snapshot = project.git_store().read(cx).status_snapshot();
                (entries, status_snapshot)
            }) else {
                return;
            };
            let rows = cx
                .background_executor()
                .spawn(async move {
                    let mut entries = entries;
                    let row_keys = entries
                        .iter()
                        .map(|entry| (entry.path.clone(), entry.is_dir))
                        .collect::<Vec<_>>();
                    let statuses = status_snapshot.statuses_for_rows(&row_keys);
                    for entry in &mut entries {
                        entry.is_ignored = statuses
                            .get(&entry.path)
                            .is_some_and(|status| status.is_ignored());
                    }
                    entries
                        .into_iter()
                        .map(|entry| {
                            let status = statuses.get(&entry.path).copied();
                            (entry, status)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |panel, cx| panel.apply_rebuild(generation, rows, cx));
        }));
    }

    /// 应用后台收集结果：过期代次直接丢弃；行集与 Git 状态在同一份快照内落地。
    fn apply_rebuild(
        &mut self,
        generation: u64,
        rows: Vec<(WorktreeEntry, Option<FileStatus>)>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.rebuild_generation {
            // 快速连续展开/折叠期间已有新重建派发，过期结果不落地。
            return;
        }
        if self.roots.is_empty() {
            return;
        }
        let expanded = self.visible_expanded();
        let rows: Vec<ProjectTreeRow> = rows
            .into_iter()
            .map(|(entry, status)| {
                let path = entry.path;
                // 深度 = 相对所属根的路径组件数（根行自身为 0；与递归收集的逐层 +1 等价）。
                let depth = self
                    .owning_root(&path)
                    .and_then(|root| path.strip_prefix(root.as_path()).ok())
                    .map_or(0, |relative| relative.components().count());
                let is_ignored = entry.is_ignored;
                ProjectTreeRow {
                    expanded: entry.is_dir && expanded.contains(&path),
                    path,
                    name: entry.name,
                    depth,
                    is_dir: entry.is_dir,
                    is_new: false,
                    is_ignored,
                    git_status: status.filter(|status| !status.is_ignored()),
                }
            })
            .collect();
        self.state.borrow_mut().replace_rows(rows);
        self.try_scroll_pending_reveal(cx);
        // 行集与状态在同一次后台任务内派生，本次落地即完整快照，不会先渲染无状态行。
        // 再触发一次状态刷新，吸收扫描期间到达的最新 Git 事件（只更新既有行，不产生空帧）。
        self.refresh_git_statuses(cx);
        cx.notify();
    }

    /// 消费待定 reveal：按实际显示行定位，包含行内新建占位行。
    fn try_scroll_pending_reveal(&mut self, cx: &App) {
        let Some(target) = self.pending_reveal.as_ref() else {
            return;
        };
        let index = self.display_rows(cx).iter().position(|row| match target {
            RevealTarget::Path(path) => !row.is_new && &row.path == path,
            RevealTarget::NewEntry => row.is_new,
        });
        if let Some(index) = index {
            self.pending_reveal = None;
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    /// 从 git 状态刷新行的忽略/颜色信息（git 事件驱动，不重扫目录）。
    fn refresh_git_statuses(&mut self, cx: &mut Context<Self>) {
        self.status_refresh_generation = self.status_refresh_generation.wrapping_add(1);
        let generation = self.status_refresh_generation;
        let entries: Vec<(AbsolutePathBuf, bool)> = self
            .state
            .borrow()
            .rows()
            .iter()
            .map(|row| (row.path.clone(), row.is_dir))
            .collect();
        let status_snapshot = self.project.read(cx).git_store().read(cx).status_snapshot();
        let task = cx
            .background_executor()
            .spawn(async move { status_snapshot.statuses_for_rows(&entries) });
        self.pending_status_refresh = Some(cx.spawn(async move |this, cx| {
            let statuses = task.await;
            let _ = this.update(cx, |tree, cx| {
                if generation != tree.status_refresh_generation {
                    return;
                }
                // 只有真实变化才重建行快照并重绘；
                // 无变化的 Git 事件不应造成整树重绘（视觉抖动）。
                let changed = tree.state.borrow_mut().update_row_details(|row| {
                    let status = statuses.get(&row.path).copied();
                    let is_ignored = status.is_some_and(FileStatus::is_ignored);
                    let git_status = status.filter(|status| !status.is_ignored());
                    (row.is_ignored != is_ignored || row.git_status != git_status).then(|| {
                        ProjectTreeRow {
                            is_ignored,
                            git_status,
                            ..row.clone()
                        }
                    })
                });
                tree.pending_status_refresh = None;
                if changed {
                    cx.notify();
                }
            });
        }));
    }

    /// 消费已完成的项目路径变化，迁移面板自己的根、展开、选择与活动位置。
    fn migrate_rename(&mut self, from: &Path, to: &Path) {
        self.roots = self
            .roots
            .drain(..)
            .map(|root| {
                absolute_for_comparison(&translate_path(&root, from, to))
                    .expect("重命名后的项目根必须是绝对路径")
            })
            .collect();
        self.state.borrow_mut().remap_keys(|path| {
            absolute_for_comparison(&translate_path(path, from, to))
                .expect("重命名后的树状态路径必须是绝对路径")
        });
        self.active_path = self.active_path.take().map(|path| {
            absolute_for_comparison(&translate_path(&path, from, to))
                .expect("重命名后的活动路径必须是绝对路径")
        });
    }

    /// 重命名后迁移树状态并重建行模型。
    fn apply_rename(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let Some(from) = absolute_for_comparison(from) else {
            return;
        };
        let Some(to) = absolute_for_comparison(to) else {
            return;
        };
        self.migrate_rename(from.as_path(), to.as_path());
        self.rebuild_rows(cx);
    }

    pub(crate) fn report_error(&self, message: String, cx: &mut App) {
        if let Some(workspace) = self.workspace.upgrade() {
            workspace.update(cx, |workspace, cx| {
                workspace.show_toast(
                    ToastKind::Error,
                    message,
                    vec![],
                    Some(Duration::from_secs(5)),
                    cx,
                );
            });
        }
    }

    /// 消费项目根集合变化：新增根默认展开，根离开工作区时清理其下的选择。
    fn worktree_set_changed(&mut self, cx: &mut Context<Self>) {
        let roots: Vec<AbsolutePathBuf> = self
            .project
            .read(cx)
            .roots()
            .map(|root| AbsolutePathBuf::new(root.to_path_buf()).expect("项目根必须是绝对路径"))
            .collect();
        if roots == self.roots {
            return;
        }
        let selected_left = {
            let mut state = self.state.borrow_mut();
            // 新增根默认展开。
            for root in &roots {
                if !self.roots.contains(root) {
                    state.expand(root.clone());
                }
            }
            state
                .selected()
                .is_some_and(|selected| !roots.iter().any(|root| selected.starts_with(root)))
        };
        if selected_left {
            self.clear_selection(cx);
        }
        self.roots = roots;
        // 行集合全变：重建时现查 git 状态，无需单独补齐。
        self.rebuild_rows(cx);
        cx.notify();
    }

    /// 面板根集合中路径的所属根；嵌套根命中多个时取最长前缀（最内层根）。
    pub(crate) fn owning_root(&self, path: &Path) -> Option<&AbsolutePathBuf> {
        longest_matching_prefix(path, &self.roots, |root| root.as_path())
    }

    /// 将活动文件标记，并在它不在视口内时滚动到可见区域。
    ///
    /// 展开祖先与选中同步完成；行重建异步进行，目标行进入行模型后完成滚动（快速连续 reveal 以最后一次为准，行已可见时立即滚动不等重建）。
    fn reveal_active_path(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let path = path.and_then(|path| absolute_for_comparison(&path));
        // 活动文件必须位于某个工作区根下，展开祖先时以所属根为边界。
        let root = path
            .as_deref()
            .and_then(|path| self.owning_root(path))
            .cloned();
        let Some((path, root)) = path.zip(root) else {
            self.active_path = None;
            self.pending_reveal = None;
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            let mut ancestor = path.parent();
            while let Some(directory) = ancestor.filter(|directory| directory.starts_with(&root)) {
                state.expand(
                    absolute_for_comparison(directory).expect("展开祖先路径必须是绝对路径"),
                );
                if directory == root.as_path() {
                    break;
                }
                ancestor = directory.parent();
            }
            self.active_path = Some(path.clone());
            state.select(path.clone());
        }
        self.pending_reveal = Some(RevealTarget::Path(path));
        self.rebuild_rows(cx);
        self.try_scroll_pending_reveal(cx);
        cx.notify();
    }

    /// 保持键盘选中项可见；仍在视口内时不改变当前滚动位置。
    fn scroll_to_selection(&self, cx: &App) {
        let selected = self.state.borrow().selected().cloned();
        if let Some(index) = selected.and_then(|path| {
            self.display_rows(cx)
                .iter()
                .position(|row| !row.is_new && row.path == path)
        }) {
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    /// 渲染行：普通态直接 Rc 克隆行快照（每帧零深拷贝）；
    /// 仅 Create 编辑态克隆快照插入临时行（低频交互，允许克隆）。
    fn dispatch_context(&self, window: &Window, cx: &Context<Self>) -> KeyContext {
        let mut context = KeyContext::new_with_defaults(cx.platform_info().os);
        context.add("ProjectTree");
        context.add(
            if self
                .entry_name_editor
                .read(cx)
                .focus_handle()
                .is_focused(window)
            {
                "editing"
            } else {
                "not_editing"
            },
        );
        // 冲突会话进行中：附加专用上下文，供 escape 取消绑定命中。
        if self.conflict.is_some() {
            context.add("conflict");
        }
        context
    }

    fn open_path(&self, path: PathBuf, options: OpenOptions, window: &mut Window, cx: &mut App) {
        if let Some(workspace) = self.workspace.upgrade() {
            workspace.update(cx, |workspace, cx| {
                workspace.open_path(path, options, window, cx)
            });
        }
    }

    fn activate_entry(
        &mut self,
        path: &AbsolutePathBuf,
        options: OpenOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_dir = {
            let state = self.state.borrow();
            state
                .rows()
                .iter()
                .find(|row| &row.path == path)
                .map(|row| row.is_dir)
        };
        let Some(is_dir) = is_dir else {
            return;
        };
        if is_dir {
            self.state.borrow_mut().toggle_expand(path);
            self.rebuild_rows(cx);
        } else {
            self.open_path(path.clone().into_path_buf(), options, window, cx);
        }
        cx.notify();
    }

    /// 激活选中行（打开文件并聚焦编辑器）。键盘 enter 与鼠标双击走这里。
    fn handle_tree_activate(
        &mut self,
        _: &TreeActivate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = self.state.borrow().selected().cloned();
        if let Some(path) = path {
            self.activate_entry(
                &path,
                OpenOptions {
                    focus: true,
                    transient: false,
                },
                window,
                cx,
            );
        }
    }

    fn stop_drag_scroll(&mut self) {
        self.drag_scroll_task = None;
        self.drag_scroll_step = Pixels::ZERO;
    }

    /// 清空选中（游标、多选集合与锚点）；空白区域点击时调用。
    ///
    /// 清空后选中可停留为空：键盘导航从空选中恢复（首/末行），新建与粘贴回退到主根。
    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.state.borrow_mut().clear_selection();
        cx.notify();
    }

    fn handle_drag_scroll<T: 'static>(
        &mut self,
        event: &DragMoveEvent<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = drag_scroll_step(event.event.position, event.bounds);
        if !event.bounds.contains(&event.event.position) {
            self.stop_drag_scroll();
            self.reset_drag_hover();
            return;
        }
        if step == Pixels::ZERO {
            self.stop_drag_scroll();
            return;
        }
        self.drag_scroll_step = step;
        self.start_drag_scroll(window, cx);

        // 容器先于行处理拖拽移动；命中的行随后重新建立悬停展开计时。
        self.reset_drag_hover();
    }

    fn start_drag_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag_scroll_task.is_some() || self.drag_scroll_step == Pixels::ZERO {
            return;
        }
        let handle = self.scroll.handle().0.borrow().base_handle.clone();
        if !can_scroll(
            handle.offset().y,
            handle.max_offset().y,
            self.drag_scroll_step,
        ) {
            return;
        }
        self.drag_scroll_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let running = this.update(cx, |tree, cx| {
                    let step = tree.drag_scroll_step;
                    let offset = handle.offset();
                    let max = handle.max_offset().y;
                    let y = (offset.y + step).clamp(-max, Pixels::ZERO);
                    if y != offset.y {
                        handle.set_offset(point(offset.x, y));
                        cx.notify();
                    }
                    if !can_scroll(y, max, step) {
                        tree.drag_scroll_task = None;
                        return false;
                    }
                    true
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(AUTOSCROLL_INTERVAL).await;
            }
        }));
    }
}

impl gpui::Render for ProjectTreePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        if !cx.has_active_drag() {
            self.finish_drag_session(cx);
        }
        if self.name_edit_focus_subscription.is_none() {
            let entry_name_editor_focus = self.entry_name_editor.read(cx).focus_handle();
            self.name_edit_focus_subscription =
                Some(cx.on_blur(&entry_name_editor_focus, window, |tree, _, cx| {
                    tree.clear_edit_state(cx);
                }));
        }

        let content = match self.roots.first() {
            None => render_empty_state(cx).into_any_element(),
            Some(root) => {
                let root = root.clone();
                let drag_marked = self.drag_marked_snapshot();
                let display_rows = self.display_rows(cx);
                let len = display_rows.len();
                let is_focused = self.focus.contains_focused(window, cx);
                // 剪切剪贴板路径快照：命中行淡显（Copy 无淡显）。
                let clipboard_cut: Rc<[AbsolutePathBuf]> = match &self.clipboard {
                    Some(TreeClipboard::Cut(paths)) => paths.clone().into(),
                    _ => Vec::new().into(),
                };
                let render_context = ProjectTreeRenderContext {
                    state: Rc::clone(&self.state),
                    rows: display_rows,
                    roots: self.roots.clone().into(),
                    focus: self.focus.clone(),
                    weak: cx.weak_entity(),
                    edit_state: self.edit_state.clone(),
                    entry_name_editor: self.entry_name_editor.clone(),
                    active_path: self.active_path.clone(),
                    clipboard_cut,
                    drag_marked,
                    drag_blocked: self.edit_state.is_some() || self.conflict.is_some(),
                };
                // 列表按内容自适应高度，行数不足时由空白区域占据剩余空间；
                // 空白区域的交互语义统一为「视为主根（首个根）目录」。
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(render_list(
                        &self.scroll,
                        len,
                        is_focused,
                        render_context,
                        window,
                        cx,
                    ))
                    // 列表预绘制后才有最新滚动范围。目录展开或视口缩小时，静止的边缘拖拽也可恢复。
                    .when(
                        self.drag_scroll_step != Pixels::ZERO && self.drag_scroll_task.is_none(),
                        |container| {
                            let tree = cx.weak_entity();
                            container.on_children_prepainted(move |_, window, cx| {
                                let _ =
                                    tree.update(cx, |tree, cx| tree.start_drag_scroll(window, cx));
                            })
                        },
                    )
                    .child(render_blank_area(
                        root,
                        self.roots.clone().into(),
                        cx.weak_entity(),
                        self.focus.clone(),
                    ))
                    .into_any_element()
            }
        };

        // 复制进度：常规流底条，不遮挡树列表末行；包含「复制中 n/N」文本与 2px 强调色进度条。
        let progress = self.active_transfer.map(|(done, total)| {
            let fraction = if total == 0 {
                1.
            } else {
                done as f32 / total as f32
            };
            let colors = color::current(cx);
            div()
                .relative()
                .flex_none()
                .w_full()
                .bg(colors.panel_background)
                .border_t_1()
                .border_color(colors.border_variant)
                .px(content_inset(window))
                .py(scale::S4)
                .flex()
                .items_center()
                .justify_end()
                .child(Text::sm_muted(window, cx).child(format!("复制中 {done}/{total}")))
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .h(fixed::INDICATOR)
                        .w(relative(fraction))
                        .bg(colors.accent),
                )
        });

        // 冲突确认浮层：会话进行中覆盖渲染，按钮回调直连面板方法（数据型交互，weak 升级防悬挂）。
        let weak = cx.weak_entity();
        let conflict_overlay = self
            .conflict
            .as_ref()
            .filter(|session| !session.is_empty())
            .and_then(|session| {
                session
                    .current_conflict()
                    .map(|(source, dest)| (session, source, dest))
            })
            .map(|(session, source, dest)| {
                let name = source
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| source.display().to_string());
                let dest_label = self
                    .project
                    .read(cx)
                    .project_relative_path(dest.as_path())
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| dest.display().to_string());
                let index = session.decisions().len() + 1;
                let weak = weak.clone();
                let mut overlay =
                    ConfirmOverlay::new("tree-conflict", format!("目标已存在：{name}"))
                        .detail(format!(
                            "目标：{dest_label}（第 {index}/{} 项）",
                            session.len()
                        ))
                        .confirm_label("覆盖")
                        .skip_label("跳过")
                        .cancel_label("取消")
                        .on_answer(Rc::new(move |answer, _window, cx| {
                            if let Some(tree) = weak.upgrade() {
                                tree.update(cx, |tree, cx| tree.resolve_conflict(answer, cx));
                            }
                        }));
                if session.remaining() > 1 {
                    overlay = overlay
                        .confirm_all_label("全部覆盖")
                        .skip_all_label("全部跳过");
                }
                overlay
            });

        div()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .key_context(self.dispatch_context(window, cx))
            .tab_index(0)
            .on_action(cx.listener(Self::handle_tree_select_prev))
            .on_action(cx.listener(Self::handle_tree_select_next))
            .on_action(cx.listener(Self::handle_tree_select_prev_extend))
            .on_action(cx.listener(Self::handle_tree_select_next_extend))
            .on_action(cx.listener(Self::handle_tree_collapse))
            .on_action(cx.listener(Self::handle_tree_expand))
            .on_action(cx.listener(Self::handle_tree_activate))
            .on_action(cx.listener(Self::handle_tree_rename))
            .on_action(cx.listener(Self::handle_tree_new_entry))
            .on_action(cx.listener(Self::handle_tree_new_folder))
            .on_action(cx.listener(Self::handle_tree_trash))
            .on_action(cx.listener(Self::handle_tree_remove_from_project))
            .on_action(cx.listener(Self::handle_tree_copy))
            .on_action(cx.listener(Self::handle_tree_copy_absolute_path))
            .on_action(cx.listener(Self::handle_tree_copy_relative_path))
            .on_action(cx.listener(Self::handle_tree_open_in_file_manager))
            .on_action(cx.listener(Self::handle_tree_cut))
            .on_action(cx.listener(Self::handle_tree_paste))
            .on_action(cx.listener(Self::handle_cancel))
            .on_action(cx.listener(Self::handle_tree_cancel_conflict))
            .on_action(cx.listener(Self::handle_tree_confirm_edit))
            .on_action(cx.listener(Self::handle_tree_cancel_edit))
            .on_action(cx.listener(Self::handle_undo))
            .on_action(cx.listener(Self::handle_redo))
            // 内部条目和系统文件使用同一条持续边缘滚动管线。
            .on_drag_move(cx.listener(Self::handle_drag_scroll::<TreeDrag>))
            .on_drag_move(cx.listener(Self::handle_drag_scroll::<ExternalPaths>))
            .on_mouse_exit(cx.listener(|tree, _: &MouseExitEvent, _, _| {
                tree.stop_drag_scroll();
                tree.reset_drag_hover();
            }))
            .on_file_drop_exit(cx.listener(|tree, _: &FileDropEvent, _, _| {
                tree.stop_drag_scroll();
                tree.reset_drag_hover();
            }))
            // 行级处理器会在命中具体行后重新调度悬停展开计时。
            // on_drag_move 在捕获阶段对全部注册元素派发且不做命中检测，需自行校验光标位于本容器内；
            // 容器先于各行注册、先于各行执行，行级处理器随后按命中结果覆盖（悬停行重新调度计时）。
            // 拖拽取消（在全部落点行之外释放鼠标）：drop 监听未命中时事件冒泡到根节点，此刻 active_drag 尚未被框架清除，据此识别取消并清理悬停状态。
            .on_mouse_up(MouseButton::Left, {
                let weak = cx.weak_entity();
                move |_event, _window, cx| {
                    if cx.has_active_drag()
                        && let Some(tree) = weak.upgrade()
                    {
                        tree.update(cx, |tree, cx| tree.finish_drag_session(cx));
                    }
                }
            })
            .child(content)
            .children(progress)
            .children(conflict_overlay)
            // 右键菜单：光标位置锚定；点击浮层外关闭（事件穿透，下层行同时响应）。
            .children(self.context_menu.render_right_click(window))
    }
}

/// 无 worktree 的空态提示。
impl EventEmitter<PanelEvent> for ProjectTreePanel {}

impl Panel for ProjectTreePanel {
    fn icon() -> &'static str {
        "icons/file_tree.svg"
    }
    fn label() -> &'static str {
        "项目树"
    }
    fn persistent_name() -> &'static str {
        "project-tree"
    }
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// 将进入项目树状态的本地路径统一为可比较的绝对路径。
fn absolute_for_comparison(path: &Path) -> Option<AbsolutePathBuf> {
    normalize_for_comparison(path).ok()
}

#[cfg(test)]
#[path = "panel/tests/mod.rs"]
mod tests;
