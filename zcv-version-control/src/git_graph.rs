//! GitGraphView —— 只读图形化提交历史视图（workspace Item）。
//!
//! 数据来自 GitStore 的后台分批加载（`load_commit_graph`），lane 布局由 `crate::graph::GraphLayoutState` 逐行计算；
//! 视图侧只负责用 `gpui::canvas` 把每行的绘制指令画成圆点与连线，并渲染提交文本。
//! 与 `DiffView` 一致，通过 `deploy_at` 在 pane 中打开/复用，不做序列化持久化。

use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    App, Bounds, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, Font,
    InteractiveElement, IntoElement, IsZero, MouseButton, PathBuilder, Pixels, Point, Render, Rgba,
    ScrollHandle, ScrollStrategy, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, TextRun, UniformListScrollHandle, WeakEntity, Window, canvas, div, point, prelude::*, px,
    uniform_list,
};
use zcv_actions::{
    Backtab, DeployDocumentFind, FindNext, FindPrevious, Tab, ToggleCaseSensitive, ToggleRegex,
    ToggleWholeWord,
};
use zcv_git::GraphCommit;

use crate::graph::{GraphLayoutState, GraphLine, GraphRowLayout};
use zcv_find::{FindBar, FindBarBinding, FindBarConfig, FindBarPresentation};
use zcv_project::{GitStoreEvent, Project};
use zcv_text::{SearchQuery, WordBoundaryPolicy};
use zcv_theme::{
    color::{self, ThemeColors},
    fixed, radius, scale, typography,
};
use zcv_ui::{
    Clickable, ContextMenu, ContextMenuEntry, ContextMenuHost, Divider, DividerTone, ListItem,
    MouseInteraction, Scrollbar, TextSize, TooltipSpec,
};
use zcv_workspace::{
    Direction, Item, ItemHandle, PaneToolbarItemEvent, PaneToolbarItemLocation,
    PaneToolbarItemView, SearchEvent, SearchableItem, SearchableItemHandle, SerializedItemProvider,
    SerializedPaneItem, Workspace, typography_for_window,
};

// ── 布局常量 ────────────────────────────────

/// 单条 lane 的水平宽度。
const LANE_WIDTH: Pixels = px(16.0);
/// 提交圆点半径。
const CIRCLE_RADIUS: Pixels = px(3.5);
/// 连线线宽。
const LINE_WIDTH: Pixels = px(1.5);
const COLUMN_COUNT: usize = 5;
// Git 图形列布局是测量驱动的像素布局，以下为图内局部常量，不属于 UI 结构间距刻度。
const COLUMN_MIN_WIDTH: Pixels = px(16.0);
const COLUMN_RESIZE_MAX_WIDTHS: [Pixels; COLUMN_COUNT] =
    [px(320.0), px(800.0), px(256.0), px(224.0), px(160.0)];
const COLUMN_CONTENT_MAX_WIDTHS: [Pixels; COLUMN_COUNT] =
    [px(256.0), px(640.0), px(192.0), px(160.0), px(112.0)];
/// 单批加载的提交数上限。
const BATCH_SIZE: usize = 100;
/// 距列表末尾多少行时预加载下一批。
const PRELOAD_ROWS: usize = 10;
const GIT_GRAPH_SERIALIZED_KIND: &str = "git-graph";

/// 一行 = 一条提交数据 + 其逐行布局指令。
struct GraphRow {
    commit: GraphCommit,
    layout: GraphRowLayout,
}

/// 列边界的拖拽载荷；
/// 实际宽度由 GitGraphView 持有，避免建立第二份列状态。
struct DraggedGitGraphColumn(usize);

impl Render for DraggedGitGraphColumn {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

struct ColumnResizeState {
    boundary: usize,
    last_x: Pixels,
}

#[derive(Clone)]
struct GitGraphRowRenderContext {
    colors: ThemeColors,
    palette: [Rgba; 6],
    row_height: Pixels,
    ref_chip_typography: (Pixels, Pixels),
    column_widths: [Pixels; COLUMN_COUNT],
    graph_content_width: Pixels,
    weak: WeakEntity<GitGraphView>,
}

pub(crate) struct GitGraphView {
    focus: FocusHandle,
    project: Entity<Project>,
    /// 已加载并完成布局的行（按 `git log` 顺序）。
    rows: Vec<GraphRow>,
    /// 跨批次承载 lane 占用状态，分批追加时复用同一实例。
    layout: GraphLayoutState,
    /// 已加载行的最大 lane 数，随追加增量更新。
    max_lanes: usize,
    /// 下一批加载的偏移量：已加载的提交数量（`None` 表示从历史开头开始）。
    offset: Option<usize>,
    /// 使仓库或分支更新时已经在途的旧加载结果失效。
    load_generation: u64,
    loading: bool,
    /// 无更多提交（加载到空批或不足一批）。
    reached_end: bool,
    /// 当前选中行下标。
    selected: Option<usize>,
    search_matches: Vec<usize>,
    active_search_match: Option<usize>,
    scroll_handle: UniformListScrollHandle,
    scrollbar: Scrollbar<UniformListScrollHandle>,
    horizontal_scroll_handle: ScrollHandle,
    horizontal_scrollbar: Scrollbar<ScrollHandle>,
    column_widths: [Pixels; COLUMN_COUNT],
    content_fit_widths: [Pixels; COLUMN_COUNT],
    content_fit_row_count: usize,
    content_fit_font_size: Pixels,
    column_widths_customized: [bool; COLUMN_COUNT],
    pending_column_reset: Option<usize>,
    column_resize: Option<ColumnResizeState>,
    _git_subscription: Subscription,
    /// 共享搜索栏会话：查询、匹配选项、可见性与按键接线由它唯一持有。
    find_bar: Entity<FindBar>,
    /// 提交行右键菜单宿主。
    context_menu: ContextMenuHost,
}

/// Git 提交图的搜索工具栏。
///
/// 作为 Pane 工具项存在：活动 Item 是提交图视图时显示搜索栏，否则隐藏；
/// 搜索目标是提交图视图自身（它实现 SearchableItem，命中计算保留在视图领域逻辑中）。
pub(crate) struct GitGraphFindControls {
    active_view: Option<Entity<GitGraphView>>,
    binding: FindBarBinding,
}

impl GitGraphFindControls {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|controls, cx| controls.binding.clear(cx))
            .detach();
        Self {
            active_view: None,
            binding: FindBarBinding::default(),
        }
    }
}

impl EventEmitter<PaneToolbarItemEvent> for GitGraphFindControls {}

impl PaneToolbarItemView for GitGraphFindControls {
    fn set_active_pane_item(
        &mut self,
        item: Option<&dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneToolbarItemLocation {
        self.active_view = item.and_then(|item| item.act_as::<GitGraphView>(cx));
        let active = self.active_view.as_ref().and_then(|view| {
            let target = view.as_searchable(cx)?.downgrade();
            Some((view.read(cx).find_bar.clone(), target))
        });
        self.binding.set_active(active, window, cx);
        if self.binding.active_bar().is_none() {
            return PaneToolbarItemLocation::Hidden;
        }
        PaneToolbarItemLocation::PrimaryLeft
    }
}

impl Render for GitGraphFindControls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(find_bar) = self.binding.active_bar().cloned() else {
            return gpui::Empty.into_any_element();
        };
        find_bar
            .update(cx, |bar, cx| bar.render(window, cx))
            .into_any_element()
    }
}

impl GitGraphView {
    fn new(project: Entity<Project>, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let scroll_handle = UniformListScrollHandle::default();
        let owner = cx.entity_id();
        let scrollbar = Scrollbar::vertical(scroll_handle.clone(), owner);
        let git_store = project.read(cx).git_store();
        let language_registry = project.read(cx).language_registry();
        let find_bar = cx.new(move |cx| {
            FindBar::new(
                FindBarConfig {
                    id_prefix: "git-graph",
                    key_context: "GitGraphFindBar",
                    query_placeholder: "在提交图中查找",
                    replace_placeholder: "替换为…",
                    presentation: FindBarPresentation::Persistent,
                },
                language_registry,
                cx,
            )
        });
        let git_subscription = cx.subscribe(&git_store, |view, _, event, cx| {
            if matches!(
                event,
                GitStoreEvent::Repositories
                    | GitStoreEvent::Head
                    | GitStoreEvent::ActiveRepositoryChanged
            ) {
                view.reload(cx);
            }
        });
        let horizontal_scroll_handle = ScrollHandle::new();
        let context_menu = ContextMenuHost::new(focus.clone(), cx.entity_id());
        let mut view = Self {
            focus,
            project,
            rows: Vec::new(),
            layout: GraphLayoutState::new(),
            max_lanes: 0,
            offset: None,
            load_generation: 0,
            loading: false,
            reached_end: false,
            selected: None,
            search_matches: Vec::new(),
            active_search_match: None,
            scroll_handle,
            scrollbar,
            horizontal_scroll_handle: horizontal_scroll_handle.clone(),
            horizontal_scrollbar: Scrollbar::horizontal(horizontal_scroll_handle, owner),
            column_widths: [COLUMN_MIN_WIDTH; COLUMN_COUNT],
            content_fit_widths: [COLUMN_MIN_WIDTH; COLUMN_COUNT],
            content_fit_row_count: 0,
            content_fit_font_size: px(0.0),
            column_widths_customized: [false; COLUMN_COUNT],
            pending_column_reset: None,
            column_resize: None,
            _git_subscription: git_subscription,
            find_bar,
            context_menu,
        };
        view.load_more(cx);
        view
    }

    fn deploy_commit_context_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        self.selected = Some(index);
        let oid = row.commit.oid.clone();
        let short_sha = oid.get(..7).unwrap_or(&oid).to_string();
        let subject = row.commit.subject.clone();
        let author = row.commit.author_name.clone();

        let menu = ContextMenu::build(window, cx, move |menu, _, _| {
            menu.entry(
                ContextMenuEntry::new("复制提交信息").handler(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(subject.clone()));
                }),
            )
            .entry(
                ContextMenuEntry::new("复制提交作者").handler(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(author.clone()));
                }),
            )
            .entry(
                ContextMenuEntry::new("复制提交哈希").handler(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(oid.clone()));
                }),
            )
            .entry(
                ContextMenuEntry::new("复制提交短哈希").handler(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(short_sha.clone()));
                }),
            )
        });

        self.context_menu.deploy_at_position(
            menu,
            position,
            |view| &mut view.context_menu,
            window,
            cx,
        );
    }

    fn begin_column_resize(&mut self, boundary: usize, x: Pixels, cx: &mut Context<Self>) {
        if boundary + 1 >= COLUMN_COUNT {
            return;
        }
        self.column_resize = Some(ColumnResizeState {
            boundary,
            last_x: x,
        });
        cx.notify();
    }

    fn resize_column(&mut self, boundary: usize, delta: Pixels, cx: &mut Context<Self>) {
        let allowed_delta = resize_column_widths(&mut self.column_widths, boundary, delta);
        if allowed_delta.is_zero() {
            return;
        }
        self.column_widths_customized[boundary] = true;
        self.column_widths_customized[boundary + 1] = true;
        cx.notify();
    }

    fn reset_column(&mut self, boundary: usize, cx: &mut Context<Self>) {
        if boundary >= COLUMN_COUNT - 1 {
            return;
        }
        self.column_widths_customized[boundary] = false;
        self.pending_column_reset = Some(boundary);
        cx.notify();
    }

    fn finish_column_resize(&mut self, cx: &mut Context<Self>) {
        if self.column_resize.take().is_some() {
            cx.notify();
        }
    }

    /// 清空旧分支的投影，并从指定仓库的全部 refs 重新加载。
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_generation = self.load_generation.wrapping_add(1);
        self.rows.clear();
        self.layout = GraphLayoutState::new();
        self.max_lanes = 0;
        self.content_fit_row_count = 0;
        self.offset = None;
        self.loading = false;
        self.reached_end = false;
        self.selected = None;
        self.search_matches.clear();
        self.active_search_match = None;
        self.load_more(cx);
    }

    /// 加载下一批提交；`loading`/`reached_end` 时跳过。后台读完成后回到实体逐条布局追加。
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let git_store = self.project.read(cx).git_store();
        if self.loading
            || self.reached_end
            || git_store.read(cx).active_repository_workdir().is_none()
        {
            return;
        }
        self.loading = true;
        let offset = self.offset;
        let generation = self.load_generation;
        let load = git_store.read(cx).load_commit_graph(offset, BATCH_SIZE);
        cx.spawn(async move |this, cx| {
            let commits = load.await;
            this.update(cx, |view, cx| {
                if view.load_generation != generation {
                    return;
                }
                view.loading = false;
                match commits {
                    Ok(commits) => view.append_commits(commits, cx),
                    // 读取失败按“到底”处理，避免反复重试刷屏。
                    Err(_) => {
                        view.reached_end = true;
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 把一批提交逐条布局后追加到 `rows`，并推进偏移量/到底标记。
    fn append_commits(&mut self, commits: Vec<GraphCommit>, cx: &mut Context<Self>) {
        if commits.is_empty() {
            self.reached_end = true;
            cx.notify();
            return;
        }
        let batch_len = commits.len();
        for commit in commits {
            let layout = self.layout.push(&commit);
            self.max_lanes = self.max_lanes.max(layout.max_lanes);
            self.rows.push(GraphRow { commit, layout });
        }
        self.offset = Some(self.rows.len());
        if batch_len < BATCH_SIZE {
            self.reached_end = true;
        }
        let query = self.find_bar.read(cx).query_text(cx);
        if query.is_empty() {
            cx.notify();
        } else {
            let options = self.find_bar.read(cx).options();
            self.run_search(
                &SearchQuery {
                    query,
                    case_sensitive: options.case_sensitive,
                    whole_word: options.whole_word,
                    regex: options.regex,
                },
                cx,
            );
        }
    }
}

impl EventEmitter<SearchEvent> for GitGraphView {}

impl Focusable for GitGraphView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.find_bar.read(cx).query_focus_handle(cx)
    }
}

impl Render for GitGraphView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *color::current(cx);
        let palette = lane_palette(&colors);
        let type_scale = typography_for_window(window, cx);
        let row_height = row_height(type_scale.content_line(), window.rem_size());
        // 视图体聚焦时仍走 GitGraphFindBar 键位上下文：
        // 提交图自身没有按键处理，搜索 action 一律转发给它持有的 FindBar。
        // 转发用弱句柄而非 cx.listener，后者会在回调期间租借视图，而 FindBar 的导航/选项操作又要回写本视图，造成同一实体二次租借。
        let root = div()
            .debug_selector(|| "git-graph-view".into())
            .size_full()
            .track_focus(&self.focus)
            .key_context("GitGraphFindBar")
            .on_action({
                let bar = self.find_bar.downgrade();
                move |_: &DeployDocumentFind, window, cx| {
                    if let Some(bar) = bar.upgrade() {
                        bar.update(cx, |bar, cx| bar.deploy(None, window, cx));
                    }
                }
            })
            .on_action({
                let bar = self.find_bar.downgrade();
                move |_: &FindNext, window, cx| {
                    if let Some(bar) = bar.upgrade() {
                        bar.update(cx, |bar, cx| bar.find_next(window, cx));
                    }
                }
            })
            .on_action({
                let bar = self.find_bar.downgrade();
                move |_: &FindPrevious, window, cx| {
                    if let Some(bar) = bar.upgrade() {
                        bar.update(cx, |bar, cx| bar.find_previous(window, cx));
                    }
                }
            })
            .on_action({
                let bar = self.find_bar.downgrade();
                move |_: &ToggleCaseSensitive, window, cx| {
                    if let Some(bar) = bar.upgrade() {
                        bar.update(cx, |bar, cx| bar.toggle_case_sensitive(window, cx));
                    }
                }
            })
            .on_action({
                let bar = self.find_bar.downgrade();
                move |_: &ToggleWholeWord, window, cx| {
                    if let Some(bar) = bar.upgrade() {
                        bar.update(cx, |bar, cx| bar.toggle_whole_word(window, cx));
                    }
                }
            })
            .on_action({
                let bar = self.find_bar.downgrade();
                move |_: &ToggleRegex, window, cx| {
                    if let Some(bar) = bar.upgrade() {
                        bar.update(cx, |bar, cx| bar.toggle_regex(window, cx));
                    }
                }
            })
            .on_action({
                let bar = self.find_bar.downgrade();
                move |_: &Tab, window, cx| {
                    if let Some(bar) = bar.upgrade() {
                        bar.update(cx, |bar, cx| bar.focus_query(window, cx));
                    }
                }
            })
            .on_action({
                let bar = self.find_bar.downgrade();
                move |_: &Backtab, window, cx| {
                    if let Some(bar) = bar.upgrade() {
                        bar.update(cx, |bar, cx| bar.focus_query(window, cx));
                    }
                }
            })
            .bg(colors.editor_background)
            // 提交文本属于内容：字号走内容通道，字体族沿用 UI 比例字体，只有短 SHA 用等宽。
            .font(typography::ui_font())
            .text_size(type_scale.content_size())
            .text_color(colors.text);
        if self.rows.is_empty() {
            let message = if self.loading {
                "加载中…"
            } else {
                "暂无提交历史"
            };
            return root.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .text_color(colors.text_placeholder)
                    .child(message),
            );
        }

        let has_query = !self.find_bar.read(cx).query_text(cx).is_empty();
        let len = if !has_query {
            self.rows.len()
        } else {
            self.search_matches.len()
        };
        self.update_content_fit_widths(window, cx);
        let weak = cx.weak_entity();
        let column_widths = self.column_widths;
        let graph_content_width = self.max_lanes as f32 * LANE_WIDTH;
        let content_width = column_widths
            .iter()
            .copied()
            .fold(px(0.0), |total, width| total + width);
        let resize_weak = weak.clone();
        let finish_resize =
            |view: &mut Self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
                view.finish_column_resize(cx)
            };
        let root = root
            .on_drag_move::<DraggedGitGraphColumn>(move |event, _, cx| {
                let boundary = event.drag(cx).0;
                let x = event.event.position.x;
                if let Some(view) = resize_weak.upgrade() {
                    view.update(cx, |view, cx| {
                        let Some(resize) = view.column_resize.as_ref() else {
                            return;
                        };
                        if resize.boundary != boundary {
                            return;
                        }
                        let delta = x - resize.last_x;
                        view.resize_column(boundary, delta, cx);
                        if let Some(resize) = view.column_resize.as_mut() {
                            resize.last_x = x;
                        }
                    });
                    cx.stop_propagation();
                }
            })
            .when(self.column_resize.is_some(), |root| {
                root.on_mouse_up(MouseButton::Left, cx.listener(finish_resize))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(finish_resize))
            });
        let row_context = GitGraphRowRenderContext {
            colors,
            palette,
            row_height,
            ref_chip_typography: TextSize::Xs.resolve(window.rem_size(), cx),
            column_widths,
            graph_content_width,
            weak: weak.clone(),
        };
        let mut list = uniform_list(
            "git-graph-list",
            len,
            cx.processor(move |view, range: std::ops::Range<usize>, _window, cx| {
                // 渲染到接近末尾时预加载下一批（load_more 内部对 loading/reached_end 幂等）。
                if range.end >= len.saturating_sub(PRELOAD_ROWS) {
                    view.load_more(cx);
                }
                range
                    .filter_map(|display_index| {
                        let index = if !has_query {
                            display_index
                        } else {
                            *view.search_matches.get(display_index)?
                        };
                        let row = view.rows.get(index)?;
                        Some(
                            render_graph_row(
                                row,
                                index,
                                view.selected == Some(index),
                                row_context.clone(),
                                cx,
                            )
                            .into_any_element(),
                        )
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0()
        .track_scroll(&self.scroll_handle);
        list.interactivity().base_style.restrict_scroll_to_axis = Some(true);

        let content = div()
            .w(content_width)
            .min_w_full()
            .flex_none()
            .h_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(render_graph_header(
                column_widths,
                colors,
                &weak,
                row_height,
                self.column_resize.as_ref().map(|resize| resize.boundary),
                cx,
            ))
            .child(list);

        let horizontal_scroll = div()
            .id("git-graph-horizontal-scroll")
            .size_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.horizontal_scroll_handle)
            .child(content);
        root.child(
            div()
                .relative()
                .size_full()
                .child(horizontal_scroll)
                .child(self.scrollbar.overlay())
                .child(self.horizontal_scrollbar.overlay()),
        )
        .children(self.context_menu.render_right_click(window))
    }
}

impl GitGraphView {
    /// 根据已加载提交的实际字宽增量更新尚未手动调整的列。
    fn update_content_fit_widths(&mut self, window: &Window, cx: &App) {
        let font_size = typography_for_window(window, cx).content_size();
        if self.content_fit_font_size != font_size
            || self.content_fit_row_count == 0
            || self.content_fit_row_count > self.rows.len()
        {
            self.content_fit_widths =
                content_fit_column_widths(&self.rows, self.max_lanes, window, cx);
            self.content_fit_row_count = self.rows.len();
            self.content_fit_font_size = font_size;
        } else if self.content_fit_row_count < self.rows.len() {
            let new_widths = measure_rows_widths(
                &self.rows[self.content_fit_row_count..],
                self.max_lanes,
                window,
                cx,
            );
            for index in 0..COLUMN_COUNT {
                self.content_fit_widths[index] = self.content_fit_widths[index]
                    .max(new_widths[index])
                    .min(COLUMN_CONTENT_MAX_WIDTHS[index]);
            }
            self.content_fit_row_count = self.rows.len();
        }

        let pending_reset = self.pending_column_reset.take();
        if let Some(boundary) = pending_reset {
            reset_column_width(
                &mut self.column_widths,
                boundary,
                self.content_fit_widths[boundary],
            );
        }

        for index in 0..COLUMN_COUNT {
            if !self.column_widths_customized[index] && Some(index) != pending_reset {
                self.column_widths[index] = self.content_fit_widths[index];
            }
        }
    }
}

impl Item for GitGraphView {
    type Event = SearchEvent;

    fn tab_content_text(&self, cx: &App) -> SharedString {
        self.project
            .read(cx)
            .git_store()
            .read(cx)
            .active_repository_name()
            .unwrap_or_else(|| "版本控制图".to_owned())
            .into()
    }

    fn tab_icon(&self, _cx: &App) -> Option<SharedString> {
        Some("icons/git_graph.svg".into())
    }

    fn serialized_pane_item(&self, cx: &App) -> Option<SerializedPaneItem> {
        Some(SerializedPaneItem::Custom {
            kind: GIT_GRAPH_SERIALIZED_KIND.into(),
            state: serde_json::json!({
                "query": self.find_bar.read(cx).query_text(cx),
                "options": self.find_bar.read(cx).options(),
            }),
        })
    }

    fn as_searchable(
        &self,
        self_handle: &Entity<Self>,
        _cx: &App,
    ) -> Option<Box<dyn SearchableItemHandle>> {
        Some(Box::new(self_handle.clone()))
    }
}

/// 从布局恢复 Git 提交图；提交数据根据当前活动仓库重新加载。
pub(super) struct GitGraphSerializedItemProvider;

impl SerializedItemProvider for GitGraphSerializedItemProvider {
    fn kind(&self) -> &'static str {
        GIT_GRAPH_SERIALIZED_KIND
    }

    fn restore(
        &self,
        state: serde_json::Value,
        project: Entity<Project>,
        _window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Task<anyhow::Result<Box<dyn ItemHandle>>> {
        let view = cx.new(|cx| GitGraphView::new(project, cx));
        let query = state
            .get("query")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        let options = state
            .get("options")
            .and_then(serde_json::Value::as_object)
            .map(|object| {
                serde_json::from_value(serde_json::Value::Object(object.clone()))
                    .unwrap_or_default()
            })
            .unwrap_or_default();
        view.update(cx, |view, cx| {
            let find_bar = view.find_bar.clone();
            find_bar.update(cx, |bar, cx| bar.restore(query, options, cx));
        });
        Task::ready(Ok(Box::new(view) as Box<dyn ItemHandle>))
    }
}

impl GitGraphView {
    fn scroll_to_active_match(&self) {
        if let Some(match_index) = self.active_search_match
            && let Some(row_index) = self.search_matches.get(match_index)
        {
            self.scroll_handle
                .scroll_to_item(*row_index, ScrollStrategy::Center);
        }
    }
}

impl SearchableItem for GitGraphView {
    /// 提交图只读，不支持替换。
    fn supports_replace(&self, _cx: &App) -> bool {
        false
    }

    fn search(&mut self, query: &SearchQuery, _window: &mut Window, cx: &mut Context<Self>) {
        self.run_search(query, cx);
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        GitGraphView::clear_search(self, window, cx);
    }

    fn search_count(&self, cx: &App) -> (usize, Option<usize>) {
        GitGraphView::search_count(self, cx)
    }

    fn activate_match_in_direction(
        &mut self,
        direction: Direction,
        count: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_active_match(direction, count, cx);
    }
}

impl GitGraphView {
    fn run_search(&mut self, query: &SearchQuery, cx: &mut Context<Self>) {
        self.search_matches.clear();
        self.active_search_match = None;

        if query.query.is_empty() {
            cx.emit(SearchEvent::MatchesInvalidated);
            cx.notify();
            return;
        }

        let Ok(prepared) = query.prepare() else {
            cx.emit(SearchEvent::MatchesInvalidated);
            cx.notify();
            return;
        };
        let word_boundary = WordBoundaryPolicy::default();

        for (index, row) in self.rows.iter().enumerate() {
            let commit = &row.commit;
            let haystack = format!(
                "{}\n{}\n{}\n{}",
                commit.subject,
                commit.author_name,
                commit.oid,
                commit.refs.join(" ")
            );
            if prepared.is_match_str(&haystack, word_boundary) {
                self.search_matches.push(index);
            }
        }
        self.active_search_match = (!self.search_matches.is_empty()).then_some(0);
        self.selected = self
            .active_search_match
            .and_then(|match_index| self.search_matches.get(match_index).copied());
        self.scroll_to_active_match();
        cx.emit(SearchEvent::MatchesInvalidated);
        if self.active_search_match.is_some() {
            cx.emit(SearchEvent::ActiveMatchChanged);
        }
        cx.notify();
    }

    fn clear_search(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.search_matches.clear();
        self.active_search_match = None;
        cx.emit(SearchEvent::MatchesInvalidated);
        cx.notify();
    }

    fn search_count(&self, _cx: &App) -> (usize, Option<usize>) {
        (
            self.search_matches.len(),
            self.active_search_match.map(|index| index + 1),
        )
    }

    fn move_active_match(&mut self, direction: Direction, count: usize, cx: &mut Context<Self>) {
        if self.search_matches.is_empty() {
            return;
        }
        let current = self.active_search_match.unwrap_or(0);
        let len = self.search_matches.len();
        let offset = count % len;
        let next = match direction {
            Direction::Next => (current + offset) % len,
            Direction::Prev => (current + len - offset) % len,
        };
        self.active_search_match = Some(next);
        self.selected = self.search_matches.get(next).copied();
        self.scroll_to_active_match();
        cx.emit(SearchEvent::ActiveMatchChanged);
        cx.notify();
    }
}

/// 打开或复用版本控制图 Item（参考 `project_diff::deploy_at`）。
///
/// 提交图只读取活动仓库；同一窗口只保留一个图 Item，切换活动仓库后已有 Item 跟随刷新。
pub(crate) fn deploy_at(
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let pane = workspace.active_pane().clone();
    let existing = pane
        .read(cx)
        .tabs()
        .find_map(|item| item.act_as::<GitGraphView>(cx));
    if let Some(existing) = existing {
        let item_id = existing.entity_id();
        pane.update(cx, |pane, cx| pane.activate_tab(item_id, window, cx));
        window.focus(&existing.read(cx).focus_handle(cx), cx);
        return;
    }

    let project = workspace.project().clone();
    let view = cx.new(|cx| GitGraphView::new(project, cx));
    let focus = pane.update(cx, |pane, cx| {
        pane.open_item(Box::new(view), false, window, cx)
    });
    window.focus(&focus, cx);
}

// ═══ 渲染辅助 ═══════════════════════════════════════════════════════

/// 单行高度：由内容行高派生（+ 少量竖直留白），随内容字号缩放。
/// uniform_list 要求所有行等高，故集中在此计算。
fn row_height(line_height: Pixels, rem_size: Pixels) -> Pixels {
    line_height + scale::to_pixels_at(scale::S4, rem_size)
}

/// 分支配色板：取主题终端 ANSI 色，随主题切换（无独立 accent 序列，故复用这组区分度高的色）。
fn lane_palette(colors: &ThemeColors) -> [Rgba; 6] {
    [
        colors.terminal_ansi_blue,
        colors.terminal_ansi_green,
        colors.terminal_ansi_magenta,
        colors.terminal_ansi_cyan,
        colors.terminal_ansi_yellow,
        colors.terminal_ansi_red,
    ]
}

/// 在画布上绘制一行的连线与圆点（坐标以画布 bounds 为原点）。
fn paint_graph(
    bounds: Bounds<Pixels>,
    layout: &GraphRowLayout,
    palette: &[Rgba; 6],
    window: &mut Window,
) {
    let top = bounds.origin.y;
    let bottom = bounds.bottom();
    let center_y = bounds.center().y;
    let lane_x = |lane: usize| bounds.origin.x + lane as f32 * LANE_WIDTH + LANE_WIDTH / 2.0;
    let dot_x = lane_x(layout.dot_lane);

    for line in &layout.lines {
        let (builder, color) = match line {
            // 竖直贯穿整行。
            GraphLine::Pass { lane, color } => {
                let x = lane_x(*lane);
                let mut builder = PathBuilder::stroke(LINE_WIDTH);
                builder.move_to(point(x, top));
                builder.line_to(point(x, bottom));
                (builder, *color)
            }
            // 上半行：从行顶汇入圆点（同 lane 为竖直，异 lane 圆角拐弯）。
            GraphLine::MergeIn { from_lane, color } => {
                let from_x = lane_x(*from_lane);
                let mut builder = PathBuilder::stroke(LINE_WIDTH);
                builder.move_to(point(from_x, top));
                if *from_lane == layout.dot_lane {
                    builder.line_to(point(dot_x, center_y));
                } else {
                    builder.curve_to(point(dot_x, center_y), point(from_x, center_y));
                }
                (builder, *color)
            }
            // 下半行：从圆点分叉到行底（同 lane 为竖直，异 lane 圆角拐弯）。
            GraphLine::ForkOut { to_lane, color } => {
                let to_x = lane_x(*to_lane);
                let mut builder = PathBuilder::stroke(LINE_WIDTH);
                builder.move_to(point(dot_x, center_y));
                if *to_lane == layout.dot_lane {
                    builder.line_to(point(to_x, bottom));
                } else {
                    builder.curve_to(point(to_x, bottom), point(to_x, center_y));
                }
                (builder, *color)
            }
        };
        if let Ok(path) = builder.build() {
            window.paint_path(path, palette[color % palette.len()]);
        }
    }

    draw_commit_circle(
        dot_x,
        center_y,
        palette[layout.dot_color % palette.len()],
        window,
    );
}

/// 用两段半圆弧填充一个提交圆点。
fn draw_commit_circle(center_x: Pixels, center_y: Pixels, color: Rgba, window: &mut Window) {
    let radius = CIRCLE_RADIUS;
    let mut builder = PathBuilder::fill();
    builder.move_to(point(center_x + radius, center_y));
    builder.arc_to(
        point(radius, radius),
        px(0.0),
        false,
        true,
        point(center_x - radius, center_y),
    );
    builder.arc_to(
        point(radius, radius),
        px(0.0),
        false,
        true,
        point(center_x + radius, center_y),
    );
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// 渲染单行：左侧图形画布 + 右侧文本区；点击选中高亮。
fn graph_column(width: Pixels, colors: &ThemeColors, with_right_border: bool) -> Div {
    let mut column = div().w(width).h_full().flex().items_center().flex_none();
    if with_right_border {
        column = column.border_r_1().border_color(colors.border_variant);
    }
    column
}

fn render_graph_row(
    row: &GraphRow,
    index: usize,
    selected: bool,
    context: GitGraphRowRenderContext,
    cx: &App,
) -> impl IntoElement {
    let GitGraphRowRenderContext {
        colors,
        palette,
        row_height,
        ref_chip_typography,
        column_widths,
        graph_content_width,
        weak,
    } = context;
    // 标签配色跟随该 commit 的 lane 颜色，与圆点/连线呼应。
    let accent = palette[row.layout.dot_color % palette.len()];
    let layout = row.layout.clone();
    let click_weak = weak.clone();
    let context_weak = weak.clone();
    ListItem::interactive(("git-graph-row", index), selected, cx)
        .debug_selector(move || format!("git-graph-row-{index}"))
        .h(row_height)
        .w_full()
        .on_action_click(move |_event, _window, cx| {
            if let Some(view) = click_weak.upgrade() {
                view.update(cx, |view, cx| {
                    view.selected = Some(index);
                    cx.notify();
                });
            }
        })
        .on_context_press(move |event, window, cx| {
            if let Some(view) = context_weak.upgrade() {
                view.update(cx, |view, cx| {
                    view.deploy_commit_context_menu(index, event.position, window, cx);
                });
            }
        })
        .child(
            graph_column(column_widths[0], &colors, true)
                .flex()
                .justify_center()
                .overflow_hidden()
                .child(
                    canvas(
                        |_bounds, _window, _cx| {},
                        move |bounds, _state, window, _cx| {
                            paint_graph(bounds, &layout, &palette, window);
                        },
                    )
                    .w(graph_content_width)
                    .h(row_height),
                ),
        )
        .child(render_commit_column(
            &row.commit,
            &colors,
            accent,
            ref_chip_typography,
            column_widths[1],
        ))
        .child(render_muted_column(
            format!("git-graph-author-{}", row.commit.oid),
            row.commit.author_name.clone(),
            &colors,
            column_widths[2],
        ))
        .child(render_muted_column(
            format!("git-graph-time-{}", row.commit.oid),
            relative_time(row.commit.timestamp),
            &colors,
            column_widths[3],
        ))
        .child(render_sha_column(
            &row.commit.oid,
            &colors,
            column_widths[4],
        ))
}

/// 根据已加载内容计算默认列宽；默认值只受内容最大宽度限制。
fn content_fit_column_widths(
    rows: &[GraphRow],
    max_lanes: usize,
    window: &Window,
    cx: &App,
) -> [Pixels; COLUMN_COUNT] {
    let ui_font = typography::ui_font();
    let font_size = typography_for_window(window, cx).content_size();
    let header_padding = scale::to_pixels(scale::S6, window) * 2.0 + fixed::HAIRLINE;
    let labels = ["图形", "提交信息", "作者", "时间", "哈希"];
    let widths = labels.map(|label| {
        measure_text_width(window, label, ui_font.clone(), font_size) + header_padding
    });

    let batch_widths = measure_rows_widths(rows, max_lanes, window, cx);
    std::array::from_fn(|index| {
        widths[index]
            .max(batch_widths[index])
            .min(COLUMN_CONTENT_MAX_WIDTHS[index])
    })
}

/// 测量一批提交行所需的各列宽度。
fn measure_rows_widths(
    rows: &[GraphRow],
    max_lanes: usize,
    window: &Window,
    cx: &App,
) -> [Pixels; COLUMN_COUNT] {
    let ui_font = typography::ui_font();
    let content_font = typography::content_font();
    let font_size = typography_for_window(window, cx).content_size();
    let cell_padding = scale::to_pixels(scale::S2, window) * 2.0 + fixed::HAIRLINE;
    let mut widths = [px(0.0); COLUMN_COUNT];

    widths[0] = max_lanes as f32 * LANE_WIDTH;
    for row in rows {
        let refs = parse_refs(&row.commit.refs);
        let refs_width: Pixels = refs
            .iter()
            .map(|reference| {
                measure_text_width(window, &reference.label, ui_font.clone(), font_size)
                    + scale::to_pixels(scale::S2, window) * 3.0
            })
            .sum();
        let ref_gaps = scale::to_pixels(scale::S8, window) * refs.len() as f32;
        let commit_width = scale::to_pixels(scale::S6, window)
            + refs_width
            + ref_gaps
            + measure_text_width(window, &row.commit.subject, ui_font.clone(), font_size)
            + cell_padding;
        widths[1] = widths[1].max(commit_width);

        widths[2] = widths[2].max(
            measure_text_width(window, &row.commit.author_name, ui_font.clone(), font_size)
                + cell_padding,
        );
        let time = relative_time(row.commit.timestamp);
        widths[3] = widths[3]
            .max(measure_text_width(window, &time, ui_font.clone(), font_size) + cell_padding);
        let short_sha = row.commit.oid.get(..7).unwrap_or(&row.commit.oid);
        widths[4] = widths[4].max(
            measure_text_width(window, short_sha, content_font.clone(), font_size) + cell_padding,
        );
    }

    widths
}

/// 使用与提交列表相同的字体和字号测量单行文本，显式换行时取最长一行。
fn measure_text_width(window: &Window, text: &str, font: Font, font_size: Pixels) -> Pixels {
    text.split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() {
                return px(0.0);
            }
            let run = TextRun {
                len: line.len(),
                font: font.clone(),
                color: window.text_style().color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .layout_line(line, font_size, &[run], None)
                .width
        })
        .max()
        .unwrap_or(px(0.0))
}

/// 调整相邻列的宽度：拖动边界只在两侧列之间重新分配空间，并保留两侧边界。
fn resize_column_widths(
    widths: &mut [Pixels; COLUMN_COUNT],
    boundary: usize,
    delta: Pixels,
) -> Pixels {
    if boundary + 1 >= COLUMN_COUNT {
        return px(0.0);
    }
    let left = widths[boundary];
    let right = widths[boundary + 1];
    let min_delta = (COLUMN_MIN_WIDTH - left).max(right - COLUMN_RESIZE_MAX_WIDTHS[boundary + 1]);
    let max_delta = (COLUMN_RESIZE_MAX_WIDTHS[boundary] - left).min(right - COLUMN_MIN_WIDTH);
    if min_delta > max_delta {
        return px(0.0);
    }
    let allowed_delta = delta.clamp(min_delta, max_delta);
    widths[boundary] = left + allowed_delta;
    widths[boundary + 1] = right - allowed_delta;
    allowed_delta
}

/// 将边界左侧的列恢复到内容适应宽度，并把宽度差交给右侧列。
fn reset_column_width(
    widths: &mut [Pixels; COLUMN_COUNT],
    boundary: usize,
    target_width: Pixels,
) -> Pixels {
    if boundary >= COLUMN_COUNT - 1 {
        return px(0.0);
    }
    resize_column_widths(widths, boundary, target_width - widths[boundary])
}

/// 表头：每个可见列都有边界线，边界处的热区负责启动拖拽调整。
fn render_graph_header(
    column_widths: [Pixels; COLUMN_COUNT],
    colors: ThemeColors,
    weak: &WeakEntity<GitGraphView>,
    row_height: Pixels,
    active_resize_boundary: Option<usize>,
    cx: &App,
) -> impl IntoElement {
    let labels = ["图形", "提交信息", "作者", "时间", "哈希"];
    let mut header = div()
        .id("git-graph-header")
        .w_full()
        .h(row_height)
        .flex()
        .items_center()
        .flex_none()
        .bg(colors.editor_background)
        .text_color(colors.text_placeholder)
        .border_b_1()
        .border_color(Divider::color(DividerTone::Subtle, cx));

    for (index, label) in labels.into_iter().enumerate() {
        let mut cell = graph_column(column_widths[index], &colors, index + 1 < COLUMN_COUNT)
            .relative()
            .px(scale::S6)
            .child(label);
        if index == 1 {
            cell = cell.flex_1().min_w_0();
        }

        if index + 1 < COLUMN_COUNT {
            let resize_weak = weak.clone();
            let is_resizing = active_resize_boundary == Some(index);
            let resize_handle = Divider::resize_handle(
                ("git-graph-column-resize", index),
                gpui::Axis::Vertical,
                is_resizing,
                {
                    let reset_weak = weak.clone();
                    move |cx| {
                        if let Some(view) = reset_weak.upgrade() {
                            view.update(cx, |view, cx| view.reset_column(index, cx));
                        }
                    }
                },
                cx,
            )
            .debug_selector(move || format!("git-graph-column-resize-{index}"))
            .top_0()
            .right(Divider::RESIZE_HITBOX * -0.5)
            .on_primary_press(move |event, _window, cx| {
                if let Some(view) = resize_weak.upgrade() {
                    view.update(cx, |view, cx| {
                        view.begin_column_resize(index, event.position.x, cx);
                    });
                }
            })
            .on_drag(DraggedGitGraphColumn(index), move |_, _, _, cx| {
                cx.new(|_| DraggedGitGraphColumn(index))
            });
            cell = cell.child(resize_handle);
        }
        header = header.child(cell);
    }
    header
}

/// 提交信息列：分支/tag 标签与 subject 共用提交描述列，subject 在该列内截断。
fn render_commit_column(
    commit: &GraphCommit,
    colors: &ThemeColors,
    accent: Rgba,
    ref_chip_typography: (Pixels, Pixels),
    width: Pixels,
) -> Div {
    let mut column = graph_column(width, colors, true)
        .flex_1()
        .min_w_0()
        .gap(scale::S6)
        .pl(scale::S6)
        .overflow_hidden();

    let refs = parse_refs(&commit.refs);
    if !refs.is_empty() {
        let mut chips = div()
            .flex()
            .items_center()
            .gap(scale::S4)
            .min_w_0()
            .max_w(gpui::relative(0.5))
            .overflow_hidden();
        for reference in refs {
            chips = chips.child(render_ref_chip(&reference, accent, ref_chip_typography));
        }
        column = column.child(chips);
    }

    column.child(
        Clickable::new(format!("git-graph-subject-{}", commit.oid))
            .flex_grow()
            .without_hover_fill()
            .padding(scale::S2)
            .tooltip(TooltipSpec::from_lines([&commit.subject]))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    .text_color(colors.text)
                    .child(commit.subject.clone()),
            ),
    )
}

/// 文本列（作者 / 相对时间）：独立列宽，内容截断时通过 tooltip 查看完整值。
fn render_muted_column(id: String, text: String, colors: &ThemeColors, width: Pixels) -> Div {
    graph_column(width, colors, true)
        .min_w_0()
        .overflow_hidden()
        .child(
            Clickable::new(id)
                .without_hover_fill()
                .padding(scale::S2)
                .tooltip(TooltipSpec::from_lines([&text]))
                .child(
                    div()
                        .overflow_hidden()
                        .truncate()
                        .text_color(colors.text_muted)
                        .child(text),
                ),
        )
}

/// 短哈希列：展示短值，tooltip 保留完整 OID。
fn render_sha_column(oid: &str, colors: &ThemeColors, width: Pixels) -> Div {
    let short_sha = oid.get(..7).unwrap_or(oid).to_string();
    graph_column(width, colors, false)
        .min_w_0()
        .overflow_hidden()
        .child(
            Clickable::new(format!("git-graph-sha-{oid}"))
                .without_hover_fill()
                .padding(scale::S2)
                .tooltip(TooltipSpec::from_lines([oid]))
                .child(
                    div()
                        .overflow_hidden()
                        .truncate()
                        .text_color(colors.text_muted)
                        .font(typography::content_font())
                        .child(short_sha),
                ),
        )
}

/// 标签类型：决定 chip 的配色（当前分支高亮，tag 弱化，普通分支常规）。
enum RefKind {
    Head,
    Tag,
    Branch,
}

struct CommitRef {
    label: String,
    kind: RefKind,
}

/// 解析 `%D` 分段：`HEAD -> main`（当前分支）、`HEAD`（游离）、`tag: v1.0`（标签）、其余为分支。
fn parse_refs(refs: &[String]) -> Vec<CommitRef> {
    refs.iter()
        .filter_map(|raw| {
            let raw = raw.trim();
            if raw.is_empty() {
                return None;
            }
            if let Some(name) = raw.strip_prefix("tag: ") {
                Some(CommitRef {
                    label: name.to_string(),
                    kind: RefKind::Tag,
                })
            } else if let Some(branch) = raw.strip_prefix("HEAD -> ") {
                Some(CommitRef {
                    label: branch.to_string(),
                    kind: RefKind::Head,
                })
            } else if raw == "HEAD" {
                Some(CommitRef {
                    label: "HEAD".to_string(),
                    kind: RefKind::Head,
                })
            } else {
                Some(CommitRef {
                    label: raw.to_string(),
                    kind: RefKind::Branch,
                })
            }
        })
        .collect()
}

/// 渲染单个分支/tag 标签：配色取自该 commit 的 lane 颜色 `accent`，用同色的半透明背景 + 边框 + 文字呈现，使标签与图中圆点/连线颜色呼应；
/// HEAD（当前分支）用更高的背景与边框不透明度突出。
fn render_ref_chip(
    reference: &CommitRef,
    accent: Rgba,
    (font_size, line_height): (Pixels, Pixels),
) -> Div {
    let (bg_alpha, border_alpha) = match reference.kind {
        RefKind::Head => (0.20, 0.70),
        RefKind::Tag => (0.10, 0.34),
        RefKind::Branch => (0.12, 0.42),
    };
    div()
        .flex_none()
        .whitespace_nowrap()
        .px(scale::S4)
        .py(scale::S2)
        .rounded(radius::R4)
        .border_1()
        .bg(accent.opacity(bg_alpha))
        .border_color(accent.opacity(border_alpha))
        .text_size(font_size)
        .line_height(line_height)
        .text_color(accent)
        .child(reference.label.clone())
}

/// 由 unix 时间戳与当前时间差计算中文相对时间（不引入时区/时间库依赖）。
fn relative_time(timestamp: i64) -> String {
    const MINUTE: i64 = 60;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const MONTH: i64 = 30 * DAY;
    const YEAR: i64 = 365 * DAY;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let diff = now - timestamp;
    if diff < MINUTE {
        "刚刚".to_string()
    } else if diff < HOUR {
        format!("{} 分钟前", diff / MINUTE)
    } else if diff < DAY {
        format!("{} 小时前", diff / HOUR)
    } else if diff < MONTH {
        format!("{} 天前", diff / DAY)
    } else if diff < YEAR {
        format!("{} 个月前", diff / MONTH)
    } else {
        format!("{} 年前", diff / YEAR)
    }
}

#[cfg(test)]
#[path = "tests/git_graph_tests.rs"]
mod tests;
