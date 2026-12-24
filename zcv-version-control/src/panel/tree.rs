use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
};

use zcv_git::{DiffStat, FileStatus};
use zcv_path::{AbsolutePathBuf, RelativePathBuf, compare_tree_entries};
use zcv_project::{AutoFoldDir, ProjectDiffKind, RepositorySnapshot, auto_fold_dirs};
use zcv_ui::TreeRow;

use crate::project_diff::classify::{Role, role};

/// 按用户界面顺序持有三类 Git 变更数据，字段顺序就是展示顺序。
///
/// 使用显式字段而不是数组下标，避免存储顺序与界面顺序分离后发生分组错位。
#[derive(Clone, Debug, Default)]
pub(super) struct GitSections<T> {
    pub(super) conflict: T,
    pub(super) staged: T,
    pub(super) unstaged: T,
}

impl<T> GitSections<T> {
    pub(super) fn iter(&self) -> impl Iterator<Item = (GitSection, &T)> {
        [
            (GitSection::Conflict, &self.conflict),
            (GitSection::Staged, &self.staged),
            (GitSection::Unstaged, &self.unstaged),
        ]
        .into_iter()
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = (GitSection, &mut T)> {
        [
            (GitSection::Conflict, &mut self.conflict),
            (GitSection::Staged, &mut self.staged),
            (GitSection::Unstaged, &mut self.unstaged),
        ]
        .into_iter()
    }

    pub(super) fn get_mut(&mut self, section: GitSection) -> &mut T {
        match section {
            GitSection::Conflict => &mut self.conflict,
            GitSection::Staged => &mut self.staged,
            GitSection::Unstaged => &mut self.unstaged,
        }
    }

    pub(super) fn get(&self, section: GitSection) -> &T {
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
pub(super) fn build_section_trees<'a>(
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
pub(super) fn flatten_rows(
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
pub(super) fn collect_directory_keys(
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

/// 变更分组。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum GitSection {
    Staged,
    Unstaged,
    Conflict,
}

impl GitSection {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Staged => "已暂存",
            Self::Unstaged => "未暂存",
            Self::Conflict => "冲突",
        }
    }

    pub(super) fn empty_message(self) -> &'static str {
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
pub(super) enum GitRow {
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
pub(super) struct GitTreeRow {
    /// 所在分组（选中/展开键的一部分；(section, path) 在可见行内唯一）。
    pub(super) section: GitSection,
    /// 绝对路径（打开回调用）。
    pub(super) path: AbsolutePathBuf,
    /// 目录模式显示节点名，角色模式显示仓库相对路径。
    pub(super) name: String,
    pub(super) depth: usize,
    pub(super) is_dir: bool,
    pub(super) expanded: bool,
    /// 文件 = 自身状态；目录 = 该分组子集内后代的聚合。
    pub(super) status: Option<FileStatus>,
    /// 该分组视角的 diff 统计（目录行 = 子项求和）。
    pub(super) diff_stat: DiffStat,
}

/// 分组树的节点（含合成目录）。
#[derive(Debug)]
pub(super) struct GitTreeNode {
    pub(super) path: AbsolutePathBuf,
    pub(super) name: String,
    pub(super) is_dir: bool,
    pub(super) status: Option<FileStatus>,
    pub(super) diff_stat: DiffStat,
    pub(super) children: Vec<GitTreeNode>,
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
pub(super) fn row_entry_key(row: &GitRow) -> Option<(GitSection, AbsolutePathBuf)> {
    match row {
        GitRow::Entry(entry) => Some((entry.section, entry.path.clone())),
        GitRow::Header { .. } | GitRow::Empty(_) => None,
    }
}
