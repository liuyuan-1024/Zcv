//! 已暂存/未暂存变更的多文件编辑器。
//!
//! GitStore 的状态快照决定文件集合，Project/BufferStore 继续拥有真实文件文档，MultiBuffer 只组合这些文档。
//! 点击版本管理条目时按分组复用对应 Item 并定位文件，不为 Git 状态建立界面侧副本。

use std::{
    any::TypeId,
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use futures::{StreamExt, stream};
use futures_lite::future::yield_now;
use gpui::{
    AnyElement, AnyEntity, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    ParentElement, Render, SharedString, Styled, Subscription, Task, WeakEntity, Window, div,
    prelude::*,
};
use zcv_actions::{DeployFind, DeployReplace};
use zcv_buffer_diff::{BufferDiff, BufferDiffEvent, BufferDiffInput, diff_line_boundary};
use zcv_editor::{
    DiffHunkDelegate, Editor, EditorEvent, EditorHunk, FileDisplay, FileDisplayContent,
    FileDisplayEntry, HunkControlTarget,
};
use zcv_git::{ConflictChoice, FileStatus, GitHunkOperation, GitRevision, StatusCode};
use zcv_language::{LanguageBuffer, LanguageBufferEvent};
use zcv_multi_buffer::{
    DiffExcerptRanges, DiffFile, DiffHunkSource, ExcerptLocation, ExcerptRange, MultiBuffer,
};
use zcv_path::{AbsolutePathBuf, compare_tree_entries};
use zcv_project::{
    ConflictSet, ConflictSetSnapshot, FileSaveConflictPolicy, GitStoreEvent, Project,
};
use zcv_search::{SearchBar, SearchBarBinding, SearchBarConfig, SearchBarPresentation};
use zcv_text::{BufferId, ByteOffset, Snapshot, TextRange};
use zcv_theme::{color, scale};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Checkbox, SvgIcon};
use zcv_workspace::{
    DefaultPage, Item, ItemEvent, ItemHandle, SearchableItemHandle, SerializedItemProvider,
    SerializedPaneItem, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView, Workspace,
};
const PROJECT_DIFF_SERIALIZED_KIND: &str = "project-diff";
const DIFF_CONTEXT_LINES: usize = 2;
const MAX_CONCURRENT_BUFFER_LOADS: usize = 16;

#[derive(Clone)]
struct GitChangeFile {
    path: PathBuf,
    status: FileStatus,
}

/// 内容装配结果独立于 Git 文件成员关系；文本投影就绪后才允许交互。
#[derive(Clone, Debug, PartialEq, Eq)]
enum FileContent {
    Loading,
    Text,
    Unsupported,
    Failed(String),
}

struct DiffFileSubscription {
    diff: Entity<BufferDiff>,
    _subscription: Subscription,
}

struct ConflictFileSubscription {
    source: Entity<LanguageBuffer>,
    set: Entity<ConflictSet>,
    _subscription: Subscription,
}

struct ProjectDiffHunkDelegate {
    view: WeakEntity<DiffView>,
}

impl ProjectDiffHunkDelegate {
    fn render_conflict_controls(
        &self,
        block: &EditorHunk,
        row: usize,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let (path, conflict_index) = block.id.rsplit_once('\n')?;
        let conflict_index = conflict_index.parse::<usize>().ok()?;
        let path = PathBuf::from(path);
        let colors = *color::current(cx);
        let controls = div()
            .flex()
            .items_center()
            .gap(scale::S2)
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(colors.border)
            .bg(colors.editor_background);
        let make_button = |id: String, label: &'static str, choice: ConflictChoice| {
            let view_for_click = self.view.clone();
            let path = path.clone();
            Button::text(id, label)
                .size(ButtonSize::Medium)
                .on_click(move |_, _, cx| {
                    if let Some(view) = view_for_click.upgrade() {
                        view.update(cx, |view, cx| {
                            view.resolve_conflict_for_path(&path, conflict_index, choice, cx)
                        });
                    }
                })
                .into_any_element()
        };
        Some(
            controls
                .child(make_button(
                    format!("project-conflict-ours-{row}"),
                    "保留当前内容",
                    ConflictChoice::Ours,
                ))
                .child(make_button(
                    format!("project-conflict-theirs-{row}"),
                    "保留传入内容",
                    ConflictChoice::Theirs,
                ))
                .child(make_button(
                    format!("project-conflict-both-{row}"),
                    "保留双方内容",
                    ConflictChoice::Both,
                ))
                .into_any_element(),
        )
    }
}

impl DiffHunkDelegate for ProjectDiffHunkDelegate {
    fn render_hunk_controls(
        &self,
        target: &HunkControlTarget,
        row: usize,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let HunkControlTarget::Editor(hunk) = target else {
            let HunkControlTarget::Diff(diff) = target else {
                return None;
            };
            return Some(self.render_diff_hunk_controls(row, diff, cx));
        };
        self.render_conflict_controls(hunk, row, cx)
    }

    fn render_file_header_controls(
        &self,
        path: &Path,
        sticky: bool,
        row: usize,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let view = self.view.upgrade()?;
        let (kind, is_dirty, path) = {
            let view = view.read(cx);
            let is_dirty = view.diff_subscriptions.values().any(|subscription| {
                let diff = subscription.diff.read(cx);
                diff.path() == path && diff.working().read(cx).is_dirty()
            });
            (view.kind, is_dirty, path.to_path_buf())
        };
        if is_dirty {
            return Some(
                SvgIcon::new("icons/circle.svg")
                    .color(color::current(cx).icon_accent)
                    .label("未保存修改")
                    .into_any_element(),
            );
        }
        if kind == ProjectDiffKind::Conflict {
            return None;
        }
        let checked = kind == ProjectDiffKind::Staged;
        let view_for_click = self.view.clone();
        Some(
            Checkbox::new(
                format!(
                    "project-diff-header-staged-{sticky}-{row}-{}",
                    path.display()
                ),
                checked,
            )
            .tooltip(if checked { "取消暂存" } else { "暂存" })
            .on_click(move |_window, cx| {
                if let Some(view) = view_for_click.upgrade() {
                    view.update(cx, |view, cx| {
                        let operation = if checked {
                            GitHunkOperation::Unstage
                        } else {
                            GitHunkOperation::Stage
                        };
                        view.toggle_file_staged(&path, operation, cx);
                    });
                }
            })
            .into_any_element(),
        )
    }
}

impl ProjectDiffHunkDelegate {
    fn render_diff_hunk_controls(
        &self,
        row: usize,
        hunk_source: &DiffHunkSource,
        cx: &mut App,
    ) -> AnyElement {
        let Some(view) = self.view.upgrade() else {
            return div().into_any_element();
        };
        let (kind, is_created_file) = {
            let view = view.read(cx);
            let Some(subscription) = view.diff_subscriptions.get(&hunk_source.buffer_id) else {
                return div().into_any_element();
            };
            (view.kind, subscription.diff.read(cx).is_created())
        };
        let colors = *color::current(cx);
        let controls = div()
            .flex()
            .items_center()
            .gap(scale::S2)
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(colors.border)
            .bg(colors.editor_background);

        match kind {
            ProjectDiffKind::Conflict => div().into_any_element(),
            ProjectDiffKind::Unstaged => {
                let stage_view = self.view.clone();
                let stage_hunk = hunk_source.clone();
                let restore_view = self.view.clone();
                let restore_hunk = hunk_source.clone();
                controls
                    .child(
                        Button::text(("stage-hunk", row), "暂存")
                            .size(ButtonSize::Medium)
                            .label("暂存此变更块")
                            .on_click(move |_event, _window, cx| {
                                let _ = stage_view.update(cx, |view, cx| {
                                    view.apply_hunk_action(
                                        stage_hunk.clone(),
                                        GitHunkOperation::Stage,
                                        cx,
                                    );
                                });
                            }),
                    )
                    .child(
                        Button::text(("restore-hunk", row), "重做")
                            .size(ButtonSize::Medium)
                            .label(if is_created_file {
                                "新建文件不能重做单个变更块"
                            } else {
                                "用暂存区内容重做此变更块"
                            })
                            .disabled(is_created_file)
                            .on_click(move |_event, _window, cx| {
                                let _ = restore_view.update(cx, |view, cx| {
                                    view.apply_hunk_action(
                                        restore_hunk.clone(),
                                        GitHunkOperation::Restore,
                                        cx,
                                    );
                                });
                            }),
                    )
                    .into_any_element()
            }
            ProjectDiffKind::Staged => {
                let unstage_view = self.view.clone();
                let unstage_hunk = hunk_source.clone();
                controls
                    .child(
                        Button::text(("unstage-hunk", row), "取消暂存")
                            .size(ButtonSize::Medium)
                            .label("取消暂存此变更块")
                            .on_click(move |_event, _window, cx| {
                                let _ = unstage_view.update(cx, |view, cx| {
                                    view.apply_hunk_action(
                                        unstage_hunk.clone(),
                                        GitHunkOperation::Unstage,
                                        cx,
                                    );
                                });
                            }),
                    )
                    .into_any_element()
            }
        }
    }
}

/// 版本管理面板分组对应的比较范围。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProjectDiffKind {
    Staged,
    Unstaged,
    Conflict,
}

impl ProjectDiffKind {
    fn base_revision(self) -> GitRevision {
        match self {
            Self::Staged => GitRevision::Head,
            Self::Unstaged => GitRevision::Index,
            Self::Conflict => GitRevision::Index,
        }
    }

    pub(crate) fn includes(self, status: FileStatus) -> bool {
        match self {
            Self::Staged => status.has_staged(),
            Self::Unstaged => status.has_unstaged(),
            Self::Conflict => matches!(status, FileStatus::Unmerged),
        }
    }

    fn is_deleted(self, status: FileStatus) -> bool {
        matches!(
            (self, status),
            (
                Self::Staged,
                FileStatus::Tracked {
                    index_status: StatusCode::Deleted,
                    ..
                },
            ) | (
                Self::Unstaged,
                FileStatus::Tracked {
                    worktree_status: StatusCode::Deleted,
                    ..
                },
            )
        )
    }

    fn title(self) -> &'static str {
        match self {
            Self::Staged => "已暂存更改",
            Self::Unstaged => "未暂存更改",
            Self::Conflict => "冲突解决",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Staged => "icons/lock.svg",
            Self::Unstaged => "icons/diff.svg",
            Self::Conflict => "icons/warning.svg",
        }
    }

    fn serialized_name(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Unstaged => "unstaged",
            Self::Conflict => "conflict",
        }
    }

    fn from_serialized_name(name: &str) -> Option<Self> {
        match name {
            "staged" => Some(Self::Staged),
            "unstaged" => Some(Self::Unstaged),
            "conflict" => Some(Self::Conflict),
            _ => None,
        }
    }
}

#[derive(Clone)]
enum DiffViewEvent {
    Editor(EditorEvent),
    RepositoryChanged,
    SelectionChanged,
}

struct DiffView {
    kind: ProjectDiffKind,
    project: Entity<Project>,
    empty_focus: FocusHandle,
    editor: Entity<Editor>,
    multi_buffer: Entity<MultiBuffer>,
    files: Vec<GitChangeFile>,
    selected_path: Option<PathBuf>,
    pending_path: Option<PathBuf>,
    contents: HashMap<PathBuf, FileContent>,
    /// 投影退出后仍持有未保存的真实文档，直到保存完成或视图关闭。
    retained_documents: HashMap<BufferId, (Entity<LanguageBuffer>, Subscription)>,
    revision_load_task: Option<Task<()>>,
    /// 按工作区 Buffer 身份拥有 diff 订阅，控件与文件头共享此领域入口。
    diff_subscriptions: HashMap<BufferId, DiffFileSubscription>,
    conflict_files: HashMap<PathBuf, ConflictFileSubscription>,
    /// 本差异视图的搜索会话：查询、匹配选项、可见性与替换开关由它唯一持有。
    search_bar: Entity<SearchBar>,
    _subscriptions: Vec<Subscription>,
}

/// 项目差异的工具栏视图。
///
/// 作为 Pane 工具项存在：活动 Item 是本差异视图时显示文件操作和集合搜索，否则隐藏；
/// 搜索目标解析为差异视图暴露的内层编辑器。
pub(crate) struct ProjectDiffToolbar {
    active_view: Option<Entity<DiffView>>,
    binding: SearchBarBinding,
    subscription: Option<Subscription>,
}

impl ProjectDiffToolbar {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|toolbar, cx| toolbar.binding.clear(cx))
            .detach();
        Self {
            active_view: None,
            binding: SearchBarBinding::default(),
            subscription: None,
        }
    }
}

impl ProjectDiffToolbar {
    fn sync_binding(&mut self, window: &mut Window, cx: &mut Context<Self>) -> ToolbarItemLocation {
        let active = self.active_view.as_ref().and_then(|view| {
            let target = view.read(cx).as_searchable(view, cx)?.downgrade();
            Some((view.read(cx).search_bar.clone(), target))
        });
        self.binding.set_active(active, window, cx);
        if self.active_view.is_some() {
            ToolbarItemLocation::PrimaryRight
        } else {
            ToolbarItemLocation::Hidden
        }
    }
}

impl EventEmitter<ToolbarItemEvent> for ProjectDiffToolbar {}

impl ToolbarItemView for ProjectDiffToolbar {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ToolbarItemLocation {
        self.active_view = item.and_then(|item| item.act_as::<DiffView>(cx));
        self.subscription = self.active_view.as_ref().map(|view| {
            cx.observe_in(view, window, |toolbar, _, window, cx| {
                let location = toolbar.sync_binding(window, cx);
                cx.emit(ToolbarItemEvent::ChangeLocation(location));
                cx.notify();
            })
        });
        self.sync_binding(window, cx)
    }
}

impl Render for ProjectDiffToolbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.active_view.clone() else {
            return div().into_any_element();
        };
        let folding =
            zcv_editor::file_folding_button("project-diff-expansion", &view.read(cx).editor, cx);
        // 重做全部属于未暂存集合的文件操作。
        let external = (view.read(cx).kind == ProjectDiffKind::Unstaged).then(|| {
            let weak = view.downgrade();
            Button::text("project-diff-operation", "重做全部")
                .size(ButtonSize::Loose)
                .style(ButtonStyle::Solid)
                .label("双击还原所有未暂存修改")
                .on_click(move |event, _, cx| {
                    // 危险操作：仅鼠标双击确认，单击不生效。
                    if !matches!(event, gpui::ClickEvent::Mouse(event) if event.down.click_count >= 2)
                    {
                        return;
                    }
                    if let Some(view) = weak.upgrade() {
                        view.update(cx, |view, cx| view.restore_all(cx));
                    }
                })
                .into_any_element()
        });
        let search_bar = view.read(cx).search_bar.clone();
        div()
            .debug_selector(|| "project-diff-file-tools".into())
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .gap(scale::S6)
            .child(folding)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .debug_selector(|| "collection-search-region".into())
                    .child(search_bar.update(cx, |bar, cx| bar.render(window, cx))),
            )
            .children(external)
            .into_any_element()
    }
}

impl DiffView {
    fn resolve_conflict_for_path(
        &mut self,
        path: &Path,
        conflict_index: usize,
        choice: ConflictChoice,
        cx: &mut Context<Self>,
    ) {
        let result = self.project.update(cx, |project, cx| {
            project.resolve_conflict(path, conflict_index, choice, cx)
        });
        if let Err(error) = result {
            cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                "保存冲突解决结果失败：{error:#}"
            ))));
            return;
        }
        self.sync_conflict_projection(cx);
        cx.notify();
    }

    /// 重做全部文件：先按文件聚合、解析出全部源 hunk，再逐个文件一次性提交。
    ///
    /// 逐个 hunk 应用会因投影重建让后续 hunk 的显示坐标失配，且同一文件的 pending 会互相覆盖，结果只重做了第一个文件的一部分。
    fn restore_all(&mut self, cx: &mut Context<Self>) {
        let grouped = self
            .diff_subscriptions
            .values()
            .filter_map(|subscription| {
                let diff = subscription.diff.read(cx);
                // 新增文件没有可还原的旧侧内容，重做会清空文件。
                if diff.is_created() {
                    return None;
                }
                let ranges = diff
                    .snapshot()
                    .visible_hunks(&diff.working().read(cx).text_snapshot())
                    .iter()
                    .map(|hunk| hunk.buffer_range.clone())
                    .collect::<Vec<_>>();
                Some((subscription.diff.clone(), ranges))
            })
            .collect::<Vec<_>>();
        for (diff, ranges) in grouped {
            let Some(operations) = diff.read(cx).operations() else {
                continue;
            };
            if operations.supports_restore() {
                operations.restore(diff, ranges, cx);
            }
        }
    }

    fn new(kind: ProjectDiffKind, project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        let weak_view = cx.weak_entity();
        let empty_focus = cx.focus_handle();
        let multi_buffer = match kind {
            ProjectDiffKind::Staged => cx.new(MultiBuffer::empty_tree_ordered_read_only),
            ProjectDiffKind::Unstaged | ProjectDiffKind::Conflict => {
                cx.new(MultiBuffer::empty_tree_ordered)
            }
        };
        let editor = cx.new(|cx| {
            let mut editor = Editor::for_multi_buffer(multi_buffer.clone(), cx);
            editor.set_diff_hunks_expanded_by_default(true, cx);
            editor.set_diff_hunk_delegate(
                Some(Arc::new(ProjectDiffHunkDelegate {
                    view: weak_view.clone(),
                })),
                cx,
            );
            editor
        });
        let git_store = project.read(cx).git_store();
        let subscriptions = vec![
            // diff hunk 在后台完成后由 MultiBuffer 重新物化 excerpts；
            // 此时重试待定位路径，避免首次点击只能停在默认的第一个文件，第二次点击才生效。
            cx.observe(&multi_buffer, |view, _, cx| view.sync_file_display(cx)),
            cx.subscribe(&editor, |view, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::SelectionsChanged) && view.pending_path.is_none() {
                    let path = view.editor.read(cx).active_file_block_path(cx).or_else(|| {
                        view.editor
                            .read(cx)
                            .excerpt_location(cx)
                            .map(|location| location.path)
                    });
                    if let Some(path) = path
                        && view.files.iter().any(|file| file.path == path)
                        && view.selected_path.as_ref() != Some(&path)
                    {
                        view.selected_path = Some(path);
                        cx.emit(DiffViewEvent::SelectionChanged);
                        cx.notify();
                    }
                }
                cx.emit(DiffViewEvent::Editor(event.clone()));
            }),
            // 展开状态变化由 MultiBuffer 自己按文件重物化并推显示链；视图只需跟随重绘，不再整体重建投影。
            cx.subscribe(&editor, |_view, _, event: &EditorEvent, cx| match event {
                EditorEvent::DiffHunksExpandedChanged | EditorEvent::BufferFoldChanged => {
                    cx.notify()
                }
                EditorEvent::DocumentChanged
                | EditorEvent::SelectionsChanged
                | EditorEvent::Edited { .. }
                | EditorEvent::PathChanged
                | EditorEvent::DirtyChanged
                | EditorEvent::OpenExcerptsRequested { .. }
                | EditorEvent::Error(_) => {}
            }),
            cx.subscribe(&git_store, |view, _, event, cx| match event {
                GitStoreEvent::Repositories | GitStoreEvent::Statuses | GitStoreEvent::Head => {
                    if matches!(event, GitStoreEvent::Head) {
                        // HEAD 变化后旧 hunk 的旧侧坐标空间失效：按默认策略重置展开状态，避免新 diff 按失效的行号误迁移状态。
                        view.editor
                            .update(cx, |editor, cx| editor.reset_diff_hunk_expansion_state(cx));
                    }
                    view.refresh_files(cx);
                }
                GitStoreEvent::RevisionSupportChanged | GitStoreEvent::ActiveRepositoryChanged => {
                    if matches!(event, GitStoreEvent::ActiveRepositoryChanged) {
                        view.reset_projection_for_repository_change(cx);
                    }
                    view.refresh_files(cx);
                }
                GitStoreEvent::HunkOperationFailed(message) => {
                    cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                        "变更块操作失败：{message}"
                    ))));
                }
                GitStoreEvent::JobsUpdated
                | GitStoreEvent::Committed(_)
                | GitStoreEvent::CommitFailed(_, _)
                | GitStoreEvent::Uncommitted(_, _)
                | GitStoreEvent::UncommitFailed(_, _)
                | GitStoreEvent::PathOperationFailed(_)
                | GitStoreEvent::RevisionLoadFailed(_)
                | GitStoreEvent::StatusScanFailed(_)
                | GitStoreEvent::RepositoryDiscoveryChanged => {}
            }),
        ];
        let language_registry = project.read(cx).language_registry();
        let mut view = Self {
            kind,
            project,
            empty_focus,
            editor,
            multi_buffer,
            files: Vec::new(),
            selected_path: None,
            pending_path: None,
            contents: HashMap::new(),
            retained_documents: HashMap::new(),
            revision_load_task: None,
            diff_subscriptions: HashMap::default(),
            conflict_files: HashMap::default(),
            search_bar: cx.new(move |cx| {
                SearchBar::new(
                    SearchBarConfig {
                        id_prefix: "project-diff",
                        key_context: "ProjectDiffSearchBar",
                        query_placeholder: "搜索...",
                        replace_placeholder: "替换为...",
                        presentation: SearchBarPresentation::Persistent,
                    },
                    language_registry,
                    cx,
                )
            }),
            _subscriptions: subscriptions,
        };
        view.refresh_files(cx);
        view
    }

    /// 活动仓库切换时，旧仓库的投影、订阅与待定位路径都不再属于当前视图。
    ///
    /// 不同仓库可能存在相同的相对路径，不能依赖显示路径判断旧投影是否仍可见；
    /// 这里先整体清除本视图拥有的投影，再由 refresh_files 从新仓库重建。
    fn reset_projection_for_repository_change(&mut self, cx: &mut Context<Self>) {
        self.retain_dirty_documents(cx);
        self.revision_load_task = None;
        self.selected_path = None;
        self.pending_path = None;
        self.contents.clear();
        self.editor.update(cx, |editor, cx| {
            editor.set_file_display(FileDisplay::multiple(Vec::new()), cx)
        });
        self.editor
            .update(cx, |editor, cx| editor.reset_diff_hunk_expansion_state(cx));
        if self.kind == ProjectDiffKind::Conflict {
            self.conflict_files.clear();
            self.multi_buffer.update(cx, |buffer, cx| buffer.clear(cx));
            self.editor
                .update(cx, |editor, cx| editor.set_editor_hunks(Vec::new(), cx));
        } else {
            self.diff_subscriptions.clear();
            self.editor.update(cx, |editor, cx| {
                editor.clear_diffs(cx);
            });
        }
        cx.emit(DiffViewEvent::RepositoryChanged);
    }

    /// 从 GitStore 权威快照重建文件集合；真实内容始终复用 Project 的文档实体。
    fn refresh_files(&mut self, cx: &mut Context<Self>) {
        let git_store = self.project.read(cx).git_store();
        let changed = {
            let store = git_store.read(cx);
            let mut changed = store
                .active_repository_workdir()
                .map(|workdir| {
                    store
                        .statuses_for_repository(workdir)
                        .filter(|(_, entry)| self.kind.includes(entry.status))
                        .map(|(relative, entry)| GitChangeFile {
                            path: workdir.join(relative.as_path()),
                            status: entry.status,
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            changed.sort_by(|left, right| {
                compare_tree_entries((&left.path, false), (&right.path, false))
            });
            changed
        };

        self.retain_dirty_documents(cx);
        self.revision_load_task = None;
        self.files = changed;
        self.contents = self
            .files
            .iter()
            .map(|file| (file.path.clone(), FileContent::Loading))
            .collect();
        if self
            .selected_path
            .as_ref()
            .is_none_or(|path| !self.contents.contains_key(path))
        {
            self.selected_path = self.files.first().map(|file| file.path.clone());
        }
        self.pending_path = self.selected_path.clone();
        cx.emit(DiffViewEvent::SelectionChanged);
        cx.notify();
        let visible_source_paths = self
            .files
            .iter()
            .map(|file| file.path.clone())
            .collect::<HashSet<_>>();
        self.diff_subscriptions.retain(|_, subscription| {
            visible_source_paths.contains(subscription.diff.read(cx).path())
        });

        if self.kind == ProjectDiffKind::Conflict {
            self.sync_conflict_projection(cx);
        } else {
            self.sync_projection_paths(cx);
        }
        self.sync_file_display(cx);
        self.load_revision_text_in_order(cx);
    }

    /// 状态刷新时移除消失的文件；未挂接文件由有界加载任务按路径加入。
    fn sync_projection_paths(&mut self, cx: &mut Context<Self>) {
        let visible = {
            let project = self.project.read(cx);
            self.files
                .iter()
                .map(|file| {
                    project
                        .relative_display_path(&file.path)
                        .unwrap_or(&file.path)
                        .to_path_buf()
                })
                .collect::<HashSet<_>>()
        };
        let attached = self.editor.read(cx).diff_paths(cx);
        for path in attached {
            if !visible.contains(&path) {
                self.editor.update(cx, |editor, cx| {
                    editor.remove_diff(&path, cx);
                });
            }
        }
    }

    /// Git 状态决定文件集合；冲突范围快照决定各文件可见窗口。
    fn sync_conflict_projection(&mut self, cx: &mut Context<Self>) {
        self.retain_dirty_documents(cx);
        let attached = self.multi_buffer.update(cx, |buffer, cx| {
            buffer.snapshot(cx).excerpts().fold(
                HashMap::<PathBuf, Vec<_>>::new(),
                |mut paths, excerpt| {
                    paths
                        .entry(excerpt.display_path().to_path_buf())
                        .or_default()
                        .push((
                            excerpt.path().to_path_buf(),
                            excerpt.buffer_id(),
                            excerpt.source_range(),
                        ));
                    paths
                },
            )
        });
        let visible_files = self
            .files
            .iter()
            .map(|file| file.path.clone())
            .collect::<HashSet<_>>();
        let visible_display_paths = {
            let project = self.project.read(cx);
            self.files
                .iter()
                .map(|file| {
                    project
                        .relative_display_path(&file.path)
                        .unwrap_or(&file.path)
                        .to_path_buf()
                })
                .collect::<HashSet<_>>()
        };
        self.conflict_files
            .retain(|path, _| visible_files.contains(path));
        for (display_path, excerpts) in &attached {
            if !visible_display_paths.contains(display_path) {
                self.multi_buffer.update(cx, |buffer, cx| {
                    buffer.remove_excerpts_for_path(&excerpts[0].0, cx);
                });
            }
        }
        for file in &self.files {
            let Some(subscription) = self.conflict_files.get(&file.path) else {
                continue;
            };
            let Some(conflicts) = subscription.set.read(cx).snapshot() else {
                continue;
            };
            if conflicts.text().version() != subscription.source.read(cx).text_snapshot().version()
            {
                continue;
            }
            let windows = conflict_excerpt_windows(&conflicts, DIFF_CONTEXT_LINES);
            let display_path = self
                .project
                .read(cx)
                .relative_display_path(&file.path)
                .unwrap_or(&file.path)
                .to_path_buf();
            let current = attached.get(&display_path);
            if windows.is_empty() {
                if let Some(current) = current {
                    self.multi_buffer.update(cx, |buffer, cx| {
                        buffer.remove_excerpts_for_path(&current[0].0, cx);
                    });
                }
                continue;
            }
            let excerpts = windows
                .into_iter()
                .map(|lines| {
                    ExcerptRange::line_range(subscription.source.clone(), lines, cx)
                        .with_display_path(display_path.clone())
                })
                .collect::<Vec<_>>();
            let same_ranges = current.is_some_and(|current| {
                current.len() == excerpts.len()
                    && current
                        .iter()
                        .zip(&excerpts)
                        .all(|((_, buffer_id, range), excerpt)| {
                            *buffer_id == subscription.source.read(cx).buffer_id()
                                && *range == excerpt.source_range()
                        })
            });
            if !same_ranges {
                self.multi_buffer.update(cx, |buffer, cx| {
                    buffer.set_excerpts_for_path(excerpts, cx);
                });
            }
        }
        let hunks = self.conflict_editor_hunks(cx);
        self.editor.update(cx, |editor, cx| {
            editor.set_editor_hunks(hunks, cx);
        });
    }

    fn conflict_editor_hunks(&mut self, cx: &mut Context<Self>) -> Vec<EditorHunk> {
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let mut hunks = Vec::new();
        for file in &self.files {
            let Some(subscription) = self.conflict_files.get(&file.path) else {
                continue;
            };
            let Some(conflicts) = subscription.set.read(cx).snapshot() else {
                continue;
            };
            if conflicts.text().version() != subscription.source.read(cx).text_snapshot().version()
            {
                continue;
            }
            let display_path = self
                .project
                .read(cx)
                .relative_display_path(&file.path)
                .unwrap_or(&file.path)
                .to_path_buf();
            for (index, region) in conflicts.regions().iter().enumerate() {
                let Some(excerpt) = snapshot.excerpts().find(|excerpt| {
                    excerpt.display_path() == display_path
                        && excerpt.source_range().start().get() <= region.outer.start
                        && excerpt.source_range().end().get() >= region.outer.end
                }) else {
                    continue;
                };
                let output_offset = |offset: usize| {
                    excerpt.output_range().start().get() + offset
                        - excerpt.source_range().start().get()
                };
                let Some(hunk) = EditorHunk::conflict(
                    format!("{}\n{index}", file.path.display()),
                    region.outer.clone(),
                    region.theirs.start,
                    output_offset,
                ) else {
                    continue;
                };
                hunks.push(hunk);
            }
        }
        hunks
    }

    /// 构造单个变更文件的统一投影项（预创建 diff 实体 + 显示策略）。
    fn build_file_input(
        &mut self,
        file: &GitChangeFile,
        working: Entity<LanguageBuffer>,
        revisions: (Option<Arc<str>>, Option<Arc<str>>),
        cx: &mut Context<Self>,
    ) -> DiffFile {
        let git_store = self.project.read(cx).git_store();
        let (base_text, index_text) = revisions;
        let display_path = self
            .project
            .read(cx)
            .relative_display_path(&file.path)
            .unwrap_or(&file.path)
            .to_path_buf();
        let input = BufferDiffInput {
            working,
            base_text,
            index_text,
            path: file.path.clone(),
            language_registry: git_store.read(cx).language_registry(),
            key: self.kind as u64,
            operations: (self.kind != ProjectDiffKind::Conflict).then(|| {
                git_store
                    .read(cx)
                    .diff_operations(self.kind.base_revision())
            }),
        };
        // GitStore 预创建并按 (working, base, index) 共享；同一文件跨视图复用 diff 实体。
        let base_revision = self.kind.base_revision();
        let diff = git_store.update(cx, |store, cx| store.file_diff(&input, base_revision, cx));
        self.subscribe_to_diff_ranges(&diff, cx);
        let excerpt_ranges = project_diff_excerpt_ranges(&diff, DIFF_CONTEXT_LINES, cx);
        DiffFile {
            diff,
            display_path,
            excerpt_ranges,
        }
    }

    /// Git diff 视图拥有可见 hunk 范围，并在 BufferDiff 变化时先更新 excerpts；
    /// MultiBuffer 随后仅按同一事件的受影响范围同步 diff transform。
    fn subscribe_to_diff_ranges(&mut self, diff: &Entity<BufferDiff>, cx: &mut Context<Self>) {
        let buffer_id = diff.read(cx).working().read(cx).buffer_id();
        if self
            .diff_subscriptions
            .get(&buffer_id)
            .is_some_and(|subscription| subscription.diff.entity_id() == diff.entity_id())
        {
            return;
        }
        let event_path = diff.read(cx).path().clone();
        let subscription = cx.subscribe(diff, move |view, diff, event, cx| {
            let BufferDiffEvent::DiffChanged { changed_range } = event;
            if !view.files.iter().any(|file| file.path == event_path) {
                return;
            }
            let display_path = view
                .project
                .read(cx)
                .relative_display_path(&event_path)
                .unwrap_or(&event_path)
                .to_path_buf();
            let excerpt_ranges = project_diff_excerpt_ranges(&diff, DIFF_CONTEXT_LINES, cx);
            view.retain_dirty_documents(cx);
            view.editor.update(cx, |editor, cx| {
                editor.update_diff_excerpt_ranges(
                    &display_path,
                    excerpt_ranges,
                    changed_range.clone(),
                    cx,
                );
            });
            view.sync_file_display(cx);
        });
        self.diff_subscriptions.insert(
            buffer_id,
            DiffFileSubscription {
                diff: diff.clone(),
                _subscription: subscription,
            },
        );
    }

    /// 把打开请求中的 Deleted 片段换算为工作区文件中的合法定位行列（0-based）。
    ///
    /// Deleted 片段的内容来自 Git 修订文本，其字节坐标在打开的工作区文件中不存在；
    /// 换算由 MultiBuffer 按投影数据完成（修订行 → hunk → 工作区行 + 列钳制）。
    fn deleted_navigation_target(
        &self,
        location: &ExcerptLocation,
        working_text: &Snapshot,
        cx: &App,
    ) -> Option<(PathBuf, usize, usize)> {
        self.multi_buffer
            .read(cx)
            .deleted_navigation_target(location, working_text, cx)
            .map(|(line, column)| (location.path.clone(), line, column))
    }

    fn toggle_file_staged(
        &mut self,
        path: &Path,
        operation: GitHunkOperation,
        cx: &mut Context<Self>,
    ) {
        let git_store = self.project.read(cx).git_store();
        let path = AbsolutePathBuf::new(path.to_path_buf()).expect("Git 变更路径必须是绝对路径");
        git_store.update(cx, |store, cx| match operation {
            GitHunkOperation::Stage => store.stage_paths(vec![path.clone()], cx),
            GitHunkOperation::Unstage => store.unstage_paths(vec![path], cx),
            GitHunkOperation::Restore => unreachable!("文件复选框不执行工作区还原"),
        });
    }

    /// 执行一个变更块操作。
    ///
    /// 能力由视图在构造与渲染时决定（按钮只在支持该操作的 diff kind 上出现）；
    /// 这里不再把"能力缺失"或"锚点过期"转成要求用户刷新的错误。
    /// 锚点落后由 GitStore 在当前快照上重新解析；对当前快照已无对象的操作是静默空操作。
    fn apply_hunk_action(
        &mut self,
        info: DiffHunkSource,
        operation: GitHunkOperation,
        cx: &mut Context<Self>,
    ) {
        let Some(subscription) = self.diff_subscriptions.get(&info.buffer_id) else {
            return;
        };
        let diff = subscription.diff.clone();
        if let Some(range) = info.range {
            if let Some(operations) = diff.read(cx).operations() {
                match operation {
                    GitHunkOperation::Stage if operations.supports_staging() => {
                        operations.stage(diff, vec![range], cx)
                    }
                    GitHunkOperation::Unstage if operations.supports_unstaging() => {
                        operations.unstage(diff, vec![range], cx)
                    }
                    GitHunkOperation::Restore if operations.supports_restore() => {
                        operations.restore(diff, vec![range], cx)
                    }
                    GitHunkOperation::Stage
                    | GitHunkOperation::Unstage
                    | GitHunkOperation::Restore => {}
                }
            }
        } else {
            // 整文件新增块没有行级 hunk：按路径整体暂存/取消暂存。
            let git_store = self.project.read(cx).git_store();
            let path = AbsolutePathBuf::new(diff.read(cx).path().clone())
                .expect("Git 变更路径必须是绝对路径");
            git_store.update(cx, |store, cx| match operation {
                GitHunkOperation::Stage => store.stage_paths(vec![path.clone()], cx),
                GitHunkOperation::Unstage => store.unstage_paths(vec![path], cx),
                GitHunkOperation::Restore => {}
            });
        }
        // 行级操作写入 pending 后由 BufferDiffEvent::DiffChanged 驱动物化；
        // 整文件路径操作由 GitStore 状态事件刷新。
    }

    fn revision_requirements_ready(&self, file: &GitChangeFile, cx: &App) -> bool {
        let git_store = self.project.read(cx).git_store();
        let store = git_store.read(cx);
        (self.kind == ProjectDiffKind::Conflict
            || store.revision_document_loaded(self.kind.base_revision(), &file.path))
            && (self.kind != ProjectDiffKind::Staged
                || store.revision_document_loaded(GitRevision::Index, &file.path))
    }

    /// 按路径顺序读取并挂接变更文件，同一文件的修订可以并行读取。
    /// 加载任务由视图持有；状态刷新或视图关闭时取消旧任务。
    fn load_revision_text_in_order(&mut self, cx: &mut Context<Self>) {
        let git_store = self.project.read(cx).git_store();
        let project = self.project.clone();
        let kind = self.kind;
        let revisions = revisions_for_kind(kind);
        let background = cx.background_executor().clone();
        let files = self.files.clone();
        if files.is_empty() {
            self.revision_load_task = None;
            return;
        }
        self.revision_load_task = Some(cx.spawn(async move |this, cx| {
            let async_cx = cx.clone();
            let mut loads = stream::iter(files.into_iter().map(move |file| {
                let git_store = git_store.clone();
                let project = project.clone();
                let revisions = revisions.clone();
                let background = background.clone();
                let mut cx = async_cx.clone();
                async move {
                    let source_load = (kind != ProjectDiffKind::Staged).then(|| {
                        project.update(&mut cx, |project, cx| {
                            if kind.is_deleted(file.status) && !file.path.exists() {
                                Task::ready(project.open_deleted_buffer(&file.path, cx))
                            } else {
                                project.open_buffer_async(file.path.clone(), cx)
                            }
                        })
                    });
                    let tasks = git_store.update(&mut cx, |store, cx| {
                        let mut tasks = Vec::new();
                        for revision in revisions {
                            tasks.push(store.load_revision_document(revision, &file.path, cx));
                        }
                        tasks
                    });
                    let mut error = None;
                    for task in tasks {
                        if let Err(failure) = task.await {
                            error = Some(format!("{failure:#}"));
                        }
                    }
                    let mut unsupported = git_store.read_with(&cx, |store, _| {
                        revisions_for_kind(kind).into_iter().any(|revision| {
                            store
                                .revision_unsupported_reason(revision, &file.path)
                                .is_some()
                        })
                    });
                    let working = if let Some(source_load) = source_load {
                        match source_load.await {
                            Ok(source) => Some(source),
                            Err(failure) => {
                                if failure.unsupported_reason().is_some() {
                                    unsupported = true;
                                } else {
                                    error = Some(format!("{failure:#}"));
                                }
                                None
                            }
                        }
                    } else {
                        None
                    };
                    let revision_texts = if error.is_none()
                        && !unsupported
                        && kind != ProjectDiffKind::Conflict
                    {
                        let (base, index) = git_store.update(&mut cx, |store, cx| {
                            let base = store
                                .revision_document(kind.base_revision(), &file.path)
                                .map(|source| source.read(cx).text_snapshot());
                            let index = (kind == ProjectDiffKind::Staged)
                                .then(|| store.revision_document(GitRevision::Index, &file.path))
                                .flatten()
                                .map(|source| source.read(cx).text_snapshot());
                            (base, index)
                        });
                        background
                            .spawn(async move {
                                let base = base.map(revision_snapshot_text);
                                let index = if kind == ProjectDiffKind::Staged {
                                    Some(
                                        index
                                            .map(revision_snapshot_text)
                                            .unwrap_or_else(|| Arc::from("")),
                                    )
                                } else {
                                    base.clone()
                                };
                                (base, index)
                            })
                            .await
                    } else {
                        (None, None)
                    };
                    (file, working, revision_texts, unsupported, error)
                }
            }))
            .buffered(MAX_CONCURRENT_BUFFER_LOADS);

            while let Some((file, working, revisions, unsupported, error)) = loads.next().await {
                yield_now().await;
                this.update(cx, |view, cx| {
                    if let Some(error) = error {
                        view.remove_file_projection(&file.path, cx);
                        view.contents
                            .insert(file.path.clone(), FileContent::Failed(error.clone()));
                        cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                            "读取变更文件失败（{}）：{error}",
                            file.path.display()
                        ))));
                    } else if unsupported {
                        view.remove_file_projection(&file.path, cx);
                        view.contents
                            .insert(file.path.clone(), FileContent::Unsupported);
                    } else {
                        view.contents.insert(file.path.clone(), FileContent::Text);
                        if kind == ProjectDiffKind::Conflict {
                            if let Some(source) = working {
                                let git_store = view.project.read(cx).git_store();
                                let set = git_store
                                    .update(cx, |store, cx| store.conflict_set(source.clone(), cx));
                                let subscription = cx.subscribe(&set, |view, _, _, cx| {
                                    view.sync_conflict_projection(cx);
                                    view.sync_file_display(cx);
                                });
                                view.conflict_files.insert(
                                    file.path.clone(),
                                    ConflictFileSubscription {
                                        source,
                                        set,
                                        _subscription: subscription,
                                    },
                                );
                                view.sync_conflict_projection(cx);
                            }
                            view.sync_file_display(cx);
                            cx.notify();
                            return;
                        }
                        let display_path = view
                            .project
                            .read(cx)
                            .relative_display_path(&file.path)
                            .unwrap_or(&file.path);
                        if !view
                            .editor
                            .read(cx)
                            .diff_paths(cx)
                            .iter()
                            .any(|path| path == display_path)
                            && view.files.iter().any(|current| current.path == file.path)
                            && view.revision_requirements_ready(&file, cx)
                        {
                            let source = if kind == ProjectDiffKind::Staged {
                                let git_store = view.project.read(cx).git_store();
                                git_store.update(cx, |store, cx| {
                                    store.revision_diff_document(GitRevision::Index, &file.path, cx)
                                })
                            } else {
                                working
                            };
                            if let Some(source) = source {
                                let diff_file = view.build_file_input(&file, source, revisions, cx);
                                view.editor.update(cx, |editor, cx| {
                                    editor.add_diff(diff_file, cx);
                                });
                            }
                        }
                    }
                    view.sync_file_display(cx);
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    fn retain_dirty_documents(&mut self, cx: &mut Context<Self>) {
        self.retained_documents
            .retain(|_, (source, _)| source.read(cx).is_dirty());
        if self.kind == ProjectDiffKind::Staged {
            return;
        }
        for (source, _) in self.multi_buffer.read(cx).file_buffers(cx) {
            let id = source.read(cx).buffer_id();
            if source.read(cx).is_dirty() && !self.retained_documents.contains_key(&id) {
                let subscription = cx.subscribe(&source, |view, source, event, cx| {
                    if matches!(
                        event,
                        LanguageBufferEvent::TextChanged | LanguageBufferEvent::MetadataChanged
                    ) {
                        if !source.read(cx).is_dirty() {
                            view.retained_documents.remove(&source.read(cx).buffer_id());
                        }
                        cx.emit(DiffViewEvent::Editor(EditorEvent::DirtyChanged));
                    }
                });
                self.retained_documents.insert(id, (source, subscription));
            }
        }
    }

    fn remove_file_projection(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.retain_dirty_documents(cx);
        self.diff_subscriptions
            .retain(|_, subscription| subscription.diff.read(cx).path() != path);
        self.conflict_files.remove(path);
        if self.kind == ProjectDiffKind::Conflict {
            self.multi_buffer.update(cx, |buffer, cx| {
                buffer.remove_excerpts_for_path(path, cx);
            });
            self.sync_conflict_projection(cx);
        } else {
            let display = self
                .project
                .read(cx)
                .relative_display_path(path)
                .unwrap_or(path)
                .to_path_buf();
            self.editor.update(cx, |editor, cx| {
                editor.remove_diff(&display, cx);
            });
        }
    }

    fn text_active(&self, cx: &App) -> bool {
        self.editor
            .read(cx)
            .excerpt_location(cx)
            .is_some_and(|location| {
                self.selected_path.as_ref() == Some(&location.path)
                    && self.contents.get(&location.path) == Some(&FileContent::Text)
            })
    }

    fn calculated_paths(&self, cx: &App) -> HashSet<PathBuf> {
        if self.kind == ProjectDiffKind::Conflict {
            self.conflict_files
                .iter()
                .filter_map(|(path, file)| {
                    let snapshot = file.set.read(cx).snapshot()?;
                    (snapshot.text().version() == file.source.read(cx).text_snapshot().version())
                        .then(|| path.clone())
                })
                .collect::<HashSet<_>>()
        } else {
            self.diff_subscriptions
                .values()
                .filter_map(|file| {
                    let diff = file.diff.read(cx);
                    diff.is_current_version_calculated(cx)
                        .then(|| diff.path().clone())
                })
                .collect::<HashSet<_>>()
        }
    }

    fn sync_file_display(&mut self, cx: &mut Context<Self>) {
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let projected = snapshot
            .excerpts()
            .map(|excerpt| excerpt.path().to_path_buf())
            .collect::<HashSet<_>>();
        let calculated_paths = self.calculated_paths(cx);
        let selection_kind_changed = self.selected_path.as_ref().is_some_and(|path| {
            let selected_block = self.editor.read(cx).active_file_block_path(cx);
            let was_default_page = selected_block.as_ref() == Some(path);
            let is_default_page = !projected.contains(path);
            was_default_page != is_default_page
        });
        let entries = self
            .files
            .iter()
            .map(|file| {
                let display_path = self
                    .project
                    .read(cx)
                    .relative_display_path(&file.path)
                    .unwrap_or(&file.path)
                    .to_path_buf();
                let content = if projected.contains(&file.path) {
                    FileDisplayContent::Text
                } else {
                    let page = match self.contents.get(&file.path) {
                        Some(FileContent::Unsupported) => {
                            DefaultPage::unsupported_file(file.path.clone())
                        }
                        Some(FileContent::Failed(error)) => {
                            DefaultPage::message(format!("读取变更文件失败：{error}"))
                        }
                        Some(FileContent::Text) if calculated_paths.contains(&file.path) => {
                            DefaultPage::message("该文件没有可展示的文本差异")
                        }
                        Some(FileContent::Loading | FileContent::Text) | None => {
                            DefaultPage::message("正在加载变更文件…")
                        }
                    };
                    FileDisplayContent::DefaultPage(page)
                };
                FileDisplayEntry {
                    path: file.path.clone(),
                    display_path,
                    content,
                }
            })
            .collect();
        self.editor.update(cx, |editor, cx| {
            editor.set_file_display(FileDisplay::multiple(entries), cx)
        });
        if selection_kind_changed && self.pending_path.is_none() {
            self.pending_path = self.selected_path.clone();
        }
        self.apply_pending_path(cx);
        if selection_kind_changed {
            cx.notify();
        }
    }

    fn move_to_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.selected_path = Some(path.clone());
        self.pending_path = Some(path);
        self.apply_pending_path(cx);
        cx.emit(DiffViewEvent::SelectionChanged);
        cx.notify();
    }

    fn apply_pending_path(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.pending_path.as_ref() else {
            return;
        };
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let mut excerpts = snapshot.excerpts();
        let Some(excerpt) = excerpts.find(|excerpt| excerpt.path() == path) else {
            let path = path.clone();
            let moved = self
                .editor
                .update(cx, |editor, cx| editor.navigate_to_file_block(&path, cx));
            let loading = match self.contents.get(&path) {
                Some(FileContent::Loading) | None => true,
                Some(FileContent::Text) => !self.calculated_paths(cx).contains(&path),
                Some(FileContent::Unsupported | FileContent::Failed(_)) => false,
            };
            if moved && !loading {
                self.pending_path = None;
            }
            return;
        };
        let offset = excerpt.output_range().start().get();
        let moved = self.editor.update(cx, |editor, cx| {
            <Editor as Item>::navigate_to_byte_range(editor, offset..offset, cx)
        });
        if moved {
            self.pending_path = None;
        }
    }
}
impl EventEmitter<DiffViewEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.files.is_empty() {
            self.empty_focus.clone()
        } else {
            self.editor.read(cx).focus_handle()
        }
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.files.is_empty() {
            DefaultPage::message("当前分组没有变更文件").into_any_element()
        } else {
            self.editor.clone().into_any_element()
        };
        div()
            .debug_selector({
                let empty = self.files.is_empty();
                move || {
                    if empty {
                        "empty-project-diff-view".into()
                    } else {
                        "project-diff-view".into()
                    }
                }
            })
            .track_focus(&self.empty_focus)
            .key_context("DiffView")
            .on_action({
                let search_bar = self.search_bar.downgrade();
                move |_: &DeployFind, window, cx| {
                    if let Some(search_bar) = search_bar.upgrade() {
                        search_bar.update(cx, |bar, cx| bar.deploy(None, window, cx));
                    }
                }
            })
            .on_action({
                let search_bar = self.search_bar.downgrade();
                move |_: &DeployReplace, window, cx| {
                    if let Some(search_bar) = search_bar.upgrade() {
                        search_bar.update(cx, |bar, cx| bar.deploy_replace(window, cx));
                    }
                }
            })
            .size_full()
            .bg(color::current(cx).editor_background)
            .child(content)
    }
}

impl Item for DiffView {
    type Event = DiffViewEvent;

    fn tab_content_text(&self, cx: &App) -> SharedString {
        let title = self.kind.title();
        let project = self.project.read(cx);
        let git_store = project.git_store();
        let git_store = git_store.read(cx);
        // 单根项目且活动仓库就是项目根时，根名/仓库名不提供额外消歧信息。
        let show_repository = project.has_multiple_roots()
            || git_store.active_repository_workdir() != project.main_root();
        match git_store.active_repository_name() {
            Some(name) if show_repository => format!("{title} · {name}").into(),
            _ => title.into(),
        }
    }

    fn tab_icon(&self, _cx: &App) -> Option<SharedString> {
        Some(self.kind.icon().into())
    }

    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        match event {
            DiffViewEvent::Editor(event) => <Editor as Item>::to_item_events(event, emit),
            DiffViewEvent::RepositoryChanged => emit(ItemEvent::UpdateTab),
            DiffViewEvent::SelectionChanged => emit(ItemEvent::UpdateBreadcrumbs),
        }
    }

    fn active_path(&self, _cx: &App) -> Option<PathBuf> {
        self.selected_path.clone()
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        Some(SerializedPaneItem::Custom {
            kind: PROJECT_DIFF_SERIALIZED_KIND.into(),
            state: serde_json::json!({
                "kind": self.kind.serialized_name(),
                "active_path": self.active_path(cx),
            }),
        })
    }

    fn multi_buffer(&self, _cx: &App) -> Option<Entity<MultiBuffer>> {
        Some(self.multi_buffer.clone())
    }

    fn can_save(&self, cx: &App) -> bool {
        self.text_active(cx)
            && self.kind != ProjectDiffKind::Staged
            && <Editor as Item>::can_save(self.editor.read(cx), cx)
    }

    fn file_buffers(&self, cx: &App) -> Vec<(Entity<LanguageBuffer>, PathBuf)> {
        if self.kind == ProjectDiffKind::Staged {
            return Vec::new();
        }
        let mut buffers = self.multi_buffer.read(cx).file_buffers(cx);
        let mut ids = buffers
            .iter()
            .map(|(source, _)| source.entity_id())
            .collect::<HashSet<_>>();
        for (source, _) in self.retained_documents.values() {
            if ids.insert(source.entity_id())
                && let Some(path) = source.read(cx).file_path()
            {
                buffers.push((source.clone(), path));
            }
        }
        buffers
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.file_buffers(cx)
            .iter()
            .any(|(source, _)| source.read(cx).is_dirty())
    }

    fn conflicted_file_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.file_buffers(cx)
            .into_iter()
            .filter_map(|(source, path)| source.read(cx).has_disk_conflict().then_some(path))
            .collect()
    }

    fn save(
        &mut self,
        project: Entity<Project>,
        conflict_policy: FileSaveConflictPolicy,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        if !self.text_active(cx) {
            return Task::ready(Err(anyhow::anyhow!("当前文件不支持文本保存")));
        }
        let buffers = self
            .file_buffers(cx)
            .into_iter()
            .filter(|(source, _)| source.read(cx).is_dirty() && !source.read(cx).is_read_only())
            .collect();
        let result = project.update(cx, |project, cx| {
            project.save_file_buffers(buffers, conflict_policy, cx)
        });
        Task::ready(result.map_err(anyhow::Error::from))
    }

    fn reload_conflicted_files(
        &mut self,
        project: Entity<Project>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let buffers = self
            .file_buffers(cx)
            .into_iter()
            .filter(|(source, _)| source.read(cx).has_disk_conflict())
            .collect();
        project.update(cx, |project, cx| {
            project.reload_conflicted_file_buffers(buffers, cx)
        })
    }

    fn as_searchable(
        &self,
        _self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn SearchableItemHandle>> {
        Some(Box::new(self.editor.clone()) as Box<dyn SearchableItemHandle>)
    }

    fn act_as_type(
        &self,
        type_id: TypeId,
        self_handle: &Entity<Self>,
        cx: &App,
    ) -> Option<AnyEntity> {
        if type_id == TypeId::of::<Self>() {
            Some(self_handle.clone().into())
        } else if type_id == TypeId::of::<Editor>() && self.text_active(cx) {
            Some(self.editor.clone().into())
        } else {
            None
        }
    }
}

/// 从布局恢复 Git 组合文档；
/// 内容和文件集合始终由当前 GitStore 状态重新生成。
pub(super) struct ProjectDiffSerializedItemProvider;

impl SerializedItemProvider for ProjectDiffSerializedItemProvider {
    fn kind(&self) -> &'static str {
        PROJECT_DIFF_SERIALIZED_KIND
    }

    fn restore(
        &self,
        state: serde_json::Value,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>> {
        let result = project_diff_state(&state).map(|(kind, active_path)| {
            let view = cx.new(|cx| DiffView::new(kind, project, cx));
            if let Some(path) = active_path {
                view.update(cx, |view, cx| view.move_to_path(path, cx));
            }
            subscribe_to_open_excerpts(&view, window, cx);
            Box::new(view) as Box<dyn ItemHandle>
        });
        Task::ready(result)
    }
}

fn project_diff_state(
    state: &serde_json::Value,
) -> anyhow::Result<(ProjectDiffKind, Option<PathBuf>)> {
    let kind = state
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .and_then(ProjectDiffKind::from_serialized_name)
        .ok_or_else(|| anyhow::anyhow!("项目差异标签缺少有效分组"))?;
    let active_path = state
        .get("active_path")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from);
    Ok((kind, active_path))
}

fn revisions_for_kind(kind: ProjectDiffKind) -> Vec<GitRevision> {
    match kind {
        ProjectDiffKind::Staged => vec![GitRevision::Head, GitRevision::Index],
        ProjectDiffKind::Unstaged => vec![GitRevision::Index],
        ProjectDiffKind::Conflict => Vec::new(),
    }
}

/// Git diff 视图把可见 hunk 扩展为配置上下文行，并合并相交或相邻的窗口。
fn revision_snapshot_text(snapshot: Snapshot) -> Arc<str> {
    let range =
        TextRange::new(ByteOffset::ZERO, snapshot.len_bytes()).expect("修订全文范围必须有效");
    Arc::from(
        snapshot
            .slice_text(range)
            .expect("修订全文必须可读")
            .as_str(),
    )
}

fn project_diff_excerpt_ranges(
    diff: &Entity<BufferDiff>,
    context_lines: usize,
    cx: &App,
) -> DiffExcerptRanges {
    let diff = diff.read(cx);
    let working = diff.working().clone();
    let working_text = working.read(cx).text_snapshot();
    let line_count = working_text.line_count();
    if diff.is_created() && !diff.is_current_version_calculated(cx) {
        return DiffExcerptRanges::FullFile;
    }
    if !diff.is_current_version_calculated(cx) {
        return DiffExcerptRanges::Windows(Vec::new());
    }
    let hunks = diff.snapshot().visible_hunks(&working_text);
    if hunks.is_empty() {
        return if diff.is_created() {
            DiffExcerptRanges::FullFile
        } else {
            DiffExcerptRanges::Windows(Vec::new())
        };
    }

    let mut ranges = Vec::<Range<usize>>::with_capacity(hunks.len());
    for hunk in hunks {
        let start = hunk
            .buffer_range
            .start
            .resolve_in(&working_text)
            .expect("当前 BufferDiff hunk 必须能映射到 working 快照");
        let end = hunk
            .buffer_range
            .end
            .resolve_in(&working_text)
            .expect("当前 BufferDiff hunk 必须能映射到 working 快照");
        let start = diff_line_boundary(&working_text, start)
            .min(line_count)
            .saturating_sub(context_lines);
        let end = diff_line_boundary(&working_text, end)
            .min(line_count)
            .saturating_add(context_lines)
            .min(line_count);
        if let Some(previous) = ranges.last_mut()
            && start <= previous.end
        {
            previous.end = previous.end.max(end);
        } else {
            ranges.push(start..end);
        }
    }
    DiffExcerptRanges::Windows(ranges)
}

/// 冲突标记连同上下文构成可见窗口；相邻窗口在组合层只有一个 excerpt。
fn conflict_excerpt_windows(
    conflicts: &ConflictSetSnapshot,
    context_lines: usize,
) -> Vec<Range<usize>> {
    let text = conflicts.text();
    let line_count = text.line_count();
    let mut windows = Vec::<Range<usize>>::new();
    for region in conflicts.regions() {
        let start = diff_line_boundary(text, ByteOffset::new(region.outer.start))
            .saturating_sub(context_lines);
        let end = diff_line_boundary(text, ByteOffset::new(region.outer.end))
            .saturating_add(context_lines)
            .min(line_count);
        if let Some(previous) = windows.last_mut()
            && start <= previous.end
        {
            previous.end = previous.end.max(end);
        } else {
            windows.push(start..end);
        }
    }
    windows
}

fn subscribe_to_open_excerpts(
    view: &Entity<DiffView>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    cx.subscribe_in(view, window, |workspace, view, event, window, cx| {
        let DiffViewEvent::Editor(EditorEvent::OpenExcerptsRequested { locations, .. }) = event
        else {
            return;
        };
        for location in locations {
            // Deleted 片段的内容来自 Git 修订文本，换算为工作区文件的真实行列；
            // 其余片段坐标直接可用，保持字节导航。
            let navigation = workspace.project().update(cx, |project, cx| {
                let Ok(buffer) = project.open_buffer(&location.path, cx) else {
                    return None;
                };
                let text = cx.read_entity(&buffer, |buffer, _| buffer.text_snapshot());
                cx.read_entity(view, |view, cx| {
                    view.deleted_navigation_target(location, &text, cx)
                })
            });
            if let Some((path, line, column)) = navigation {
                workspace.open_path_at_line_column(path, line, column, window, cx);
            } else {
                workspace.open_path_at(
                    location.path.clone(),
                    location.source_range.start().get()..location.source_range.end().get(),
                    window,
                    cx,
                );
            }
        }
    })
    .detach();
}

/// 打开或复用未提交变更 Item，并定位到版本管理面板选择的文件。
pub(crate) fn deploy_at(
    workspace: &mut Workspace,
    kind: ProjectDiffKind,
    path: PathBuf,
    focus_opened_item: bool,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let pane = workspace.pane().clone();
    let existing = pane.read(cx).tabs().find_map(|item| {
        item.act_as::<DiffView>(cx)
            .filter(|view| view.read(cx).kind == kind)
    });
    if let Some(existing) = existing {
        let item_id = existing.entity_id();
        pane.update(cx, |pane, cx| pane.activate_tab(item_id, window, cx));
        existing.update(cx, |view, cx| view.move_to_path(path, cx));
        if focus_opened_item {
            window.focus(&existing.read(cx).focus_handle(cx), cx);
        }
        return;
    }

    let project = workspace.project().clone();
    let view = cx.new(|cx| DiffView::new(kind, project, cx));
    view.update(cx, |view, cx| view.move_to_path(path, cx));
    subscribe_to_open_excerpts(&view, window, cx);
    let focus = pane.update(cx, |pane, cx| {
        pane.open_item(Box::new(view), false, window, cx)
    });
    if focus_opened_item {
        window.focus(&focus, cx);
    }
}
#[cfg(test)]
#[path = "test/project_diff_tests.rs"]
mod tests;
