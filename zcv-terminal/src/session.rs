//! 终端状态机、渲染内容快照与 PTY 会话构建。
//!
//! 事件流分层：alacritty IO 线程 → 事件通道 → 主线程批处理队列 → 每帧渲染快照。

use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    mem,
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::Arc,
};

use alacritty_terminal::{
    term::cell::Flags,
    vte::ansi::{Color, CursorShape, Rgb},
};
use anyhow::{Context as _, Result};
use async_channel::{Receiver, unbounded};
use gpui::{
    App, BackgroundExecutor, Bounds, ClipboardItem, Context, EventEmitter, MouseButton, Pixels,
    Size, Task, TouchPhase, Window,
};
use zcv_settings::{SettingsStore, TerminalCursorShape, UserSettings};

use crate::{
    alacritty::{self, AlacrittyTermConfig, AlacrittyTermLock, PtySender},
    mappings::mouse::{grid_point_and_side, mouse_button_report, mouse_moved_report},
    palette,
    pty_info::PtyProcessInfo,
};
use zcv_ui::{AUTOSCROLL_INTERVAL, DragAutoscroll};

/// 调试用的默认终端尺寸（创建后由视图第一帧真实尺寸覆盖）。
const DEBUG_TERMINAL_WIDTH: f32 = 500.;
const DEBUG_TERMINAL_HEIGHT: f32 = 30.;
const DEBUG_CELL_WIDTH: f32 = 5.;
const DEBUG_LINE_HEIGHT: f32 = 5.;
/// 创建时未确定窗口 id 时的占位值（unix 上无实际用途）。
const DUMMY_WINDOW_ID: u64 = 0;

fn scroll_lines_for_pixels(
    remainder: &mut Pixels,
    phase: TouchPhase,
    delta: Pixels,
    line_height: Pixels,
) -> i32 {
    match phase {
        TouchPhase::Started => {
            *remainder = Pixels::ZERO;
            0
        }
        TouchPhase::Moved => {
            *remainder += delta;
            let lines = (f32::from(*remainder) / f32::from(line_height)) as i32;
            if lines != 0 {
                *remainder = Pixels::from(f32::from(*remainder) % f32::from(line_height));
            }
            lines
        }
        TouchPhase::Ended | TouchPhase::Cancelled => 0,
    }
}

// ─── 尺寸与坐标 ───────────────────────────────────────────────────

/// 像素边界：由视图每帧计算，携带单元格宽高。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TerminalBounds {
    size: Size<Pixels>,
    cell_width: Pixels,
    cell_height: Pixels,
}

impl TerminalBounds {
    pub(crate) fn new(cell_width: Pixels, cell_height: Pixels, size: Size<Pixels>) -> Self {
        TerminalBounds {
            size,
            cell_width,
            cell_height,
        }
    }

    /// 可见行数；容忍浮点精度，避免少算一行。
    pub(crate) fn num_lines(&self) -> usize {
        let raw = f32::from(self.size.height) / f32::from(self.cell_height);
        raw.next_up().floor().max(1.) as usize
    }

    /// 可见列数；同样容忍浮点精度。
    pub(crate) fn num_columns(&self) -> usize {
        let raw = f32::from(self.size.width) / f32::from(self.cell_width);
        raw.next_up().floor().max(2.) as usize
    }

    pub(crate) fn cell_width(&self) -> Pixels {
        self.cell_width
    }

    pub(crate) fn line_height(&self) -> Pixels {
        self.cell_height
    }
}

impl Default for TerminalBounds {
    fn default() -> Self {
        TerminalBounds::new(
            Pixels::from(DEBUG_CELL_WIDTH),
            Pixels::from(DEBUG_LINE_HEIGHT),
            Size {
                width: Pixels::from(DEBUG_TERMINAL_WIDTH),
                height: Pixels::from(DEBUG_TERMINAL_HEIGHT),
            },
        )
    }
}

/// 网格坐标，行号为绝对坐标：滚动回看顶行为负行号。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Point {
    pub(crate) line: i32,
    pub(crate) column: usize,
}

// ─── 渲染快照 ─────────────────────────────────────────────────────

/// 一次渲染所需的全部终端状态快照；渲染层只读快照，不触碰终端锁。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Content {
    /// 全部显示行（含滚动回看）的单元格，绝对坐标。
    pub(crate) cells: Vec<IndexedCell>,
    pub mode: Modes,
    pub(crate) total_lines: usize,
    pub(crate) display_offset: usize,
    pub(crate) columns: usize,
    pub(crate) screen_lines: usize,
    pub(crate) selection_text: Option<String>,
    pub selection: Option<SelectionRange>,
    pub cursor: Cursor,
    /// 光标格（含宽字符标志：光标块宽度按网格判定，不重复查 unicode 宽度表）。
    pub(crate) cursor_cell: Cell,
    pub(crate) terminal_bounds: TerminalBounds,
    pub(crate) scrolled_to_top: bool,
    pub(crate) scrolled_to_bottom: bool,
    /// 底部行是否有非空内容（底部锚定用）。
    pub(crate) bottom_row_occupied: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct IndexedCell {
    pub point: Point,
    pub cell: Cell,
}

/// 单元格的薄包装，公开样式查询接口；内部直接持有关联的 alacritty 单元格。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cell {
    cell: alacritty::AlacrittyCell,
}

impl Cell {
    pub(crate) fn new(cell: alacritty::AlacrittyCell) -> Self {
        Cell { cell }
    }

    pub(crate) fn character(&self) -> char {
        self.cell.c
    }

    pub(crate) fn foreground(&self) -> Color {
        self.cell.fg
    }

    pub(crate) fn background(&self) -> Color {
        self.cell.bg
    }

    pub(crate) fn is_inverse(&self) -> bool {
        self.cell.flags.contains(Flags::INVERSE)
    }

    pub(crate) fn is_wide_char_spacer(&self) -> bool {
        self.cell.flags.contains(Flags::WIDE_CHAR_SPACER)
            || self.cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
    }

    pub(crate) fn is_wide_char(&self) -> bool {
        self.cell.flags.contains(Flags::WIDE_CHAR)
    }

    pub(crate) fn is_dim(&self) -> bool {
        self.cell.flags.contains(Flags::DIM)
    }

    pub(crate) fn is_bold(&self) -> bool {
        self.cell.flags.contains(Flags::BOLD)
    }

    pub(crate) fn is_italic(&self) -> bool {
        self.cell.flags.contains(Flags::ITALIC)
    }

    pub(crate) fn has_underline(&self) -> bool {
        self.cell.flags.contains(Flags::ALL_UNDERLINES)
    }

    pub(crate) fn has_strikeout(&self) -> bool {
        self.cell.flags.contains(Flags::STRIKEOUT)
    }

    pub(crate) fn zerowidth(&self) -> Option<&[char]> {
        self.cell.zerowidth()
    }
}

/// 光标：形状与网格坐标（绝对坐标）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub shape: CursorShape,
    pub point: Point,
}

/// 终端模式子集（渲染与输入映射需要的位）；完整模式保留在封装层。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Modes(u32);

impl Modes {
    pub(crate) const SHOW_CURSOR: Modes = Modes(1 << 0);
    pub(crate) const APP_CURSOR: Modes = Modes(1 << 1);
    pub(crate) const APP_KEYPAD: Modes = Modes(1 << 2);
    pub(crate) const MOUSE_REPORT_CLICK: Modes = Modes(1 << 3);
    pub(crate) const MOUSE_MOTION: Modes = Modes(1 << 4);
    pub(crate) const MOUSE_DRAG: Modes = Modes(1 << 5);
    pub(crate) const SGR_MOUSE: Modes = Modes(1 << 6);
    pub(crate) const UTF8_MOUSE: Modes = Modes(1 << 7);
    pub(crate) const LINE_WRAP: Modes = Modes(1 << 8);
    pub(crate) const INSERT: Modes = Modes(1 << 9);
    pub(crate) const ALT_SCREEN: Modes = Modes(1 << 10);
    pub(crate) const ALTERNATE_SCROLL: Modes = Modes(1 << 11);
    pub(crate) const BRACKETED_PASTE: Modes = Modes(1 << 12);
    pub(crate) const FOCUS_IN_OUT: Modes = Modes(1 << 13);
    pub(crate) const MOUSE_MODE: Modes =
        Modes(Self::MOUSE_REPORT_CLICK.0 | Self::MOUSE_MOTION.0 | Self::MOUSE_DRAG.0);
    pub(crate) const NONE: Modes = Modes(0);

    pub(crate) fn empty() -> Modes {
        Modes::NONE
    }

    pub(crate) fn contains(&self, other: Modes) -> bool {
        self.0 & other.0 == other.0
    }

    /// 与任一标志有交集（MOUSE_MODE 等合集判断用）。
    pub(crate) fn intersects(&self, other: Modes) -> bool {
        self.0 & other.0 != 0
    }
}

impl std::ops::BitOr for Modes {
    type Output = Modes;

    fn bitor(self, rhs: Modes) -> Modes {
        Modes(self.0 | rhs.0)
    }
}

impl std::ops::BitOrAssign for Modes {
    fn bitor_assign(&mut self, rhs: Modes) {
        self.0 |= rhs.0;
    }
}

// ─── 选择 ─────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionType {
    Simple,
    Semantic,
    Lines,
}

/// 选择锚点所在格子的侧边（决定半格命中与扩展方向）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SelectionPoint {
    pub point: Point,
    pub(crate) side: SelectionSide,
}

/// 终端元素提供的像素布局，用于把窗口级鼠标事件转换为终端网格坐标。
///
/// 坐标转换属于交互边界：元素拥有当前帧的布局，终端拥有转换后的手势状态。
#[derive(Clone, Copy)]
pub(crate) struct SelectionGeometry {
    pub origin: gpui::Point<Pixels>,
    pub(crate) cell_width: Pixels,
    pub line_height: Pixels,
    pub(crate) screen_lines: usize,
}

impl SelectionGeometry {
    fn point_for(&self, position: gpui::Point<Pixels>, content: &Content) -> SelectionPoint {
        let (point, side) = grid_point_and_side(
            position,
            self.origin,
            self.cell_width,
            self.line_height,
            content.display_offset,
            content.screen_lines,
            content.columns,
        );
        SelectionPoint { point, side }
    }

    fn selection_bounds(&self) -> Bounds<Pixels> {
        let height = self.line_height * self.screen_lines as f32;
        Bounds::new(self.origin, gpui::size(Pixels::from(1.), height))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) ty: SelectionType,
    pub start: SelectionPoint,
    pub end: SelectionPoint,
}

/// 网格坐标下的选择范围（绝对坐标，start 在 end 之上）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SelectionRange {
    pub start: Point,
    pub end: Point,
    pub(crate) is_block: bool,
}

impl SelectionRange {
    pub(crate) fn contains(&self, point: Point) -> bool {
        point >= self.start && point <= self.end
    }
}

// ─── 滚动 ─────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scroll {
    Delta(i32),
    Bottom,
}

// ─── 事件 ─────────────────────────────────────────────────────────

/// PTY/终端层事件：由封装层监听器产出，经事件通道交给主线程。
pub(crate) enum PtyEvent {
    Title(Option<String>),
    ClipboardStore(String),
    ClipboardLoad(Arc<dyn Fn(&str) -> String + Sync + Send>),
    ColorRequest(usize, Arc<dyn Fn(Rgb) -> String + Sync + Send>),
    PtyWrite(Vec<u8>),
    TextAreaSizeRequest(Arc<dyn Fn(alacritty_terminal::event::WindowSize) -> String + Sync + Send>),
    Wakeup,
    Bell,
    Exit,
    ChildExit(ExitStatus),
}

/// 主线程待处理事件队列。
pub(crate) enum InternalEvent {
    Bell,
    Wakeup,
    Title(Option<String>),
    ClipboardStore(String),
    ClipboardLoad(Arc<dyn Fn(&str) -> String + Sync + Send>),
    ColorRequest(usize, Arc<dyn Fn(Rgb) -> String + Sync + Send>),
    PtyWrite(Vec<u8>),
    TextAreaSizeRequest(Arc<dyn Fn(alacritty_terminal::event::WindowSize) -> String + Sync + Send>),
    Resize(TerminalBounds),
    Clear,
    Scroll(Scroll),
    SetSelection(Option<Selection>),
    UpdateSelection(SelectionPoint),
    ChildExit(ExitStatus),
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MouseGesture {
    Selecting,
    Reporting(MouseButton),
}

struct SelectionDrag {
    geometry: SelectionGeometry,
    autoscroll: DragAutoscroll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerminalLifecycle {
    Running,
    Closing,
    Exited,
}

impl TerminalLifecycle {
    fn begin_close(&mut self) -> bool {
        if *self == Self::Exited {
            return false;
        }
        *self = Self::Closing;
        true
    }

    fn mark_exited(&mut self) -> bool {
        let changed = *self != Self::Exited;
        *self = Self::Exited;
        changed
    }
}

/// 终端向视图层上抛的事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Event {
    TitleChanged(Option<String>),
    Bell,
    Wakeup,
    SelectionsChanged,
    ProcessExited(Option<i32>),
    Error(String),
}

impl EventEmitter<Event> for Terminal {}

// ─── 终端设置 ─────────────────────────────────────────────────────

/// 终端行为设置快照，从 zcv-settings 的用户配置读取。
#[derive(Clone, Debug)]
pub(crate) struct TerminalSettings {
    /// 终端字号：设置值或会话缩放值。
    pub(crate) font_size: f32,
    pub line_height: f32,
    pub(crate) max_scroll_history_lines: usize,
    pub cursor_shape: CursorShape,
    pub(crate) alternate_scroll: bool,
    pub(crate) option_as_meta: bool,
    pub shell: Option<String>,
}

impl TerminalSettings {
    pub(crate) fn from_user_settings(
        settings: &UserSettings,
        font_size_override: Option<f32>,
    ) -> Self {
        TerminalSettings {
            font_size: font_size_override.unwrap_or(settings.terminal_font_size),
            line_height: settings.terminal_line_height,
            max_scroll_history_lines: settings.terminal_max_scroll_history_lines,
            cursor_shape: match settings.terminal_cursor_shape {
                TerminalCursorShape::Block => CursorShape::Block,
                TerminalCursorShape::Underline => CursorShape::Underline,
                TerminalCursorShape::Bar => CursorShape::Beam,
                TerminalCursorShape::Hollow => CursorShape::HollowBlock,
            },
            alternate_scroll: settings.terminal_alternate_scroll,
            option_as_meta: settings.terminal_option_as_meta,
            shell: settings.terminal_shell.clone(),
        }
    }

    pub(crate) fn load(cx: &App, font_size_override: Option<f32>) -> Self {
        let settings = SettingsStore::get(cx);
        Self::from_user_settings(&settings, font_size_override)
    }
}

// ─── 终端构造参数 ────────────────────────────────────────────────

/// 终端构造参数：只承载工作目录，其余设置读取用户配置。
pub(crate) struct TerminalBuilder {
    cwd: Option<PathBuf>,
}

impl Default for TerminalBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalBuilder {
    pub(crate) fn new() -> Self {
        TerminalBuilder { cwd: None }
    }

    pub(crate) fn set_cwd(mut self, cwd: Option<PathBuf>) -> Self {
        self.cwd = cwd;
        self
    }

    pub(crate) fn build(&self, cx: &App) -> Result<PreparedTerminal> {
        if let Some(cwd) = &self.cwd {
            // Alacritty 的 Unix 后端会忽略子进程切换工作目录时的错误。
            let metadata = std::fs::metadata(cwd)
                .with_context(|| format!("无法访问终端工作目录：{}", cwd.display()))?;
            anyhow::ensure!(metadata.is_dir(), "终端工作目录不是目录：{}", cwd.display());
        }

        let settings = TerminalSettings::load(cx, None);
        let bounds = TerminalBounds::default();
        let shell_name = configured_shell_name(settings.shell.as_deref());

        // 注入终端环境变量，保证 shell 以终端语义启动。
        let env = HashMap::from([
            ("TERM".into(), "xterm-256color".into()),
            ("COLORTERM".into(), "truecolor".into()),
        ]);

        // 解析 shell 程序：用户显式配置时原样启动。
        // 无配置时不传 shell，alacritty 在 macOS 上会经 `/usr/bin/login` 启动登录 shell（打印 "Last login"、argv[0] 前缀 `-` 触发登录模式，读取 /etc/zprofile 的path_helper 重建 PATH），nvm/Homebrew 安装的命令才可用；
        let shell = settings
            .shell
            .as_deref()
            .map(|program| (program.to_string(), Vec::new()));

        let config =
            alacritty::pty_term_config(settings.max_scroll_history_lines, settings.cursor_shape);
        let (events_tx, events_rx) = unbounded();
        let term = alacritty::new_term(&config, &bounds, &events_tx, settings.alternate_scroll);
        let pty = alacritty::open_pty(
            &alacritty::pty_options(shell, self.cwd.clone(), env),
            &bounds,
            DUMMY_WINDOW_ID,
        )
        .context("无法创建 PTY")?;
        let process_id_getter = alacritty::process_id_getter(&pty);
        let process_info = Arc::new(PtyProcessInfo::new(process_id_getter));
        let pty_tx = alacritty::spawn_event_loop(term.clone(), &events_tx, pty, true)
            .context("无法启动 PTY 事件循环")?;
        let background_executor = cx.background_executor().clone();
        let initial_content = alacritty::make_content(&term.lock(), None);

        Ok(PreparedTerminal(Terminal {
            term,
            term_config: config,
            pty_resources: PtyResources::Active(pty_tx),
            events: Default::default(),
            events_rx: Some(events_rx),
            event_loop_task: None,
            last_content: initial_content,
            title: None,
            shell_name,
            scroll_px: Pixels::ZERO,
            process_info,
            background_executor,
            lifecycle: TerminalLifecycle::Running,
            exit_status: None,
            cwd: self.cwd.clone(),
            font_size_override: None,
            mouse_gesture: None,
            selection_drag: None,
            selection_autoscroll_task: None,
        }))
    }
}

// ─── 终端 ─────────────────────────────────────────────────────────

/// PTY 已创建、等待绑定到 GPUI Entity 的终端。
pub(crate) struct PreparedTerminal(Terminal);

impl PreparedTerminal {
    pub(crate) fn activate(self, cx: &mut Context<Terminal>) -> Terminal {
        let mut terminal = self.0;
        terminal.start(cx);
        terminal
    }
}

/// 终端持有的 PTY 运行资源：活动时是事件循环发送句柄，关闭后释放。
///
/// 关闭终端把该状态替换为 [`PtyResources::Released`]，之后的写入与尺寸通知自然成为空操作，
/// 不再需要额外的“是否已关闭”标志。
enum PtyResources {
    Active(PtySender),
    Released,
}

impl PtyResources {
    /// 把输入字节写入 PTY；资源已释放时忽略。
    fn notify(&self, input: impl Into<Cow<'static, [u8]>>) {
        if let Self::Active(pty_tx) = self {
            pty_tx.notify(input);
        }
    }

    /// 通知 PTY 调整窗口尺寸；资源已释放时忽略。
    fn resize(&self, bounds: &TerminalBounds) -> anyhow::Result<()> {
        match self {
            Self::Active(pty_tx) => pty_tx.resize(bounds),
            Self::Released => Ok(()),
        }
    }

    /// 关闭事件循环并标记资源已释放；重复调用是空操作。
    fn release(&mut self) -> anyhow::Result<()> {
        match mem::replace(self, Self::Released) {
            Self::Active(pty_tx) => pty_tx.shutdown(),
            Self::Released => Ok(()),
        }
    }
}

/// 终端状态机：持有 alacritty 模拟器、PTY 运行资源与主线程事件队列。
pub(crate) struct Terminal {
    pub(crate) term: Arc<AlacrittyTermLock>,
    term_config: AlacrittyTermConfig,
    pty_resources: PtyResources,
    events: VecDeque<InternalEvent>,
    events_rx: Option<Receiver<PtyEvent>>,
    event_loop_task: Option<Task<()>>,
    last_content: Content,
    pub(crate) title: Option<String>,
    shell_name: String,
    scroll_px: Pixels,
    process_info: Arc<PtyProcessInfo>,
    background_executor: BackgroundExecutor,
    lifecycle: TerminalLifecycle,
    exit_status: Option<Option<i32>>,
    /// 当前工作目录（持久化恢复终端会话用）。
    pub(crate) cwd: Option<PathBuf>,
    /// 当前终端会话的临时字号覆盖；None 时跟随 SettingsStore。
    font_size_override: Option<f32>,
    /// 终端交互手势的唯一状态所有者。
    mouse_gesture: Option<MouseGesture>,
    selection_drag: Option<SelectionDrag>,
    /// 当前选区手势的自动滚动计时任务；结束手势或销毁终端时取消。
    selection_autoscroll_task: Option<Task<()>>,
}

impl Terminal {
    fn start(&mut self, cx: &mut Context<Self>) {
        self.settings_changed(cx);
        cx.observe_global::<SettingsStore>(|terminal, cx| terminal.settings_changed(cx))
            .detach();
        self.spawn_event_loop(cx);
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings(cx);
        alacritty::update_cursor_shape(&self.term, &mut self.term_config, settings.cursor_shape);
        cx.notify();
    }

    pub(crate) fn settings(&self, cx: &App) -> TerminalSettings {
        TerminalSettings::load(cx, self.font_size_override)
    }

    pub(crate) fn set_font_size_override(
        &mut self,
        font_size: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        self.font_size_override = font_size;
        cx.notify();
    }

    /// 启动主线程事件泵：收集一批事件（≤100）合并上抛，避免逐条唤醒渲染。
    fn spawn_event_loop(&mut self, cx: &mut Context<Self>) {
        let rx = self.events_rx.take().expect("事件通道只消费一次");
        let task = cx.spawn(async move |this, cx| {
            let mut batch = Vec::new();
            loop {
                batch.clear();
                match rx.recv().await {
                    Ok(event) => batch.push(event),
                    // 通道关闭：终端已销毁。
                    Err(_) => return,
                }
                // 非阻塞收敛同批事件。
                while batch.len() < 100 {
                    match rx.try_recv() {
                        Ok(event) => batch.push(event),
                        Err(_) => break,
                    }
                }
                if this
                    .update(cx, |terminal, cx| {
                        terminal.push_pty_events(mem::take(&mut batch), cx)
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        self.event_loop_task = Some(task);
    }

    fn push_pty_events(&mut self, events: Vec<PtyEvent>, cx: &mut Context<Self>) {
        for event in events {
            match event {
                PtyEvent::Title(title) => self.events.push_back(InternalEvent::Title(title)),
                PtyEvent::ClipboardStore(text) => {
                    self.events.push_back(InternalEvent::ClipboardStore(text))
                }
                PtyEvent::ClipboardLoad(formatter) => self
                    .events
                    .push_back(InternalEvent::ClipboardLoad(formatter)),
                PtyEvent::ColorRequest(index, formatter) => self
                    .events
                    .push_back(InternalEvent::ColorRequest(index, formatter)),
                PtyEvent::PtyWrite(bytes) => self.events.push_back(InternalEvent::PtyWrite(bytes)),
                PtyEvent::TextAreaSizeRequest(formatter) => self
                    .events
                    .push_back(InternalEvent::TextAreaSizeRequest(formatter)),
                PtyEvent::Wakeup => self.events.push_back(InternalEvent::Wakeup),
                PtyEvent::Bell => self.events.push_back(InternalEvent::Bell),
                PtyEvent::Exit => self.events.push_back(InternalEvent::Exit),
                PtyEvent::ChildExit(status) => {
                    self.events.push_back(InternalEvent::ChildExit(status))
                }
            }
        }
        cx.notify();
    }

    /// 视图每帧调用：通知尺寸变化（行列或格宽变化才入队，合并连续 resize）。
    pub(crate) fn set_size(&mut self, bounds: TerminalBounds, cx: &mut Context<Self>) {
        let old_bounds = self.last_content.terminal_bounds;
        self.last_content.terminal_bounds = bounds;

        let requires_resize = old_bounds.num_lines() != bounds.num_lines()
            || old_bounds.num_columns() != bounds.num_columns()
            || old_bounds.cell_width() != bounds.cell_width()
            || old_bounds.line_height() != bounds.line_height();

        if !requires_resize {
            return;
        }

        if let Some(event) = self
            .events
            .iter_mut()
            .find(|event| matches!(event, InternalEvent::Resize(_)))
        {
            *event = InternalEvent::Resize(bounds);
        } else {
            self.events.push_back(InternalEvent::Resize(bounds));
        }
        cx.notify();
    }

    /// 视图每帧调用：排空事件队列并刷新渲染快照。
    pub(crate) fn sync(&mut self, cx: &mut Context<Self>) {
        self.process_terminal_events(cx);
        self.last_content = alacritty::make_content(&self.term.lock(), Some(&self.last_content));
    }

    fn process_terminal_events(&mut self, cx: &mut Context<Self>) {
        for event in self.events.drain(..) {
            match event {
                InternalEvent::Resize(bounds) => {
                    // 先通知 PTY（触发 SIGWINCH），再调整网格。
                    if let Err(error) = self.pty_resources.resize(&bounds) {
                        cx.emit(Event::Error(zcv_i18n::fmt::terminal::resize_failed(
                            cx,
                            format_args!("{error:#}"),
                        )));
                    }
                    alacritty::resize(&mut self.term.lock(), &bounds);
                }
                InternalEvent::Clear => {
                    alacritty::clear_screen(&mut self.term.lock());
                    self.scroll_px = Pixels::ZERO;
                    self.selection_drag = None;
                    self.selection_autoscroll_task = None;
                    if matches!(self.mouse_gesture, Some(MouseGesture::Selecting)) {
                        self.mouse_gesture = None;
                    }
                    cx.emit(Event::SelectionsChanged);
                }
                InternalEvent::PtyWrite(bytes) => self.pty_resources.notify(bytes),
                InternalEvent::Scroll(scroll) => {
                    self.term.lock().scroll_display(scroll.to_alacritty());
                }
                InternalEvent::SetSelection(selection) => {
                    self.term.lock().selection = selection.map(|s| s.to_alacritty());
                    cx.emit(Event::SelectionsChanged);
                }
                InternalEvent::UpdateSelection(point) => {
                    if alacritty::update_selection(&mut self.term.lock(), point.point, point.side) {
                        cx.emit(Event::SelectionsChanged);
                    }
                }
                InternalEvent::Title(title) => {
                    self.title = title.clone();
                    cx.emit(Event::TitleChanged(title));
                }
                InternalEvent::ClipboardStore(text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                InternalEvent::ClipboardLoad(formatter) => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        self.pty_resources.notify(formatter(&text).into_bytes());
                    }
                }
                InternalEvent::ColorRequest(index, formatter) => {
                    let color = self.term.lock().colors()[index]
                        .unwrap_or_else(|| to_vte_rgb(palette::get_color_at_index(index, cx)));
                    self.pty_resources.notify(formatter(color).into_bytes());
                }
                InternalEvent::TextAreaSizeRequest(formatter) => {
                    let size =
                        alacritty::window_size_from_bounds(&self.last_content.terminal_bounds);
                    self.pty_resources.notify(formatter(size).into_bytes());
                }
                InternalEvent::Bell => {
                    cx.emit(Event::Bell);
                }
                InternalEvent::Wakeup => {
                    cx.emit(Event::Wakeup);
                    self.process_info.clone().refresh(cx);
                }
                InternalEvent::ChildExit(status) => {
                    self.process_info.mark_exited();
                    if self.lifecycle.mark_exited() {
                        self.exit_status = Some(status.code());
                        cx.emit(Event::ProcessExited(status.code()));
                    }
                }
                InternalEvent::Exit => {
                    self.process_info.mark_exited();
                    if self.lifecycle.mark_exited() {
                        self.exit_status = Some(None);
                        cx.emit(Event::ProcessExited(None));
                    }
                }
            }
        }
    }

    // ── 输入 ──

    /// 把输入字节写入 PTY（不附带 UI 状态变更）。
    pub(crate) fn write_to_pty(&self, bytes: Vec<u8>) {
        self.pty_resources.notify(bytes);
    }

    /// 用户输入：先滚到底部并清除选择，再写入 PTY。
    pub(crate) fn write_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.events.push_back(InternalEvent::Scroll(Scroll::Bottom));
        self.events.push_back(InternalEvent::SetSelection(None));
        self.pty_resources.notify(bytes);
        cx.notify();
    }

    /// 按前台程序声明的粘贴模式发送文本。
    pub(crate) fn paste(&mut self, text: &str, cx: &mut Context<Self>) {
        self.write_input(paste_bytes(text, self.last_content.mode), cx);
    }

    // ── 滚动 ──

    pub(crate) fn scroll_lines(&mut self, lines: i32, cx: &mut Context<Self>) {
        self.events
            .push_back(InternalEvent::Scroll(Scroll::Delta(lines)));
        cx.notify();
    }

    /// 滚轮与选区自动滚动共用跨事件的像素余量，输出终端可消费的整行数。
    pub(crate) fn scroll_lines_for_pixels(
        &mut self,
        phase: TouchPhase,
        delta: Pixels,
        line_height: Pixels,
    ) -> i32 {
        scroll_lines_for_pixels(&mut self.scroll_px, phase, delta, line_height)
    }

    pub(crate) fn scroll_px(
        &mut self,
        phase: TouchPhase,
        delta: Pixels,
        line_height: Pixels,
        cx: &mut Context<Self>,
    ) {
        let lines = self.scroll_lines_for_pixels(phase, delta, line_height);
        if lines != 0 {
            self.scroll_lines(lines, cx);
        }
    }

    // ── 选择 ──

    pub(crate) fn select_range(
        &mut self,
        ty: SelectionType,
        start: SelectionPoint,
        end: Option<SelectionPoint>,
        cx: &mut Context<Self>,
    ) {
        let selection = Selection {
            ty,
            start,
            end: end.unwrap_or(start),
        };
        self.events
            .push_back(InternalEvent::SetSelection(Some(selection)));
        cx.notify();
    }

    pub(crate) fn update_selection(&mut self, point: SelectionPoint, cx: &mut Context<Self>) {
        self.events.push_back(InternalEvent::UpdateSelection(point));
        cx.notify();
    }

    /// 处理终端区域内的鼠标按下，并返回是否需要捕获指针。
    pub(crate) fn mouse_down(
        &mut self,
        event: &gpui::MouseDownEvent,
        geometry: SelectionGeometry,
        cx: &mut Context<Self>,
    ) -> bool {
        let point = geometry.point_for(event.position, &self.last_content);
        if self.last_content.mode.intersects(Modes::MOUSE_MODE) && !event.modifiers.shift {
            if let Some(bytes) = mouse_button_report(
                event.button,
                &event.modifiers,
                point.point,
                self.last_content.display_offset,
                self.last_content.screen_lines,
                &self.last_content.mode,
                true,
            ) {
                self.write_to_pty(bytes);
                self.selection_autoscroll_task = None;
                self.mouse_gesture = Some(MouseGesture::Reporting(event.button));
                return true;
            }
            return false;
        }

        if event.button != MouseButton::Left {
            return false;
        }

        let ty = match event.click_count {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.selection_autoscroll_task = None;
        self.mouse_gesture = Some(MouseGesture::Selecting);
        self.selection_drag = Some(SelectionDrag {
            geometry,
            autoscroll: DragAutoscroll::default(),
        });
        self.select_range(ty, point, None, cx);
        true
    }

    /// 处理拖拽与报告模式的移动；选区滚动和选区更新保持在同一个模型操作内。
    pub(crate) fn mouse_move(
        &mut self,
        event: &gpui::MouseMoveEvent,
        geometry: SelectionGeometry,
        cx: &mut Context<Self>,
    ) {
        match self.mouse_gesture {
            Some(MouseGesture::Reporting(button)) => {
                if event.pressed_button == Some(button)
                    && let Some(bytes) = mouse_moved_report(
                        event.pressed_button,
                        &event.modifiers,
                        geometry.point_for(event.position, &self.last_content).point,
                        self.last_content.display_offset,
                        self.last_content.screen_lines,
                        &self.last_content.mode,
                    )
                {
                    self.write_to_pty(bytes);
                }
            }
            Some(MouseGesture::Selecting) if event.pressed_button == Some(MouseButton::Left) => {
                let mut autoscroll = DragAutoscroll::default();
                autoscroll.update(
                    event.position,
                    geometry.selection_bounds(),
                    geometry.line_height,
                );
                let active = autoscroll.delta().y != Pixels::ZERO;
                self.selection_drag = Some(SelectionDrag {
                    geometry,
                    autoscroll,
                });
                self.update_selection(geometry.point_for(event.position, &self.last_content), cx);
                if active {
                    self.schedule_selection_autoscroll(cx);
                }
            }
            _ => {}
        }
    }

    /// 结束当前鼠标手势。选区本身不清除，供复制动作继续读取。
    pub(crate) fn mouse_up(
        &mut self,
        event: &gpui::MouseUpEvent,
        geometry: SelectionGeometry,
        cx: &mut Context<Self>,
    ) {
        let gesture = self.mouse_gesture.take();
        self.selection_drag = None;
        self.selection_autoscroll_task = None;

        let Some(MouseGesture::Reporting(button)) = gesture else {
            return;
        };
        if button == event.button
            && let Some(bytes) = mouse_button_report(
                event.button,
                &event.modifiers,
                geometry.point_for(event.position, &self.last_content).point,
                self.last_content.display_offset,
                self.last_content.screen_lines,
                &self.last_content.mode,
                false,
            )
        {
            self.write_to_pty(bytes);
            cx.notify();
        }
    }

    pub(crate) fn selection_started(&self) -> bool {
        matches!(self.mouse_gesture, Some(MouseGesture::Selecting))
    }

    fn schedule_selection_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.selection_autoscroll_task.is_some() {
            return;
        }
        self.selection_autoscroll_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSCROLL_INTERVAL).await;
            let _ = this.update(cx, |terminal, cx| {
                terminal.selection_autoscroll_task = None;
                terminal.selection_autoscroll_tick(cx);
            });
        }));
    }

    fn selection_autoscroll_tick(&mut self, cx: &mut Context<Self>) {
        let (geometry, position, delta) = match self.selection_drag.as_ref() {
            Some(drag) => (
                drag.geometry,
                drag.autoscroll.position(),
                drag.autoscroll.delta().y,
            ),
            None => return,
        };
        if delta == Pixels::ZERO {
            return;
        }
        self.scroll_px(TouchPhase::Moved, delta, geometry.line_height, cx);
        self.update_selection(geometry.point_for(position, &self.last_content), cx);
        self.schedule_selection_autoscroll(cx);
    }

    /// 当前选择文本（来自最新渲染快照）。
    pub(crate) fn selection_text(&self) -> Option<String> {
        self.last_content.selection_text.clone()
    }

    // ── 动作 ──

    /// 把选择复制到系统剪贴板。
    pub(crate) fn copy(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// 清除其他内容，保留当前完整逻辑行；不向前台程序发送输入。
    pub(crate) fn clear(&mut self, cx: &mut Context<Self>) {
        self.events.push_back(InternalEvent::Clear);
        cx.notify();
    }

    pub(crate) fn tab_title(&self, cx: &App) -> String {
        if let Some(title) = self
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            return title.to_owned();
        }
        let directory_name =
            self.cwd.as_deref().and_then(path_name).unwrap_or_else(|| {
                zcv_i18n::t(cx, zcv_i18n::key::terminal::PANEL_LABEL).to_owned()
            });
        format!("{directory_name} — {}", self.shell_name)
    }

    /// 进程是否已退出。
    pub(crate) fn is_exited(&self) -> bool {
        self.lifecycle == TerminalLifecycle::Exited
    }

    /// 进程退出状态；未退出时返回 `None`，已退出但无退出码时返回 `Some(None)`。
    pub(crate) fn exit_status(&self) -> Option<Option<i32>> {
        self.exit_status
    }

    /// 当前工作目录。
    pub(crate) fn working_directory(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    pub(crate) fn last_content(&self) -> &Content {
        &self.last_content
    }

    /// 更新聚焦状态，向终端报告 focus in/out（focus reporting 模式）。
    pub(crate) fn focus_terminal(&mut self, focused: bool, cx: &mut Context<Self>) {
        let term = &mut *self.term.lock();
        if term.is_focused == focused {
            return;
        }
        term.is_focused = focused;
        if self.last_content.mode.contains(Modes::FOCUS_IN_OUT) {
            self.pty_resources.notify(if focused {
                b"\x1b[I".as_slice()
            } else {
                b"\x1b[O".as_slice()
            });
        }
        cx.notify();
    }

    /// 请求终止 shell 进程树并关闭 PTY；调用方负责把失败呈现给用户。
    pub(crate) fn close(&mut self) -> Result<()> {
        if !self.lifecycle.begin_close() {
            return Ok(());
        }

        let terminate_result = self
            .process_info
            .terminate_process_tree(&self.background_executor)
            .context("终止终端进程树失败");
        let shutdown_result = self.pty_resources.release().context("关闭终端事件循环失败");

        terminate_result.and(shutdown_result)
    }

    fn close_during_drop(&mut self) {
        if let Err(error) = self.close() {
            log::warn!(
                "关闭终端资源失败；错误类别={:?}",
                error.chain().find_map(|cause| cause
                    .downcast_ref::<std::io::Error>()
                    .map(|error| error.kind()))
            );
        }
    }
}

fn configured_shell_name(configured_shell: Option<&str>) -> String {
    configured_shell
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("SHELL").map(PathBuf::from))
        .as_deref()
        .and_then(path_name)
        .map(|name| name.trim_start_matches('-').to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "shell".to_owned())
}

fn path_name(path: &Path) -> Option<String> {
    path.file_name()
        .or_else(|| (!path.as_os_str().is_empty()).then_some(path.as_os_str()))
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

/// 把 RGBA 转换回 alacritty 的 RGB（OSC 颜色查询应答用）。
fn to_vte_rgb(rgba: gpui::Rgba) -> Rgb {
    Rgb {
        r: (rgba.r * 255.) as u8,
        g: (rgba.g * 255.) as u8,
        b: (rgba.b * 255.) as u8,
    }
}

fn paste_bytes(text: &str, mode: Modes) -> Vec<u8> {
    if mode.contains(Modes::BRACKETED_PASTE) {
        // 清除 ESC，确保正文无法提前结束括号粘贴。
        let text = text.replace('\x1b', "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        // 普通粘贴把每处换行作为一次 Enter 发送，CRLF 也只发送一个 CR。
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.close_during_drop();
    }
}

#[cfg(test)]
#[path = "tests/mod.rs"]
pub(crate) mod tests;
