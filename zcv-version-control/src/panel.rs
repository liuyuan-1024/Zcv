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
use zcv_git::{DiffStat, FileStatus};
use zcv_path::{AbsolutePathBuf, RelativePathBuf, compare_tree_entries};
use zcv_project::{
    AutoFoldDir, DiffGrouping, GitOperationKind, GitScanState, GitStoreEvent, Project,
    ProjectDiffKind, RepositorySnapshot, auto_fold_dirs,
};
use zcv_ui::{ContextMenuHost, PopoverLayer, Scrollbar, TreeRow, TreeState};
use zcv_workspace::{Panel, PanelEvent};

use crate::{
    branch_picker::{BranchPicker, GitBranchAction},
    project_diff::classify::{Role, role},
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

// ═══ 分组与建树纯函数 ═══════════════════════════════════════════

/// 按用户界面顺序持有三类 Git 变更数据，字段顺序就是展示顺序。
///
/// 使用显式字段而不是数组下标，避免存储顺序与界面顺序分离后发生分组错位。
#[derive(Clone, Debug, Default)]
struct GitSections<T> {
    conflict: T,
    staged: T,
    unstaged: T,
}

impl<T> GitSections<T> {
    fn iter(&self) -> impl Iterator<Item = (GitSection, &T)> {
        [
            (GitSection::Conflict, &self.conflict),
            (GitSection::Staged, &self.staged),
            (GitSection::Unstaged, &self.unstaged),
        ]
        .into_iter()
    }

    fn iter_mut(&mut self) -> impl Iterator<Item = (GitSection, &mut T)> {
        [
            (GitSection::Conflict, &mut self.conflict),
            (GitSection::Staged, &mut self.staged),
            (GitSection::Unstaged, &mut self.unstaged),
        ]
        .into_iter()
    }

    fn get_mut(&mut self, section: GitSection) -> &mut T {
        match section {
            GitSection::Conflict => &mut self.conflict,
            GitSection::Staged => &mut self.staged,
            GitSection::Unstaged => &mut self.unstaged,
        }
    }
    fn get(&self, section: GitSection) -> &T {
        match section {
            GitSection::Conflict => &self.conflict,
            GitSection::Staged => &self.staged,
            GitSection::Unstaged => &self.unstaged,
        }
    }
}

/// 按活动仓库构建分组变更树。
///
/// 仓库集合用于确定路径归属：嵌套仓库中的文件只属于最内的仓库，
/// 不会因为父仓库的目录级未跟踪条目串到活动仓库的变更树。
fn build_section_trees<'a>(
    active_workdir: Option<&Path>,
    repositories: impl Iterator<Item = (&'a Path, Option<&'a RepositorySnapshot>)>,
) -> GitSections<Vec<GitTreeNode>> {
    let repositories: Vec<_> = repositories.collect();
    let mut roots = GitSections::default();
    let Some(workdir) = active_workdir else {
        return roots;
    };
    let Some(snapshot) = repositories
        .iter()
        .find(|(path, _)| *path == workdir)
        .and_then(|(_, snapshot)| *snapshot)
    else {
        return roots;
    };
    for (kind, section) in [
        (ProjectDiffKind::Staged, GitSection::Staged),
        (ProjectDiffKind::Unstaged, GitSection::Unstaged),
        (ProjectDiffKind::Conflict, GitSection::Conflict),
    ] {
        for file in
            zcv_project::diff_file_list(kind, Some(workdir), repositories.iter().copied()).files
        {
            let relative = RelativePathBuf::from_path(
                file.path
                    .strip_prefix(workdir)
                    .expect("集合路径必须属于仓库"),
            )
            .expect("仓库路径必须为相对路径");
            let entry = &snapshot.statuses_by_path[&relative];
            let stat = if kind == ProjectDiffKind::Staged {
                entry.staged_diff_stat
            } else {
                entry.unstaged_diff_stat
            };
            insert_entry(
                roots.get_mut(section),
                workdir,
                &relative,
                file.status,
                stat,
            );
        }
    }
    for (_, section_tree) in roots.iter_mut() {
        for node in section_tree.iter_mut() {
            finalize_node(node);
        }
        // 顶层节点与子目录使用同一树形顺序。
        section_tree.sort_by(|a, b| {
            compare_tree_entries((a.path.as_path(), a.is_dir), (b.path.as_path(), b.is_dir))
        });
    }
    roots
}

/// 把一条状态条目插入分组树，合成缺失的中间目录节点。
///
/// 树内路径相对活动仓库工作目录；面板顶部已显示仓库名，目录树不需要重复仓库前缀。
fn insert_entry(
    nodes: &mut Vec<GitTreeNode>,
    workdir: &Path,
    relative: &RelativePathBuf,
    status: FileStatus,
    diff_stat: DiffStat,
) {
    let absolute = AbsolutePathBuf::new(workdir.join(relative.as_path()))
        .expect("Git 状态路径必须解析为绝对路径");
    let key = relative.as_path();
    let mut current = nodes;
    let mut components = key.components().peekable();
    let mut prefix = PathBuf::new();
    while let Some(component) = components.next() {
        let name = component.as_os_str().to_string_lossy().into_owned();
        prefix.push(&name);
        let is_last = components.peek().is_none();
        let node_absolute = if is_last {
            absolute.clone()
        } else {
            AbsolutePathBuf::new(workdir.join(&prefix)).expect("Git 目录路径必须解析为绝对路径")
        };
        if is_last {
            // 叶子：同名节点已存在（路径冲突的理论分支）时更新状态，不覆盖目录结构。
            match current.iter_mut().find(|node| node.name == name) {
                Some(node) => {
                    node.status = Some(status);
                    node.diff_stat = diff_stat;
                }
                None => current.push(GitTreeNode {
                    path: node_absolute,
                    name,
                    is_dir: false,
                    status: Some(status),
                    diff_stat,
                    children: Vec::new(),
                }),
            }
        } else {
            // 先取下标再借用，避免 match 分支里对同一节点列表的连续可变借用。
            if let Some(index) = current.iter().position(|node| node.name == name) {
                current = &mut current[index].children;
            } else {
                current.push(GitTreeNode {
                    path: node_absolute,
                    name,
                    is_dir: true,
                    status: None,
                    diff_stat: DiffStat::default(),
                    children: Vec::new(),
                });
                current = &mut current.last_mut().expect("刚插入的目录节点").children;
            }
        }
    }
}

/// 目录节点聚合子项状态（priority 最高）与 diff 统计（求和），并排序 children。
///
/// 排序规则：目录优先，再按名称自然排序。
fn finalize_node(node: &mut GitTreeNode) {
    if node.is_dir {
        let mut status: Option<FileStatus> = None;
        let mut diff_stat = DiffStat::default();
        for child in &mut node.children {
            finalize_node(child);
            diff_stat.added += child.diff_stat.added;
            diff_stat.deleted += child.diff_stat.deleted;
            if let Some(child_status) = child.status {
                status = Some(match status {
                    Some(current) if current.priority() >= child_status.priority() => current,
                    _ => child_status,
                });
            }
        }
        node.status = status;
        node.diff_stat = diff_stat;
    }
    node.children.sort_by(|a, b| {
        compare_tree_entries((a.path.as_path(), a.is_dir), (b.path.as_path(), b.is_dir))
    });
}

fn count_files(nodes: &[GitTreeNode]) -> usize {
    nodes
        .iter()
        .map(|node| {
            if node.is_dir {
                count_files(&node.children)
            } else {
                1
            }
        })
        .sum()
}

/// 树 → 有序行列表：分组头前置，展开的空组显示一行提示，非空组按 DFS 先序展开；折叠的分区只留标题行。
fn flatten_rows(
    trees: &GitSections<Vec<GitTreeNode>>,
    expanded: &HashSet<(GitSection, AbsolutePathBuf)>,
    collapsed: &HashSet<(GitSection, Option<Role>)>,
    role_root: Option<&Path>,
) -> Vec<GitRow> {
    let mut rows = Vec::new();
    for (section, tree) in trees.iter() {
        let section_collapsed = collapsed.contains(&(section, None));
        rows.push(GitRow::Header {
            section,
            role: None,
            collapsed: section_collapsed,
            file_count: count_files(tree),
            paths: tree.iter().map(|node| node.path.clone()).collect(),
        });
        if !section_collapsed {
            if tree.is_empty() {
                rows.push(GitRow::Empty(section));
            } else if let Some(root) = role_root {
                let mut files = Vec::new();
                collect_role_files(tree, root, &mut files);
                files.sort_by_key(|(role, ..)| *role);
                for group in files.chunk_by(|a, b| a.0 == b.0) {
                    let role = Some(group[0].0);
                    let folded = collapsed.contains(&(section, role));
                    // 分区可按目录暂存，角色只能按本组的精确文件路径暂存，折叠不改变范围。
                    rows.push(GitRow::Header {
                        section,
                        role,
                        collapsed: folded,
                        file_count: group.len(),
                        paths: group.iter().map(|(_, node, _)| node.path.clone()).collect(),
                    });
                    if folded {
                        continue;
                    }
                    for (_, node, relative) in group {
                        rows.push(GitRow::Entry(GitTreeRow {
                            section,
                            path: node.path.clone(),
                            name: relative.display().to_string(),
                            depth: 2,
                            is_dir: false,
                            expanded: false,
                            status: node.status,
                            diff_stat: node.diff_stat,
                        }));
                    }
                }
            } else {
                flatten_nodes(&mut rows, tree, section, 1, expanded);
            }
        }
    }
    rows
}

// 遍历完整变更树，目录的展开状态只影响目录模式。
fn collect_role_files<'a>(
    nodes: &'a [GitTreeNode],
    root: &Path,
    files: &mut Vec<(Role, &'a GitTreeNode, &'a Path)>,
) {
    for node in nodes {
        if node.is_dir {
            collect_role_files(&node.children, root, files);
        } else {
            let relative = node
                .path
                .as_path()
                .strip_prefix(root)
                .expect("文件属于活动仓库");
            files.push((role(relative), node, relative));
        }
    }
}

fn flatten_nodes(
    rows: &mut Vec<GitRow>,
    nodes: &[GitTreeNode],
    section: GitSection,
    depth: usize,
    expanded: &HashSet<(GitSection, AbsolutePathBuf)>,
) {
    for node in nodes {
        // 变更树只包含有变更的路径，因此连续的单子目录可以在行模型中压成一行。
        let (visible_node, folded_name) = if node.is_dir {
            auto_fold_dirs(node, |candidate| {
                expanded.contains(&(section, candidate.path.clone()))
            })
        } else {
            (node, node.name.clone())
        };

        let is_expanded =
            visible_node.is_dir && expanded.contains(&(section, visible_node.path.clone()));
        rows.push(GitRow::Entry(GitTreeRow {
            section,
            path: visible_node.path.clone(),
            name: folded_name,
            depth,
            is_dir: node.is_dir,
            expanded: is_expanded,
            status: visible_node.status,
            diff_stat: visible_node.diff_stat,
        }));
        if is_expanded {
            flatten_nodes(rows, &visible_node.children, section, depth + 1, expanded);
        }
    }
}

/// 收集所有分组树中的目录节点键（分组、绝对路径）。
fn collect_directory_keys(
    trees: &GitSections<Vec<GitTreeNode>>,
) -> HashSet<(GitSection, AbsolutePathBuf)> {
    let mut keys = HashSet::new();
    for (section, tree) in trees.iter() {
        collect_dirs(tree, section, &mut keys);
    }
    keys
}

fn collect_dirs(
    nodes: &[GitTreeNode],
    section: GitSection,
    keys: &mut HashSet<(GitSection, AbsolutePathBuf)>,
) {
    for node in nodes {
        if node.is_dir {
            keys.insert((section, node.path.clone()));
            collect_dirs(&node.children, section, keys);
        }
    }
}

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

// ═══ 内部类型 ════════════════════════════════════════════════════

/// 变更分组。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum GitSection {
    Staged,
    Unstaged,
    Conflict,
}

impl GitSection {
    fn label(self) -> &'static str {
        match self {
            Self::Staged => "已暂存",
            Self::Unstaged => "未暂存",
            Self::Conflict => "冲突",
        }
    }

    fn empty_message(self) -> &'static str {
        match self {
            Self::Staged => "没有已暂存的更改",
            Self::Unstaged => "没有未暂存的更改",
            Self::Conflict => "没有未解决的冲突",
        }
    }
}

impl From<GitSection> for ProjectDiffKind {
    fn from(section: GitSection) -> Self {
        match section {
            GitSection::Staged => Self::Staged,
            GitSection::Unstaged => Self::Unstaged,
            GitSection::Conflict => Self::Conflict,
        }
    }
}

/// 统一行模型：分组头和空分组提示不可选择，只有条目行参与树交互。
#[derive(Clone, Debug)]
enum GitRow {
    Header {
        section: GitSection,
        role: Option<Role>,
        file_count: usize,
        collapsed: bool,
        paths: Rc<[AbsolutePathBuf]>,
    },
    Empty(GitSection),
    Entry(GitTreeRow),
}

/// 变更树行。
#[derive(Clone, Debug)]
struct GitTreeRow {
    /// 所在分组（选中/展开键的一部分；(section, path) 在可见行内唯一）。
    section: GitSection,
    /// 绝对路径（打开回调用）。
    path: AbsolutePathBuf,
    /// 目录模式显示节点名，角色模式显示仓库相对路径。
    name: String,
    depth: usize,
    is_dir: bool,
    expanded: bool,
    /// 文件 = 自身状态；目录 = 该分组子集内后代的聚合。
    status: Option<FileStatus>,
    /// 该分组视角的 diff 统计（目录行 = 子项求和）。
    diff_stat: DiffStat,
}

/// 分组树的节点（含合成目录）。
#[derive(Debug)]
struct GitTreeNode {
    path: AbsolutePathBuf,
    name: String,
    is_dir: bool,
    status: Option<FileStatus>,
    diff_stat: DiffStat,
    children: Vec<GitTreeNode>,
}

impl AutoFoldDir for GitTreeNode {
    fn dir_name(&self) -> &str {
        &self.name
    }

    fn single_dir_child(&self) -> Option<&Self> {
        (self.children.len() == 1 && self.children[0].is_dir).then(|| &self.children[0])
    }
}

impl TreeRow for GitRow {
    fn is_dir(&self) -> bool {
        matches!(self, GitRow::Entry(entry) if entry.is_dir)
    }
    fn depth(&self) -> usize {
        match self {
            GitRow::Entry(entry) => entry.depth,
            GitRow::Header { .. } | GitRow::Empty(_) => 0,
        }
    }
    fn expanded(&self) -> bool {
        matches!(self, GitRow::Entry(entry) if entry.expanded)
    }
}

/// 行 → 选中/展开键（分组头和空分组提示为 None）。
fn row_entry_key(row: &GitRow) -> Option<(GitSection, AbsolutePathBuf)> {
    match row {
        GitRow::Entry(entry) => Some((entry.section, entry.path.clone())),
        GitRow::Header { .. } | GitRow::Empty(_) => None,
    }
}

#[cfg(test)]
#[path = "panel/tests/mod.rs"]
mod tests;
