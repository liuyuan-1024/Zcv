//! 已暂存/未暂存变更的多文件编辑器。
//!
//! GitStore 的状态快照决定文件集合，Project/BufferStore 继续拥有真实文件文档，MultiBuffer 只组合这些文档。
//! 点击版本管理条目时按分组复用对应 Item 并定位文件，不为 Git 状态建立界面侧副本。

use std::{
    any::TypeId,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AnyElement, AnyEntity, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    ParentElement, Render, SharedString, Styled, Subscription, Task, WeakEntity, Window, div,
    prelude::*,
};
use zcv_actions::{DeployFind, DeployReplace};
use zcv_editor::{
    DiffHunkDelegate, Editor, EditorEvent, EditorHunk, FileDisplay, HunkControlTarget,
};
use zcv_git::{ConflictChoice, GitHunkOperation};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{DiffHunkSource, ExcerptLocation, MultiBuffer};
use zcv_path::AbsolutePathBuf;
use zcv_project::{FileSaveConflictPolicy, GitStoreEvent, Project, ProjectDiffKind};
use zcv_search::{SearchBar, SearchBarBinding, SearchBarConfig, SearchBarPresentation};
use zcv_text::Snapshot;
use zcv_theme::{color, scale};
use zcv_ui::{Button, ButtonSize, ButtonStyle, Checkbox, SvgIcon};
use zcv_workspace::{
    DefaultPage, Item, ItemEvent, ItemHandle, SearchableItemHandle, SerializedItemProvider,
    SerializedPaneItem, ToolbarItemEvent, ToolbarItemLocation, ToolbarItemView, Workspace,
};
#[path = "project_diff/document.rs"]
mod document;
use document::{DiffDocument, FileContent};

const PROJECT_DIFF_SERIALIZED_KIND: &str = "project-diff";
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
            let is_dirty = view.document.diffs().any(|subscription| {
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
            let Some(subscription) = view.document.diff_for_buffer(hunk_source.buffer_id, cx)
            else {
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

fn diff_title(kind: ProjectDiffKind) -> &'static str {
    match kind {
        ProjectDiffKind::Staged => "已暂存更改",
        ProjectDiffKind::Unstaged => "未暂存更改",
        ProjectDiffKind::Conflict => "冲突解决",
    }
}

fn diff_icon(kind: ProjectDiffKind) -> &'static str {
    match kind {
        ProjectDiffKind::Staged => "icons/lock.svg",
        ProjectDiffKind::Unstaged => "icons/diff.svg",
        ProjectDiffKind::Conflict => "icons/warning.svg",
    }
}

fn serialized_diff_kind(kind: ProjectDiffKind) -> &'static str {
    match kind {
        ProjectDiffKind::Staged => "staged",
        ProjectDiffKind::Unstaged => "unstaged",
        ProjectDiffKind::Conflict => "conflict",
    }
}

fn deserialize_diff_kind(name: &str) -> Option<ProjectDiffKind> {
    match name {
        "staged" => Some(ProjectDiffKind::Staged),
        "unstaged" => Some(ProjectDiffKind::Unstaged),
        "conflict" => Some(ProjectDiffKind::Conflict),
        _ => None,
    }
}

#[derive(Clone)]
enum DiffViewEvent {
    Editor(EditorEvent),
    RepositoryChanged,
    DocumentChanged,
    NavigationRequested,
}

/// 显式导航请求可早于仓库发现；确定仓库后只属于该范围。
struct PendingNavigation {
    path: PathBuf,
    repository: Option<PathBuf>,
}

struct DiffView {
    kind: ProjectDiffKind,
    project: Entity<Project>,
    empty_focus: FocusHandle,
    editor: Entity<Editor>,
    multi_buffer: Entity<MultiBuffer>,
    document: DiffDocument,
    pending_navigation: Option<PendingNavigation>,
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
        self.document.sync_conflict_projection(cx);
        cx.notify();
    }

    /// 重做全部文件：先按文件聚合、解析出全部源 hunk，再逐个文件一次性提交。
    ///
    /// 逐个 hunk 应用会因投影重建让后续 hunk 的显示坐标失配，且同一文件的 pending 会互相覆盖，结果只重做了第一个文件的一部分。
    fn restore_all(&mut self, cx: &mut Context<Self>) {
        let grouped = self
            .document
            .diffs()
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
        let own = cx.entity();
        let subscriptions = vec![
            cx.subscribe(&own, |view, _, event, cx| {
                if matches!(event, DiffViewEvent::DocumentChanged) {
                    view.sync_file_display(cx);
                }
            }),
            // diff hunk 在后台完成后由 MultiBuffer 重新物化 excerpts；
            // 此时重试待定位路径，避免首次点击只能停在默认的第一个文件，第二次点击才生效。
            cx.observe(&multi_buffer, |view, _, cx| view.sync_file_display(cx)),
            cx.subscribe(&editor, |_, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::SelectionsChanged) {
                    cx.notify();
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
                GitStoreEvent::Repositories
                | GitStoreEvent::RepositoryDiscoveryChanged
                | GitStoreEvent::Statuses
                | GitStoreEvent::Head => {
                    if matches!(event, GitStoreEvent::Head) {
                        // HEAD 变化后旧 hunk 的旧侧坐标空间失效：按默认策略重置展开状态，避免新 diff 按失效的行号误迁移状态。
                        view.editor
                            .update(cx, |editor, cx| editor.reset_diff_hunk_expansion_state(cx));
                    }
                    view.refresh_files(cx);
                }
                GitStoreEvent::RevisionSupportChanged | GitStoreEvent::ActiveRepositoryChanged => {
                    if matches!(event, GitStoreEvent::ActiveRepositoryChanged) {
                        cx.emit(DiffViewEvent::RepositoryChanged);
                    }
                    view.refresh_files(cx);
                }
                GitStoreEvent::WorktreeChanged(paths) => {
                    view.document.invalidate_worktree_paths(paths, cx);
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
                | GitStoreEvent::StatusScanFailed(_) => {}
            }),
        ];
        let language_registry = project.read(cx).language_registry();
        let mut view = Self {
            kind,
            project: project.clone(),
            empty_focus,
            editor: editor.clone(),
            multi_buffer: multi_buffer.clone(),
            document: DiffDocument::new(
                kind,
                project.clone(),
                editor.clone(),
                multi_buffer.clone(),
            ),
            pending_navigation: None,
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

    fn refresh_files(&mut self, cx: &mut Context<Self>) {
        self.document.refresh_files(cx);
        self.reconcile_pending_navigation(cx);
        self.sync_file_display(cx);
    }

    fn reconcile_pending_navigation(&mut self, cx: &App) {
        let Some(request) = &mut self.pending_navigation else {
            return;
        };
        let store = self.project.read(cx).git_store();
        let store = store.read(cx);
        let scope_changed = match (&request.repository, store.active_repository_workdir()) {
            (Some(expected), active) => active != Some(expected.as_path()),
            (None, Some(active)) if request.path.starts_with(active) => {
                request.repository = Some(active.to_path_buf());
                false
            }
            (None, Some(_)) => true,
            (None, None) => store.repository_discovery().ready().is_some(),
        };
        let members_known = store
            .active_repository_status()
            .and_then(|state| state.ready())
            .is_some();
        if scope_changed || (members_known && self.document.content(&request.path).is_none()) {
            self.pending_navigation = None;
        }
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
        let Some(subscription) = self.document.diff_for_buffer(info.buffer_id, cx) else {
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

    fn text_active(&self, cx: &App) -> bool {
        self.editor
            .read(cx)
            .excerpt_location(cx)
            .is_some_and(|location| {
                self.active_path(cx).as_ref() == Some(&location.path)
                    && self.document.content(&location.path) == Some(&FileContent::Text)
            })
    }

    fn sync_file_display(&mut self, cx: &mut Context<Self>) {
        let entries = self.document.display_entries(cx);
        self.editor.update(cx, |editor, cx| {
            editor.set_file_display(FileDisplay::multiple(entries), cx)
        });
        self.apply_pending_navigation(cx);
    }

    fn move_to_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let repository = self
            .project
            .read(cx)
            .git_store()
            .read(cx)
            .active_repository_workdir()
            .map(Path::to_path_buf);
        self.pending_navigation = Some(PendingNavigation { path, repository });
        self.sync_file_display(cx);
        cx.emit(DiffViewEvent::NavigationRequested);
        cx.notify();
    }

    fn apply_pending_navigation(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.pending_navigation.as_ref() else {
            return;
        };
        let path = &request.path;
        if matches!(
            self.document.content(path),
            None | Some(FileContent::Loading)
        ) {
            return;
        }
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let mut excerpts = snapshot.excerpts();
        let Some(excerpt) = excerpts.find(|excerpt| excerpt.path() == path) else {
            if self.document.content(path) == Some(&FileContent::Text)
                && !self.document.calculated_paths(cx).contains(path)
            {
                return;
            }
            let path = path.clone();
            self.pending_navigation = None;
            self.editor
                .update(cx, |editor, cx| editor.navigate_to_file_block(&path, cx));
            return;
        };
        let offset = excerpt.output_range().start().get();
        self.pending_navigation = None;
        self.editor.update(cx, |editor, cx| {
            <Editor as Item>::navigate_to_byte_range(editor, offset..offset, cx)
        });
    }
}
impl EventEmitter<DiffViewEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.document.file_list.files.is_empty() {
            self.empty_focus.clone()
        } else {
            self.editor.read(cx).focus_handle()
        }
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if self.document.file_list.files.is_empty() {
            DefaultPage::message("当前分组没有变更文件").into_any_element()
        } else {
            self.editor.clone().into_any_element()
        };
        div()
            .debug_selector({
                let empty = self.document.file_list.files.is_empty();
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
        let title = diff_title(self.kind);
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
        Some(diff_icon(self.kind).into())
    }

    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        match event {
            DiffViewEvent::Editor(
                EditorEvent::SelectionsChanged | EditorEvent::DocumentChanged,
            ) => emit(ItemEvent::UpdateBreadcrumbs),
            DiffViewEvent::Editor(event) => <Editor as Item>::to_item_events(event, emit),
            DiffViewEvent::RepositoryChanged => emit(ItemEvent::UpdateTab),
            DiffViewEvent::NavigationRequested => emit(ItemEvent::UpdateBreadcrumbs),
            DiffViewEvent::DocumentChanged => emit(ItemEvent::UpdateBreadcrumbs),
        }
    }

    fn active_path(&self, cx: &App) -> Option<PathBuf> {
        self.pending_navigation
            .as_ref()
            .map(|request| request.path.clone())
            .or_else(|| {
                let editor = self.editor.read(cx);
                editor
                    .active_file_block_path(cx)
                    .or_else(|| editor.excerpt_location(cx).map(|location| location.path))
                    .filter(|path| self.document.content(path).is_some())
            })
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        Some(SerializedPaneItem::Custom {
            kind: PROJECT_DIFF_SERIALIZED_KIND.into(),
            state: serde_json::json!({
                "kind": serialized_diff_kind(self.kind),
                "active_path": self.active_path(cx),
            }),
        })
    }

    fn multi_buffer(&self, _cx: &App) -> Option<Entity<MultiBuffer>> {
        Some(self.multi_buffer.clone())
    }

    fn can_save(&self, cx: &App) -> bool {
        self.file_buffers(cx).iter().any(|(source, _)| {
            let source = source.read(cx);
            source.is_dirty() && !source.is_read_only()
        })
    }

    fn file_buffers(&self, cx: &App) -> Vec<(Entity<LanguageBuffer>, PathBuf)> {
        self.document.file_buffers(cx)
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
        .and_then(deserialize_diff_kind)
        .ok_or_else(|| anyhow::anyhow!("项目差异标签缺少有效分组"))?;
    let active_path = state
        .get("active_path")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from);
    Ok((kind, active_path))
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
