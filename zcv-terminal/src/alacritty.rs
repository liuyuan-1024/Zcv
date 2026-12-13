//! alacritty_terminal fork 的薄封装：类型别名、事件监听器、PTY 发送器、构造序列与操作函数。
//!
//! 依赖的 alacritty_terminal 是第三方维护的 fork（MIT/Apache-2.0），与上游差异仅在 tty 进程组管理。
//! 本模块参考成熟实现对上游的职责划分（其代码为 GPL-3.0，本文件独立实现）。

#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::{borrow::Cow, collections::HashMap, io, path::PathBuf, sync::Arc};

use alacritty_terminal::{
    event::{Event as AlacTermEvent, EventListener, Notify, WindowSize},
    event_loop::{EventLoop, Msg, Notifier},
    grid::{Dimensions, Scroll as AlacScroll},
    index::{Direction, Line, Point as AlacPoint},
    selection::{Selection as AlacSelection, SelectionType as AlacSelectionType},
    sync::FairMutex,
    term::{Config, Osc52, SEMANTIC_ESCAPE_CHARS, Term, TermMode, cell::Cell as AlacCell},
    tty,
    vte::ansi::{ClearMode, CursorShape, CursorStyle, Handler, NamedPrivateMode, PrivateMode},
};
use anyhow::Context as _;
use async_channel::Sender;

use crate::{
    Cell, Content, Cursor, IndexedCell, Modes, Point, PtyEvent, Scroll, Selection, SelectionRange,
    SelectionSide, SelectionType, TerminalBounds, pty_info::ProcessIdGetter,
};

pub(super) type AlacrittyTermConfig = Config;
pub(super) type AlacrittyTerm = Term<TerminalListener>;
pub(super) type AlacrittyTermLock = FairMutex<AlacrittyTerm>;
pub(super) type AlacrittyCell = AlacCell;

/// 把 alacritty 终端产生的事件转发到主线程的事件通道。
#[derive(Clone)]
pub(super) struct TerminalListener {
    events_tx: Sender<PtyEvent>,
}

impl EventListener for TerminalListener {
    fn send_event(&self, event: AlacTermEvent) {
        let event = match event {
            AlacTermEvent::MouseCursorDirty => return,
            AlacTermEvent::Title(title) => PtyEvent::Title(Some(title)),
            AlacTermEvent::ResetTitle => PtyEvent::Title(None),
            AlacTermEvent::ClipboardStore(_, text) => PtyEvent::ClipboardStore(text),
            AlacTermEvent::ClipboardLoad(_, formatter) => PtyEvent::ClipboardLoad(formatter),
            AlacTermEvent::ColorRequest(index, formatter) => {
                PtyEvent::ColorRequest(index, formatter)
            }
            AlacTermEvent::CursorBlinkingChange => return,
            AlacTermEvent::PtyWrite(bytes) => PtyEvent::PtyWrite(bytes.into_bytes()),
            AlacTermEvent::TextAreaSizeRequest(formatter) => {
                PtyEvent::TextAreaSizeRequest(formatter)
            }
            AlacTermEvent::Wakeup => PtyEvent::Wakeup,
            AlacTermEvent::Bell => PtyEvent::Bell,
            AlacTermEvent::Exit => PtyEvent::Exit,
            AlacTermEvent::ChildExit(status) => PtyEvent::ChildExit(status),
        };
        // 事件通道在 IO 线程发送；终端销毁后忽略发送失败。
        let _ = self.events_tx.try_send(event);
    }
}

/// 向 alacritty 事件循环线程发送消息的唯一句柄（写输入、调整尺寸、关闭）。
///
/// 只有活动终端持有该句柄；终端关闭后对应资源由 `PtyResources` 标记为释放。
pub(super) struct PtySender {
    notifier: Notifier,
}

impl PtySender {
    /// 把输入字节写入 PTY。
    pub(super) fn notify(&self, input: impl Into<Cow<'static, [u8]>>) {
        self.notifier.notify(input);
    }

    /// 通知 PTY 调整窗口尺寸（触发 SIGWINCH 与 shell 的 resize 感知）。
    pub(super) fn resize(&self, bounds: &TerminalBounds) -> anyhow::Result<()> {
        self.notifier
            .0
            .send(Msg::Resize(window_size_from_bounds(bounds)))
            .map_err(|_| anyhow::anyhow!("终端事件循环已退出"))?;
        Ok(())
    }

    /// 优雅关闭事件循环线程。
    pub(super) fn shutdown(&self) -> anyhow::Result<()> {
        self.notifier
            .0
            .send(Msg::Shutdown)
            .map_err(|_| anyhow::anyhow!("终端事件循环已退出"))?;
        Ok(())
    }
}

pub(super) fn window_size_from_bounds(bounds: &TerminalBounds) -> WindowSize {
    WindowSize {
        num_lines: bounds.num_lines() as u16,
        num_cols: bounds.num_columns() as u16,
        cell_width: f32::from(bounds.cell_width()) as u16,
        cell_height: f32::from(bounds.line_height()) as u16,
    }
}

/// 构造 alacritty 配置：滚动回看上限、默认光标形状、语义选择分隔符与 OSC52 策略。
pub(super) fn pty_term_config(scrolling_history: usize, cursor_shape: CursorShape) -> Config {
    Config {
        scrolling_history,
        default_cursor_style: CursorStyle {
            shape: cursor_shape,
            blinking: false,
        },
        // 追加制表符作为语义选择的额外分隔符。
        semantic_escape_chars: format!("{SEMANTIC_ESCAPE_CHARS}─"),
        osc52: Osc52::OnlyCopy,
        ..Config::default()
    }
}

/// 更新默认样式，保留终端程序通过控制序列指定的光标样式。
pub(super) fn update_cursor_shape(
    term: &AlacrittyTermLock,
    config: &mut AlacrittyTermConfig,
    shape: CursorShape,
) {
    if config.default_cursor_style.shape != shape {
        config.default_cursor_style.shape = shape;
        term.lock().set_options(config.clone());
    }
}

/// 组装 PTY 启动参数：shell 程序、工作目录、环境变量与信号掩码。
pub(super) fn pty_options(
    shell: Option<(String, Vec<String>)>,
    working_directory: Option<PathBuf>,
    env: HashMap<String, String>,
) -> tty::Options {
    tty::Options {
        shell: shell.map(|(program, args)| tty::Shell::new(program, args)),
        working_directory,
        drain_on_exit: true,
        env,
        #[cfg(not(windows))]
        child_signal_mask: tty::SignalMask::current().ok(),
        #[cfg(windows)]
        escape_args: false,
    }
}

/// 打开 PTY 并启动 shell 子进程。
pub(super) fn open_pty(
    options: &tty::Options,
    bounds: &TerminalBounds,
    window_id: u64,
) -> io::Result<tty::Pty> {
    tty::new(options, window_size_from_bounds(bounds), window_id)
}

#[cfg(unix)]
pub(super) fn process_id_getter(pty: &tty::Pty) -> ProcessIdGetter {
    ProcessIdGetter::new(pty.file().as_raw_fd(), pty.child().id())
}

#[cfg(windows)]
pub(super) fn process_id_getter(pty: &tty::Pty) -> ProcessIdGetter {
    let fallback_pid = pty.child_watcher().pid().map(u32::from).unwrap_or_default();
    ProcessIdGetter::new(fallback_pid)
}

/// 创建终端模拟器实例（网格状态机），包裹在公平锁中以供 IO 线程与 UI 线程共享。
pub(super) fn new_term(
    config: &Config,
    bounds: &TerminalBounds,
    events_tx: &Sender<PtyEvent>,
    alternate_scroll: bool,
) -> Arc<AlacrittyTermLock> {
    let mut term = Term::new(
        config.clone(),
        bounds,
        TerminalListener {
            events_tx: events_tx.clone(),
        },
    );
    if !alternate_scroll {
        term.unset_private_mode(PrivateMode::Named(NamedPrivateMode::AlternateScroll));
    }
    Arc::new(FairMutex::new(term))
}

/// 启动 PTY IO 线程并返回发送句柄。
pub(super) fn spawn_event_loop(
    term: Arc<AlacrittyTermLock>,
    events_tx: &Sender<PtyEvent>,
    pty: tty::Pty,
    drain_on_exit: bool,
) -> anyhow::Result<PtySender> {
    let event_loop = EventLoop::new(
        term,
        TerminalListener {
            events_tx: events_tx.clone(),
        },
        pty,
        drain_on_exit,
        false,
    )
    .context("创建终端事件循环失败")?;
    let pty_tx = event_loop.channel();
    // 线程随 Msg::Shutdown 优雅退出，句柄无需保留。
    let _io_thread = event_loop.spawn();
    Ok(PtySender {
        notifier: Notifier(pty_tx),
    })
}

pub(super) fn resize(term: &mut AlacrittyTerm, bounds: &TerminalBounds) {
    term.resize(*bounds);
}

/// 清除其他内容，保留光标所在的完整逻辑行及其折行属性。
/// 普通屏幕的 ANSI 全屏擦除会把旧内容推入历史，因此直接更新模型，不依赖前台重绘。
pub(super) fn clear_screen(term: &mut AlacrittyTerm) {
    let cursor = term.grid().cursor.point;
    let start = term.line_search_left(cursor).line;
    let end = term.line_search_right(cursor).line;
    // 逻辑行的前缀可能已经滚入历史，必须在清除历史之前取得完整范围。
    let rows = (start.0..=end.0)
        .map(|line| term.grid()[Line(line)].clone())
        .collect::<Vec<_>>();
    let screen_lines = term.screen_lines();
    let history_lines = rows.len().saturating_sub(screen_lines);

    term.clear_screen(ClearMode::Saved);
    let grid = term.grid_mut();
    grid.reset_region(..);
    // 超过一屏的逻辑行仍需要历史空间；只为保留的行分配，不带回此前输出。
    let region = Line(0)..Line(screen_lines as i32);
    let mut remaining = history_lines;
    while remaining > 0 {
        let count = remaining.min(screen_lines);
        grid.scroll_up(&region, count);
        remaining -= count;
    }
    let first_line = -(history_lines as i32);
    for (index, row) in rows.into_iter().enumerate() {
        grid[Line(first_line + index as i32)] = row;
    }
    grid.cursor.point.line = Line(first_line + cursor.line.0 - start.0);
    term.selection = None;
}

/// 更新既有选择到新位置；没有进行中的选择时返回 false。
pub(super) fn update_selection(
    term: &mut AlacrittyTerm,
    point: Point,
    side: SelectionSide,
) -> bool {
    let Some(mut selection) = term.selection.take() else {
        return false;
    };
    selection.update(point.to_alacritty(), side.to_alacritty());
    term.selection = Some(selection);
    true
}

/// 生成渲染快照：一次性读取网格、光标、模式与选择状态。
///
/// 坐标约定：网格单元格与选择均使用绝对坐标（滚动回看顶行为负行号）；
/// 光标同样是绝对坐标，这里统一换算成视口行（0 = 视口顶），渲染层直接定位。
/// 泛型化以支持测试用 `Term<VoidListener>`（mock_term）。
pub(super) fn make_content<T: EventListener>(
    term: &Term<T>,
    last_content: Option<&Content>,
) -> Content {
    let content = term.renderable_content();
    let display_offset = content.display_offset;
    let cells: Vec<IndexedCell> = content
        .display_iter
        .map(|indexed| {
            let point = Point {
                line: indexed.point.line.0,
                column: indexed.point.column.0,
            };
            IndexedCell {
                point,
                cell: Cell::new(indexed.cell.clone()),
            }
        })
        .collect();

    let selection_text = content.selection.and_then(|_| term.selection_to_string());
    let grid = term.grid();
    // 光标点是网格绝对行（滚动时不变，跟随内容）；视口行 = 绝对行 + 回看偏移。
    let cursor = Cursor {
        shape: content.cursor.shape,
        point: Point {
            line: content.cursor.point.line.0 + display_offset as i32,
            column: content.cursor.point.column.0,
        },
    };
    let cursor_cell = Cell::new(grid[content.cursor.point].clone());
    let bottom_line = term.screen_lines() as i32 - 1 - display_offset as i32;
    let bottom_row_occupied = content.cursor.point.line.0 >= bottom_line
        || cells
            .iter()
            .rev()
            .take_while(|cell| cell.point.line >= bottom_line)
            .any(|cell| cell.cell.character() != ' ');

    Content {
        cells,
        mode: Modes::from_alacritty(content.mode),
        total_lines: grid.total_lines(),
        display_offset,
        columns: grid.columns(),
        screen_lines: grid.screen_lines(),
        selection_text,
        selection: content.selection.map(|range| SelectionRange {
            start: Point {
                line: range.start.line.0,
                column: range.start.column.0,
            },
            end: Point {
                line: range.end.line.0,
                column: range.end.column.0,
            },
            is_block: range.is_block,
        }),
        cursor,
        cursor_cell,
        terminal_bounds: last_content.map_or_else(TerminalBounds::default, |c| c.terminal_bounds),
        scrolled_to_top: display_offset == grid.history_size(),
        scrolled_to_bottom: display_offset == 0,
        bottom_row_occupied,
    }
}

// ─── 坐标与类型映射 ────────────────────────────────────────────────

impl Scroll {
    pub(super) fn to_alacritty(self) -> AlacScroll {
        match self {
            Scroll::Delta(lines) => AlacScroll::Delta(lines),
            Scroll::Bottom => AlacScroll::Bottom,
        }
    }
}

impl Point {
    pub(super) fn to_alacritty(self) -> AlacPoint {
        AlacPoint::new(self.line.into(), self.column.into())
    }
}

impl SelectionSide {
    pub(super) fn to_alacritty(self) -> Direction {
        match self {
            SelectionSide::Left => Direction::Left,
            SelectionSide::Right => Direction::Right,
        }
    }
}

impl SelectionType {
    pub(super) fn to_alacritty(self) -> AlacSelectionType {
        match self {
            SelectionType::Simple => AlacSelectionType::Simple,
            SelectionType::Semantic => AlacSelectionType::Semantic,
            SelectionType::Lines => AlacSelectionType::Lines,
        }
    }
}

impl Selection {
    pub(super) fn to_alacritty(&self) -> AlacSelection {
        let mut selection = AlacSelection::new(
            self.ty.to_alacritty(),
            self.start.point.to_alacritty(),
            self.start.side.to_alacritty(),
        );
        selection.update(self.end.point.to_alacritty(), self.end.side.to_alacritty());
        selection
    }
}

impl Modes {
    pub(super) fn from_alacritty(mode: TermMode) -> Modes {
        let mut result = Modes::empty();
        if mode.contains(TermMode::SHOW_CURSOR) {
            result |= Modes::SHOW_CURSOR;
        }
        if mode.contains(TermMode::APP_CURSOR) {
            result |= Modes::APP_CURSOR;
        }
        if mode.contains(TermMode::APP_KEYPAD) {
            result |= Modes::APP_KEYPAD;
        }
        if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            result |= Modes::MOUSE_REPORT_CLICK;
        }
        if mode.contains(TermMode::MOUSE_MOTION) {
            result |= Modes::MOUSE_MOTION;
        }
        if mode.contains(TermMode::MOUSE_DRAG) {
            result |= Modes::MOUSE_DRAG;
        }
        if mode.contains(TermMode::SGR_MOUSE) {
            result |= Modes::SGR_MOUSE;
        }
        if mode.contains(TermMode::UTF8_MOUSE) {
            result |= Modes::UTF8_MOUSE;
        }
        if mode.contains(TermMode::LINE_WRAP) {
            result |= Modes::LINE_WRAP;
        }
        if mode.contains(TermMode::INSERT) {
            result |= Modes::INSERT;
        }
        if mode.contains(TermMode::ALT_SCREEN) {
            result |= Modes::ALT_SCREEN;
        }
        if mode.contains(TermMode::ALTERNATE_SCROLL) {
            result |= Modes::ALTERNATE_SCROLL;
        }
        if mode.contains(TermMode::BRACKETED_PASTE) {
            result |= Modes::BRACKETED_PASTE;
        }
        if mode.contains(TermMode::FOCUS_IN_OUT) {
            result |= Modes::FOCUS_IN_OUT;
        }
        result
    }
}

impl Dimensions for TerminalBounds {
    fn total_lines(&self) -> usize {
        self.num_lines()
    }

    fn screen_lines(&self) -> usize {
        self.num_lines()
    }

    fn columns(&self) -> usize {
        self.num_columns()
    }
}
