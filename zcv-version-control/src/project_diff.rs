//! 已暂存/未暂存变更的多文件编辑器。
//!
//! GitStore 的状态快照决定文件集合，Project/BufferStore 继续拥有真实文件文档，MultiBuffer 只组合这些文档。
//! 点击版本管理条目时按分组复用对应 Item 并定位文件，不为 Git 状态建立界面侧副本。

use std::{
    any::TypeId,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    AnyEntity, App, Context, Entity, EventEmitter, FocusHandle, Focusable, ParentElement, Render,
    SharedString, Styled, Subscription, Task, Window, canvas, div, prelude::*,
};
use serde_json::{Value, json};
use zcv_actions::{
    DeployDocumentFind, DeployDocumentReplace, NextHunk, PrevHunk, ToggleDiffViewStyle,
};
use zcv_editor::{DiffLayout, Editor, EditorEvent, FileDisplay};
use zcv_find::{FindBar, FindBarConfig, FindBarPresentation, FindToolbarHost};
use zcv_git::{ConflictChoice, GitHunkOperation};
use zcv_i18n::{key, t};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{DiffHunkSource, ExcerptLocation, MultiBuffer, PathOrder, ResolvedDiffHunk};
use zcv_path::AbsolutePathBuf;
use zcv_project::{
    DiffGrouping, FileSaveConflictPolicy, GitStoreEvent, Project, ProjectDiffKind,
    ProjectDiffSource, ProjectEvent,
};
use zcv_settings::{DiffViewStyle, SettingsStore, update_user_settings};
use zcv_text::{Line, Snapshot};
use zcv_theme::scale;
use zcv_ui::{Button, ButtonSize, Surface, bar_actions};
use zcv_workspace::{
    DefaultPage, Item, ItemEvent, ItemHandle, PaneToolbarItemLocation, SearchableItemHandle,
    SerializedItemProvider, SerializedPaneItem, Workspace,
};
pub(crate) mod classify;
mod delegate;
mod document;
use delegate::ProjectDiffHunkDelegate;
#[cfg(test)]
use delegate::scope_expansion;
use document::{DiffDocument, FileContent};

const PROJECT_DIFF_SERIALIZED_KIND: &str = "project-diff";
const NARROW_FALLBACK_HYSTERESIS_COLUMNS: usize = 6;

fn resolved_hunk_visual_lines(resolved: &ResolvedDiffHunk) -> Range<usize> {
    match &resolved.old_range {
        Some(old) => {
            let start = old.start.min(resolved.hunk.range.start);
            let end = old.end.max(resolved.hunk.range.end);
            start..end
        }
        None => resolved.hunk.range.clone(),
    }
}

pub(crate) fn diff_title(kind: ProjectDiffKind) -> &'static str {
    match kind {
        ProjectDiffKind::Staged => "暂存区",
        ProjectDiffKind::Unstaged => "工作区",
        ProjectDiffKind::Conflict => "冲突区",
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
pub(crate) enum DiffViewEvent {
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

pub(crate) struct DiffView {
    kind: ProjectDiffKind,
    project: Entity<Project>,
    empty_focus: FocusHandle,
    editor: Entity<Editor>,
    multi_buffer: Entity<MultiBuffer>,
    document: DiffDocument,
    preferred_style: DiffViewStyle,
    narrow_fallback: bool,
    pending_navigation: Option<PendingNavigation>,
    /// 本差异视图的搜索会话：查询、匹配选项、可见性与替换开关由它唯一持有。
    find_bar: Entity<FindBar>,
    _subscriptions: Vec<Subscription>,
}

impl FindToolbarHost for DiffView {
    const OBSERVE_CHANGES: bool = true;

    fn find_location(&self) -> PaneToolbarItemLocation {
        if self.document.file_list().files.is_empty() {
            PaneToolbarItemLocation::Hidden
        } else {
            PaneToolbarItemLocation::PrimaryRight
        }
    }

    fn find_bar(&self) -> &Entity<FindBar> {
        &self.find_bar
    }

    fn leading_control(&self, cx: &App) -> Option<(&'static str, gpui::AnyElement)> {
        let folding = zcv_editor::file_folding_button("project-diff-expansion", &self.editor, cx);
        if self.kind == ProjectDiffKind::Conflict {
            return Some(("project-diff-file-tools", folding));
        }
        // 与标注导航控件一致，用 L1 轻底槽将上下差异跳转收拢为独立导航单元。
        let hunk_nav = Surface::inline(cx)
            .control_box()
            .flex_none()
            .flex()
            .items_center()
            .gap(scale::S2)
            .child(
                Button::icon(
                    "project-diff-prev-hunk",
                    "icons/chevron_up.svg",
                    ButtonSize::Inline,
                )
                .on_action_in(&self.empty_focus, PrevHunk),
            )
            .child(
                Button::icon(
                    "project-diff-next-hunk",
                    "icons/chevron_down.svg",
                    ButtonSize::Inline,
                )
                .on_action_in(&self.empty_focus, NextHunk),
            );
        let mode_toggle = {
            let effective = self.effective_style();
            let (icon, tooltip_key) = match effective {
                DiffViewStyle::Unified => (
                    "icons/diff_split.svg",
                    key::version_control::SWITCH_TO_SPLIT_DIFF,
                ),
                DiffViewStyle::Split => (
                    "icons/diff_unified.svg",
                    key::version_control::SWITCH_TO_UNIFIED_DIFF,
                ),
            };
            let tooltip = if self.narrow_fallback && self.preferred_style == DiffViewStyle::Split {
                t(cx, key::version_control::DIFF_SPLIT_NARROW_FALLBACK)
            } else {
                t(cx, tooltip_key)
            };
            Button::icon("project-diff-toggle-view-style", icon, ButtonSize::Inline)
                .label(tooltip)
                .on_action_in(&self.empty_focus, ToggleDiffViewStyle)
        };
        let controls = bar_actions()
            .flex_none()
            .child(folding)
            .child(mode_toggle)
            .child(hunk_nav)
            .into_any_element();
        Some(("project-diff-file-tools", controls))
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

    pub(crate) fn effective_style(&self) -> DiffViewStyle {
        if self.kind == ProjectDiffKind::Conflict || self.narrow_fallback {
            DiffViewStyle::Unified
        } else {
            self.preferred_style
        }
    }

    pub(crate) fn set_diff_view_style(&mut self, style: DiffViewStyle, cx: &mut Context<Self>) {
        if self.kind == ProjectDiffKind::Conflict {
            return;
        }
        self.preferred_style = style;
        self.reconcile_diff_layout(cx);
        cx.notify();
    }

    pub(crate) fn toggle_diff_view_style(&mut self, cx: &mut Context<Self>) {
        if self.kind == ProjectDiffKind::Conflict {
            return;
        }
        let next = match self.effective_style() {
            DiffViewStyle::Unified => DiffViewStyle::Split,
            DiffViewStyle::Split => DiffViewStyle::Unified,
        };
        self.set_diff_view_style(next, cx);
        if let Err(error) = update_user_settings(cx, |content| {
            content.diff_view_style = Some(next);
        }) {
            cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                "保存差异视图模式失败：{error:#}"
            ))));
        }
    }

    pub(crate) fn update_viewport_columns(&mut self, columns: usize, cx: &mut Context<Self>) {
        if self.kind == ProjectDiffKind::Conflict {
            return;
        }
        let min_width = SettingsStore::get(cx).minimum_split_diff_width;
        let next_fallback = if self.narrow_fallback {
            columns < min_width.saturating_add(NARROW_FALLBACK_HYSTERESIS_COLUMNS)
        } else {
            columns < min_width
        };
        if self.narrow_fallback != next_fallback {
            self.narrow_fallback = next_fallback;
            self.reconcile_diff_layout(cx);
            cx.notify();
        }
    }

    fn reconcile_diff_layout(&mut self, cx: &mut Context<Self>) {
        let target_layout = match self.effective_style() {
            DiffViewStyle::Unified => DiffLayout::Unified,
            DiffViewStyle::Split => DiffLayout::Split,
        };
        if self.editor.read(cx).diff_layout(cx) == target_layout {
            return;
        }
        let saved_scroll = self.editor.read(cx).capture_scroll_preservation(cx);
        self.multi_buffer.update(cx, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(target_layout == DiffLayout::Unified, cx);
        });
        self.editor.update(cx, |editor, cx| {
            editor.set_diff_layout(target_layout, cx);
            if let Some(saved) = saved_scroll {
                editor.apply_scroll_preservation(saved, cx);
            }
        });
    }

    fn new(kind: ProjectDiffKind, project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        let preferred_style = if kind == ProjectDiffKind::Conflict {
            DiffViewStyle::Unified
        } else {
            SettingsStore::get(cx).diff_view_style
        };
        let initial_layout = match preferred_style {
            DiffViewStyle::Unified => DiffLayout::Unified,
            DiffViewStyle::Split => DiffLayout::Split,
        };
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
            editor.set_diff_hunks_expanded_by_default(initial_layout == DiffLayout::Unified, cx);
            editor.set_diff_layout(initial_layout, cx);
            editor.set_diff_hunk_delegate(
                Some(Arc::new(ProjectDiffHunkDelegate {
                    view: weak_view.clone(),
                })),
                cx,
            );
            editor
        });
        let git_store = project.read(cx).git_store();
        let source = cx.new(|cx| ProjectDiffSource::new(kind, project.clone(), cx));
        let grouping = git_store.read(cx).diff_grouping();
        let own = cx.entity();
        let subscriptions = vec![
            cx.observe(&grouping, |view, grouping, cx| {
                view.document.set_grouping(*grouping.read(cx), cx);
            }),
            cx.subscribe(&source, |view, _, _, cx| view.refresh_files(cx)),
            cx.subscribe(&project, |_, _, event, cx| {
                if matches!(event, ProjectEvent::AnnotationsChanged) {
                    cx.notify();
                }
            }),
            cx.subscribe(&own, |view, _, event, cx| {
                if matches!(event, DiffViewEvent::DocumentChanged) {
                    view.sync_file_display(cx);
                }
            }),
            // diff hunk 在后台完成后由 MultiBuffer 重新物化 excerpts；
            // 此时重试待定位路径，避免首次点击只能停在默认的第一个文件，第二次点击才生效。
            cx.observe(&multi_buffer, |view, _, cx| view.sync_file_display(cx)),
            cx.subscribe(&editor, |view, _, event: &EditorEvent, cx| {
                if matches!(event, EditorEvent::BufferFoldChanged) {
                    view.document.sync_auto_folds(cx);
                }
                if matches!(
                    event,
                    EditorEvent::SelectionsChanged
                        | EditorEvent::DiffHunksExpandedChanged
                        | EditorEvent::BufferFoldChanged
                ) {
                    cx.notify();
                }
                cx.emit(DiffViewEvent::Editor(event.clone()));
            }),
            cx.observe_global::<SettingsStore>(|view, cx| {
                if view.kind != ProjectDiffKind::Conflict {
                    let configured = SettingsStore::get(cx).diff_view_style;
                    if view.preferred_style != configured {
                        view.preferred_style = configured;
                        view.reconcile_diff_layout(cx);
                        cx.notify();
                    }
                }
            }),
            cx.subscribe(&git_store, |view, _, event, cx| match event {
                GitStoreEvent::Head => {
                    view.editor
                        .update(cx, |editor, cx| editor.reset_diff_hunk_expansion_state(cx));
                }
                GitStoreEvent::ActiveRepositoryChanged => {
                    cx.emit(DiffViewEvent::RepositoryChanged);
                }
                GitStoreEvent::HunkOperationFailed(message) => {
                    cx.emit(DiffViewEvent::Editor(EditorEvent::Error(format!(
                        "变更块操作失败：{message}"
                    ))));
                }
                GitStoreEvent::Repositories
                | GitStoreEvent::RepositoryDiscoveryChanged
                | GitStoreEvent::Statuses
                | GitStoreEvent::RevisionSupportChanged
                | GitStoreEvent::StatusRefreshFinished
                | GitStoreEvent::WorktreeChanged(_)
                | GitStoreEvent::JobsUpdated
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
                project.clone(),
                source,
                editor.clone(),
                multi_buffer.clone(),
                cx,
            ),
            preferred_style,
            narrow_fallback: false,
            pending_navigation: None,
            find_bar: cx.new(move |cx| {
                FindBar::new(
                    FindBarConfig {
                        id_prefix: "project-diff",
                        key_context: "ProjectDiffFindBar",
                        query_placeholder: key::find::QUERY_DIFF,
                        replace_placeholder: key::find::REPLACE_PLACEHOLDER,
                        presentation: FindBarPresentation::Persistent,
                    },
                    language_registry,
                    cx,
                )
            }),
            _subscriptions: subscriptions,
        };
        view.document.set_grouping(*grouping.read(cx), cx);
        view.refresh_files(cx);
        view
    }

    fn refresh_files(&mut self, cx: &mut Context<Self>) {
        self.document.refresh_files(cx);
        self.reconcile_pending_navigation(cx);
        self.sync_file_display(cx);
        cx.notify();
    }

    #[cfg(test)]
    fn current_cursor_line(&self, cx: &mut Context<Self>) -> Option<usize> {
        let anchor = self.editor.read(cx).cursor_anchor();
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let offset = snapshot.projected_anchor_offset(&anchor).ok()??;
        snapshot.byte_to_line(offset).ok().map(Line::get)
    }

    fn navigate_hunk(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.kind == ProjectDiffKind::Conflict {
            return false;
        }
        let snapshot = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.snapshot(cx));
        let mut targets: Vec<(Range<usize>, DiffHunkSource)> = snapshot
            .resolved_diff_hunks()
            .into_iter()
            .map(|(_, item)| (resolved_hunk_visual_lines(&item), item.source))
            .collect();
        if targets.is_empty() {
            return false;
        }
        targets.sort_by_key(|(lines, _)| lines.start);
        let anchor = self.editor.read(cx).cursor_anchor();
        let cursor_line = snapshot
            .projected_anchor_offset(&anchor)
            .ok()
            .flatten()
            .and_then(|offset| snapshot.byte_to_line(offset).ok())
            .map_or(0, Line::get);
        let chosen = if forward {
            targets
                .iter()
                .find(|(lines, _)| lines.start > cursor_line)
                .or_else(|| targets.first())
        } else {
            targets
                .iter()
                .rev()
                .find(|(lines, _)| lines.start < cursor_line)
                .or_else(|| targets.last())
        };
        let Some((target_lines, source)) = chosen else {
            return false;
        };
        let target_path = self
            .document
            .diff_for_buffer(source.buffer_id, cx)
            .map(|subscription| subscription.diff.read(cx).path().clone());
        if let Some(path) = target_path {
            self.editor.update(cx, |editor, cx| {
                if editor.is_file_folded(&path, cx) {
                    editor.set_file_folded(&path, false, cx);
                }
            });
        }
        let target_line = target_lines
            .start
            .min(snapshot.line_count().saturating_sub(1));
        let Ok(offset) = snapshot.line_start_byte(Line::new(target_line)) else {
            return false;
        };
        let offset = offset.get();
        self.editor.update(cx, |editor, cx| {
            <Editor as Item>::navigate_to_byte_range(editor, offset..offset, cx)
        });
        cx.notify();
        true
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
                    && matches!(
                        self.document.content(&location.path),
                        Some(FileContent::Text(_))
                    )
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
            if matches!(self.document.content(path), Some(FileContent::Text(_)))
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
        if self.document.file_list().files.is_empty() {
            self.empty_focus.clone()
        } else {
            self.editor.read(cx).focus_handle()
        }
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let empty = self.document.file_list().files.is_empty();
        let content = if empty {
            DefaultPage::message("当前分组没有变更文件").into_any_element()
        } else {
            self.editor.clone().into_any_element()
        };
        let weak_view = cx.weak_entity();
        let char_width =
            (f32::from(zcv_workspace::typography_for_window(window, cx).content_size()) * 0.6)
                .max(1.0);
        let current_fallback = self.narrow_fallback;
        let min_width = SettingsStore::get(cx).minimum_split_diff_width;
        let width_observer = (self.kind != ProjectDiffKind::Conflict && !empty).then(|| {
            canvas(
                move |bounds, _window, cx| {
                    let width = f32::from(bounds.size.width);
                    if width > 0.0 {
                        let columns = (width / char_width).floor() as usize;
                        let next_fallback = if current_fallback {
                            columns < min_width.saturating_add(NARROW_FALLBACK_HYSTERESIS_COLUMNS)
                        } else {
                            columns < min_width
                        };
                        if next_fallback != current_fallback
                            && let Some(view) = weak_view.upgrade()
                        {
                            cx.defer(move |cx| {
                                view.update(cx, |view, cx| {
                                    view.update_viewport_columns(columns, cx);
                                });
                            });
                        }
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        });
        div()
            .debug_selector({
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
                let find_bar = self.find_bar.downgrade();
                move |_: &DeployDocumentFind, window, cx| {
                    if let Some(find_bar) = find_bar.upgrade() {
                        find_bar.update(cx, |bar, cx| bar.deploy(None, window, cx));
                    }
                }
            })
            .on_action({
                let find_bar = self.find_bar.downgrade();
                move |_: &DeployDocumentReplace, window, cx| {
                    if let Some(find_bar) = find_bar.upgrade() {
                        find_bar.update(cx, |bar, cx| bar.deploy_replace(window, cx));
                    }
                }
            })
            .on_action(cx.listener(|view, _: &NextHunk, _, cx| {
                view.navigate_hunk(true, cx);
            }))
            .on_action(cx.listener(|view, _: &PrevHunk, _, cx| {
                view.navigate_hunk(false, cx);
            }))
            .on_action(cx.listener(|view, _: &ToggleDiffViewStyle, _, cx| {
                view.toggle_diff_view_style(cx);
            }))
            .relative()
            .size_full()
            .children(width_observer)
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
            state: json!({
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
        state: Value,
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

fn project_diff_state(state: &Value) -> anyhow::Result<(ProjectDiffKind, Option<PathBuf>)> {
    let kind = state
        .get("kind")
        .and_then(Value::as_str)
        .and_then(deserialize_diff_kind)
        .ok_or_else(|| anyhow::anyhow!("项目差异标签缺少有效分组"))?;
    let active_path = state
        .get("active_path")
        .and_then(Value::as_str)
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
    let pane = workspace.active_pane().clone();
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
#[path = "project_diff/tests/mod.rs"]
mod tests;
