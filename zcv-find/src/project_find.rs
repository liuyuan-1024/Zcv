//! 项目级跨文件内容查找视图。
//!
//! 与文档内查找复用 FindBar 会话和快捷键；本 Item 负责跨项目内查找，
//! 并把按路径排序的 excerpts 写入 MultiBuffer。

use std::{any::TypeId, mem, path::PathBuf, time::Duration};

use gpui::{
    AnyEntity, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Task, WeakEntity, Window, div,
    prelude::*,
};
use zcv_actions::{DeployDocumentFind, DeployProjectFind};
use zcv_editor::{Editor, EditorEvent};
use zcv_i18n::{key, t};
use zcv_multi_buffer::{ExcerptLocation, ExcerptRange, MultiBuffer};
use zcv_project::{FileSaveConflictPolicy, Project};
use zcv_text::SearchQuery;
use zcv_ui::{Button, ButtonSize};
use zcv_workspace::{
    Direction, Item, ItemEvent, ItemHandle, SearchEvent, SearchableItem, SearchableItemHandle,
    SerializedItemProvider, SerializedPaneItem, StatusItemView, Workspace,
};

use crate::{FindBar, FindBarConfig, FindBarPresentation, FindToolbarHost, MatchOptions};

const PROJECT_FIND_SERIALIZED_KIND: &str = "project-find";

/// 项目内查找标签自身持久化的查询状态。
///
/// 匹配选项以 [`MatchOptions`] 表达，序列化时与查询字段并列。
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct ProjectFindState {
    query: String,
    #[serde(flatten)]
    options: MatchOptions,
}

#[derive(Clone, Debug)]
pub(crate) enum ProjectFindEvent {
    Updated,
    Edited,
    DirtyChanged,
    OpenExcerptsRequested(Vec<ExcerptLocation>),
}

/// 输入防抖窗口：快速连续击键合并为一次全项目扫描。
const SEARCH_DEBOUNCE: Duration = Duration::from_millis(100);
/// 流式装配的批大小：收满该数量片段才追加一次 MultiBuffer。
const SEARCH_BATCH_SIZE: usize = 16;
/// 批次间的让出间隔：每批装配后给主循环一次重绘机会。
const SEARCH_BATCH_YIELD: Duration = Duration::from_millis(1);

pub(crate) struct ProjectFindView {
    project: Entity<Project>,
    results_editor: Entity<Editor>,
    excerpts: Entity<MultiBuffer>,
    search_generation: u64,
    debounce_task: Option<Task<()>>,
    pending_search: Option<Task<()>>,
    search_error: Option<String>,
    /// 本 Item 的查找会话：查询、匹配选项、可见性与按键接线由它唯一持有。
    find_bar: Entity<FindBar>,
    _subscriptions: Vec<Subscription>,
}

impl FindToolbarHost for ProjectFindView {
    fn find_bar(&self) -> &Entity<FindBar> {
        &self.find_bar
    }

    fn leading_control(&self, cx: &App) -> Option<(&'static str, gpui::AnyElement)> {
        Some((
            "project-find-file-tools",
            zcv_editor::file_folding_button("project-find-expansion", &self.results_editor, cx),
        ))
    }
}

pub(crate) struct ProjectFindSerializedItemProvider;

impl SerializedItemProvider for ProjectFindSerializedItemProvider {
    fn kind(&self) -> &'static str {
        PROJECT_FIND_SERIALIZED_KIND
    }

    fn restore(
        &self,
        state: serde_json::Value,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>> {
        let state: ProjectFindState = match serde_json::from_value(state) {
            Ok(state) => state,
            Err(error) => {
                return Task::ready(Err(anyhow::anyhow!("项目内查找标签状态无效：{error}")));
            }
        };
        let view = cx.new(|cx| ProjectFindView::new(project, cx));
        let find_bar = view.read(cx).find_bar.clone();
        find_bar.update(cx, |bar, cx| bar.restore(&state.query, state.options, cx));
        find_bar.update(cx, |bar, cx| bar.deploy(None, window, cx));
        subscribe_to_open_excerpts(&view, window, cx);
        Task::ready(Ok(Box::new(view) as Box<dyn ItemHandle>))
    }
}

impl ProjectFindView {
    pub(crate) fn new(project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        // 查找输入框共享 Project 持有的唯一语言注册表，不自建。
        let language_registry = project.read(cx).language_registry();
        let excerpts = cx.new(MultiBuffer::empty);
        let results_editor = cx.new(|cx| {
            let mut editor = Editor::for_multi_buffer(excerpts.clone(), cx);
            editor.bind_annotations(project.clone(), cx);
            editor
        });
        let subscriptions = vec![
            cx.observe(&results_editor, |_, _, cx| cx.notify()),
            cx.subscribe(
                &results_editor,
                |_, _, event: &EditorEvent, cx| match event {
                    EditorEvent::Edited { .. } => cx.emit(ProjectFindEvent::Edited),
                    EditorEvent::DirtyChanged => cx.emit(ProjectFindEvent::DirtyChanged),
                    EditorEvent::OpenExcerptsRequested { locations, .. } => {
                        cx.emit(ProjectFindEvent::OpenExcerptsRequested(locations.clone()));
                    }
                    EditorEvent::PathChanged
                    | EditorEvent::FileDeleted
                    | EditorEvent::DocumentChanged
                    | EditorEvent::SelectionsChanged
                    | EditorEvent::Scrolled => {}
                    EditorEvent::DiffHunksExpandedChanged | EditorEvent::BufferFoldChanged => {}
                    EditorEvent::Error(_) => {}
                },
            ),
        ];
        Self {
            project,
            results_editor,
            excerpts,
            search_generation: 0,
            debounce_task: None,
            pending_search: None,
            search_error: None,
            find_bar: cx.new(move |cx| {
                FindBar::new(
                    FindBarConfig {
                        id_prefix: "project-find",
                        key_context: "ProjectFindBar",
                        query_placeholder: key::find::QUERY_PROJECT,
                        replace_placeholder: key::find::REPLACE_PLACEHOLDER,
                        presentation: FindBarPresentation::Persistent,
                    },
                    language_registry,
                    cx,
                )
            }),
            _subscriptions: subscriptions,
        }
    }

    fn run_search(&mut self, query: SearchQuery, window: &mut Window, cx: &mut Context<Self>) {
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        if query.query.is_empty() {
            self.reset_results(None, window, cx);
            return;
        }
        if let Err(error) = query.prepare() {
            self.reset_results(Some(error.to_string()), window, cx);
            return;
        }
        self.search_error = None;

        let results = self
            .project
            .update(cx, |project, cx| project.search(query.clone(), cx));
        let search_task = results.task;
        let results_rx = results.rx;
        self.excerpts.update(cx, |buffer, cx| buffer.clear(cx));
        self.results_editor.update(cx, |editor, cx| {
            SearchableItem::clear_search(editor, window, cx)
        });
        cx.emit(SearchEvent::MatchesInvalidated);
        cx.notify();

        let show_root = self.project.read(cx).has_multiple_roots();
        let project = self.project.clone();
        let results_editor = self.results_editor.clone();
        self.pending_search = Some(cx.spawn_in(window, async move |this, cx| {
            let _search_task = search_task;
            // 项目按根 id 顺序、根内自然路径顺序发送文件；组合文档以同序批量追加。
            let mut batched = Vec::<Vec<ExcerptRange>>::new();
            let mut batched_excerpt_count = 0usize;
            loop {
                // 被更新的查询取代时放弃本次流式装配；
                // 放弃通道会让后台在下次发送时感知并提前结束扫描。
                if this
                    .update_in(cx, |this, _, _| this.search_generation != generation)
                    .unwrap_or(true)
                {
                    break;
                }
                let item = match results_rx.recv().await {
                    Ok(item) => item,
                    // 通道关闭：后台扫描结束，装配剩余批次。
                    Err(_) => break,
                };
                // 文件读取和文本构建留在后台；Project 仍按路径安装或复用唯一文档。
                let loading = project.update(cx, |project, cx| {
                    project.open_buffer_async(item.path.clone(), cx)
                });
                let project_path = item.project_path.clone();
                // 根标签只用于消歧多根项目；单根项目的搜索 header 与大纲显示相对路径。
                let display_path = PathBuf::from(
                    item.display_path
                        .project_relative_path(show_root)
                        .unwrap_or_else(|| item.display_path.to_display_string()),
                );
                let Ok(source) = loading.await else {
                    continue;
                };
                if this
                    .update_in(cx, |this, _, _| this.search_generation != generation)
                    .unwrap_or(true)
                {
                    break;
                }
                let excerpts = item
                    .excerpts
                    .into_iter()
                    .map(|excerpt| {
                        ExcerptRange::new(source.clone(), excerpt.range, excerpt.matches)
                            .with_project_path(project_path.clone())
                            .with_display_path(display_path.clone())
                    })
                    .collect::<Vec<_>>();
                batched_excerpt_count += excerpts.len();
                batched.push(excerpts);
                if batched_excerpt_count < SEARCH_BATCH_SIZE {
                    continue;
                }
                let batch = mem::take(&mut batched);
                batched_excerpt_count = 0;
                this.update_in(cx, |this, _window, cx| {
                    this.append_search_batch(batch, &results_editor, query.clone(), cx);
                })
                .ok();
                // 让出主循环：每批装配后重绘，结果渐进可见。
                cx.background_executor().timer(SEARCH_BATCH_YIELD).await;
            }
            this.update_in(cx, |this, _window, cx| {
                if this.search_generation != generation {
                    return;
                }
                if !batched.is_empty() {
                    this.append_search_batch(batched, &results_editor, query, cx);
                }
                this.pending_search = None;
                cx.emit(SearchEvent::MatchesInvalidated);
                cx.emit(ProjectFindEvent::Updated);
                cx.notify();
            })
            .ok();
        }));
    }

    /// 将新增片段追加到组合文档，并按最终投影一次更新该批匹配高亮。
    fn append_search_batch(
        &mut self,
        batches: Vec<Vec<ExcerptRange>>,
        results_editor: &Entity<Editor>,
        query: SearchQuery,
        cx: &mut Context<Self>,
    ) {
        let appended = self.excerpts.update(cx, |buffer, cx| {
            buffer.append_excerpts_for_paths(batches, cx)
        });
        results_editor.update(cx, |editor, cx| {
            editor.append_search_ranges(query, appended, cx)
        });
        cx.emit(SearchEvent::MatchesInvalidated);
        cx.notify();
    }

    fn reset_results(
        &mut self,
        error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.debounce_task = None;
        self.pending_search = None;
        self.search_error = error;
        self.excerpts.update(cx, |buffer, cx| buffer.clear(cx));
        self.results_editor.update(cx, |editor, cx| {
            SearchableItem::clear_search(editor, window, cx)
        });
        cx.emit(SearchEvent::MatchesInvalidated);
        cx.emit(ProjectFindEvent::Updated);
        cx.notify();
    }
}

impl EventEmitter<ProjectFindEvent> for ProjectFindView {}
impl EventEmitter<SearchEvent> for ProjectFindView {}

impl Focusable for ProjectFindView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.results_editor.read(cx).focus_handle()
    }
}

impl Render for ProjectFindView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (match_count, _) = SearchableItem::search_count(self, cx);
        let has_results = match_count > 0;
        let has_query = !self.find_bar.read(cx).query_text(cx).is_empty();
        let is_searching = self.debounce_task.is_some() || self.pending_search.is_some();
        let empty_message = if has_results || !has_query {
            None
        } else if let Some(error) = self.search_error.as_ref() {
            Some(zcv_i18n::fmt::find::invalid_regex(cx, error))
        } else if is_searching {
            Some(t(cx, key::find::SEARCHING).to_owned())
        } else {
            Some(t(cx, key::find::NO_RESULTS).to_owned())
        };

        div()
            .on_action({
                let find_bar = self.find_bar.downgrade();
                move |_: &DeployDocumentFind, window, cx| {
                    if let Some(find_bar) = find_bar.upgrade() {
                        find_bar.update(cx, |bar, cx| bar.deploy(None, window, cx));
                    }
                }
            })
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .when(has_results, |element| {
                        element.child(self.results_editor.clone())
                    })
                    .when_some(empty_message, |element, message| {
                        element.child(zcv_ui::centered_empty_state(cx).child(message))
                    }),
            )
    }
}

impl Item for ProjectFindView {
    type Event = ProjectFindEvent;

    fn tab_content_text(&self, cx: &App) -> SharedString {
        t(cx, key::find::PROJECT_FIND_TITLE).into()
    }

    fn tab_icon(&self, _cx: &App) -> Option<SharedString> {
        Some("icons/magnifying_glass.svg".into())
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        // 查询与选项的唯一权威在共享查找栏；序列化时读取，不另存副本。
        let state = ProjectFindState {
            query: self.find_bar.read(cx).query_text(cx),
            options: self.find_bar.read(cx).options(),
        };
        Some(SerializedPaneItem::Custom {
            kind: PROJECT_FIND_SERIALIZED_KIND.into(),
            state: serde_json::to_value(state).ok()?,
        })
    }

    fn to_item_events(event: &Self::Event, emit: &mut dyn FnMut(ItemEvent)) {
        match event {
            ProjectFindEvent::Updated => emit(ItemEvent::UpdateTab),
            ProjectFindEvent::Edited => emit(ItemEvent::Edit),
            ProjectFindEvent::DirtyChanged => emit(ItemEvent::UpdateTab),
            ProjectFindEvent::OpenExcerptsRequested(_) => {}
        }
    }

    fn active_path(&self, cx: &App) -> Option<PathBuf> {
        self.results_editor
            .read(cx)
            .excerpt_location(cx)
            .map(|location| location.path)
    }

    fn multi_buffer(&self, _cx: &App) -> Option<Entity<MultiBuffer>> {
        Some(self.excerpts.clone())
    }

    /// 搜索结果同样是编辑器：
    /// 把内层 `results_editor` 暴露给编辑器级消费者（状态栏、代码大纲等）。
    fn act_as_type(
        &self,
        type_id: TypeId,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<AnyEntity> {
        if type_id == TypeId::of::<Self>() {
            Some(self_handle.clone().into())
        } else if type_id == TypeId::of::<Editor>() {
            Some(self.results_editor.clone().into())
        } else {
            None
        }
    }

    fn can_save(&self, cx: &App) -> bool {
        <Editor as Item>::can_save(self.results_editor.read(cx), cx)
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.results_editor.read(cx).is_dirty(cx)
    }

    fn conflicted_file_paths(&self, cx: &App) -> Vec<PathBuf> {
        <Editor as Item>::conflicted_file_paths(self.results_editor.read(cx), cx)
    }

    fn save(
        &mut self,
        project: Entity<Project>,
        conflict_policy: FileSaveConflictPolicy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.results_editor.update(cx, |editor, cx| {
            <Editor as Item>::save(editor, project, conflict_policy, window, cx)
        })
    }

    fn reload_conflicted_files(
        &mut self,
        project: Entity<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        self.results_editor.update(cx, |editor, cx| {
            <Editor as Item>::reload_conflicted_files(editor, project, window, cx)
        })
    }

    /// 当前 Item 的搜索目标是项目内查找视图本身；结果编辑器只展示项目查询结果。
    fn as_searchable(
        &self,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn SearchableItemHandle>> {
        Some(Box::new(self_handle.clone()))
    }
}

impl SearchableItem for ProjectFindView {
    /// 项目内查找结果只读，不支持替换。
    fn supports_replace(&self, _cx: &App) -> bool {
        false
    }

    fn search(&mut self, query: &SearchQuery, window: &mut Window, cx: &mut Context<Self>) {
        // 防抖合并击键；等窗内出现更新的查询（或搜索被清空）时放弃本次搜索。
        self.search_generation = self.search_generation.wrapping_add(1);
        let generation = self.search_generation;
        let query = query.clone();
        self.debounce_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            this.update_in(cx, |this, window, cx| {
                if this.search_generation == generation {
                    this.debounce_task = None;
                    this.run_search(query, window, cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_generation = self.search_generation.wrapping_add(1);
        self.reset_results(None, window, cx);
    }

    fn search_count(&self, cx: &App) -> (usize, Option<usize>) {
        SearchableItem::search_count(self.results_editor.read(cx), cx)
    }

    fn search_error(&self, _cx: &App) -> Option<String> {
        self.search_error.clone()
    }

    fn activate_match_in_direction(
        &mut self,
        direction: Direction,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.results_editor.update(cx, |editor, cx| {
            SearchableItem::activate_match_in_direction(editor, direction, count, window, cx)
        });
        cx.emit(SearchEvent::ActiveMatchChanged);
        cx.notify();
    }
}

/// 把项目内查找的「打开片段」请求接到工作区打开文件。
///
/// 新建（deploy）与布局恢复（restore）两条创建路径都必须接线：
/// 订阅属于 Workspace，视图自身只发事件，恢复出的标签漏接就再没有人处理打开请求。
fn subscribe_to_open_excerpts(
    view: &Entity<ProjectFindView>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    cx.subscribe_in(view, window, |workspace, _, event, window, cx| {
        let ProjectFindEvent::OpenExcerptsRequested(locations) = event else {
            return;
        };
        for location in locations {
            workspace.open_path_at(
                location.path.clone(),
                location.source_range.start().get()..location.source_range.end().get(),
                window,
                cx,
            );
        }
    })
    .detach();
}

pub(crate) fn deploy(
    workspace: &mut Workspace,
    seed: Option<String>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let pane = workspace.active_pane().clone();
    let existing = pane
        .read(cx)
        .tabs()
        .find_map(|item| item.act_as::<ProjectFindView>(cx));
    if let Some(existing) = existing {
        let item_id = existing.entity_id();
        pane.update(cx, |pane, cx| pane.activate_tab(item_id, window, cx));
        // 查找栏以项目内查找视图为目标，deploy 会读取视图，不能在视图更新期间调用。
        let find_bar = existing.read(cx).find_bar.clone();
        find_bar.update(cx, |bar, cx| bar.deploy(seed, window, cx));
        return;
    }

    let project = workspace.project().clone();
    let view = cx.new(|cx| ProjectFindView::new(project, cx));
    let find_bar = view.read(cx).find_bar.clone();
    find_bar.update(cx, |bar, cx| bar.deploy(seed, window, cx));
    subscribe_to_open_excerpts(&view, window, cx);
    workspace.open_item(Box::new(view), window, cx);
    // open_item 会把焦点交给 Item 主内容（结果编辑器）；项目内查找打开后应直接可输入。
    find_bar.update(cx, |bar, cx| bar.focus_query(window, cx));
}

/// 状态栏中的项目内查找入口。
pub(crate) struct ProjectFindButton {
    workspace: WeakEntity<Workspace>,
}

impl ProjectFindButton {
    pub(crate) fn new(workspace: WeakEntity<Workspace>) -> Self {
        Self { workspace }
    }
}

impl StatusItemView for ProjectFindButton {
    fn set_active_pane_item(&mut self, _item: Option<&dyn ItemHandle>, _cx: &mut Context<Self>) {}
}

impl Render for ProjectFindButton {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = self.workspace.clone();
        Button::icon(
            "project-find-button",
            "icons/magnifying_glass.svg",
            ButtonSize::Compact,
        )
        .on_action_click(DeployProjectFind, move |_, window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    crate::deploy_project_find(workspace, window, cx);
                })
                .ok();
        })
        .into_any_element()
    }
}

#[cfg(test)]
#[path = "tests/project_find_tests.rs"]
mod tests;
