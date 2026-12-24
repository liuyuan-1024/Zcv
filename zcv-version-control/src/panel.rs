//! VersionControlPanel —— 版本管理面板 Entity 组件。
//!
//! 仓库发现完成后才显示仓库视图或初始化入口；仓库状态加载时先显示仓库选择器。
//! 仓库状态可用后展示当前活动仓库的分支、变更树与提交区。
//! 项目名按钮打开仓库选择器，分支名按钮打开当前仓库的分支选择器；分支行右侧提供拉取、推送、获取远程更新入口。
//! 活动仓库由 GitStore 权威持有。
//! 部分暂存文件同时出现在已暂存与未暂存两组；未解决的合并冲突展示在最上方的独立组中，不能直接暂存。
//! 行尾复选框（或空格键）切换条目的暂存/取消暂存：冲突组不提供暂存操作。
//! 右键菜单按仓库、分组和明确文件清单执行操作；文件首项打开工作区文件，左键仍查看差异。
//! macOS 在变更树聚焦时按 ⌘⌫ 放弃当前项更改，与右键菜单共用确认流程。
//! 放弃更改须确认；未暂存的已跟踪文件恢复到 index，未跟踪文件单独移到回收站。
//! 各仓库未提交的提交草稿按工作目录保存在面板内，切换仓库保留，仓库消失时释放。

mod context_menu;
mod render;
mod tree;

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window, prelude::*,
};
use serde_json::{Value, json};
use zcv_actions::{
    Activate, Collapse, Commit, CopyPath, CopyRelativePath, DiscardChanges, Expand, InitRepository,
    SelectNext, SelectPrev, ToggleStaged, Uncommit,
};
use zcv_editor::Editor;
use zcv_path::AbsolutePathBuf;
use zcv_project::{
    DiffGrouping, GitOperationKind, GitScanState, GitStoreEvent, Project, ProjectDiffKind,
};
use zcv_ui::{ContextMenuHost, PopoverLayer, Scrollbar, TreeState};
use zcv_workspace::{Panel, PanelEvent};

#[cfg(test)]
use self::tree::GitSections;
use self::tree::{
    GitRow, GitSection, GitTreeNode, build_section_trees, collect_directory_keys, flatten_rows,
    row_entry_key,
};
use crate::{
    branch_picker::{BranchPicker, GitBranchAction},
    project_diff::classify::Role,
    repository_picker::RepositoryPicker,
};

const COMMIT_LINES: usize = 7;

/// 面板只发布明确的领域请求，工作区接入入口负责执行跨实体操作。
#[derive(Clone)]
pub(crate) enum VersionControlEvent {
    OpenDiff(ProjectDiffKind, PathBuf, bool),
    OpenGraph,
    Remote(GitOperationKind),
    Branch(GitBranchAction),
    OpenFile(PathBuf),
    TrashFiles {
        workdir: PathBuf,
        paths: Vec<AbsolutePathBuf>,
    },
    DiscardFiles {
        workdir: PathBuf,
        paths: Vec<AbsolutePathBuf>,
    },
    Error(String),
}

// 版本控制快捷键由统一快捷键注册表加载，按 GitPanel 子上下文限定焦点范围。

// ═══ Entity ═══════════════════════════════════════════════════════

pub struct VersionControlPanel {
    /// 面板根焦点，标识整个面板焦点子树；不代表变更树本体聚焦。
    focus: FocusHandle,
    /// 变更树专属焦点，仅挂载在变更树容器上。
    changes_tree_focus: FocusHandle,
    project: Entity<Project>,
    state: Rc<RefCell<TreeState<(GitSection, AbsolutePathBuf), GitRow>>>,
    /// 上次重建时存在的目录键，用于区分新目录与已折叠目录。
    directory_keys: HashSet<(GitSection, AbsolutePathBuf)>,
    collapsed_groups: HashSet<(GitSection, Option<Role>)>,
    scroll_handle: UniformListScrollHandle,
    scrollbar: Scrollbar<UniformListScrollHandle>,
    /// 每个仓库独立的提交信息编辑器；切换仓库保留草稿，仓库消失时释放。
    commit_states: HashMap<AbsolutePathBuf, CommitState>,
    commit_layout: Option<render::CommitLayout>,
    repository_picker: Entity<RepositoryPicker>,
    branch_picker: Entity<BranchPicker>,
    context_menu: ContextMenuHost,
}

struct CommitState {
    editor: Entity<Editor>,
    _subscription: Subscription,
    /// 仅清除本次成功提交的原草稿，保留任务在途期间的新输入。
    pending_message: Option<String>,
}

impl EventEmitter<VersionControlEvent> for VersionControlPanel {}

impl VersionControlPanel {
    pub(crate) fn new(
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let changes_tree_focus = cx.focus_handle();
        cx.on_focus(&changes_tree_focus, window, |_, _, cx| cx.notify())
            .detach();
        cx.on_blur(&changes_tree_focus, window, |_, _, cx| cx.notify())
            .detach();
        let git_store = project.read(cx).git_store();
        cx.observe(&git_store.read(cx).diff_grouping(), |panel, _, cx| {
            panel.rebuild_rows(cx);
            cx.emit(PanelEvent::StateChanged);
            cx.notify();
        })
        .detach();
        let picker_layer = PopoverLayer::default();
        let panel_weak = cx.weak_entity();
        let repository_picker = cx.new(|cx| {
            RepositoryPicker::new(
                git_store.clone(),
                Rc::new(move |workdir, _window, cx| {
                    if let Some(panel) = panel_weak.upgrade() {
                        panel.update(cx, |panel, cx| panel.select_repository(workdir, cx));
                    }
                }),
                picker_layer.clone(),
                window,
                cx,
            )
        });
        let panel = cx.weak_entity();
        let branch_picker = cx.new(|cx| {
            BranchPicker::new(
                git_store.clone(),
                Rc::new(move |action, _, cx| {
                    let _ = panel.update(cx, |_, cx| cx.emit(VersionControlEvent::Branch(action)));
                }),
                picker_layer,
                window,
                cx,
            )
        });
        cx.subscribe_in(&git_store, window, |panel, _, event, window, cx| {
            match event {
                GitStoreEvent::Repositories | GitStoreEvent::Statuses => {
                    panel.rebuild_rows(cx);
                }
                GitStoreEvent::ActiveRepositoryChanged => {
                    panel.context_menu.dismiss(window, cx);
                    // 切换活动仓库后旧行身份全部失效；清空选中，避免跨仓库沿用选择。
                    panel.state.borrow_mut().clear_selection();
                    panel.rebuild_rows(cx);
                }
                GitStoreEvent::Head | GitStoreEvent::RepositoryDiscoveryChanged => {}
                GitStoreEvent::Committed(workdir) => {
                    if let Some(state) = panel.commit_states.get_mut(workdir)
                        && let Some(message) = state.pending_message.take()
                        && state.editor.read(cx).text(cx) == message
                    {
                        state
                            .editor
                            .update(cx, |editor, cx| editor.set_text("", cx));
                    }
                }
                GitStoreEvent::CommitFailed(workdir, _) => {
                    if let Some(state) = panel.commit_states.get_mut(workdir) {
                        state.pending_message = None;
                    }
                }
                GitStoreEvent::Uncommitted(workdir, message) => {
                    if let Some(state) = panel.commit_states.get_mut(workdir) {
                        state
                            .editor
                            .update(cx, |editor, cx| editor.set_text(message, cx));
                        state.pending_message = None;
                    }
                }
                // 变更块操作失败由项目差异视图负责提示与恢复；撤销提交失败由 Workspace toast。
                GitStoreEvent::JobsUpdated
                | GitStoreEvent::PathOperationFailed(_)
                | GitStoreEvent::HunkOperationFailed(_)
                | GitStoreEvent::UncommitFailed(_, _)
                | GitStoreEvent::RevisionLoadFailed(_)
                | GitStoreEvent::StatusScanFailed(_)
                | GitStoreEvent::RevisionSupportChanged
                | GitStoreEvent::WorktreeChanged(_)
                | GitStoreEvent::StatusRefreshFinished => {}
            }
            cx.notify();
        })
        .detach();
        let scroll_handle = UniformListScrollHandle::default();
        let mut panel = Self {
            focus,
            changes_tree_focus: changes_tree_focus.clone(),
            project,
            state: Rc::new(RefCell::new(TreeState::new(row_entry_key))),
            directory_keys: HashSet::new(),
            collapsed_groups: HashSet::new(),
            scroll_handle: scroll_handle.clone(),
            scrollbar: Scrollbar::vertical(scroll_handle, cx.entity_id()),
            commit_states: HashMap::new(),
            commit_layout: None,
            repository_picker,
            branch_picker,
            context_menu: ContextMenuHost::new(changes_tree_focus, cx.entity_id()),
        };
        panel.rebuild_rows(cx);
        panel
    }

    /// 打开面板内嵌的分支选择器（快捷键入口）。
    pub(crate) fn toggle_branch_picker(&mut self, window: &mut Window, cx: &mut App) {
        self.branch_picker
            .update(cx, |picker, cx| picker.toggle(window, cx));
    }

    /// 用户从仓库选择器选择仓库：活动仓库权威状态写回 GitStore。
    fn select_repository(&mut self, workdir: AbsolutePathBuf, cx: &mut Context<Self>) {
        let store = self.project.read(cx).git_store();
        store.update(cx, |store, cx| {
            store.set_active_repository(workdir, cx);
        });
    }

    fn open_git_graph(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(VersionControlEvent::OpenGraph);
    }

    fn run_git_operation(
        &mut self,
        operation: GitOperationKind,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(VersionControlEvent::Remote(operation));
    }

    /// 当前活动仓库工作目录（读取 GitStore 权威状态）。
    fn active_workdir(&self, cx: &App) -> Option<AbsolutePathBuf> {
        self.project
            .read(cx)
            .git_store()
            .read(cx)
            .active_repository_workdir()
            .map(|workdir| {
                AbsolutePathBuf::new(workdir.to_path_buf()).expect("仓库工作目录必须是绝对路径")
            })
    }

    /// 从 GitStore 快照重建活动仓库的行模型（订阅事件 / 折叠展开后调用）。
    ///
    /// 仓库集合与活动仓库身份由 GitStore 持有；仓库消失时同步释放对应提交编辑器。
    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let git_store = self.project.read(cx).git_store();
        let (all_workdirs, trees) = {
            let store = git_store.read(cx);
            let all_workdirs: HashSet<AbsolutePathBuf> = store
                .repositories()
                .map(|(workdir, _)| {
                    AbsolutePathBuf::new(workdir.to_path_buf()).expect("仓库工作目录必须是绝对路径")
                })
                .collect();
            let trees = build_section_trees(
                store.active_repository_workdir(),
                store
                    .repositories()
                    .map(|(path, status)| (path, status.ready())),
            );
            (all_workdirs, trees)
        };
        self.commit_states
            .retain(|workdir, _| all_workdirs.contains(workdir));
        for workdir in &all_workdirs {
            if self.commit_states.contains_key(workdir) {
                continue;
            }
            let language_registry = self.project.read(cx).language_registry();
            let editor = cx.new(move |cx| {
                let mut editor =
                    Editor::auto_height(COMMIT_LINES, Some(COMMIT_LINES), language_registry, cx);
                editor.set_placeholder_text("输入提交信息…", cx);
                editor
            });
            let subscription = cx.observe(&editor, |_, _, cx| cx.notify());
            self.commit_states.insert(
                workdir.clone(),
                CommitState {
                    editor,
                    _subscription: subscription,
                    pending_message: None,
                },
            );
        }
        let mut state = self.state.borrow_mut();
        let directories = collect_directory_keys(&trees);
        state.reconcile_expansion(&self.directory_keys, &directories);
        self.directory_keys = directories;
        let store = git_store.read(cx);
        let role_root = match store.diff_grouping().read(cx) {
            DiffGrouping::Tree => None,
            DiffGrouping::Role => store.active_repository_workdir(),
        };
        let rows = flatten_rows(&trees, state.expanded(), &self.collapsed_groups, role_root);
        state.replace_rows(rows);
        state.ensure_selected();
    }

    fn toggle_group_collapsed(
        &mut self,
        section: GitSection,
        role: Option<Role>,
        cx: &mut Context<Self>,
    ) {
        let key = (section, role);
        if !self.collapsed_groups.remove(&key) {
            self.collapsed_groups.insert(key);
        }
        self.rebuild_rows(cx);
        cx.notify();
    }

    fn toggle_group_all(&self, section: GitSection, role: Option<Role>, cx: &mut Context<Self>) {
        let paths = self.state.borrow().rows().iter().find_map(|row| match row {
            GitRow::Header {
                section: s,
                role: r,
                paths,
                ..
            } if (*s, *r) == (section, role) => Some(paths.to_vec()),
            _ => None,
        });
        if let Some(paths) = paths {
            self.toggle_paths(section, paths, cx);
        }
    }

    fn toggle_paths(
        &self,
        section: GitSection,
        paths: Vec<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let store = self.project.read(cx).git_store();
        match section {
            GitSection::Staged => store.update(cx, |store, cx| store.unstage_paths(paths, cx)),
            GitSection::Unstaged => store.update(cx, |store, cx| store.stage_paths(paths, cx)),
            GitSection::Conflict => {}
        }
    }

    /// 激活选中行的共享逻辑：目录→展开/折叠；文件→打开。
    ///
    /// 焦点策略仅作用于差异文件：单击保留面板焦点，双击和 Enter 聚焦差异视图。
    fn activate_selected(&mut self, focus_opened_item: bool, cx: &mut Context<Self>) {
        let row = {
            let state = self.state.borrow();
            state.selected_idx().map(|idx| state.rows()[idx].clone())
        };
        let Some(GitRow::Entry(entry)) = row else {
            return;
        };
        if entry.is_dir {
            let key = (entry.section, entry.path.clone());
            self.state.borrow_mut().toggle_expand(&key);
            self.rebuild_rows(cx);
        } else {
            cx.emit(VersionControlEvent::OpenDiff(
                ProjectDiffKind::from(entry.section),
                entry.path.into_path_buf(),
                focus_opened_item,
            ));
        }
        cx.notify();
    }

    fn handle_select_prev(&mut self, _: &SelectPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.state.borrow_mut().select_up();
        self.scroll_to_selection();
        cx.notify();
    }

    fn handle_select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.state.borrow_mut().select_down();
        self.scroll_to_selection();
        cx.notify();
    }

    /// 保持键盘选中项可见；行索引直接对应当前渲染列表。
    fn scroll_to_selection(&self) {
        if let Some(index) = self.state.borrow().selected_idx() {
            self.scroll_handle
                .scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    fn handle_collapse(&mut self, _: &Collapse, _: &mut Window, cx: &mut Context<Self>) {
        let rebuild = self.state.borrow_mut().collapse_selection();
        if rebuild {
            self.rebuild_rows(cx);
        }
        self.scroll_to_selection();
        cx.notify();
    }

    fn handle_expand(&mut self, _: &Expand, _: &mut Window, cx: &mut Context<Self>) {
        let rebuild = self.state.borrow_mut().expand_selection();
        if rebuild {
            self.rebuild_rows(cx);
        }
        self.scroll_to_selection();
        cx.notify();
    }

    fn handle_activate(&mut self, _: &Activate, _: &mut Window, cx: &mut Context<Self>) {
        self.activate_selected(true, cx);
    }

    fn handle_init_repository(
        &mut self,
        _: &InitRepository,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.init_repository(cx);
    }

    fn init_repository(&mut self, cx: &mut Context<Self>) {
        let project = self.project.read(cx);
        if project.roots().next().is_some() {
            project.git_store().update(cx, |store, cx| {
                if !store.has_repositories()
                    && matches!(store.repository_discovery(), GitScanState::Ready(()))
                {
                    store.git_init(cx);
                }
            });
        }
    }

    /// 切换指定行（分组 + 路径）的暂存状态：未暂存组 → 暂存，已暂存组 → 取消暂存。
    ///
    /// 复选框点击与空格键共用（交互规范：方法复用，不走 dispatch 合流）。
    /// 完成后 GitStore 自动重扫，Statuses 事件驱动行模型重建。
    fn toggle_staged_for(
        &mut self,
        section: GitSection,
        path: &AbsolutePathBuf,
        cx: &mut Context<Self>,
    ) {
        self.toggle_paths(section, vec![path.clone()], cx);
    }

    /// 空格键：切换选中行的暂存状态。
    fn handle_toggle_staged(
        &mut self,
        _: &ToggleStaged,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = {
            let state = self.state.borrow();
            state.selected_idx().map(|idx| state.rows()[idx].clone())
        };
        let Some(GitRow::Entry(entry)) = row else {
            return;
        };
        self.toggle_staged_for(entry.section, &entry.path, cx);
    }

    fn handle_commit(&mut self, _: &Commit, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(workdir) = self.active_workdir(cx) {
            self.commit_repository(&workdir, window, cx);
        }
    }

    /// 提交按钮和快捷键都使用活动仓库这一唯一目标。
    fn commit_repository(
        &mut self,
        workdir: &AbsolutePathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = self.project.read(cx).git_store();
        if !store.read(cx).has_staged_changes(workdir.as_path()) {
            return;
        }
        let Some(state) = self.commit_states.get_mut(workdir) else {
            return;
        };
        if state.pending_message.is_some() {
            return;
        }
        let message = state.editor.read(cx).text(cx);
        if message.trim().is_empty() {
            let focus = state.editor.read(cx).focus_handle();
            window.focus(&focus, cx);
            return;
        }
        state.pending_message = Some(message.clone());
        store.update(cx, |store, cx| store.commit(workdir.clone(), message, cx));
        cx.notify();
    }

    /// 撤销最近一次提交：成功后 Uncommitted 事件把消息填回对应仓库的编辑器。
    fn handle_uncommit(&mut self, _: &Uncommit, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(workdir) = self.active_workdir(cx) {
            let store = self.project.read(cx).git_store();
            store.update(cx, |store, cx| store.uncommit(workdir, cx));
        }
    }
}

impl EventEmitter<PanelEvent> for VersionControlPanel {}

impl Panel for VersionControlPanel {
    fn icon() -> &'static str {
        "icons/git_branch.svg"
    }
    fn label() -> &'static str {
        "版本控制"
    }
    fn persistent_name() -> &'static str {
        "version-control"
    }

    fn serialized_state(&self, cx: &App) -> Option<Value> {
        let grouping = self.project.read(cx).git_store().read(cx).diff_grouping();
        let order = match grouping.read(cx) {
            DiffGrouping::Tree => "tree",
            DiffGrouping::Role => "role",
        };
        Some(json!({ "grouping": order }))
    }

    fn restore_state(
        &mut self,
        state: Value,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let order = match state.get("grouping").and_then(Value::as_str) {
            Some("tree") => DiffGrouping::Tree,
            Some("role") => DiffGrouping::Role,
            _ => anyhow::bail!("版本控制面板布局缺少有效的分组方式"),
        };
        let grouping = self.project.read(cx).git_store().read(cx).diff_grouping();
        if *grouping.read(cx) != order {
            grouping.write(cx, order);
        }
        Ok(())
    }

    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
    fn activation_focus_handle(&self, _cx: &App) -> FocusHandle {
        self.changes_tree_focus.clone()
    }
}

#[cfg(test)]
#[path = "panel/tests/mod.rs"]
mod tests;
