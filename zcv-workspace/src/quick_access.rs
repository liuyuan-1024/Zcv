//! 顶栏统一入口：通过统一前缀语法聚合文件、命令（>）、符号（@）与行列跳转（:），并支持 file:line 组合直达。

use std::{
    cell::Cell,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, Context, DefiniteLength, DismissEvent, Entity, EntityId, FontWeight,
    HighlightStyle, Pixels, Render, StyledText, Subscription, Task, WeakEntity, Window, canvas,
    div, point, prelude::*,
};
use zcv_actions::{CommandMetadata, FocusQuickAccess, commands};
use zcv_fuzzy::{MatchScore, Matcher};
use zcv_multi_buffer::{MultiBufferSnapshot, OutlineEntry};
use zcv_path::RelativePathBuf;
use zcv_project::{Project, ProjectEvent, owning_workspace_root};
use zcv_text::BufferVersion;
use zcv_theme::{FileIcons, color, fixed, scale, syntax, typography};
use zcv_ui::{
    Divider, ListItem, MouseInteraction, OverlayAnchor, Picker, PickerDelegate, PopoverHost,
    PopoverLayer, Shortcut, Surface, SvgIcon, Text, TextSize, TextTone, bar_height, overlay,
};

use crate::{OpenOptions, Pane, Workspace, WorkspaceEvent};

const TRIGGER_WIDTH: DefiniteLength = scale::structural(280.0);
const EXPANDED_WIDTH: DefiniteLength = scale::structural(540.0);
const EXPAND_DURATION: Duration = Duration::from_millis(140);
const MAX_RESULTS: usize = 100;
const MAX_SYMBOL_INDENT_DEPTH: usize = 6;
use zcv_i18n::{Locale, key::workspace as ws_key, t, t_for};

fn search_height(window: &Window, cx: &App) -> Pixels {
    typography::ui_line_at(window.rem_size(), cx) + scale::to_pixels(scale::S2, window) * 2.0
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
            .and_then(|rel| RelativePathBuf::from_path(rel).ok())
            .map(|rel| rel.as_str().to_owned())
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

/// 文件候选索引：分离「已就绪快照」与「扫描新鲜度状态机」，
/// 失效和重扫期间保留旧快照并在后台合并并发变更，新快照就绪后原子替换。
struct FileIndex {
    snapshot: Option<Vec<Arc<FileCandidate>>>,
    scan_state: ScanState,
    scan_task: Option<Task<()>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ScanState {
    Fresh,
    Stale,
    Scanning,
    ScanningStale,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InputMode<'a> {
    Empty,
    Mixed {
        query: &'a str,
        location: Option<(usize, usize)>,
    },
    Commands(&'a str),
    LineColumn(&'a str),
    Symbols(&'a str),
}

fn positive_index(digits: &str) -> Option<usize> {
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number = digits.bytes().fold(0usize, |number, digit| {
        number
            .saturating_mul(10)
            .saturating_add(usize::from(digit - b'0'))
    });
    number.checked_sub(1)
}

/// 拆分 `file:line[:col]` 组合输入；冒号后不是有效正整数（如 `workspace::Save` 或盘符）时原样保留。
fn split_file_location(input: &str) -> (&str, Option<(usize, usize)>) {
    if let Some(without_trailing) = input.strip_suffix(':') {
        if let Some((prefix, line_str)) = without_trailing.rsplit_once(':')
            && !prefix.is_empty()
            && !prefix.ends_with(':')
            && let Some(line) = positive_index(line_str)
        {
            return (prefix, Some((line, 0)));
        }
        if !without_trailing.is_empty() && !without_trailing.ends_with(':') {
            return (without_trailing, None);
        }
        return (input, None);
    }

    if let Some((before_last, last)) = input.rsplit_once(':')
        && let Some(last_index) = positive_index(last)
    {
        if let Some((prefix, prev)) = before_last.rsplit_once(':')
            && !prefix.is_empty()
            && !prefix.ends_with(':')
            && let Some(line) = positive_index(prev)
        {
            return (prefix, Some((line, last_index)));
        }
        if !before_last.is_empty() && !before_last.ends_with(':') {
            return (before_last, Some((last_index, 0)));
        }
    }

    (input, None)
}

fn input_mode(query: &str) -> InputMode<'_> {
    let query = query.trim();
    if query.is_empty() {
        InputMode::Empty
    } else if let Some(command) = query.strip_prefix('>') {
        InputMode::Commands(command.trim())
    } else if let Some(location) = query.strip_prefix(':') {
        InputMode::LineColumn(location.trim())
    } else if let Some(symbol) = query.strip_prefix('@') {
        InputMode::Symbols(symbol.trim())
    } else {
        let (file_query, location) = split_file_location(query);
        InputMode::Mixed {
            query: file_query,
            location,
        }
    }
}

fn parse_line_column(input: &str) -> Option<(usize, usize)> {
    let mut numbers = input
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty());
    let line = positive_index(numbers.next()?)?;
    let column = numbers.next().map(positive_index).unwrap_or(Some(0))?;
    Some((line, column))
}

#[derive(Clone, Debug)]
struct SymbolCandidate {
    entry: OutlineEntry,
    line: Option<usize>,
    file_label: Option<String>,
}

impl PartialEq for SymbolCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.entry.display_path == other.entry.display_path
            && self.entry.item.name == other.entry.item.name
            && self.entry.item.text == other.entry.item.text
            && self.entry.item.depth == other.entry.item.depth
            && self.line == other.line
            && self.file_label == other.file_label
    }
}

impl Eq for SymbolCandidate {}

impl SymbolCandidate {
    fn from_snapshot(snapshot: &MultiBufferSnapshot) -> Vec<Arc<Self>> {
        let entries = snapshot.outline_entries();
        let multiple_files = entries.first().is_some_and(|first| {
            entries
                .iter()
                .any(|entry| entry.display_path != first.display_path)
        });
        entries
            .into_iter()
            .map(|entry| {
                let line = snapshot
                    .projected_anchor_offset(&entry.item.name_range.start)
                    .ok()
                    .flatten()
                    .and_then(|offset| snapshot.byte_to_line(offset).ok())
                    .map(|line| {
                        snapshot
                            .excerpt_for_output_line(line.get())
                            .and_then(|excerpt| excerpt.source_line_for_output_line(line.get()))
                            .unwrap_or(line.get() + 1)
                    });
                let file_label = multiple_files.then(|| {
                    entry
                        .display_path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| entry.display_path.to_string_lossy().into_owned())
                });
                Arc::new(Self {
                    entry,
                    line,
                    file_label,
                })
            })
            .collect()
    }

    fn match_score(&self, matcher: &mut Matcher) -> Option<MatchScore> {
        matcher.score_fields(&self.entry.item.name, &self.entry.item.text)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct SymbolTargetVersion {
    item_id: EntityId,
    text_version: BufferVersion,
    metadata_version: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SymbolLoadState {
    Idle,
    Loading,
    Ready,
    Unsupported,
}

struct SymbolSearchState {
    target: Option<SymbolTargetVersion>,
    symbols: Vec<Arc<SymbolCandidate>>,
    load_state: SymbolLoadState,
}

impl SymbolSearchState {
    fn new() -> Self {
        Self {
            target: None,
            symbols: Vec::new(),
            load_state: SymbolLoadState::Idle,
        }
    }

    fn set_unsupported(&mut self) {
        self.target = None;
        self.symbols.clear();
        self.load_state = SymbolLoadState::Unsupported;
    }

    fn begin_load(&mut self, target: SymbolTargetVersion) {
        self.target = Some(target);
        self.symbols.clear();
        self.load_state = SymbolLoadState::Loading;
    }

    fn set_symbols(&mut self, target: SymbolTargetVersion, symbols: Vec<Arc<SymbolCandidate>>) {
        if self.target == Some(target) {
            self.symbols = symbols;
            self.load_state = SymbolLoadState::Ready;
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum SearchResult {
    File {
        file: Arc<FileCandidate>,
        location: Option<(usize, usize)>,
    },
    Command(usize),
    LineColumn {
        line: usize,
        column: usize,
    },
    Symbol {
        symbol: Arc<SymbolCandidate>,
        indented: bool,
    },
}

fn ranked_results(
    files: &[Arc<FileCandidate>],
    commands: &[&'static CommandMetadata],
    input: &str,
) -> Vec<SearchResult> {
    let mode = input_mode(input);
    let (query, include_files, include_commands, location) = match mode {
        InputMode::Empty | InputMode::LineColumn(_) | InputMode::Symbols(_) => return Vec::new(),
        InputMode::Commands("") => {
            return (0..commands.len().min(MAX_RESULTS))
                .map(SearchResult::Command)
                .collect();
        }
        InputMode::Commands(query) => (query, false, true, None),
        InputMode::Mixed { query, location } => (query, true, location.is_none(), location),
    };
    let Some(mut matcher) = Matcher::new(query) else {
        return Vec::new();
    };
    let mut scored: Vec<(MatchScore, &str, SearchResult)> = Vec::new();
    if include_files {
        scored.extend(files.iter().filter_map(|file| {
            file.match_score(&mut matcher).map(|score| {
                (
                    score,
                    file.relative.as_str(),
                    SearchResult::File {
                        file: file.clone(),
                        location,
                    },
                )
            })
        }));
    }
    if include_commands {
        scored.extend(commands.iter().enumerate().filter_map(|(index, command)| {
            Locale::ALL
                .into_iter()
                .filter_map(|locale| {
                    matcher.score_fields(t_for(locale, command.title_key), command.action_name)
                })
                .max()
                .map(|score| (score, command.action_name, SearchResult::Command(index)))
        }));
    }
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

fn ranked_symbols(symbols: &[Arc<SymbolCandidate>], query: &str) -> Vec<SearchResult> {
    if query.is_empty() {
        return symbols
            .iter()
            .take(MAX_RESULTS)
            .map(|symbol| SearchResult::Symbol {
                symbol: symbol.clone(),
                indented: true,
            })
            .collect();
    }
    let Some(mut matcher) = Matcher::new(query) else {
        return Vec::new();
    };
    let mut scored: Vec<(MatchScore, usize, Arc<SymbolCandidate>)> = symbols
        .iter()
        .enumerate()
        .filter_map(|(index, symbol)| {
            symbol
                .match_score(&mut matcher)
                .map(|score| (score, index, symbol.clone()))
        })
        .collect();
    let compare = |left: &(MatchScore, usize, Arc<SymbolCandidate>),
                   right: &(MatchScore, usize, Arc<SymbolCandidate>)| {
        right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1))
    };
    if scored.len() > MAX_RESULTS {
        scored.select_nth_unstable_by(MAX_RESULTS, compare);
        scored.truncate(MAX_RESULTS);
    }
    scored.sort_unstable_by(compare);
    scored
        .into_iter()
        .map(|(_, _, symbol)| SearchResult::Symbol {
            symbol,
            indented: false,
        })
        .collect()
}

impl FileIndex {
    fn new() -> Self {
        Self {
            snapshot: None,
            scan_state: ScanState::Stale,
            scan_task: None,
        }
    }

    fn files(&self) -> &[Arc<FileCandidate>] {
        self.snapshot.as_deref().unwrap_or(&[])
    }

    fn is_initial_loading(&self) -> bool {
        self.snapshot.is_none()
            && matches!(
                self.scan_state,
                ScanState::Scanning | ScanState::ScanningStale
            )
    }

    fn mark_stale(&mut self) {
        self.scan_state = match self.scan_state {
            ScanState::Fresh | ScanState::Stale => ScanState::Stale,
            ScanState::Scanning | ScanState::ScanningStale => ScanState::ScanningStale,
        };
    }

    fn begin_scan(&mut self, task: Task<()>) {
        self.scan_state = ScanState::Scanning;
        self.scan_task = Some(task);
    }

    /// 落地一次后台扫描结果；返回 `(是否首次建立快照, 期间是否又收到失效信号需要补扫)`。
    fn finish_scan(&mut self, paths: Vec<PathBuf>, roots: &[PathBuf]) -> (bool, bool) {
        let was_initial = self.snapshot.is_none();
        let rescan_needed = self.scan_state == ScanState::ScanningStale;
        self.snapshot = Some(
            paths
                .into_iter()
                .map(|path| Arc::new(FileCandidate::new(path, roots)))
                .collect(),
        );
        self.scan_task = None;
        self.scan_state = if rescan_needed {
            ScanState::Stale
        } else {
            ScanState::Fresh
        };
        (was_initial, rescan_needed)
    }
}

/// 快速访问的业务数据；输入、列表和通用选择交互由 Picker 拥有。
struct QuickAccessDelegate {
    file_index: FileIndex,
    symbols: SymbolSearchState,
    workspace: WeakEntity<Workspace>,
    active_pane: Entity<Pane>,
    commands: Vec<&'static CommandMetadata>,
    recent_commands: Vec<&'static str>,
    results: Vec<SearchResult>,
    last_query: String,
    selected_index: usize,
    project: Entity<Project>,
    symbol_task: Option<Task<()>>,
    _project_subscription: Subscription,
    _workspace_subscription: Option<Subscription>,
}

impl QuickAccessDelegate {
    fn new(
        project: Entity<Project>,
        active_pane: Entity<Pane>,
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
                    picker.delegate_mut().file_index.mark_stale();
                    let query = picker.search_input().text(cx);
                    if picker.search_input().focus_handle(cx).is_focused(window)
                        && matches!(input_mode(&query), InputMode::Mixed { .. })
                        && let Some(was_initial) = picker.delegate_mut().ensure_files_fresh(cx)
                        && picker
                            .delegate_mut()
                            .reconcile_mixed_results(&query, was_initial)
                    {
                        picker.matches_updated(cx);
                    }
                }
            });
        let workspace_subscription = workspace.upgrade().map(|workspace| {
            cx.subscribe(&workspace, |picker, _, event: &WorkspaceEvent, _| {
                if let WorkspaceEvent::ActivePaneChanged { pane } = event {
                    picker.delegate_mut().active_pane = pane.clone();
                }
            })
        });
        Self {
            file_index: FileIndex::new(),
            symbols: SymbolSearchState::new(),
            workspace,
            active_pane,
            commands: commands().collect(),
            recent_commands: Vec::new(),
            results: Vec::new(),
            last_query: String::new(),
            selected_index: 0,
            project,
            symbol_task: None,
            _project_subscription: project_subscription,
            _workspace_subscription: workspace_subscription,
        }
    }

    fn active_pane(&self) -> &Entity<Pane> {
        &self.active_pane
    }

    /// 当索引处于 `Stale` 时确保刷新；若无项目根则同步落空并返回 `Some(was_initial)`，
    /// 否则在后台启动单次扫描并返回 `None`。
    fn ensure_files_fresh(&mut self, cx: &mut Context<Picker<Self>>) -> Option<bool> {
        if self.file_index.scan_state != ScanState::Stale {
            return None;
        }
        let roots: Vec<PathBuf> = self
            .project
            .read(cx)
            .roots()
            .map(Path::to_path_buf)
            .collect();
        if roots.is_empty() {
            let (was_initial, _) = self.file_index.finish_scan(Vec::new(), &[]);
            return Some(was_initial);
        }
        let scan = self.project.read(cx).searchable_file_paths(cx);
        let task = cx.spawn(async move |picker, cx| {
            let files = scan.await;
            let _ = picker.update(cx, |picker, cx| {
                let query = picker.search_input().text(cx);
                let in_mixed = matches!(input_mode(&query), InputMode::Mixed { .. });
                let (was_initial, rescan_needed) =
                    picker.delegate_mut().file_index.finish_scan(files, &roots);
                if in_mixed {
                    let mut changed = picker
                        .delegate_mut()
                        .reconcile_mixed_results(&query, was_initial);
                    if rescan_needed
                        && let Some(empty_initial) = picker.delegate_mut().ensure_files_fresh(cx)
                    {
                        changed |= picker
                            .delegate_mut()
                            .reconcile_mixed_results(&query, empty_initial);
                    }
                    if changed {
                        picker.matches_updated(cx);
                    }
                }
            });
        });
        self.file_index.begin_scan(task);
        None
    }

    /// 用最新文件快照重新计算混合搜索结果：结果无变化时返回 false 避免重排；
    /// 结果变化时优先按候选项身份保留当前选中项。
    fn reconcile_mixed_results(&mut self, query: &str, was_initial: bool) -> bool {
        let new_results = ranked_results(self.file_index.files(), &self.commands, query);
        if new_results == self.results {
            return was_initial;
        }
        let previous = self.results.get(self.selected_index).cloned();
        self.results = new_results;
        self.selected_index = previous
            .and_then(|item| self.results.iter().position(|candidate| candidate == &item))
            .unwrap_or_else(|| {
                self.selected_index
                    .min(self.results.len().saturating_sub(1))
            });
        true
    }

    fn active_item_supports_line_column(&self, cx: &App) -> bool {
        self.active_pane()
            .read(cx)
            .active_item()
            .is_some_and(|item| item.can_navigate_to_line_column(cx))
    }

    fn ensure_symbols_loaded(&mut self, cx: &mut Context<Picker<Self>>) {
        let active = self
            .active_pane()
            .read(cx)
            .active_item()
            .map(|item| (item.item_id(), item.multi_buffer(cx)));
        let Some((item_id, Some(multi_buffer))) = active else {
            self.symbol_task = None;
            self.symbols.set_unsupported();
            return;
        };
        let snapshot = multi_buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
        let target = SymbolTargetVersion {
            item_id,
            text_version: snapshot.version(),
            metadata_version: snapshot.metadata_version(),
        };
        if self.symbols.target == Some(target)
            && matches!(
                self.symbols.load_state,
                SymbolLoadState::Ready | SymbolLoadState::Loading
            )
        {
            return;
        }
        self.symbols.begin_load(target);
        let load = cx
            .background_executor()
            .spawn(async move { SymbolCandidate::from_snapshot(&snapshot) });
        self.symbol_task = Some(cx.spawn(async move |picker, cx| {
            let symbols = load.await;
            let _ = picker.update(cx, |picker, cx| {
                let delegate = picker.delegate_mut();
                delegate.symbol_task = None;
                delegate.symbols.set_symbols(target, symbols);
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
    fn placeholder_text(&self, cx: &App) -> gpui::SharedString {
        t(cx, ws_key::QUICK_ACCESS_PLACEHOLDER).into()
    }

    fn update_matches(&mut self, query: String, cx: &mut Context<Picker<Self>>) {
        let mode = input_mode(&query);
        if matches!(mode, InputMode::Mixed { .. }) {
            let _ = self.ensure_files_fresh(cx);
        }
        if matches!(mode, InputMode::Symbols(_)) {
            self.ensure_symbols_loaded(cx);
        }
        self.last_query = query.clone();
        self.results = match mode {
            InputMode::Empty => self.recent_open_files(cx),
            InputMode::Commands("") => self.ordered_commands(),
            InputMode::Mixed { .. } | InputMode::Commands(_) => {
                ranked_results(self.file_index.files(), &self.commands, &query)
            }
            InputMode::LineColumn(location) => {
                if !self.active_item_supports_line_column(cx) {
                    Vec::new()
                } else {
                    parse_line_column(location)
                        .map(|(line, column)| vec![SearchResult::LineColumn { line, column }])
                        .unwrap_or_default()
                }
            }
            InputMode::Symbols(symbol_query) => {
                if self.symbols.load_state == SymbolLoadState::Ready {
                    ranked_symbols(&self.symbols.symbols, symbol_query)
                } else {
                    Vec::new()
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
            SearchResult::File { file, location } => {
                let _ = self.workspace.update(cx, |workspace, cx| {
                    if let Some((line, column)) = location {
                        workspace.open_path_at_line_column(
                            file.path.clone(),
                            line,
                            column,
                            window,
                            cx,
                        );
                    } else {
                        workspace.open_path(
                            file.path.clone(),
                            OpenOptions {
                                focus: true,
                                transient: false,
                            },
                            window,
                            cx,
                        );
                    }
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
                let Some(target) = self
                    .active_pane()
                    .read(cx)
                    .active_item()
                    .map(|item| item.boxed_clone())
                else {
                    return;
                };
                if target.navigate_to_line_column(line, column, cx) {
                    cx.emit(DismissEvent);
                }
            }
            SearchResult::Symbol { symbol, .. } => {
                let Some(target) = self
                    .active_pane()
                    .read(cx)
                    .active_item()
                    .map(|item| item.boxed_clone())
                else {
                    return;
                };
                if target.navigate_to_anchor_range(symbol.entry.item.name_range.clone(), cx) {
                    cx.emit(DismissEvent);
                }
            }
        }
    }

    fn render_empty(&self, query: &str, cx: &App) -> Option<AnyElement> {
        let key = match input_mode(query) {
            InputMode::LineColumn(_) if !self.active_item_supports_line_column(cx) => {
                ws_key::LINE_COLUMN_UNSUPPORTED
            }
            InputMode::LineColumn("") => ws_key::LINE_COLUMN_HINT,
            InputMode::LineColumn(_) => ws_key::LINE_COLUMN_INVALID,
            InputMode::Symbols(_) => match self.symbols.load_state {
                SymbolLoadState::Unsupported => ws_key::SYMBOLS_UNSUPPORTED,
                SymbolLoadState::Loading | SymbolLoadState::Idle => ws_key::SYMBOLS_LOADING,
                SymbolLoadState::Ready if self.symbols.symbols.is_empty() => ws_key::SYMBOLS_NONE,
                SymbolLoadState::Ready => ws_key::SYMBOLS_NO_MATCH,
            },
            InputMode::Empty => ws_key::QUICK_ACCESS_EMPTY_HINT,
            InputMode::Commands("") => ws_key::COMMANDS_EMPTY_HINT,
            InputMode::Mixed { .. } if self.file_index.is_initial_loading() => {
                ws_key::SEARCHING_FILES
            }
            _ => ws_key::NO_RESULTS,
        };
        Some(
            div()
                .w_full()
                .px(scale::S10)
                .py(scale::S6)
                .text_color(color::current(cx).text_placeholder)
                .child(t(cx, key))
                .into_any_element(),
        )
    }

    fn render_match(
        &self,
        index: usize,
        selected: bool,
        window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) -> AnyElement {
        let highlight_query = match input_mode(&self.last_query) {
            InputMode::Mixed { query, .. }
            | InputMode::Commands(query)
            | InputMode::Symbols(query)
                if !query.is_empty() =>
            {
                Some(query)
            }
            _ => None,
        };
        let item = match &self.results[index] {
            SearchResult::Command(command) => {
                let command = &self.commands[*command];
                let title = t(cx, command.title_key);
                let description = t(cx, command.description_key);
                let mut content = div().flex().items_center().gap(scale::S6).min_w_0().child(
                    div()
                        .flex_shrink_0()
                        .child(highlighted_text(title, highlight_query, cx)),
                );
                if !description.is_empty() {
                    content = content.child(
                        Text::styled(TextSize::Sm, TextTone::Placeholder, window, cx)
                            .debug_selector(move || format!("quick-access-description-{index}"))
                            .min_w_0()
                            .truncate()
                            .child(description),
                    );
                }
                let mut item = ListItem::new(("quick-access-command", index))
                    .toggle_state(selected)
                    .start_slot(SvgIcon::new("icons/chevron_right.svg"))
                    .child(content);
                let action = (command.action)();
                if let Some(shortcut) = Shortcut::for_action(action.as_ref(), cx) {
                    item = item.end_slot(
                        shortcut.debug_selector(format!("quick-access-shortcut-{index}")),
                    );
                }
                item
            }
            SearchResult::File { file, location } => {
                let mut content = div().flex().items_center().gap(scale::S6).min_w_0().child(
                    div()
                        .flex_shrink_0()
                        .child(highlighted_text(&file.name, highlight_query, cx)),
                );
                if !file.parent.is_empty() {
                    content = content.child(
                        Text::styled(TextSize::Sm, TextTone::Placeholder, window, cx)
                            .debug_selector(move || format!("quick-access-parent-{index}"))
                            .min_w_0()
                            .truncate()
                            .child(file.parent.clone()),
                    );
                }
                let mut item = ListItem::new(("quick-access-file", index))
                    .toggle_state(selected)
                    .start_slot(
                        div()
                            .debug_selector(move || format!("quick-access-file-icon-{index}"))
                            .child(SvgIcon::new(FileIcons::get_icon(&file.path))),
                    )
                    .child(content);
                if let Some((line, column)) = *location {
                    let badge = if column > 0 {
                        format!(":{}:{}", line + 1, column + 1)
                    } else {
                        format!(":{}", line + 1)
                    };
                    item = item.end_slot(
                        Text::styled(TextSize::Sm, TextTone::Placeholder, window, cx)
                            .debug_selector(move || format!("quick-access-file-location-{index}"))
                            .child(badge),
                    );
                }
                item
            }
            SearchResult::LineColumn { line, column } => {
                ListItem::new(("quick-access-line-column", index))
                    .toggle_state(selected)
                    .start_slot(SvgIcon::new("icons/hash.svg"))
                    .child(zcv_i18n::fmt::workspace::go_to_line_column(
                        cx,
                        line + 1,
                        column + 1,
                    ))
            }
            SearchResult::Symbol { symbol, indented } => {
                let indent = if *indented {
                    let depth = symbol.entry.item.depth.min(MAX_SYMBOL_INDENT_DEPTH) as f32;
                    scale::to_pixels(scale::S12, window) * depth
                } else {
                    Pixels::ZERO
                };
                let label = highlighted_symbol_text(
                    &symbol.entry.item.text,
                    &symbol.entry.item.highlight_ranges,
                    highlight_query,
                    cx,
                );
                let mut content = div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .pl(indent)
                    .child(div().min_w_0().truncate().child(label));
                if let Some(file_label) = &symbol.file_label {
                    content = content.gap(scale::S6).child(
                        Text::styled(TextSize::Sm, TextTone::Placeholder, window, cx)
                            .flex_shrink_0()
                            .child(file_label.clone()),
                    );
                }
                let mut item = ListItem::new(("quick-access-symbol", index))
                    .toggle_state(selected)
                    .child(content);
                if let Some(line) = symbol.line {
                    item = item.end_slot(
                        Text::styled(TextSize::Sm, TextTone::Placeholder, window, cx)
                            .debug_selector(move || format!("quick-access-symbol-line-{index}"))
                            .child(format!(":{line}")),
                    );
                }
                item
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
        self.active_pane()
            .read(cx)
            .recent_file_paths(cx)
            .into_iter()
            .take(MAX_RESULTS)
            .map(|path| SearchResult::File {
                file: Arc::new(FileCandidate::new(path, &roots)),
                location: None,
            })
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

fn match_byte_ranges(text: &str, query: Option<&str>) -> Vec<Range<usize>> {
    let Some(matcher) = query.and_then(Matcher::new) else {
        return Vec::new();
    };
    let positions = matcher.match_positions(text);
    if positions.is_empty() {
        return Vec::new();
    }
    let char_offsets: Vec<(usize, usize)> = text
        .char_indices()
        .map(|(start, ch)| (start, start + ch.len_utf8()))
        .collect();
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for pos in positions {
        let Some(&(start, end)) = char_offsets.get(pos) else {
            continue;
        };
        if let Some(last) = ranges.last_mut()
            && last.end == start
        {
            last.end = end;
        } else {
            ranges.push(start..end);
        }
    }
    ranges
}

fn highlighted_text(text: &str, query: Option<&str>, cx: &App) -> AnyElement {
    let ranges = match_byte_ranges(text, query);
    if ranges.is_empty() {
        return text.to_owned().into_any_element();
    }
    let style = HighlightStyle {
        color: Some(color::current(cx).icon_accent.into()),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let highlights: Vec<(Range<usize>, HighlightStyle)> =
        ranges.into_iter().map(|range| (range, style)).collect();
    StyledText::new(text.to_owned())
        .with_highlights(highlights)
        .into_any_element()
}

fn highlighted_symbol_text(
    text: &str,
    syntax_ranges: &[(Range<usize>, Arc<str>)],
    query: Option<&str>,
    cx: &App,
) -> AnyElement {
    let match_ranges = match_byte_ranges(text, query);
    if syntax_ranges.is_empty() && match_ranges.is_empty() {
        return text.to_owned().into_any_element();
    }
    let names: Vec<Arc<str>> = syntax_ranges
        .iter()
        .map(|(_, name)| Arc::clone(name))
        .collect();
    let syntax_styles: Vec<(Range<usize>, HighlightStyle)> = syntax_ranges
        .iter()
        .map(|(range, _)| range.clone())
        .zip(syntax::style_table(&names, cx))
        .collect();
    let match_style = HighlightStyle {
        color: Some(color::current(cx).icon_accent.into()),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let highlights = merge_highlights(&syntax_styles, &match_ranges, match_style);
    if highlights.is_empty() {
        return text.to_owned().into_any_element();
    }
    StyledText::new(text.to_owned())
        .with_highlights(highlights)
        .into_any_element()
}

/// 将语法高亮区间与模糊匹配高亮区间合并为有序不重叠片段；匹配高亮优先覆盖语法色。
fn merge_highlights(
    syntax_styles: &[(Range<usize>, HighlightStyle)],
    match_ranges: &[Range<usize>],
    match_style: HighlightStyle,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if match_ranges.is_empty() {
        return syntax_styles.to_vec();
    }
    if syntax_styles.is_empty() {
        return match_ranges
            .iter()
            .cloned()
            .map(|range| (range, match_style))
            .collect();
    }
    let mut points = Vec::with_capacity((syntax_styles.len() + match_ranges.len()) * 2);
    for (range, _) in syntax_styles {
        points.push(range.start);
        points.push(range.end);
    }
    for range in match_ranges {
        points.push(range.start);
        points.push(range.end);
    }
    points.sort_unstable();
    points.dedup();

    let mut merged: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut syntax_ix = 0;
    let mut match_ix = 0;
    for window in points.windows(2) {
        let (start, end) = (window[0], window[1]);
        if start >= end {
            continue;
        }
        while syntax_ix < syntax_styles.len() && syntax_styles[syntax_ix].0.end <= start {
            syntax_ix += 1;
        }
        while match_ix < match_ranges.len() && match_ranges[match_ix].end <= start {
            match_ix += 1;
        }
        let in_match = match_ix < match_ranges.len() && match_ranges[match_ix].start <= start;
        let style = if in_match {
            Some(match_style)
        } else if syntax_ix < syntax_styles.len() && syntax_styles[syntax_ix].0.start <= start {
            Some(syntax_styles[syntax_ix].1)
        } else {
            None
        };
        if let Some(style) = style {
            merged.push((start..end, style));
        }
    }
    merged
}

/// 常驻顶栏入口及结果浮层的布局宿主；不持有输入、选中索引或列表状态。
pub(crate) struct QuickAccess {
    picker: Entity<Picker<QuickAccessDelegate>>,
    host: PopoverHost,
    workspace: WeakEntity<Workspace>,
    slot_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    expand_started_at: Option<Instant>,
    _focus_subscription: Subscription,
    _blur_subscription: Subscription,
    _picker_subscription: Subscription,
    _dismiss_subscription: Subscription,
}

impl QuickAccess {
    pub(crate) fn new(
        project: Entity<Project>,
        initial_pane: Entity<Pane>,
        workspace: WeakEntity<Workspace>,
        picker_layer: PopoverLayer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let picker = cx.new(|cx| {
            let delegate =
                QuickAccessDelegate::new(project, initial_pane, workspace.clone(), window, cx);
            Picker::new(
                delegate,
                scale::to_pixels(EXPANDED_WIDTH, window),
                window,
                cx,
            )
        });
        let input_focus = picker.read(cx).search_input().focus_handle(cx);
        let host = PopoverHost::new(input_focus.clone(), cx.entity_id(), picker_layer);
        let focus_subscription = cx.on_focus(&input_focus, window, |search, _, cx| {
            search.picker.update(cx, |picker, cx| {
                let query = picker.search_input().text(cx);
                if matches!(input_mode(&query), InputMode::Mixed { .. }) {
                    picker.delegate_mut().file_index.mark_stale();
                }
                picker.refresh(cx);
            });
            cx.notify();
        });
        let blur_subscription = cx.on_blur(&input_focus, window, |search, _, cx| {
            search.host.clear();
            search.expand_started_at = None;
            search.picker.update(cx, |picker, cx| {
                let query = picker.search_input().text(cx);
                if matches!(
                    input_mode(&query),
                    InputMode::LineColumn(_) | InputMode::Symbols(_)
                ) {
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
            slot_bounds: Rc::new(Cell::new(None)),
            expand_started_at: None,
            _focus_subscription: focus_subscription,
            _blur_subscription: blur_subscription,
            _picker_subscription: picker_subscription,
            _dismiss_subscription: dismiss_subscription,
        }
    }

    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.host.is_open();
        self.host.activate(window, cx);
        if !was_open {
            self.expand_started_at = Some(cx.background_executor().now());
        }
        window.focus(&self.picker.read(cx).search_input().focus_handle(cx), cx);
        cx.notify();
    }

    fn open_with_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.update(cx, |picker, cx| {
            picker.set_query(query, cx);
        });
        self.activate(window, cx);
    }

    pub(crate) fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.update(cx, |picker, cx| {
            let query = picker.search_input().text(cx);
            if matches!(
                input_mode(&query),
                InputMode::LineColumn(_) | InputMode::Symbols(_)
            ) {
                picker.set_query("", cx);
            } else {
                picker.refresh(cx);
            }
        });
        self.activate(window, cx);
    }

    pub(crate) fn focus_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_with_query("> ", window, cx);
    }

    pub(crate) fn focus_line_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_with_query(":", window, cx);
    }

    fn restore_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.host.dismiss(window, cx);
        self.expand_started_at = None;
        self.picker.update(cx, |picker, cx| {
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

    fn expand_progress(
        &self,
        target_width: Pixels,
        trigger_width: Pixels,
        window: &mut Window,
        cx: &App,
    ) -> f32 {
        if cx.reduce_motion() || target_width <= trigger_width {
            return 1.0;
        }
        let Some(started_at) = self.expand_started_at else {
            return 1.0;
        };
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(started_at);
        let raw = (elapsed.as_secs_f32() / EXPAND_DURATION.as_secs_f32()).clamp(0.0, 1.0);
        if raw < 1.0 {
            window.request_animation_frame();
        }
        // 三次缓出，起手迅速、落位干脆。
        1.0 - (1.0 - raw).powi(3)
    }

    fn palette(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        slot: Bounds<Pixels>,
    ) -> AnyElement {
        let target_width = slot.size.width;
        let trigger_width = scale::to_pixels(TRIGGER_WIDTH, window).min(target_width);
        let progress = self.expand_progress(target_width, trigger_width, window, cx);
        let current_width = trigger_width + (target_width - trigger_width) * progress;
        let origin = point(
            slot.left() + (target_width - current_width) / 2.0,
            slot.top(),
        );
        // 结果列表按目标宽度排版，展开期间由外层裁剪，避免每帧宽度变化引起路径省略号抖动。
        let inner_width = (target_width - fixed::HAIRLINE * 2.0).max(Pixels::ZERO);

        let (input, results, mode_icon) = self.picker.update(cx, |picker, cx| {
            let mode_icon = match input_mode(&picker.search_input().text(cx)) {
                InputMode::Commands(_) => "icons/chevron_right.svg",
                InputMode::LineColumn(_) => "icons/hash.svg",
                InputMode::Symbols(_) => "icons/at_sign.svg",
                InputMode::Empty | InputMode::Mixed { .. } => "icons/magnifying_glass.svg",
            };
            (
                picker.render_input(cx),
                picker.render_results(inner_width, window, cx),
                mode_icon,
            )
        });
        // 浮层顶边与触发条齐平，输入行高度按标题栏底线反推（扣除浮层顶边框与分隔线各 1px），保证任意 UI 字号下中间分隔线与标题栏底线严格重合。
        let header_height = (bar_height(window, cx) - slot.top() - fixed::HAIRLINE * 2.0)
            .max(typography::ui_line_at(window.rem_size(), cx));
        let colors = *color::current(cx);
        let weak = cx.weak_entity();
        overlay(window)
            .anchor(OverlayAnchor::AtPosition(origin))
            .min_width(current_width)
            .on_dismiss(move |_, window, cx| {
                let _ = weak.update(cx, |search, cx| search.restore_focus(window, cx));
            })
            .child(
                Surface::modal(cx)
                    .panel_shell()
                    .id("quick-access-palette")
                    .debug_selector(|| "quick-access-palette".into())
                    .w(current_width)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_primary_press(cx.listener(|search, _, window, cx| {
                        let input_focus = search.picker.read(cx).search_input().focus_handle(cx);
                        if input_focus.is_focused(window) {
                            window.focus(&input_focus, cx);
                        } else {
                            search.focus(window, cx);
                        }
                    }))
                    .child(
                        div()
                            .h(header_height)
                            .flex()
                            .items_center()
                            .gap(scale::S6)
                            .px(scale::S10)
                            .child(
                                div()
                                    .debug_selector(|| "quick-access-mode-icon".into())
                                    .child(SvgIcon::new(mode_icon).color(colors.icon_accent)),
                            )
                            .child(div().flex_1().min_w_0().child(input)),
                    )
                    .child(Divider::horizontal(cx).debug_selector(|| "quick-access-divider".into()))
                    .child(div().w(inner_width).flex_shrink_0().child(results)),
            )
            .into_any_element()
    }
}

impl Render for QuickAccess {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *color::current(cx);
        let is_open = self.host.is_open();
        let shortcut = Shortcut::for_action(&FocusQuickAccess, cx);
        let trigger_height = search_height(window, cx);
        let right_padding = if shortcut.is_some() {
            // 与 Shortcut 键帽保持上、下、右三边等距留白，使外框（6px）与键帽（4px）严格同心。
            ((trigger_height - fixed::HAIRLINE * 2.0 - Shortcut::height(window)) / 2.0)
                .max(Pixels::ZERO)
        } else {
            scale::to_pixels(scale::S8, window)
        };
        let mut trigger = Surface::inline(cx)
            .bg(colors.element_hover)
            .border_color(colors.border)
            .control_shell()
            .id("top-bar.quick-access")
            .debug_selector(|| "quick-access-input".into())
            .relative()
            .flex()
            .items_center()
            .min_w_0()
            .w(TRIGGER_WIDTH)
            .max_w_full()
            .h(trigger_height)
            .pl(scale::S8)
            .pr(right_padding)
            .gap(scale::S6)
            .cursor_pointer()
            .on_primary_press(cx.listener(|search, _, window, cx| {
                if !search.host.is_open() {
                    search.focus(window, cx);
                }
            }))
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
                    .child(t(cx, ws_key::QUICK_ACCESS)),
            );
        if let Some(shortcut) = shortcut {
            trigger = trigger.child(shortcut);
        }
        let slot_bounds = self.slot_bounds.clone();
        let weak = cx.weak_entity();
        div()
            .flex()
            .flex_initial()
            .justify_center()
            .min_w_0()
            .w(EXPANDED_WIDTH)
            .max_w_full()
            .relative()
            .child(trigger)
            .child(
                // 使用顶栏实际分配的槽位锚定浮层，避免遮住两侧按钮。
                canvas(
                    move |bounds, window, cx| {
                        if slot_bounds.replace(Some(bounds)) != Some(bounds) && is_open {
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
                el.when_some(
                    self.slot_bounds
                        .get()
                        .filter(|slot| slot.size.width > fixed::HAIRLINE * 2.0),
                    |el, slot| el.child(self.palette(window, cx, slot)),
                )
            })
    }
}

#[cfg(test)]
#[path = "tests/quick_access_tests.rs"]
mod tests;
