use std::{collections::HashSet, path::Path, rc::Rc};

use zcv_git::{DiffStat, FileStatus};
use zcv_path::{AbsolutePathBuf, RelativePathBuf, compare_tree_entries};
use zcv_project::{AutoFoldDir, ProjectDiffKind, RepositorySnapshot, auto_fold_dirs};
use zcv_ui::TreeRow;

use crate::project_diff::classify::{Role, role};

pub(super) struct SectionTree {
    kind: ProjectDiffKind,
    roots: Vec<GitTreeNode>,
    file_count: usize,
}

/// 按活动仓库构建分组变更树。
///
/// 仓库集合用于确定路径归属：嵌套仓库中的文件只属于最内的仓库，
/// 不会因为父仓库的目录级未跟踪条目串到活动仓库的变更树。
pub(super) fn build_section_trees<'a>(
    active_workdir: Option<&Path>,
    repositories: impl Iterator<Item = (&'a Path, Option<&'a RepositorySnapshot>)>,
) -> [SectionTree; 3] {
    let repositories: Vec<_> = repositories.collect();
    let active = repositories
        .iter()
        .copied()
        .find(|(path, _)| Some(*path) == active_workdir);

    [
        ProjectDiffKind::Conflict,
        ProjectDiffKind::Staged,
        ProjectDiffKind::Unstaged,
    ]
    .map(|kind| {
        let Some((workdir, Some(snapshot))) = active else {
            return SectionTree {
                kind,
                roots: Vec::new(),
                file_count: 0,
            };
        };
        let files =
            zcv_project::diff_file_list(kind, Some(workdir), repositories.iter().copied()).files;
        let file_count = files.len();
        let mut roots = Vec::new();
        for file in files {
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
            insert_entry(&mut roots, workdir, &relative, file.status, stat);
        }
        SectionTree {
            kind,
            roots,
            file_count,
        }
    })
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
    let mut current = nodes;
    let mut components = relative.as_path().components().peekable();
    let mut prefix = workdir.to_path_buf();
    while let Some(component) = components.next() {
        prefix.push(component);
        let is_dir = components.peek().is_some();
        // 完整文件路径的排序不能决定校对等价的同级目录顺序，按节点自身的路径定位。
        let index = match current.binary_search_by(|node| {
            compare_tree_entries((node.path.as_path(), node.is_dir), (&prefix, is_dir))
        }) {
            Ok(index) => index,
            Err(index) => {
                current.insert(
                    index,
                    GitTreeNode {
                        path: AbsolutePathBuf::new(prefix.clone())
                            .expect("Git 状态路径必须为绝对路径"),
                        name: component.as_os_str().to_string_lossy().into_owned(),
                        is_dir,
                        status,
                        diff_stat: DiffStat::default(),
                        children: Vec::new(),
                    },
                );
                index
            }
        };
        let node = &mut current[index];
        if status.priority() > node.status.priority() {
            node.status = status;
        }
        node.diff_stat.added += diff_stat.added;
        node.diff_stat.deleted += diff_stat.deleted;
        current = &mut node.children;
    }
}

/// 树 → 有序行列表：分组头前置，展开的空组显示一行提示，非空组按 DFS 先序展开；折叠的分区只留标题行。
pub(super) fn flatten_rows(
    trees: &[SectionTree],
    expanded: &HashSet<(ProjectDiffKind, AbsolutePathBuf)>,
    collapsed: &HashSet<(ProjectDiffKind, Option<Role>)>,
    role_root: Option<&Path>,
) -> Vec<GitRow> {
    let mut rows = Vec::new();
    for group in trees {
        let section = group.kind;
        let tree = &group.roots;
        let section_collapsed = collapsed.contains(&(section, None));
        rows.push(GitRow::Header {
            section,
            role: None,
            collapsed: section_collapsed,
            file_count: group.file_count,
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
    section: ProjectDiffKind,
    depth: usize,
    expanded: &HashSet<(ProjectDiffKind, AbsolutePathBuf)>,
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
    trees: &[SectionTree],
) -> HashSet<(ProjectDiffKind, AbsolutePathBuf)> {
    let mut keys = HashSet::new();
    for group in trees {
        collect_dirs(&group.roots, group.kind, &mut keys);
    }
    keys
}

fn collect_dirs(
    nodes: &[GitTreeNode],
    section: ProjectDiffKind,
    keys: &mut HashSet<(ProjectDiffKind, AbsolutePathBuf)>,
) {
    for node in nodes {
        if node.is_dir {
            keys.insert((section, node.path.clone()));
            collect_dirs(&node.children, section, keys);
        }
    }
}

/// 统一行模型：分组头和空分组提示不可选择，只有条目行参与树交互。
#[derive(Clone, Debug)]
pub(super) enum GitRow {
    Header {
        section: ProjectDiffKind,
        role: Option<Role>,
        file_count: usize,
        collapsed: bool,
        paths: Rc<[AbsolutePathBuf]>,
    },
    Empty(ProjectDiffKind),
    Entry(GitTreeRow),
}

/// 变更树行。
#[derive(Clone, Debug)]
pub(super) struct GitTreeRow {
    /// 所在分组（选中/展开键的一部分；(section, path) 在可见行内唯一）。
    pub(super) section: ProjectDiffKind,
    /// 绝对路径（打开回调用）。
    pub(super) path: AbsolutePathBuf,
    /// 目录模式显示节点名，角色模式显示仓库相对路径。
    pub(super) name: String,
    pub(super) depth: usize,
    pub(super) is_dir: bool,
    pub(super) expanded: bool,
    /// 文件 = 自身状态；目录 = 该分组子集内后代的聚合。
    pub(super) status: FileStatus,
    /// 该分组视角的 diff 统计（目录行 = 子项求和）。
    pub(super) diff_stat: DiffStat,
}

/// 分组树的节点（含合成目录）。
#[derive(Debug)]
struct GitTreeNode {
    path: AbsolutePathBuf,
    name: String,
    is_dir: bool,
    status: FileStatus,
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
pub(super) fn row_entry_key(row: &GitRow) -> Option<(ProjectDiffKind, AbsolutePathBuf)> {
    match row {
        GitRow::Entry(entry) => Some((entry.section, entry.path.clone())),
        GitRow::Header { .. } | GitRow::Empty(_) => None,
    }
}
