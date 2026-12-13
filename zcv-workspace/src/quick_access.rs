//! 顶栏统一入口：普通访问聚合文件和命令，行列入口复用输入和结果面板。

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyElement, App, Bounds, Context, DismissEvent, Entity, FontWeight, HighlightStyle,
    MouseButton, Pixels, Render, StyledText, Subscription, Task, WeakEntity, Window, canvas, div,
    point, prelude::*,
};
use zcv_actions::{CommandMetadata, FocusQuickAccess, commands};
use zcv_fuzzy::{MatchScore, Matcher};
use zcv_picker::{Picker, PickerDelegate, picker_divider};
use zcv_project::{Project, ProjectEvent, owning_workspace_root};
use zcv_theme::{FileIcons, color, fixed, radius, scale};
use zcv_title_bar::TitleBar;
use zcv_ui::{
    ListItem, OverlayAnchor, OverlayOutside, PopoverHost, PopoverLayer, Shortcut, Surface, SvgIcon,
    overlay,
};

use crate::{ItemHandle, OpenOptions, Pane, Workspace, typography_for_window};

const SEARCH_WIDTH: gpui::DefiniteLength = scale::structural(420.0);
const PALETTE_WIDTH: gpui::DefiniteLength = scale::structural(540.0);
const MAX_RESULTS: usize = 100;
const MIXED_PLACEHOLDER: &str = "搜索文件或命令（> 仅搜索命令）";
const LINE_COLUMN_PLACEHOLDER: &str = "输入行号或行:列，例如 42:8";

fn search_height(window: &Window, cx: &App) -> Pixels {
    typography_for_window(window, cx).ui_line() + scale::to_pixels(scale::S4, window) * 2.0
}

#[derive(Debug, Eq, PartialEq)]
struct FileCandidate {
    path: PathBuf,
    relative: String,
    parent: String,
    name: String,
}

impl FileCandidate {
    fn new(path: PathBuf, roots: &[PathBuf]) -> Self {
        // 嵌套根命中多个时取最长前缀，相对路径最短；项目外单文件保留完整路径。
        let relative = owning_workspace_root(&path, roots)
            .and_then(|root| path.strip_prefix(root).ok())
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| path.to_string_lossy().replace('\\', "/"));
        let name = path
            .file_name()
            .expect("项目候选文件必须有文件名")
            .to_string_lossy()
            .into_owned();
        let parent = relative
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_owned())
            .unwrap_or_default();
        Self {
            path,
            relative,
            parent,
            name,
        }
    }

    fn match_score(&self, matcher: &mut Matcher) -> Option<MatchScore> {
        matcher.score_fields(&self.name, &self.relative)
    }
}

struct FileSearchState {
    files: Vec<Arc<FileCandidate>>,
    load_state: FileLoadState,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum FileLoadState {
    Stale,
    Loading,
    Ready,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InputMode<'a> {
    Empty,
    Mixed(&'a str),
    Commands(&'a str),
}

enum AccessMode {
    Mixed,
    LineColumn(Box<dyn ItemHandle>),
}

impl AccessMode {
    fn line_column_supported(&self, cx: &App) -> bool {
        match self {
            Self::Mixed => false,
            Self::LineColumn(target) => target.can_navigate_to_line_column(cx),
        }
    }
}

fn input_mode(query: &str) -> InputMode<'_> {
    let query = query.trim();
    if let Some(command) = query.strip_prefix('>') {
        InputMode::Commands(command.trim())
    } else if query.is_empty() {
        InputMode::Empty
    } else {
        InputMode::Mixed(query)
    }
}

fn parse_line_column(input: &str) -> Option<(usize, usize)> {
    fn positive_index(digits: &str) -> Option<usize> {
        let number = digits.bytes().fold(0usize, |number, digit| {
            number
                .saturating_mul(10)
                .saturating_add(usize::from(digit - b'0'))
        });
        number.checked_sub(1)
    }

    let mut numbers = input
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty());
    let line = positive_index(numbers.next()?)?;
    let column = numbers.next().map(positive_index).unwrap_or(Some(0))?;
    Some((line, column))
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum SearchResult {
    File(Arc<FileCandidate>),
    Command(usize),
    LineColumn { line: usize, column: usize },
}

fn ranked_results(
    files: &[Arc<FileCandidate>],
    commands: &[&'static CommandMetadata],
    input: &str,
) -> Vec<SearchResult> {
    let mode = input_mode(input);
    let query = match mode {
        InputMode::Empty => return Vec::new(),
        InputMode::Commands("") => {
            return (0..commands.len().min(MAX_RESULTS))
                .map(SearchResult::Command)
                .collect();
        }
        InputMode::Mixed(query) | InputMode::Commands(query) => query,
    };
    let Some(mut matcher) = Matcher::new(query) else {
        return Vec::new();
    };
    let mut scored: Vec<(MatchScore, &str, SearchResult)> = Vec::new();
    if matches!(mode, InputMode::Mixed(_)) {
        scored.extend(files.iter().filter_map(|file| {
            file.match_score(&mut matcher).map(|score| {
                (
                    score,
                    file.relative.as_str(),
                    SearchResult::File(file.clone()),
                )
            })
        }));
    }
    scored.extend(commands.iter().enumerate().filter_map(|(index, command)| {
        matcher
            .score_fields(command.title, command.action_name)
            .map(|score| (score, command.action_name, SearchResult::Command(index)))
    }));
    let compare = |left: &(MatchScore, &str, SearchResult),
                   right: &(MatchScore, &str, SearchResult)| {
        right.0.cmp(&left.0).then_with(|| left.1.cmp(right.1))
    };
    if scored.len() > MAX_RESULTS {
        scored.select_nth_unstable_by(MAX_RESULTS, compare);
        scored.truncate(MAX_RESULTS);
    }
    scored.sort_unstable_by(compare);
    scored.into_iter().map(|(_, _, result)| result).collect()
}

impl FileSearchState {
    fn new() -> Self {
        Self {
            files: Vec::new(),
            load_state: FileLoadState::Stale,
        }
    }

    fn begin_scan(&mut self) {
        self.files.clear();
        self.load_state = FileLoadState::Loading;
    }

    fn invalidate(&mut self) {
        self.files.clear();
        self.load_state = FileLoadState::Stale;
    }

    fn set_files(&mut self, paths: Vec<PathBuf>, roots: &[PathBuf]) {
        self.files = paths
            .into_iter()
            .map(|path| Arc::new(FileCandidate::new(path, roots)))
            .collect();
        self.load_state = FileLoadState::Ready;
    }
}

/// 快速访问的业务数据；输入、列表和通用选择交互由 Picker 拥有。
struct QuickAccessDelegate {
    state: FileSearchState,
    workspace: WeakEntity<Workspace>,
    pane: Entity<Pane>,
    commands: Vec<&'static CommandMetadata>,
    recent_commands: Vec<&'static str>,
    results: Vec<SearchResult>,
    last_query: String,
    selected_index: usize,
    mode: AccessMode,
    project: Entity<Project>,
    scan_task: Option<Task<()>>,
    _project_subscription: Subscription,
}

impl QuickAccessDelegate {
    fn new(
        project: Entity<Project>,
        pane: Entity<Pane>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> Self {
        let project_subscription =
            cx.subscribe_in(&project, window, |picker, _, event, window, cx| {
                if matches!(
                    event,
                    ProjectEvent::FileSystemChanged
                        | ProjectEvent::WorktreeAdded { .. }
                        | ProjectEvent::WorktreeRemoved { .. }
                        | ProjectEvent::WorktreeRootChanged { .. }
                ) {
                    picker.delegate_mut().invalidate_files();
                    let query = picker.search_input().text(cx);
                    if picker.search_input().focus_handle(cx).is_focused(window)
                        && matches!(picker.delegate().mode, AccessMode::Mixed)
                        && matches!(input_mode(&query), InputMode::Mixed(_))
                    {
                        picker.refresh(cx);
                    }
                }
            });
        Self {
            state: FileSearchState::new(),
            workspace,
            pane,
            commands: commands().collect(),
            recent_commands: Vec::new(),
            results: Vec::new(),
            last_query: String::new(),
            selected_index: 0,
            mode: AccessMode::Mixed,
            project,
            scan_task: None,
            _project_subscription: project_subscription,
        }
    }

    fn invalidate_files(&mut self) {
        self.scan_task = None;
        self.state.invalidate();
    }

    fn start_scan(&mut self, cx: &mut Context<Picker<Self>>) {
        let roots: Vec<PathBuf> = self
            .project
            .read(cx)
            .roots()
            .map(Path::to_path_buf)
            .collect();
        if roots.is_empty() {
            self.state.set_files(Vec::new(), &[]);
            return;
        }
        let scan = self.project.read(cx).searchable_file_paths(cx);
        self.state.begin_scan();
        self.scan_task = Some(cx.spawn(async move |picker, cx| {
            let files = scan.await;
            let _ = picker.update(cx, |picker, cx| {
                let delegate = picker.delegate_mut();
                delegate.scan_task = None;
                delegate.state.set_files(files, &roots);
                picker.refresh(cx);
            });
        }));
    }
}

impl PickerDelegate for QuickAccessDelegate {
    fn match_count(&self) -> usize {
        self.results.len()
    }
    fn selected_index(&self) -> usize {
        self.selected_index
    }
    fn set_selected_index(&mut self, index: usize) {
        self.selected_index = index;
    }
    fn placeholder_text(&self) -> &str {
        match self.mode {
            AccessMode::Mixed => MIXED_PLACEHOLDER,
            AccessMode::LineColumn(_) => LINE_COLUMN_PLACEHOLDER,
        }
    }

    fn update_matches(&mut self, query: String, cx: &mut Context<Picker<Self>>) {
        if matches!(self.mode, AccessMode::Mixed)
            && matches!(input_mode(&query), InputMode::Mixed(_))
            && self.state.load_state == FileLoadState::Stale
        {
            self.start_scan(cx);
        }
        self.last_query = query.clone();
        self.results = match &self.mode {
            AccessMode::Mixed => match input_mode(&query) {
                InputMode::Empty => self.recent_open_files(cx),
                InputMode::Commands("") => self.ordered_commands(),
                _ => ranked_results(&self.state.files, &self.commands, &query),
            },
            AccessMode::LineColumn(_) => {
                if !self.mode.line_column_supported(cx) {
                    Vec::new()
                } else {
                    parse_line_column(query.trim())
                        .map(|(line, column)| vec![SearchResult::LineColumn { line, column }])
                        .unwrap_or_default()
                }
            }
        };
        self.selected_index = 0;
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        let Some(result) = self.results.get(self.selected_index).cloned() else {
            return;
        };
        match result {
            SearchResult::File(file) => {
                let _ = self.workspace.update(cx, |workspace, cx| {
                    workspace.open_path(
                        file.path.clone(),
                        OpenOptions {
                            focus: true,
                            transient: false,
                        },
                        window,
                        cx,
                    )
                });
            }
            SearchResult::Command(index) => {
                let action_name = self.commands[index].action_name;
                self.recent_commands.retain(|&name| name != action_name);
                self.recent_commands.insert(0, action_name);
                let action = (self.commands[index].action)();
                // 先结束选择会话并归还焦点，再把命令分发给其实际目标。
                cx.emit(DismissEvent);
                window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
            }
            SearchResult::LineColumn { line, column } => {
                if let AccessMode::LineColumn(target) = &self.mode
                    && target.navigate_to_line_column(line, column, cx)
                {
                    cx.emit(DismissEvent);
                }
            }
        }
    }

    fn render_empty(&self, query: &str, cx: &App) -> Option<AnyElement> {
        let text = match (&self.mode, input_mode(query)) {
            (AccessMode::LineColumn(_), _) if !self.mode.line_column_supported(cx) => {
                "该文件不支持跳转到指定行列"
            }
            (AccessMode::LineColumn(_), InputMode::Empty) => "输入行列数字，例如 42:8、第42行第8列",
            (AccessMode::LineColumn(_), _) => "请输入有效的行号或行列",
            (AccessMode::Mixed, InputMode::Empty) => "输入文件或命令 · > 仅搜索命令",
            (AccessMode::Mixed, InputMode::Commands("")) => "输入命令名称",
            (AccessMode::Mixed, InputMode::Mixed(_))
                if self.state.load_state == FileLoadState::Loading =>
            {
                "正在查找文件…"
            }
            _ => "无搜索结果",
        };
        Some(
            div()
                .w_full()
                .p(scale::S6)
                .text_color(color::current(cx).text_placeholder)
                .child(text)
                .into_any_element(),
        )
    }

    fn render_match(
        &self,
        index: usize,
        selected: bool,
        cx: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        let highlight_query = match input_mode(&self.last_query) {
            InputMode::Mixed(query) | InputMode::Commands(query) if !query.is_empty() => {
                Some(query)
            }
            _ => None,
        };
        let ui_size = zcv_theme::typography::current(cx).ui_size();
        let item = match &self.results[index] {
            SearchResult::Command(command) => {
                let command = &self.commands[*command];
                let mut content = div().flex().items_center().gap(scale::S6).min_w_0().child(
                    div().flex_shrink_0().child(highlighted_text(
                        command.title,
                        highlight_query,
                        cx,
                    )),
                );
                if !command.description.is_empty() {
                    content = content.child(
                        zcv_ui::Text::at(
                            zcv_ui::TextSize::Sm,
                            zcv_ui::TextTone::Placeholder,
                            ui_size,
                            cx,
                        )
                        .min_w_0()
                        .truncate()
                        .child(command.description),
                    );
                }
                let mut item = ListItem::new(("quick-access-command", index))
                    .rounded()
                    .toggle_state(selected)
                    .start_slot(SvgIcon::new("icons/chevron_right.svg"))
                    .child(content);
                let action = (command.action)();
                if let Some(shortcut) = zcv_keymap::display_shortcut(action.as_ref(), cx) {
                    item = item.end_slot(
                        Shortcut::new(shortcut)
                            .debug_selector(format!("quick-access-shortcut-{index}")),
                    );
                }
                item
            }
            SearchResult::File(file) => {
                let mut content = div().flex().items_center().gap(scale::S6).min_w_0().child(
                    div()
                        .flex_shrink_0()
                        .child(highlighted_text(&file.name, highlight_query, cx)),
                );
                if !file.parent.is_empty() {
                    content = content.child(
                        zcv_ui::Text::at(
                            zcv_ui::TextSize::Sm,
                            zcv_ui::TextTone::Placeholder,
                            ui_size,
                            cx,
                        )
                        .min_w_0()
                        .truncate()
                        .child(file.parent.clone()),
                    );
                }
                ListItem::new(("quick-access-file", index))
                    .rounded()
                    .toggle_state(selected)
                    .start_slot(SvgIcon::new(FileIcons::get_icon(&file.path)))
                    .child(content)
            }
            SearchResult::LineColumn { line, column } => {
                ListItem::new(("quick-access-line-column", index))
                    .rounded()
                    .toggle_state(selected)
                    .start_slot(SvgIcon::new("icons/hash.svg"))
                    .child(format!("跳转到第 {} 行，第 {} 列", line + 1, column + 1))
            }
        };
        item.into_any_element()
    }
}

impl QuickAccessDelegate {
    fn recent_open_files(&self, cx: &App) -> Vec<SearchResult> {
        let roots: Vec<PathBuf> = self
            .project
            .read(cx)
            .roots()
            .map(Path::to_path_buf)
            .collect();
        self.pane
            .read(cx)
            .recent_file_paths(cx)
            .into_iter()
            .take(MAX_RESULTS)
            .map(|path| SearchResult::File(Arc::new(FileCandidate::new(path, &roots))))
            .collect()
    }

    fn ordered_commands(&self) -> Vec<SearchResult> {
        let mut ordered = Vec::with_capacity(self.commands.len().min(MAX_RESULTS));
        for &action_name in &self.recent_commands {
            if let Some(index) = self
                .commands
                .iter()
                .position(|command| command.action_name == action_name)
            {
                ordered.push(SearchResult::Command(index));
            }
        }
        for (index, command) in self.commands.iter().enumerate() {
            if ordered.len() >= MAX_RESULTS {
                break;
            }
            if !self.recent_commands.contains(&command.action_name) {
                ordered.push(SearchResult::Command(index));
            }
        }
        ordered
    }
}

fn highlighted_text(text: &str, query: Option<&str>, cx: &App) -> AnyElement {
    let Some(matcher) = query.and_then(Matcher::new) else {
        return text.to_owned().into_any_element();
    };
    let positions = matcher.match_positions(text);
    if positions.is_empty() {
        return text.to_owned().into_any_element();
    }
    let char_offsets: Vec<(usize, usize)> = text
        .char_indices()
        .map(|(start, ch)| (start, start + ch.len_utf8()))
        .collect();
    let style = HighlightStyle {
        color: Some(color::current(cx).icon_accent.into()),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    for pos in positions {
        let Some(&(start, end)) = char_offsets.get(pos) else {
            continue;
        };
        if let Some((last_range, _)) = highlights.last_mut()
            && last_range.end == start
        {
            last_range.end = end;
        } else {
            highlights.push((start..end, style));
        }
    }
    StyledText::new(text.to_owned())
        .with_highlights(highlights)
        .into_any_element()
}

/// 常驻顶栏入口及结果浮层的布局宿主；不持有输入、选中索引或列表状态。
pub(crate) struct QuickAccess {
    picker: Entity<Picker<QuickAccessDelegate>>,
    host: PopoverHost,
    workspace: WeakEntity<Workspace>,
    trigger_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    _focus_subscription: Subscription,
    _blur_subscription: Subscription,
    _picker_subscription: Subscription,
    _dismiss_subscription: Subscription,
}

impl QuickAccess {
    /// 顶栏触发条的目标宽度，供 `TopBar` 参与水平居中布局。
    pub(crate) const TRIGGER_WIDTH: gpui::DefiniteLength = SEARCH_WIDTH;

    pub(crate) fn new(
        project: Entity<Project>,
        pane: Entity<Pane>,
        workspace: WeakEntity<Workspace>,
        picker_layer: PopoverLayer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let picker = cx.new(|cx| {
            let delegate = QuickAccessDelegate::new(project, pane, workspace.clone(), window, cx);
            Picker::new(delegate, scale::to_pixels(SEARCH_WIDTH, window), window, cx)
        });
        let input_focus = picker.read(cx).search_input().focus_handle(cx);
        let host = PopoverHost::new(input_focus.clone(), picker_layer);
        let focus_subscription = cx.on_focus(&input_focus, window, |search, _, cx| {
            search.picker.update(cx, |picker, cx| {
                let query = picker.search_input().text(cx);
                if matches!(picker.delegate().mode, AccessMode::Mixed)
                    && matches!(input_mode(&query), InputMode::Mixed(_))
                {
                    picker.delegate_mut().invalidate_files();
                }
                picker.refresh(cx);
            });
            cx.notify();
        });
        let blur_subscription = cx.on_blur(&input_focus, window, |search, _, cx| {
            search.host.clear();
            search.picker.update(cx, |picker, cx| {
                if !matches!(picker.delegate().mode, AccessMode::Mixed) {
                    picker.delegate_mut().mode = AccessMode::Mixed;
                    Self::sync_placeholder(picker, cx);
                    picker.set_query("", cx);
                }
            });
            cx.notify();
        });
        let picker_subscription = cx.observe(&picker, |_, _, cx| cx.notify());
        let dismiss_subscription = cx.subscribe_in(
            &picker,
            window,
            |search, _, _: &DismissEvent, window, cx| {
                search.restore_focus(window, cx);
            },
        );
        Self {
            picker,
            host,
            workspace,
            trigger_bounds: Rc::new(Cell::new(None)),
            _focus_subscription: focus_subscription,
            _blur_subscription: blur_subscription,
            _picker_subscription: picker_subscription,
            _dismiss_subscription: dismiss_subscription,
        }
    }

    fn sync_placeholder(
        picker: &mut Picker<QuickAccessDelegate>,
        cx: &mut Context<Picker<QuickAccessDelegate>>,
    ) {
        let placeholder = picker.delegate().placeholder_text().to_owned();
        picker.search_input().set_placeholder_text(&placeholder, cx);
    }

    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.update(cx, |picker, cx| {
            if !matches!(picker.delegate().mode, AccessMode::Mixed) {
                picker.delegate_mut().mode = AccessMode::Mixed;
                Self::sync_placeholder(picker, cx);
                picker.set_query("", cx);
            } else {
                Self::sync_placeholder(picker, cx);
                picker.refresh(cx);
            }
        });
        self.host.activate(window, cx);
        window.focus(&self.picker.read(cx).search_input().focus_handle(cx), cx);
        cx.notify();
    }

    pub(crate) fn focus_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.update(cx, |picker, cx| {
            picker.delegate_mut().mode = AccessMode::Mixed;
            Self::sync_placeholder(picker, cx);
            picker.set_query("> ", cx);
        });
        self.host.activate(window, cx);
        window.focus(&self.picker.read(cx).search_input().focus_handle(cx), cx);
        cx.notify();
    }

    pub(crate) fn focus_line_column(
        &mut self,
        target: Box<dyn ItemHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker.update(cx, |picker, cx| {
            picker.delegate_mut().mode = AccessMode::LineColumn(target);
            Self::sync_placeholder(picker, cx);
            picker.set_query("", cx);
        });
        self.host.activate(window, cx);
        window.focus(&self.picker.read(cx).search_input().focus_handle(cx), cx);
        cx.notify();
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.host.dismiss(window, cx);
        self.picker.update(cx, |picker, cx| {
            picker.delegate_mut().mode = AccessMode::Mixed;
            Self::sync_placeholder(picker, cx);
            picker.set_query("", cx);
        });
        if self
            .picker
            .read(cx)
            .search_input()
            .focus_handle(cx)
            .is_focused(window)
            && let Some(workspace) = self.workspace.upgrade()
        {
            workspace.update(cx, |workspace, cx| workspace.focus_center_pane(window, cx));
        }
        cx.notify();
    }

    fn palette(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        trigger_bounds: Bounds<Pixels>,
    ) -> AnyElement {
        let margin = scale::to_pixels(scale::S8, window);
        let max_width =
            (window.viewport_size().width - margin * 2.0).max(trigger_bounds.size.width);
        let width = scale::to_pixels(PALETTE_WIDTH, window)
            .max(trigger_bounds.size.width)
            .min(max_width);
        let left = (trigger_bounds.center().x - width * 0.5)
            .max(margin)
            .min((window.viewport_size().width - width - margin).max(margin));

        let (input, results, mode_icon) = self.picker.update(cx, |picker, cx| {
            picker.set_width(width - fixed::HAIRLINE * 2.0);
            let mode_icon = match picker.delegate().mode {
                AccessMode::LineColumn(_) => "icons/hash.svg",
                AccessMode::Mixed => match input_mode(&picker.search_input().text(cx)) {
                    InputMode::Commands(_) => "icons/chevron_right.svg",
                    InputMode::Empty | InputMode::Mixed(_) => "icons/magnifying_glass.svg",
                },
            };
            (
                picker.render_input(cx),
                picker.render_results(window, cx),
                mode_icon,
            )
        });
        // 浮层顶边与触发条齐平，输入行高度按标题栏底线反推（扣除浮层顶边框与分隔线各 1px），保证任意 UI 字号下中间分隔线与标题栏底线严格重合。
        let header_height =
            (TitleBar::height(window, cx) - trigger_bounds.top() - fixed::HAIRLINE * 2.0)
                .max(typography_for_window(window, cx).ui_line());
        let colors = *color::current(cx);
        let weak = cx.weak_entity();
        overlay(window)
            .anchor(OverlayAnchor::AtPosition(point(left, trigger_bounds.top())))
            .min_width(width)
            .outside(OverlayOutside::Passthrough(Box::new(
                move |_, window, cx| {
                    let _ = weak.update(cx, |search, cx| search.restore_focus(window, cx));
                },
            )))
            .child(
                Surface::modal(cx)
                    .shell(radius::outer(ListItem::CORNER_RADIUS, scale::S6))
                    .id("quick-access-palette")
                    .debug_selector(|| "quick-access-palette".into())
                    .w(width)
                    .flex()
                    .flex_col()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|search, _, window, cx| {
                            let input_focus =
                                search.picker.read(cx).search_input().focus_handle(cx);
                            if input_focus.is_focused(window) {
                                window.focus(&input_focus, cx);
                            } else {
                                search.focus(window, cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        div()
                            .h(header_height)
                            .flex()
                            .items_center()
                            .gap(scale::S6)
                            .px(scale::S6)
                            .child(SvgIcon::new(mode_icon).color(colors.icon_accent))
                            .child(div().flex_1().min_w_0().child(input)),
                    )
                    .child(picker_divider(cx).debug_selector(|| "quick-access-divider".into()))
                    .child(results),
            )
            .into_any_element()
    }
}

impl Render for QuickAccess {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *color::current(cx);
        let is_open = self.host.is_open();
        let shortcut = zcv_keymap::display_shortcut(&FocusQuickAccess, cx);
        let mut trigger = div()
            .id("top-bar.quick-access")
            .debug_selector(|| "quick-access-input".into())
            .relative()
            .flex()
            .items_center()
            .w_full()
            .max_w(SEARCH_WIDTH)
            .h(search_height(window, cx))
            .px(scale::S6)
            .gap(scale::S6)
            .rounded(radius::outer(radius::R2, scale::S4))
            .border_1()
            .border_color(colors.border_variant)
            .bg(colors.element_hover)
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|search, _, window, cx| {
                    if !search.host.is_open() {
                        search.focus(window, cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .when(!is_open, |el| {
                el.hover(move |style| style.bg(colors.element_active).border_color(colors.border))
            })
            .child(SvgIcon::new("icons/magnifying_glass.svg").size(window.rem_size()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.text_placeholder)
                    .child("搜索文件或命令"),
            );
        if let Some(shortcut) = shortcut {
            trigger = trigger.child(Shortcut::new(shortcut));
        }
        let trigger_bounds = self.trigger_bounds.clone();
        let weak = cx.weak_entity();
        trigger
            .child(
                // 记录本帧触发条边界供一体化浮层锚定；浮层本体留在主渲染树，保证输入焦点与 IME 完整参与分发。
                canvas(
                    move |bounds, window, cx| {
                        let bounds = bounds.dilate(fixed::HAIRLINE);
                        if trigger_bounds.replace(Some(bounds)) != Some(bounds) {
                            let weak = weak.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = weak.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(is_open, |el| {
                let bounds = self.trigger_bounds.get().unwrap_or_else(|| {
                    let width = scale::to_pixels(SEARCH_WIDTH, window);
                    Bounds::new(
                        point(
                            (window.viewport_size().width - width) * 0.5,
                            scale::to_pixels(scale::S8, window),
                        ),
                        gpui::size(width, search_height(window, cx)),
                    )
                });
                el.child(self.palette(window, cx, bounds))
            })
    }
}

#[cfg(test)]
#[path = "tests/quick_access_tests.rs"]
mod tests;
