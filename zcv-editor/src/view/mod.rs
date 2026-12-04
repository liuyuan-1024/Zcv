//! Editor View 的跨帧状态与交互。

use std::{
    collections::BTreeSet,
    num::NonZeroUsize,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Font,
    IntoElement, KeyContext, Pixels, Point, Render, Styled, Subscription, Task, TextRun,
    TouchPhase, Window, div, point, prelude::*, px,
};
use zcv_actions::{
    Backspace, Copy, Cut, Delete, DeleteToBeginningOfLine, DeleteToEndOfLine, DeleteToNextWordEnd,
    DeleteToPreviousWordStart, Indent, MoveDown, MoveLeft, MoveLineDown, MoveLineUp, MovePageDown,
    MovePageUp, MoveRight, MoveToBeginning, MoveToBeginningOfLine, MoveToEnd, MoveToEndOfLine,
    MoveToNextWord, MoveToPreviousWord, MoveUp, Newline, OpenExcerpts, Outdent, Paste, Redo,
    SelectAll, SelectDown, SelectLargerSyntaxNode, SelectLeft, SelectPageDown, SelectPageUp,
    SelectRight, SelectSmallerSyntaxNode, SelectToBeginning, SelectToBeginningOfLine, SelectToEnd,
    SelectToEndOfLine, SelectToNextWord, SelectToPreviousWord, SelectUp, Undo, UnfoldAll,
};
use zcv_language::{AutoClosePair, BracketPair, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{
    DiffExcerptRanges, DiffFile, ExcerptDiffKind, ExcerptLocation, MultiBuffer, MultiBufferAnchor,
    MultiBufferEvent, MultiBufferOffset, MultiBufferSnapshot,
};
use zcv_settings::{CursorShape, SettingsStore, SoftWrapMode};
use zcv_text::{
    Affinity, Buffer, BufferConfig, BufferId, BufferVersion, Edit, Line, LineRange, LogicalColumn,
    MovementDirection, MovementUnit, Position, TextError, TextResult, TransactionId,
    TransactionMergePolicy, TransactionMetadata, TransactionSource,
};
use zcv_theme::{color, typography};
use zcv_ui::{AUTOSCROLL_INTERVAL, BlinkManager, DragAutoscroll};
use zcv_workspace::typography_for_window;

use crate::{
    FileDisplay, FileDisplayContent, FileDisplayEntry,
    scrollbar::{ScrollbarMarker, ScrollbarMarkerState},
};

use super::{
    cursor_animation::{CursorAnimation, CursorViewport},
    display_map::{
        ChunkRendererId, DisplayMap, DisplayPoint, DisplayRow, DisplayRowEvent, DisplaySnapshot,
        EditorHunk, FoldBias, FoldPlaceholder, HighlightStyles, HunkControlTarget,
    },
    element::{EditorElement, EditorInputLayout},
    file_display::FileDisplayLayout,
    scroll::{ScrollManager, ScrollViewport, ScrollbarThumbState},
    selection::{
        EditOutcome, EditPlan, Selection, SelectionHistory, SelectionSet, replace_selections,
    },
};

mod git_diff;
mod indent_guides;
mod jsx_tag_auto_close;
mod presentation;
mod search;
mod syntax;

pub use syntax::{OutlineSource, OutlineVersion};
pub use zcv_multi_buffer::OutlineEntry;

pub(crate) use search::EditorSearch;

/// 导航跳转（打开文件/行列定位）时目标行距视口顶部的固定行数，留出上下文。
pub(super) const NAVIGATION_TOP_OFFSET: usize = 4;

/// Editor 自身的领域事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    /// 编辑器选择位置发生变化。
    SelectionsChanged,
    /// 编辑器关联的文件路径发生变化。
    PathChanged,
    /// 文档内容被编辑；只在真实事务提交时发布。
    Edited { transaction_id: TransactionId },
    /// 文档内容、组合投影或源语法元数据推进；由组合文档事件翻译而来。
    ///
    /// 派生视图（如大纲）据此按版本重取，不监听通用重绘通知；
    /// 滚动、绘制与选择变化不发布本事件。
    DocumentChanged,
    /// 文档是否包含未保存修改发生变化。
    DirtyChanged,
    /// 复合文档请求宿主打开底层文件。
    OpenExcerptsRequested {
        locations: Vec<ExcerptLocation>,
        split: bool,
    },
    /// 删除/修改块的展开折叠状态变化（宿主按展开状态重建组合文档内容）。
    DiffHunksExpandedChanged,
    /// 文件标题的整文件折叠策略变化。
    BufferFoldChanged,
    /// 用户主动操作失败，由宿主工作区负责展示。
    Error(String),
}

/// Editor 负责把控件定位到 hunk 右上角，具体按钮与操作由宿主视图提供。
pub trait DiffHunkDelegate {
    fn render_hunk_controls(
        &self,
        _target: &HunkControlTarget,
        _row: usize,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    /// 文件级操作使用路径身份，不依赖正文是否具有文本 Buffer。
    fn render_file_header_controls(
        &self,
        _path: &Path,
        _sticky: bool,
        _row: usize,
        _editor: &Entity<Editor>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }
}

/// 一帧渲染使用的只读编辑器快照。
///
/// 聚合显示快照、占位显示快照、滚动锚点与显示选项；
/// 渲染层从同一份快照读取，不在布局过程中分别读取 `Editor` 字段。
/// 可丢弃、可重建，不是新的文档模型；由 [`Editor::snapshot`] 按当前帧派生。
#[derive(Clone)]
pub(crate) struct EditorSnapshot {
    display_snapshot: DisplaySnapshot,
    placeholder_display_snapshot: Option<DisplaySnapshot>,
    mode: EditorMode,
    shows_gutter: bool,
    soft_wrap: SoftWrap,
    preferred_line_length: usize,
    scroll_anchor: DisplayPoint,
    scroll_offset: Point<Pixels>,
    is_focused: bool,
}

impl EditorSnapshot {
    pub(crate) fn display_snapshot(&self) -> &DisplaySnapshot {
        &self.display_snapshot
    }

    pub(crate) fn placeholder_display_snapshot(&self) -> Option<&DisplaySnapshot> {
        self.placeholder_display_snapshot.as_ref()
    }

    pub(crate) fn mode(&self) -> &EditorMode {
        &self.mode
    }

    pub(crate) fn shows_gutter(&self) -> bool {
        self.shows_gutter
    }

    pub(crate) fn soft_wrap(&self) -> SoftWrap {
        self.soft_wrap
    }

    pub(crate) fn preferred_line_length(&self) -> usize {
        self.preferred_line_length
    }

    pub(crate) fn scroll_anchor(&self) -> DisplayPoint {
        self.scroll_anchor
    }

    pub(crate) fn scroll_offset(&self) -> Point<Pixels> {
        self.scroll_offset
    }

    /// 当前帧编辑器是否聚焦（含窗口激活）。
    pub(crate) fn is_focused(&self) -> bool {
        self.is_focused
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Motion {
    ByUnit(MovementUnit),
    LineStep,
    PageStep(usize),
    DocumentEdge,
}

const UNDO_GROUP_INTERVAL: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UndoGroupKind {
    TextInput,
    Backspace,
    Delete,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct UndoGroupAttempt {
    pub(super) kind: UndoGroupKind,
    pub(super) buffer_version: BufferVersion,
    pub(super) merge_with_previous: bool,
}

#[derive(Debug, Clone)]
struct UndoGroupState {
    kind: UndoGroupKind,
    last_edit_at: Instant,
    buffer_version: BufferVersion,
    topology_version: u64,
    transaction_id: TransactionId,
    selections: SelectionSet<MultiBufferAnchor>,
}

impl From<MovementUnit> for Motion {
    fn from(unit: MovementUnit) -> Self {
        Self::ByUnit(unit)
    }
}

/// 鼠标手势的选区粒度。
///
/// Word/Line 携带手势起点时的锚定范围：拖拽扩展与 Shift+点击按粒度扩展时，选区以该范围的两端为基准做整词/整行吸附。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MouseSelectMode {
    Character,
    Word(Range<MultiBufferAnchor>),
    Line(Range<MultiBufferAnchor>),
    All,
}

/// 拖拽中的选区状态：固定锚点 + 点击时的粒度。
#[derive(Debug, Clone)]
struct PendingSelection {
    /// 本次手势当前展示的锚定选区；松开时才提交到已确定选区。
    selection: SelectionSet<MultiBufferAnchor>,
    /// 按下点源锚点，字符粒度拖拽的固定端。
    anchor: MultiBufferAnchor,
    /// 点击时的粒度与锚定范围。
    mode: MouseSelectMode,
}

struct LineWidthCache {
    /// 显示版本：文本、折叠、换行、tab 或块拓扑任一变化都会推进它。
    version: u64,
    row: DisplayRow,
    font_id: gpui::FontId,
    font_size: Pixels,
    width: Pixels,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EditorMode {
    SingleLine,
    AutoHeight {
        min_lines: usize,
        max_lines: Option<usize>,
    },
    Full,
}

/// 软换行模式；仅编辑器内部与测试使用，外部宿主通过设置决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SoftWrap {
    /// 不换行（超长行横向滚动）。
    #[default]
    None,
    /// 超过编辑器文本区宽度换行。
    EditorWidth,
    /// 在 `preferred_line_length` 与编辑器宽度（取小者）处换行。
    Bounded,
}

impl From<SoftWrapMode> for SoftWrap {
    fn from(mode: SoftWrapMode) -> Self {
        match mode {
            SoftWrapMode::None => SoftWrap::None,
            SoftWrapMode::EditorWidth => SoftWrap::EditorWidth,
            SoftWrapMode::Bounded => SoftWrap::Bounded,
        }
    }
}

pub struct Editor {
    pub(super) active_file_block: Option<crate::FileBlockId>,
    next_file_block_id: u64,
    file_display_layout: FileDisplayLayout,
    multi_buffer: Entity<MultiBuffer>,
    last_dirty: bool,
    display_map: Entity<DisplayMap>,
    /// 本消费方已经处理的显示版本；显示命令可能在进入消费入口前提交新快照。
    processed_display_version: u64,
    mode: EditorMode,
    show_indent_guides: Option<bool>,
    active_indent_guides: indent_guides::ActiveIndentGuidesState,
    /// 空 buffer 时显示的提示文本（如提交信息编辑器的"输入提交信息…"）。
    /// 独立 DisplayMap 承载（placeholder 走真实渲染管线，折行/行高一致）。
    placeholder_display_map: Option<Entity<DisplayMap>>,
    /// 已确定的选区；鼠标手势期间不被临时选区覆盖。
    selections: SelectionSet<MultiBufferAnchor>,
    selection_history: SelectionHistory,
    /// 最近一段可合并编辑的边界状态；文本撤销事实仍只由 Buffer 历史持有。
    undo_grouping: Option<UndoGroupState>,
    /// 结构化选择扩展链；普通选区变更或文本编辑后失效。
    structured_selection_history: Vec<SelectionSet<MultiBufferAnchor>>,
    scroll_manager: ScrollManager,
    composition: Option<EditorComposition>,
    input_layout: Option<EditorInputLayout>,
    pixel_position_of_newest_cursor: Option<Point<Pixels>>,
    last_bounds: Option<Bounds<Pixels>>,
    last_line_height: Option<Pixels>,
    focus: FocusHandle,
    blink_manager: Entity<BlinkManager>,
    blink_manager_initialized: bool,
    cursor_animation: CursorAnimation,
    cursor_animation_enabled: bool,
    /// 全局设置驱动的换行模式（SettingsStore 变化时自动跟随）。
    soft_wrap: SoftWrap,
    cursor_shape: CursorShape,
    preferred_line_length: usize,
    file_diff_task: Option<Task<()>>,
    file_git_subscriptions: Option<[Subscription; 2]>,
    diff_hunk_delegate: Option<Arc<dyn DiffHunkDelegate>>,
    hovered_diff_hunk: Option<usize>,
    /// 鼠标是否位于 gutter 内；只有进入或离开时需要刷新折叠指示。
    gutter_hovered: bool,
    /// 拖拽选择自动滚动的越界状态；由 16ms 定时器持续消费，与拖动事件频率解耦。
    drag_autoscroll: DragAutoscroll,
    /// 当前手势的自动滚动计时任务；手势结束或 Editor 销毁时取消。
    drag_autoscroll_task: Option<Task<()>>,
    /// 自动滚动后等待新布局命中测试的指针位置。
    pending_drag_hit_test: Option<Point<Pixels>>,
    /// 文件内搜索状态（搜索条执行过一次搜索后存在，编辑后自动重搜）。
    /// 命中范围作为显示装饰输入注入显示链，显示坐标投影归 DisplayMap 所有。
    search: Option<EditorSearch>,
    /// 匹配括号缓存：键 = (primary head, buffer 版本, 源元数据版本)。
    /// 光标移动或任一版本推进即重查；
    /// 滚动/纯重绘帧直接命中，不再跑 tree-sitter 查询。
    bracket_pair_cache: Option<(MultiBufferOffset, BufferVersion, u64, Option<BracketPair>)>,
    /// 最近一次鼠标手势的选区粒度；Shift+点击时按此粒度扩展。
    mouse_select_mode: MouseSelectMode,
    /// 正在进行的鼠标选区手势；普通选区变更会终止它。
    pending_selection: Option<PendingSelection>,
    /// 自动补全的闭合符标记（输入闭合符时跳过、退格删除整对的数据源）。
    /// 随每次编辑经 PositionMap 推进；区域版本与当前快照失配（未跟踪的外部编辑）时整体失效。
    autoclose_regions: Vec<AutocloseRegion>,
    /// 未换行模式下最长行的像素宽度；按文本版本、显示行和字体失效。
    line_width_cache: Option<LineWidthCache>,
    /// 滚动条慢标记缓存；由显示版本失效、后台计算（对齐 ScrollbarMarkerState）。
    scrollbar_marker_state: ScrollbarMarkerState,
}

impl Editor {
    /// 由装配层注入语言注册表：单行输入编辑器不携带文件路径，但注册表必须只有一个可写所有者。
    pub fn single_line(language_registry: Arc<LanguageRegistry>, cx: &mut Context<Self>) -> Self {
        let buffer = Buffer::from_text(String::new(), BufferConfig::default())
            .expect("新建空白 Buffer 不应失败");
        let language_buffer = cx.new(|cx| LanguageBuffer::new(buffer, None, language_registry, cx));
        Self::from_language_buffer(language_buffer, EditorMode::SingleLine, cx)
    }

    /// 由装配层注入语言注册表；语义与 [`Editor::single_line`] 相同。
    pub fn auto_height(
        min_lines: usize,
        max_lines: Option<usize>,
        language_registry: Arc<LanguageRegistry>,
        cx: &mut Context<Self>,
    ) -> Self {
        let buffer = Buffer::from_text(String::new(), BufferConfig::default())
            .expect("新建空白 Buffer 不应失败");
        let language_buffer = cx.new(|cx| LanguageBuffer::new(buffer, None, language_registry, cx));
        Self::from_language_buffer(
            language_buffer,
            EditorMode::AutoHeight {
                min_lines,
                max_lines,
            },
            cx,
        )
    }

    pub fn for_multi_buffer(multi_buffer: Entity<MultiBuffer>, cx: &mut Context<Self>) -> Self {
        Self::new(multi_buffer, EditorMode::Full, cx)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// 聚焦状态由渲染快照提供时，按同一语义决定 caret 是否可见。
    ///
    /// 只读 Editor 仍保留稳定可见的 caret，使 MultiBuffer 与普通 Editor 共用同一套定位和选区反馈；
    /// 可编辑 Editor 才由 BlinkManager 控制闪烁。
    pub(crate) fn cursor_visible_with_focus(&self, is_focused: bool, cx: &App) -> bool {
        self.active_file_block.is_none()
            && is_focused
            && (self.is_read_only(cx) || self.blink_manager.read(cx).visible())
    }

    /// 窗口激活与编辑器焦点是两个独立条件，统一在这里决定闪烁生命周期。
    fn sync_cursor_blinking(&mut self, window: &Window, cx: &mut Context<Self>) {
        let should_blink =
            !self.is_read_only(cx) && window.is_window_active() && self.focus.is_focused(window);
        self.blink_manager.update(cx, |manager, cx| {
            if should_blink {
                manager.enable(cx);
            } else {
                manager.disable(cx);
            }
        });
    }

    pub fn multi_buffer(&self) -> Entity<MultiBuffer> {
        self.multi_buffer.clone()
    }

    pub fn is_read_only(&self, cx: &App) -> bool {
        self.active_file_block.is_some()
            || self.is_single_default_page(cx)
            || self.multi_buffer.read(cx).is_read_only()
    }

    pub fn excerpt_location(&self, cx: &App) -> Option<ExcerptLocation> {
        if self.active_file_block.is_some() {
            return None;
        }
        let range = self.resolved_selections(cx).primary().range();
        self.multi_buffer.read(cx).location_for_range(range)
    }

    pub fn is_buffer_folded(&self, buffer_id: BufferId, cx: &App) -> bool {
        self.display_snapshot(cx)
            .buffer_snapshot()
            .excerpts()
            .find(|excerpt| excerpt.buffer_id() == buffer_id)
            .is_some_and(|excerpt| self.is_file_folded(excerpt.file_path(), cx))
    }

    pub fn is_file_folded(&self, path: &Path, cx: &App) -> bool {
        self.display_map.read(cx).is_file_folded(path)
    }

    pub fn toggle_file_fold(&mut self, path: &Path, cx: &mut Context<Self>) {
        let folded = !self.is_file_folded(path, cx);
        self.set_files_folded([path.to_path_buf()], folded, cx);
    }

    pub fn has_expanded_buffers(&self, cx: &App) -> bool {
        self.display_snapshot(cx).has_expanded_buffers()
    }

    fn file_paths(&self, cx: &App) -> Vec<PathBuf> {
        let snapshot = self.display_snapshot(cx);
        snapshot
            .buffer_snapshot()
            .excerpts()
            .map(|excerpt| excerpt.file_path().to_path_buf())
            .chain(
                self.display_map
                    .read(cx)
                    .file_blocks()
                    .iter()
                    .filter(|file| file.properties.header)
                    .map(|file| file.properties.path.clone()),
            )
            .collect()
    }

    fn set_files_folded(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        folded: bool,
        cx: &mut Context<Self>,
    ) {
        let changed = self
            .display_map
            .update(cx, |map, cx| map.set_files_folded(paths, folded, cx));
        if changed {
            self.advance_snapshots(cx);
            self.input_layout = None;
            cx.emit(EditorEvent::BufferFoldChanged);
            cx.notify();
        }
    }

    pub fn file_buffer_ids(&self, cx: &App) -> Vec<BufferId> {
        self.display_snapshot(cx)
            .buffer_snapshot()
            .file_buffer_ids()
            .collect()
    }

    /// 折叠或展开当前组合文档的全部文件，由显示快照统一确定文件集合。
    pub fn set_all_buffers_folded(&mut self, folded: bool, cx: &mut Context<Self>) {
        self.advance_snapshots(cx);
        self.set_files_folded(self.file_paths(cx), folded, cx);
    }

    /// 有展开文件时全部折叠，否则全部展开。
    pub fn toggle_all_buffers_folded(&mut self, cx: &mut Context<Self>) {
        self.advance_snapshots(cx);
        let folded = self.has_expanded_buffers(cx);
        self.set_all_buffers_folded(folded, cx);
    }

    pub(super) fn handle_open_excerpts(
        &mut self,
        _: &OpenExcerpts,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.multi_buffer.read(cx).singleton_source().is_some() {
            cx.propagate();
            return;
        }
        let locations = self
            .resolved_selections(cx)
            .as_slice()
            .iter()
            .filter_map(|selection| {
                self.multi_buffer
                    .read(cx)
                    .location_for_range(selection.range())
            })
            .collect::<Vec<_>>();
        if !locations.is_empty() {
            cx.emit(EditorEvent::OpenExcerptsRequested {
                locations,
                split: false,
            });
        }
    }

    /// 生效的换行模式：SingleLine 恒为不换行——单行输入只有一行视口，换行会把文本切到可见范围外（光标跟随的是换行后的显示行，前段文字整体不可见）；
    /// 其余模式覆盖优先，否则跟随全局设置。
    pub(crate) fn soft_wrap(&self) -> SoftWrap {
        if self.mode == EditorMode::SingleLine {
            return SoftWrap::None;
        }
        self.soft_wrap
    }

    pub(crate) fn cursor_shape(&self) -> CursorShape {
        self.cursor_shape
    }

    pub(crate) fn cursor_animation_enabled(&self) -> bool {
        self.cursor_animation_enabled
    }

    pub(crate) fn update_cursor_animation(
        &mut self,
        offset: MultiBufferOffset,
        bounds: Bounds<Pixels>,
        viewport: CursorViewport,
        now: Instant,
    ) -> Option<Bounds<Pixels>> {
        self.cursor_animation.update(offset, bounds, viewport, now)
    }

    pub(crate) fn clear_cursor_animation(&mut self) {
        self.cursor_animation.clear();
    }

    pub(crate) fn preferred_line_length(&self) -> usize {
        self.preferred_line_length
    }

    pub(crate) fn mode(&self) -> &EditorMode {
        &self.mode
    }

    /// 由渲染层每帧调用：把文本区宽度与当前字体交给 DisplayMap，变化时启动预算内重排。
    pub(crate) fn set_wrap_width(
        &mut self,
        wrap_width: Option<Pixels>,
        font: Font,
        font_size: Pixels,
        cx: &mut Context<Self>,
    ) -> bool {
        let text_system = cx.text_system().clone();
        let changed = self.display_map.update(cx, |map, cx| {
            map.set_wrap_width(wrap_width, font.clone(), font_size, &text_system, cx)
        });
        // placeholder 是空文档接入同一渲染管线的展示源，必须与主显示映射共用同一换行配置，否则开启软换行时提示文本不折行。
        let placeholder_changed = self.placeholder_display_map.clone().is_some_and(|map| {
            map.update(cx, |map, cx| {
                map.set_wrap_width(wrap_width, font, font_size, &text_system, cx)
            })
        });
        if changed {
            self.advance_snapshots(cx);
        }
        changed || placeholder_changed
    }

    /// 回写渲染层实测的行内元素宽度；变化时推进显示投影并刷新滚动几何。
    ///
    /// 渲染层是实测宽度的唯一来源，折叠层是回写后的唯一权威；
    /// 返回是否变化，供渲染层决定是否用新快照重新布局本帧。
    pub(crate) fn update_renderer_widths(
        &mut self,
        widths: impl IntoIterator<Item = (ChunkRendererId, Pixels)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = self
            .display_map
            .update(cx, |map, cx| map.update_fold_widths(widths, cx));
        if changed {
            self.advance_snapshots(cx);
        }
        changed
    }

    pub fn file_path(&self, cx: &App) -> Option<PathBuf> {
        if self.is_single_default_page(cx) {
            return Some(
                self.display_map.read(cx).file_blocks()[0]
                    .properties
                    .path
                    .clone(),
            );
        }
        self.multi_buffer.read(cx).file_path(cx)
    }

    pub fn language_name(&self, cx: &App) -> Option<&'static str> {
        // 组合文档按光标所在 excerpt 的源语言显示。
        let offset = self.resolved_selections(cx).primary().head();
        self.multi_buffer.read(cx).language_at(offset, cx)
    }

    pub fn set_file_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.is_single_default_page(cx) {
            let properties = self.display_map.read(cx).file_blocks()[0]
                .properties
                .clone();
            let page = properties.page.with_file_path(path.clone());
            self.set_file_display(
                FileDisplay::single(FileDisplayEntry {
                    path: path.clone(),
                    display_path: path,
                    content: FileDisplayContent::DefaultPage(page),
                }),
                cx,
            );
            cx.emit(EditorEvent::PathChanged);
            return;
        }
        self.multi_buffer
            .update(cx, |buffer, cx| buffer.set_file_path(path, cx));
        cx.emit(EditorEvent::PathChanged);
    }

    /// 为当前编辑器文档安装 Git diff projection。
    ///
    /// `None` 是加载态（新 diff 尚未算完）：保留现有 hunks 与用户展开状态，不再被中间空列表清空；展开状态按工作区文本跟踪区间跨刷新迁移。
    /// diff 状态与 excerpts projection 归属当前编辑器的 MultiBuffer 文档模型；
    /// 本方法只负责把外部 Git 基准更新提交给该模型并同步视图层状态。
    /// 返回 `true` 表示组合文档被重建；
    /// 选区按当前组合结构重新解析，源退出投影时落到结构边界，不在 Editor 中保存补偿坐标。
    /// 用给定文件列表整体替换 diff 投影；刷新等结构性变化的入口。
    pub fn set_diff_files(&mut self, files: Vec<DiffFile>, cx: &mut Context<Self>) -> bool {
        let rebuilt = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.set_diff_files(files, cx));
        self.reset_after_diff_injection(rebuilt, cx);
        rebuilt
    }

    /// 按路径增量挂接一个文件的 diff。
    pub fn add_diff(&mut self, file: DiffFile, cx: &mut Context<Self>) -> bool {
        let rebuilt = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.add_diff(file, cx));
        self.reset_after_diff_injection(rebuilt, cx);
        rebuilt
    }

    /// 应用 Git diff 视图装配的新 excerpts，并按事件提供的工作区范围局部同步。
    pub fn update_diff_excerpt_ranges(
        &mut self,
        display_path: &Path,
        excerpt_ranges: DiffExcerptRanges,
        changed_range: Option<Range<zcv_text::Anchor>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let updated = self.multi_buffer.update(cx, |buffer, cx| {
            buffer.update_diff_excerpt_ranges(display_path, excerpt_ranges, changed_range, cx)
        });
        self.reset_after_diff_injection(updated, cx);
        updated
    }

    /// 移除指定显示路径的 diff。
    pub fn remove_diff(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let rebuilt = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.remove_diff(path, cx));
        self.reset_after_diff_injection(rebuilt, cx);
        rebuilt
    }

    /// 清除全部 diff。
    pub fn clear_diffs(&mut self, cx: &mut Context<Self>) -> bool {
        let rebuilt = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.clear_diffs(cx));
        self.reset_after_diff_injection(rebuilt, cx);
        rebuilt
    }

    /// 当前已挂接 diff 的显示路径集合（按组合文档顺序）。
    pub fn diff_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.multi_buffer.read(cx).diff_paths()
    }

    pub fn set_diff_hunk_delegate(
        &mut self,
        delegate: Option<Arc<dyn DiffHunkDelegate>>,
        cx: &mut Context<Self>,
    ) {
        self.diff_hunk_delegate = delegate;
        if self.diff_hunk_delegate.is_none() {
            self.hovered_diff_hunk = None;
        }
        cx.notify();
    }

    pub(crate) fn set_hovered_diff_hunk(&mut self, hunk: Option<usize>, cx: &mut Context<Self>) {
        if self.hovered_diff_hunk != hunk {
            self.hovered_diff_hunk = hunk;
            cx.notify();
        }
    }

    pub(crate) fn set_gutter_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if self.gutter_hovered != hovered {
            self.gutter_hovered = hovered;
            cx.notify();
        }
    }

    /// 注入宿主拥有的文档内 hunk 装饰。
    ///
    /// Editor 只把锚点范围交给显示链；
    /// 显示坐标投影与视口查询归 DisplayMap，不再在 Editor 中建立并列的显示坐标装饰缓存。
    pub fn set_editor_hunks(&mut self, hunks: Vec<EditorHunk>, cx: &mut Context<Self>) {
        let hunks = Arc::from(hunks);
        self.display_map
            .update(cx, |map, cx| map.set_editor_hunks(hunks, cx));
        self.advance_snapshots(cx);
        cx.notify();
    }

    pub(crate) fn diff_hunk_delegate(&self) -> Option<Arc<dyn DiffHunkDelegate>> {
        self.diff_hunk_delegate.clone()
    }

    pub(crate) fn hovered_diff_hunk(&self) -> Option<usize> {
        self.hovered_diff_hunk
    }

    /// 设置新 hunk 的初始展开策略；
    /// 用户之后的显式展开/折叠不受投影刷新覆盖。
    pub fn set_diff_hunks_expanded_by_default(&mut self, expanded: bool, cx: &mut Context<Self>) {
        self.multi_buffer.update(cx, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(expanded, cx)
        });
        self.after_diff_expansion(cx);
    }

    /// base 版本变化后由宿主调用：重置展开状态（旧侧坐标空间失效时）。
    pub fn reset_diff_hunk_expansion_state(&mut self, cx: &mut Context<Self>) {
        self.multi_buffer
            .update(cx, |buffer, cx| buffer.reset_diff_hunk_expansion_state(cx));
        self.after_diff_expansion(cx);
    }

    /// 按显示 hunk 索引切换展开/折叠（渲染层点击入口）。
    pub fn toggle_diff_hunk_at(&mut self, display_index: usize, cx: &mut Context<Self>) {
        self.multi_buffer.update(cx, |buffer, cx| {
            buffer.toggle_diff_hunk_at(display_index, cx)
        });
        self.after_diff_expansion(cx);
    }

    /// 宿主注入/刷新整份 diff 投影后同步视图层状态。
    ///
    /// 选区由源锚点拥有，组合 excerpts 重建后按当前结构重新解析；
    /// 这里只同步显示快照，不得在 Editor 中手动重置或补偿选区。
    fn reset_after_diff_injection(&mut self, rebuilt: bool, cx: &mut Context<Self>) {
        if rebuilt {
            self.advance_snapshots(cx);
        }
        cx.notify();
    }

    /// diff 展开/折叠重建后同步视图层状态：
    /// 结构刷新后由组合层按当前快照重新解析位置：
    /// 源仍可见时保持源位置，源已退出投影时落到确定的结构边界；
    /// Editor 不维护第二套补偿坐标。
    fn after_diff_expansion(&mut self, cx: &mut Context<Self>) {
        self.advance_snapshots(cx);
        cx.notify();
    }

    /// 折叠/展开指定逻辑行（gutter 折叠指示与占位符点击的共享实现）。
    ///
    /// 该行是折叠入口行则展开覆盖它的折叠；否则折叠该行的语法候选范围。
    pub(crate) fn toggle_fold_at_line(&mut self, line: Line, cx: &mut Context<Self>) {
        let display_snapshot = self.display_snapshot(cx).clone();
        if display_snapshot.is_fold_anchor_line(line) {
            let line_range =
                LineRange::new(line, Line::new(line.get() + 1)).expect("折叠入口行 +1 应合法");
            if let Err(error) = self
                .display_map
                .update(cx, |map, cx| map.unfold_lines(line_range, cx))
            {
                cx.emit(EditorEvent::Error(format!("展开折叠失败：{error:#}")));
            }
        } else {
            let range = display_snapshot
                .crease_at_line(line)
                .map(|crease| crease.range().clone());
            if let Some(range) = range
                && let Err(error) = self.display_map.update(cx, |map, cx| {
                    map.fold_range(range, FoldPlaceholder::ellipsis(), cx)
                })
            {
                cx.emit(EditorEvent::Error(format!("折叠失败：{error:#}")));
            }
        }
        self.advance_snapshots(cx);
        cx.notify();
    }

    /// 读取整份组合文本的只读边界；供 Input 契约等外部取回文本使用。
    ///
    /// 会物化整份文本，编辑与显示热路径不得调用；只需判空时用快照的 len_bytes()。
    pub fn text(&self, cx: &App) -> String {
        String::from_utf8(self.display_snapshot(cx).buffer_snapshot().text_bytes())
            .expect("组合文本必须是合法 UTF-8")
    }

    pub fn is_dirty(&self, cx: &App) -> bool {
        self.display_snapshot(cx).buffer_snapshot().is_dirty()
    }

    /// 设置空 buffer 时显示的提示文本。
    ///
    /// 文本放进独立 DisplayMap：渲染层在空 buffer 时把它的快照接入行管线，
    /// 折行/行高/滚动与真实文本一致；空文本清除 placeholder。
    pub fn set_placeholder_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        self.placeholder_display_map = if text.is_empty() {
            None
        } else {
            let buffer = Buffer::from_text(text, BufferConfig::default())
                .expect("placeholder Buffer 应能创建");
            let snapshot = self
                .multi_buffer
                .update(cx, |buffer, cx| buffer.snapshot(cx));
            let tab_width = Self::display_tab_size(&snapshot, cx);
            Some(cx.new(|cx| {
                let mut map = DisplayMap::new(buffer.snapshot(), cx);
                map.set_tab_width(tab_width, cx);
                map
            }))
        };
    }

    /// 空 buffer 且有 placeholder 时返回其快照（渲染层行数据源替换用）。
    ///
    /// 判空走当前快照的字节长度，不能在每帧渲染路径上物化整份组合文本。
    pub(super) fn placeholder_snapshot_if_empty(&self, cx: &App) -> Option<DisplaySnapshot> {
        if self
            .display_snapshot(cx)
            .buffer_snapshot()
            .len_bytes()
            .get()
            != 0
        {
            return None;
        }
        self.placeholder_display_map
            .as_ref()
            .map(|map| map.read(cx).cached_snapshot())
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.is_read_only(cx) {
            return;
        }
        self.composition = None;
        let before_selections = self.resolved_selections(cx);
        let end = self.display_snapshot(cx).buffer_snapshot().len_bytes();
        let targets = SelectionSet::new(vec![Selection::new(MultiBufferOffset::ZERO, end)]);
        let text = if self.mode == EditorMode::SingleLine {
            text.replace(['\r', '\n'], "")
        } else {
            text.to_owned()
        };
        let metadata = edit_metadata("设置文本");
        let _ = self.change_with_after(before_selections, metadata.clone(), cx, |buffer| {
            replace_selections(buffer, &targets, &text)
        });
    }

    /// 将单个选择区设置为给定的 UTF-8 字节范围。
    pub fn select_byte_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let end = self.display_snapshot(cx).buffer_snapshot().len_bytes();
        assert!(range.start <= range.end && MultiBufferOffset::new(range.end) <= end);
        self.change_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(range.start),
                MultiBufferOffset::new(range.end),
            )]),
            cx,
        );
    }

    pub(crate) fn navigation_offset(
        snapshot: &MultiBufferSnapshot,
        line: usize,
        column: usize,
    ) -> Option<MultiBufferOffset> {
        let line = Line::new(line.min(snapshot.line_count() - 1));
        let (_, max_column) = snapshot.line_content_metrics(line)?;
        snapshot
            .position_to_byte(Position::new(
                line,
                LogicalColumn::new(column.min(max_column)),
            ))
            .ok()
    }

    /// 跳转到 0-indexed 逻辑行列，超出范围时钳制到末行或行末。
    /// 列按 Unicode scalar value 计数，与 zcv-text Position 坐标一致。
    pub fn navigate_to_line_column(
        &mut self,
        line: usize,
        column: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let snapshot = self.render_snapshot(cx);
        let Some(offset) = Self::navigation_offset(&snapshot, line, column) else {
            return false;
        };
        self.change_selections(SelectionSet::caret(offset), cx);
        self.request_scroll_to_top(NAVIGATION_TOP_OFFSET, cx);
        true
    }

    /// 选区变更样板：结束组合会话、重锚定选区、请求自动滚动并清空 IME 布局缓存。
    pub(super) fn change_selections(&mut self, selections: SelectionSet, cx: &mut Context<Self>) {
        self.structured_selection_history.clear();
        self.apply_selection_change(selections, cx);
    }

    pub(super) fn begin_undo_group(&self, kind: UndoGroupKind, cx: &App) -> UndoGroupAttempt {
        let now = Instant::now();
        let snapshot = self.text_snapshot(cx);
        let topology_version = snapshot.topology_version();
        let history_transaction = self.multi_buffer.read(cx).current_history_transaction(cx);
        let merge_with_previous = self.undo_grouping.as_ref().is_some_and(|group| {
            group.kind == kind
                && now.saturating_duration_since(group.last_edit_at) < UNDO_GROUP_INTERVAL
                && group.buffer_version == snapshot.version()
                && group.topology_version == topology_version
                && Some(group.transaction_id) == history_transaction
                && group.selections == self.anchored_selections()
        });

        UndoGroupAttempt {
            kind,
            buffer_version: snapshot.version(),
            merge_with_previous,
        }
    }

    pub(super) fn finish_undo_group(&mut self, attempt: UndoGroupAttempt, cx: &App) {
        let snapshot = self.text_snapshot(cx);
        if snapshot.version() == attempt.buffer_version {
            self.undo_grouping = None;
            return;
        }

        let Some(transaction_id) = self.multi_buffer.read(cx).current_history_transaction(cx)
        else {
            self.undo_grouping = None;
            return;
        };
        self.undo_grouping = Some(UndoGroupState {
            kind: attempt.kind,
            last_edit_at: Instant::now(),
            buffer_version: snapshot.version(),
            topology_version: snapshot.topology_version(),
            transaction_id,
            selections: self.anchored_selections(),
        });
    }

    pub(super) fn break_undo_group(&mut self) {
        self.undo_grouping = None;
    }

    fn apply_selection_change(&mut self, selections: SelectionSet, cx: &mut Context<Self>) {
        self.composition = None;
        self.set_selections_without_clearing_structured_history(selections, cx);
        self.request_autoscroll(cx);
        self.input_layout = None;
    }

    pub(crate) fn render_snapshot(&self, cx: &App) -> MultiBufferSnapshot {
        self.display_snapshot(cx).buffer_snapshot().clone()
    }

    pub(super) fn text_snapshot(&self, cx: &App) -> MultiBufferSnapshot {
        self.display_snapshot(cx).buffer_snapshot().clone()
    }

    /// 当前显示快照；唯一权威由 `display_map` 实体持有，Editor 不缓存第二份。
    pub(crate) fn display_snapshot(&self, cx: &App) -> DisplaySnapshot {
        self.display_map.read(cx).cached_snapshot()
    }

    /// 构造一帧渲染使用的只读快照；渲染层从它读取显示状态与滚动/显示选项。
    ///
    /// 聚焦状态进入快照；光标可见性由渲染层用该状态与闪烁态共同决定。
    pub(crate) fn snapshot(&self, window: &Window, cx: &App) -> EditorSnapshot {
        EditorSnapshot {
            display_snapshot: self.display_snapshot(cx),
            placeholder_display_snapshot: self.placeholder_snapshot_if_empty(cx),
            mode: self.mode().clone(),
            shows_gutter: self.shows_gutter(cx),
            soft_wrap: self.soft_wrap(),
            preferred_line_length: self.preferred_line_length(),
            scroll_anchor: self.scroll_manager.anchor(),
            scroll_offset: self.scroll_manager.offset(),
            is_focused: window.is_window_active() && self.focus.is_focused(window),
        }
    }

    /// 当前缓存的滚动条标记分组（index 0 = diff，index 1 = search）。
    pub(crate) fn scrollbar_marker_groups(&self) -> [Option<Arc<[ScrollbarMarker]>>; 2] {
        self.scrollbar_marker_state.marker_groups.clone()
    }

    /// 刷新滚动条慢标记缓存；几何计算在后台执行，渲染帧只读缓存。
    pub(crate) fn refresh_scrollbar_markers(
        &mut self,
        display_snapshot: DisplaySnapshot,
        track_bounds: Bounds<Pixels>,
        scroll_per_pixel: f32,
        line_height: Pixels,
        cx: &mut Context<Self>,
    ) {
        self.scrollbar_marker_state
            .observe_track_size(track_bounds.size);
        if !self.scrollbar_marker_state.should_refresh() {
            return;
        }
        // 后台结果携带计算所用的显示版本；安装前与当前快照比较，过期即丢弃。
        let version = display_snapshot.version();
        let task = cx.background_spawn(async move {
            display_snapshot.scrollbar_marker_groups(track_bounds, scroll_per_pixel, line_height)
        });
        let handle = cx.spawn(async move |this, cx| {
            let groups = task.await;
            this.update(cx, |editor, cx| {
                let current_version = editor.display_snapshot(cx).version();
                editor.scrollbar_marker_state.finish_refresh(
                    track_bounds.size,
                    version,
                    current_version,
                    groups,
                );
                cx.notify();
            })
            .ok();
        });
        self.scrollbar_marker_state.begin_refresh(handle);
    }

    pub(super) fn longest_line_width(
        &mut self,
        row: DisplayRow,
        font: Font,
        font_size: Pixels,
        window: &mut Window,
        cx: &App,
    ) -> Pixels {
        let snapshot = self.display_snapshot(cx).clone();
        let font_id = window.text_system().resolve_font(&font);
        if let Some(cache) = &self.line_width_cache
            && cache.version == snapshot.version()
            && cache.row == row
            && cache.font_id == font_id
            && cache.font_size == font_size
        {
            return cache.width;
        }
        let width = layout_line_width(&snapshot, row, &font, font_size, window);
        self.line_width_cache = Some(LineWidthCache {
            version: snapshot.version(),
            row,
            font_id,
            font_size,
            width,
        });
        width
    }

    pub(super) fn matching_bracket_pair(&mut self, cx: &App) -> Option<BracketPair> {
        if self.active_file_block.is_some() {
            return None;
        }
        // 任一选区非空时都不显示匹配括号高亮，避免把括号强调误认成选区的一部分；
        // 判断在缓存之前，选区状态变化不会命中陈旧缓存。
        let selections = self.resolved_selections(cx);
        if selections
            .as_slice()
            .iter()
            .any(|selection| !selection.is_caret())
        {
            return None;
        }
        let display_snapshot = self.display_snapshot(cx);
        let snapshot = display_snapshot.buffer_snapshot();
        let caret = selections.primary().head();
        let buffer_version = snapshot.version();
        let metadata_version = snapshot.metadata_version();
        if let Some((cached_caret, cached_buffer, cached_metadata, cached)) =
            &self.bracket_pair_cache
            && *cached_caret == caret
            && *cached_buffer == buffer_version
            && *cached_metadata == metadata_version
        {
            return cached.clone();
        }
        let caret_offset = caret.get();
        let result = self
            .display_snapshot(cx)
            .buffer_snapshot()
            .bracket_pairs_at(caret)
            .into_iter()
            .find(|pair| {
                [
                    pair.open.start,
                    pair.open.end,
                    pair.close.start,
                    pair.close.end,
                ]
                .contains(&caret_offset)
            });
        self.bracket_pair_cache = Some((caret, buffer_version, metadata_version, result.clone()));
        result
    }

    pub(crate) fn selections(&self, cx: &App) -> SelectionSet {
        self.resolved_selections(cx)
    }

    pub(crate) fn selections_did_change(&mut self, cx: &mut Context<Self>) {
        self.blink_manager.update(cx, BlinkManager::pause_blinking);
        cx.emit(EditorEvent::SelectionsChanged);
        cx.notify();
    }

    /// 当前选择活动端在源码文档中的稳定位置。
    pub fn cursor_anchor(&self) -> MultiBufferAnchor {
        self.anchored_selections().primary().head()
    }

    /// 把 offset 版选区集合重锚定到当前显示快照版本。
    pub(crate) fn set_selections(&mut self, selections: SelectionSet, cx: &mut Context<Self>) {
        self.structured_selection_history.clear();
        self.set_selections_without_clearing_structured_history(selections, cx);
    }

    fn set_selections_without_clearing_structured_history(
        &mut self,
        selections: SelectionSet,
        cx: &mut Context<Self>,
    ) {
        // 任何普通选区替换都会终止 pending selection，避免旧鼠标锚点在之后复活。
        self.pending_selection = None;
        self.set_committed_selections(selections, cx);
    }

    fn set_committed_selections(&mut self, selections: SelectionSet, cx: &mut Context<Self>) {
        self.active_file_block = None;
        self.break_undo_group();
        self.selections = selections.anchored(self.display_snapshot(cx).buffer_snapshot());
        // 所有偏移态选择/编辑落地都经这里：自动闭合区域在此按新选择收敛，不另设清理入口。
        self.invalidate_autoclose_regions(cx);
        self.selections_did_change(cx);
    }

    /// 用已锚定的选区替换当前选择，并清空结构化选择链；结束鼠标手势。
    ///
    /// 供 undo/redo 等持有源锚点选区、又不能从偏移重新锚定的调用方使用。
    pub(super) fn replace_anchored_selections(
        &mut self,
        selections: SelectionSet<MultiBufferAnchor>,
        cx: &mut Context<Self>,
    ) {
        self.structured_selection_history.clear();
        self.restore_anchored_selections(selections, cx);
    }

    /// 用已锚定的选区替换当前选择但保留结构化选择链；结束鼠标手势。
    ///
    /// 只供结构化选择收缩恢复使用。
    pub(super) fn restore_anchored_selections(
        &mut self,
        selections: SelectionSet<MultiBufferAnchor>,
        cx: &mut Context<Self>,
    ) {
        self.active_file_block = None;
        self.break_undo_group();
        self.composition = None;
        self.pending_selection = None;
        self.selections = selections;
        // undo/redo 与结构化收缩同样属于选择落地：按当前快照收敛自动闭合区域。
        self.invalidate_autoclose_regions(cx);
        self.selections_did_change(cx);
        self.request_autoscroll(cx);
        self.input_layout = None;
    }

    /// 按当前派生快照把源锚点选区解析为投影 offset 版选区集合。
    ///
    /// 结构重建导致源退出投影时，组合层会把位置解析到确定的结构边界。
    /// 只有源 Anchor 的版本链损坏才是编辑器不变量破坏。
    fn resolved_selections(&self, cx: &App) -> SelectionSet {
        self.anchored_selections()
            .resolve(self.display_snapshot(cx).buffer_snapshot())
            .expect("选区锚点版本必须能推进到当前显示快照")
    }

    fn anchored_selections(&self) -> SelectionSet<MultiBufferAnchor> {
        self.pending_selection
            .as_ref()
            .map(|pending| pending.selection.clone())
            .unwrap_or_else(|| self.selections.clone())
    }

    /// 光标位置的 "行:列" 文本，行和列均从 1 开始计数。
    /// 组合文档（多文件编辑器）按光标所在 excerpt 映射回源文件内的真实行列。
    pub fn cursor_text(&self, cx: &App) -> String {
        if self.active_file_block.is_some() {
            return String::new();
        }
        let head = self.resolved_selections(cx).primary().head();
        let multi_snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        // 无片段的空组合文档：光标没有归属的源文件，不显示行列。
        if multi_snapshot.excerpts().next().is_none() {
            return String::new();
        }
        let Ok(point) = multi_snapshot.byte_to_position(head) else {
            return String::new();
        };
        // 行号：excerpt 映射回的源行已是 1 起始（source_start_line 约定，与 gutter/悬浮标题一致）；
        // 单文件文档的组合行是 0 起始，需转 1 起始显示。
        let line = match multi_snapshot.excerpt_for_output_line(point.line().get()) {
            // Deleted 片段的内容来自 Git 修订文本：光标停留在修订文本上，显示修订文本中的行列（该行在修订版本中的真实行号）。
            Some(excerpt) if excerpt.diff_kind() == Some(ExcerptDiffKind::Deleted) => {
                excerpt.source_start_line() + point.line().get() - excerpt.output_start_line()
            }
            // 片段内输出文本与源文本一致，列号直接沿用。
            Some(excerpt) => {
                let Some(source_line) = excerpt.source_line_for_output_line(point.line().get())
                else {
                    return String::new();
                };
                source_line
            }
            // 单文件文档：组合坐标即源坐标。
            None => point.line().get() + 1,
        };
        let column = point.column().get() + 1;
        format!("{line}:{column}")
    }

    pub(super) fn presentation(&self, cx: &App) -> EditorPresentation {
        let display_snapshot = self.display_snapshot(cx);
        let snapshot = display_snapshot.buffer_snapshot();
        EditorPresentation::new(snapshot, self.composition.as_ref())
    }

    pub(super) fn shows_gutter(&self, cx: &App) -> bool {
        self.mode == EditorMode::Full && !self.is_single_default_page(cx)
    }

    pub(super) fn active_lines_in_range(
        &self,
        visible: Option<&Range<Line>>,
        cx: &App,
    ) -> Vec<Line> {
        if self.active_file_block.is_some() {
            return Vec::new();
        }
        let Some(visible) = visible else {
            return Vec::new();
        };
        let display_snapshot = self.display_snapshot(cx);
        let snapshot = display_snapshot.buffer_snapshot();
        let mut lines = BTreeSet::new();
        for selection in self.resolved_selections(cx).as_slice() {
            let range = selection.range();
            let Ok(start) = snapshot.byte_to_line(range.start()) else {
                continue;
            };
            let Ok(mut end) = snapshot.byte_to_line(range.end()) else {
                continue;
            };
            if !range.is_empty()
                && end > start
                && snapshot.line_start_byte(end).ok() == Some(range.end())
            {
                end = Line::new(end.get() - 1);
            }
            let start = start.max(visible.start);
            let end = end.min(Line::new(visible.end.get().saturating_sub(1)));
            if start <= end {
                lines.extend((start.get()..=end.get()).map(Line::new));
            }
        }
        lines.into_iter().collect()
    }

    #[cfg(test)]
    pub(super) fn scroll_anchor(&self) -> DisplayPoint {
        self.scroll_manager.anchor()
    }

    pub(super) fn scroll_offset(&self) -> Point<Pixels> {
        self.scroll_manager.offset()
    }

    pub(super) fn longest_display_row(&self, cx: &App) -> DisplayRow {
        self.display_map.read(cx).longest_unwrapped_row()
    }

    pub(super) fn select_line(&mut self, line: Line, extend: bool, cx: &mut Context<Self>) {
        let snapshot = self.render_snapshot(cx);
        let Ok(start) = snapshot.line_start_byte(line) else {
            return;
        };
        let end = snapshot
            .line_start_byte(Line::new(line.get() + 1))
            .unwrap_or_else(|_| snapshot.len_bytes());
        let selection = if extend {
            let current = *self.resolved_selections(cx).primary();
            if end <= current.start() {
                Selection::new(current.end(), start)
            } else if start >= current.end() {
                Selection::new(current.start(), end)
            } else {
                current
            }
        } else {
            Selection::new(start, end)
        };
        self.composition = None;
        self.set_selections(SelectionSet::new(vec![selection]), cx);
        self.request_autoscroll(cx);
    }

    /// 鼠标左键按下：按点击次数开始选区手势，并记录拖拽起点。
    ///
    /// 单击定位光标、双击选中词、三击选中整行、四击及以上全选；
    /// `extend`（Shift 按下）时按上次手势粒度扩展选区。
    pub(super) fn begin_selection(
        &mut self,
        display_point: DisplayPoint,
        click_count: usize,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        self.structured_selection_history.clear();
        self.drag_autoscroll.clear();
        self.drag_autoscroll_task = None;
        self.pending_drag_hit_test = None;
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        let offset = if extend {
            let anchor = self.resolved_selections(cx).primary().tail();
            let Ok(left_offset) = self
                .display_snapshot(cx)
                .display_point_to_offset_with_bias(display_point, FoldBias::Left)
            else {
                return;
            };
            let bias = if left_offset >= anchor {
                FoldBias::Right
            } else {
                FoldBias::Left
            };
            let Ok(offset) = self
                .display_snapshot(cx)
                .display_point_to_offset_with_bias(display_point, bias)
            else {
                return;
            };
            offset
        } else {
            let Ok(offset) = self
                .display_snapshot(cx)
                .display_point_to_offset_with_bias(display_point, FoldBias::Left)
            else {
                return;
            };
            offset
        };
        let Ok(char_offset) = snapshot.byte_to_char(offset) else {
            return;
        };
        self.active_file_block = None;
        // Shift 按下时按上次手势粒度提升点击次数：双击后 Shift+点按词扩展，三击后按行扩展。
        let click_count = if extend {
            click_count.max(match self.mouse_select_mode {
                MouseSelectMode::Character => 1,
                MouseSelectMode::Word(_) => 2,
                MouseSelectMode::Line(_) => 3,
                MouseSelectMode::All => 4,
            })
        } else {
            click_count
        };

        // 本次点击粒度对应的候选范围；锚定后跨编辑仍按当前快照解析。
        let (start, end, mode) = match click_count {
            1 => (offset, offset, MouseSelectMode::Character),
            2 => {
                let Ok((word_start, word_end)) = snapshot.surrounding_word(char_offset) else {
                    return;
                };
                let Ok(word_start) = snapshot.char_to_byte(word_start) else {
                    return;
                };
                let Ok(word_end) = snapshot.char_to_byte(word_end) else {
                    return;
                };
                (
                    word_start,
                    word_end,
                    MouseSelectMode::Word(
                        snapshot.anchor_at(word_start, Affinity::Before)
                            ..snapshot.anchor_at(word_end, Affinity::After),
                    ),
                )
            }
            3 => {
                let Ok(line) = snapshot.byte_to_line(offset) else {
                    return;
                };
                let Ok(line_start) = snapshot.line_start_byte(line) else {
                    return;
                };
                let line_end = snapshot
                    .line_start_byte(Line::new(line.get() + 1))
                    .unwrap_or(snapshot.len_bytes());
                (
                    line_start,
                    line_end,
                    MouseSelectMode::Line(
                        snapshot.anchor_at(line_start, Affinity::Before)
                            ..snapshot.anchor_at(line_end, Affinity::After),
                    ),
                )
            }
            _ => (
                MultiBufferOffset::ZERO,
                snapshot.len_bytes(),
                MouseSelectMode::All,
            ),
        };

        // Shift+点击：以上次选区锚点为固定端，按点击位置向两侧扩展；点击范围覆盖锚点时整段纳入。
        let selection = if extend {
            let tail = self.resolved_selections(cx).primary().tail();
            let mut start = start;
            let mut end = end;
            let mut reversed = false;
            if start > tail {
                start = tail;
            }
            if end < tail {
                end = tail;
                reversed = true;
            }
            Selection::new(
                if reversed { end } else { start },
                if reversed { start } else { end },
            )
        } else {
            self.mouse_select_mode = mode.clone();
            Selection::new(start, end)
        };

        self.composition = None;
        self.pending_selection = Some(PendingSelection {
            selection: SelectionSet::new(vec![selection]).anchored(&snapshot),
            anchor: snapshot.anchor_at(offset, Affinity::After),
            mode,
        });
        self.invalidate_autoclose_regions(cx);
        self.selections_did_change(cx);
        self.request_autoscroll(cx);
        self.input_layout = None;
    }

    /// 鼠标拖动：按按下时的粒度把选区活动端更新到当前位置。
    ///
    /// 词/行粒度下按整词/整行边界吸附，避免半词截断。
    pub(super) fn update_selection(&mut self, display_point: DisplayPoint, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_selection.clone() else {
            return;
        };
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        // 拖动手势必须停留在其原始可见源片段中；
        // 结构重建移除该片段时结束本次更新。
        let Some(pending_anchor) = snapshot
            .projected_anchor_offset(&pending.anchor)
            .ok()
            .flatten()
        else {
            return;
        };
        let resolve_original = |range: &Range<MultiBufferAnchor>| {
            Some((
                snapshot
                    .projected_anchor_offset(&range.start)
                    .ok()
                    .flatten()?,
                snapshot
                    .projected_anchor_offset(&range.end)
                    .ok()
                    .flatten()?,
            ))
        };
        let Ok(left_offset) = self
            .display_snapshot(cx)
            .display_point_to_offset_with_bias(display_point, FoldBias::Left)
        else {
            return;
        };
        let fold_bias = if left_offset >= pending_anchor {
            FoldBias::Right
        } else {
            FoldBias::Left
        };
        let Ok(offset) = self
            .display_snapshot(cx)
            .display_point_to_offset_with_bias(display_point, fold_bias)
        else {
            return;
        };
        let Ok(char_offset) = snapshot.byte_to_char(offset) else {
            return;
        };
        let (head, tail) = match pending.mode {
            MouseSelectMode::Character => (offset, pending_anchor),
            MouseSelectMode::Word(original_range) => {
                let Some((original_start, original_end)) = resolve_original(&original_range) else {
                    // 原词锚点版本已被替换：退回按当前偏移落点。
                    return;
                };
                // 光标仍在词内（或落在原词范围内）时按整词边界吸附，head 取点击侧的词端。
                let inside = snapshot.is_inside_word(char_offset).unwrap_or(false)
                    || (original_start..original_end).contains(&offset);
                let head = if inside {
                    let Ok((word_start, word_end)) = snapshot.surrounding_word(char_offset) else {
                        return;
                    };
                    let Ok(word_start) = snapshot.char_to_byte(word_start) else {
                        return;
                    };
                    let Ok(word_end) = snapshot.char_to_byte(word_end) else {
                        return;
                    };
                    if word_start < original_start {
                        word_start
                    } else {
                        word_end
                    }
                } else {
                    offset
                };
                // 活动端在原词左侧时锚定原词右端，否则锚定左端。
                if head <= original_start {
                    (head, original_end)
                } else {
                    (head, original_start)
                }
            }
            MouseSelectMode::Line(original_range) => {
                let Some((original_start, original_end)) = resolve_original(&original_range) else {
                    // 原行锚点版本已被替换：退回按当前偏移落点。
                    return;
                };
                // 行粒度：head 所在整行纳入（含行尾换行符）。
                let Ok(line) = snapshot.byte_to_line(offset) else {
                    return;
                };
                let Ok(line_start) = snapshot.line_start_byte(line) else {
                    return;
                };
                let next_line_start = snapshot
                    .line_start_byte(Line::new(line.get() + 1))
                    .unwrap_or(snapshot.len_bytes());
                let head = if line_start < original_start {
                    line_start
                } else {
                    next_line_start
                };
                if head <= original_start {
                    (head, original_end)
                } else {
                    (head, original_start)
                }
            }
            MouseSelectMode::All => return,
        };
        self.composition = None;
        self.pending_selection
            .as_mut()
            .expect("拖拽选区必须存在进行中的手势")
            .selection = SelectionSet::new(vec![Selection::new(tail, head)]).anchored(&snapshot);
        self.invalidate_autoclose_regions(cx);
        self.selections_did_change(cx);
        self.input_layout = None;
    }

    /// 鼠标松开：把临时选区提交到已确定集合。
    pub(super) fn end_selection(&mut self) {
        self.drag_autoscroll.clear();
        self.drag_autoscroll_task = None;
        self.pending_drag_hit_test = None;
        if let Some(pending) = self.pending_selection.take() {
            self.selections = pending.selection;
        }
    }

    /// 编辑器自身是否正在拖拽选区手势（拖拽滚动的生效守卫：`dragging` 事件是窗口级的，其他面板（如终端）拖拽时编辑器不应滚动）。
    pub(super) fn has_pending_selection(&self) -> bool {
        self.pending_selection.is_some()
    }

    /// 记录拖拽自动滚动的越界意图；实际滚动由 16ms 定时器消费，与拖动事件频率解耦。
    pub(super) fn set_drag_autoscroll(
        &mut self,
        position: Point<Pixels>,
        text_bounds: Bounds<Pixels>,
        line_height: Pixels,
    ) {
        self.drag_autoscroll
            .update(position, text_bounds, line_height);
        if self.pending_drag_hit_test.is_some() {
            self.pending_drag_hit_test = Some(position);
        }
    }

    /// 指针是否已越出正文视口、需要继续自动滚动。
    pub(super) fn drag_autoscroll_active(&self) -> bool {
        self.drag_autoscroll.is_active()
    }

    /// 调度下一次自动滚动 tick；已有 tick 在途时不重复调度。
    pub(super) fn schedule_drag_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.drag_autoscroll_task.is_some() || !self.drag_autoscroll.is_active() {
            return;
        }
        self.drag_autoscroll_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSCROLL_INTERVAL).await;
            let _ = this.update(cx, |this, cx| {
                this.drag_autoscroll_task = None;
                this.drag_autoscroll_tick(cx);
            });
        }));
    }

    fn drag_autoscroll_tick(&mut self, cx: &mut Context<Self>) {
        if !self.has_pending_selection() {
            self.drag_autoscroll.clear();
            return;
        }
        let delta = self.drag_autoscroll.delta();
        if delta == point(Pixels::ZERO, Pixels::ZERO) {
            return;
        }
        if !self.scroll_by(delta, cx) {
            // 已到内容边界：停止自动滚动，避免定时器空转。
            self.drag_autoscroll.clear();
            return;
        }
        self.pending_drag_hit_test = Some(self.drag_autoscroll.position());
        self.schedule_drag_autoscroll(cx);
    }

    /// 新布局生成后解析自动滚动留下的指针位置，再更新唯一的选区状态。
    pub(super) fn resolve_pending_drag_hit_test(
        &mut self,
        layout: &EditorInputLayout,
        cx: &mut Context<Self>,
    ) {
        let Some(position) = self.pending_drag_hit_test.take() else {
            return;
        };
        if self.has_pending_selection()
            && let Some(point) = layout.display_point_for_position(position)
        {
            self.update_selection(point, cx);
        }
    }

    pub(super) fn set_ime_caret_geometry(
        &mut self,
        element_bounds: Bounds<Pixels>,
        caret_bounds: Option<Bounds<Pixels>>,
    ) {
        let Some(caret_bounds) = caret_bounds else {
            return;
        };
        self.pixel_position_of_newest_cursor = Some(point(
            caret_bounds.origin.x - element_bounds.origin.x,
            caret_bounds.origin.y - element_bounds.origin.y,
        ));
        self.last_bounds = Some(element_bounds);
        self.last_line_height = Some(caret_bounds.size.height);
    }

    pub(super) fn prepare_scroll_viewport(
        &mut self,
        viewport_size: gpui::Size<Pixels>,
        content_width: Pixels,
        line_height: Pixels,
        top_inset: Pixels,
        cx: &App,
    ) {
        let display_snapshot = self.display_snapshot(cx).clone();
        self.scroll_manager.update_viewport(
            ScrollViewport::new(
                display_snapshot.line_count(),
                viewport_size.width,
                viewport_size.height,
                content_width,
                line_height,
                top_inset,
            ),
            &display_snapshot,
        );
    }

    pub(super) fn scroll_by(&mut self, delta: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let display_snapshot = self.display_snapshot(cx).clone();
        if self.scroll_manager.scroll_by(delta, &display_snapshot) {
            self.input_layout = None;
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(super) fn filter_scroll_delta(
        &mut self,
        delta: &mut Point<Pixels>,
        touch_phase: TouchPhase,
    ) {
        self.scroll_manager.filter_scroll_delta(delta, touch_phase);
    }

    /// 布局前消费待自动滚动点并应用垂直部分（见 `ScrollManager::apply_pending_autoscroll_vertical`）。
    ///
    /// 目标显示点按当前布局快照解析：软换行宽度在此帧已确定，行号与最终布局一致，避免导航请求在换行重排前固化错误的目标行。
    pub(super) fn apply_pending_autoscroll_vertical(&mut self, cx: &App) -> bool {
        let display_snapshot = self.display_snapshot(cx).clone();
        self.scroll_manager
            .apply_pending_autoscroll_vertical(&display_snapshot)
    }

    /// 布局后做水平自动滚动钳制（见 `ScrollManager::complete_autoscroll_horizontal`）。
    pub(super) fn complete_autoscroll_horizontal(
        &mut self,
        caret_left: Option<Pixels>,
        caret_right: Option<Pixels>,
    ) -> bool {
        self.scroll_manager
            .complete_autoscroll_horizontal(caret_left, caret_right)
    }

    /// 可见区顶部滚动量（像素）。
    pub(super) fn scroll_top(&self) -> Pixels {
        self.scroll_manager.scroll_top()
    }

    /// 可滚动上界（像素）。
    pub(super) fn max_scroll_top(&self) -> Pixels {
        self.scroll_manager.max_scroll_top()
    }

    /// 绝对滚动到指定顶部位置（滚动轴拖动/跳页入口）。
    pub(super) fn scroll_to(&mut self, scroll_top: Pixels, cx: &mut Context<Self>) -> bool {
        let display_snapshot = self.display_snapshot(cx).clone();
        if self.scroll_manager.scroll_to(scroll_top, &display_snapshot) {
            self.input_layout = None;
            cx.notify();
            true
        } else {
            false
        }
    }

    /// 滚动轴 thumb 当前三态。
    pub(super) fn scrollbar_thumb_state(&self) -> ScrollbarThumbState {
        self.scroll_manager.thumb_state()
    }

    /// 置滚动轴 thumb 悬停态。
    pub(super) fn set_scrollbar_thumb_hovered(&mut self, cx: &mut Context<Self>) {
        if self.scroll_manager.set_thumb_hovered() {
            cx.notify();
        }
    }

    /// 置滚动轴 thumb 拖动态。
    pub(super) fn set_scrollbar_thumb_dragged(&mut self, cx: &mut Context<Self>) {
        if self.scroll_manager.set_thumb_dragged() {
            cx.notify();
        }
    }

    /// 复位滚动轴 thumb 为 Idle。
    pub(super) fn reset_scrollbar_thumb_state(&mut self, cx: &mut Context<Self>) {
        if self.scroll_manager.reset_thumb_state() {
            cx.notify();
        }
    }

    fn from_language_buffer(
        language_buffer: Entity<LanguageBuffer>,
        mode: EditorMode,
        cx: &mut Context<Self>,
    ) -> Self {
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(language_buffer, cx));
        Self::new(multi_buffer, mode, cx)
    }

    fn display_tab_size(snapshot: &MultiBufferSnapshot, cx: &App) -> NonZeroUsize {
        if snapshot.is_singleton() {
            snapshot.language_settings().tab.tab_size
        } else {
            SettingsStore::get(cx).tab.tab_size
        }
    }

    fn new(multi_buffer: Entity<MultiBuffer>, mode: EditorMode, cx: &mut Context<Self>) -> Self {
        // 在一次底层 Buffer 更新中建立订阅并取得同版本组合快照，关闭初始化期间的漏读窗口。
        let (multi_buffer_subscription, snapshot) =
            multi_buffer.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
        let last_dirty = snapshot.is_dirty();
        let display_map = cx.new(|cx| {
            let mut map = DisplayMap::new(snapshot.clone(), cx);
            map.set_multi_buffer(multi_buffer.clone(), multi_buffer_subscription, cx);
            map.set_tab_width(Self::display_tab_size(&snapshot, cx), cx);
            map
        });
        let display_snapshot = display_map.update(cx, |map, cx| map.snapshot(cx));
        let initial_selections =
            SelectionSet::default().anchored(display_snapshot.buffer_snapshot());
        cx.subscribe(
            &multi_buffer,
            |editor, _: Entity<MultiBuffer>, event: &MultiBufferEvent, cx| {
                editor.advance_snapshots_for_change(
                    matches!(event, MultiBufferEvent::ProjectionAppended),
                    cx,
                );
                let dirty = editor.is_dirty(cx);
                if editor.last_dirty != dirty {
                    editor.last_dirty = dirty;
                    cx.emit(EditorEvent::DirtyChanged);
                }
                // 组合文档事实统一翻译为编辑器领域事件，消费方不监听通用重绘通知。
                match event {
                    // diff 展开/折叠的唯一重建信号由组合文档发布，Editor 只翻译，不另设生产者。
                    MultiBufferEvent::DiffExpansionChanged => {
                        cx.emit(EditorEvent::DiffHunksExpandedChanged);
                        cx.emit(EditorEvent::DocumentChanged);
                    }
                    MultiBufferEvent::TextChanged
                    | MultiBufferEvent::ProjectionChanged
                    | MultiBufferEvent::ProjectionAppended
                    | MultiBufferEvent::Reparsed(_)
                    | MultiBufferEvent::MetadataChanged => {
                        cx.emit(EditorEvent::DocumentChanged);
                    }
                    MultiBufferEvent::DiffChanged => {}
                }
                cx.notify();
            },
        )
        .detach();
        let settings = SettingsStore::get(cx);
        let cursor_blink = settings.cursor_blink;
        let blink_manager = cx.new(|_| BlinkManager::new(cursor_blink));
        cx.observe(&blink_manager, |_, _, cx| cx.notify()).detach();

        // 换行模式默认来自全局设置，与编辑器模式无关。
        let show_indent_guides = (mode == EditorMode::SingleLine).then_some(false);
        let this = Self {
            multi_buffer,
            last_dirty,
            display_map,
            processed_display_version: display_snapshot.version(),
            mode,
            show_indent_guides,
            active_indent_guides: indent_guides::ActiveIndentGuidesState::default(),
            active_file_block: None,
            next_file_block_id: 0,
            file_display_layout: FileDisplayLayout::Multiple,
            placeholder_display_map: None,
            selections: initial_selections,
            selection_history: SelectionHistory::default(),
            undo_grouping: None,
            structured_selection_history: Vec::new(),
            bracket_pair_cache: None,
            scroll_manager: ScrollManager::default(),
            file_diff_task: None,
            file_git_subscriptions: None,
            diff_hunk_delegate: None,
            drag_autoscroll: DragAutoscroll::default(),
            drag_autoscroll_task: None,
            pending_drag_hit_test: None,
            search: None,
            composition: None,
            input_layout: None,
            pixel_position_of_newest_cursor: None,
            last_bounds: None,
            last_line_height: None,
            focus: cx.focus_handle(),
            blink_manager,
            blink_manager_initialized: false,
            cursor_animation: CursorAnimation::default(),
            cursor_animation_enabled: settings.cursor_animation_enabled,
            soft_wrap: settings.soft_wrap.into(),
            cursor_shape: settings.cursor_shape,
            preferred_line_length: settings.preferred_line_length,
            hovered_diff_hunk: None,
            gutter_hovered: false,
            mouse_select_mode: MouseSelectMode::Character,
            pending_selection: None,
            autoclose_regions: Vec::new(),
            line_width_cache: None,
            scrollbar_marker_state: ScrollbarMarkerState::default(),
        };
        // DisplayMap 是显示投影的唯一权威：它变化后经唯一读取入口推进并刷新滚动模型。
        cx.observe(&this.display_map, |editor, _, cx| {
            editor.advance_snapshots(cx);
            cx.notify();
        })
        .detach();
        // 设置变化时自动跟随。
        cx.observe_global::<SettingsStore>(|editor, cx| {
            let settings = SettingsStore::get(cx);
            editor.soft_wrap = settings.soft_wrap.into();
            editor.cursor_shape = settings.cursor_shape;
            editor.cursor_animation_enabled = settings.cursor_animation_enabled;
            if !editor.cursor_animation_enabled {
                editor.cursor_animation.clear();
            }
            editor.blink_manager.update(cx, |manager, cx| {
                manager.set_blink_enabled(settings.cursor_blink, cx)
            });
            editor.preferred_line_length = settings.preferred_line_length;
            editor.advance_snapshots(cx);
            cx.notify();
        })
        .detach();
        this
    }

    /// 提交一次文本编辑事务的唯一入口。
    ///
    /// 会话模型：入口统一负责会话开启/提交（`start_transaction` / `end_transaction`）、Buffer 通知、编辑后选区锚点映射、SelectionHistory 记录、display_map 同步与搜索重搜（`apply_edit_outcome` 全链路）。
    /// `metadata` 是本次会话的历史元数据（描述与合并策略），由调用方决策并经 `MultiBuffer::edit` 透传到工作区源。
    /// 返回编辑结果供需要事务身份的调用方消费（如 IME 组合会话）；失败时错误已打印、选区已恢复，调用方只需处理自身特判状态。
    pub(super) fn change(
        &mut self,
        before_selections: SelectionSet,
        metadata: TransactionMetadata,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut EditPlan<'_>) -> TextResult<EditOutcome>,
    ) -> TextResult<EditOutcome> {
        let (node_id, outcome) = self.commit_session(before_selections, metadata, cx, f)?;
        self.apply_edit_outcome(node_id, outcome, cx)
    }

    /// 两段式编辑提交：首段提交后读取新快照，再在同一会话内应用第二段编辑。
    ///
    /// 用于必须先观察提交后语法树、再补全结构文本的输入（JSX 标签自动闭合）：
    /// 两段共享同一个历史节点，撤销整体回退。
    pub(super) fn change_with_post_snapshot_edits<F, S>(
        &mut self,
        before_selections: SelectionSet,
        metadata: TransactionMetadata,
        cx: &mut Context<Self>,
        first: F,
        second: S,
    ) -> TextResult<EditOutcome>
    where
        F: FnOnce(&mut EditPlan<'_>) -> TextResult<(EditOutcome, SelectionSet)>,
        S: FnOnce(
            &MultiBufferSnapshot,
            &SelectionSet,
        ) -> TextResult<Option<(Vec<Edit>, SelectionSet)>>,
    {
        let operation = metadata.description().unwrap_or("编辑").to_owned();
        let before_snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        let session_id = self.start_transaction(cx)?;

        let mut plan = EditPlan::new(&before_snapshot);
        let (first_outcome, first_selections) = match first(&mut plan) {
            Ok(planned) => planned,
            Err(error) => {
                self.abort_session(session_id, &before_selections, &operation, &error, cx);
                return Err(error);
            }
        };
        let edits = plan.into_edits();

        let applied = if edits.is_empty() {
            Ok(())
        } else {
            self.multi_buffer
                .update(cx, |buffer, cx| buffer.edit(edits, metadata.clone(), cx))
        };
        self.advance_snapshots(cx);
        if let Err(error) = applied {
            self.abort_session(session_id, &before_selections, &operation, &error, cx);
            return Err(error);
        }

        let post_snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        let after_selections = match second(&post_snapshot, &first_selections) {
            Ok(Some((follow_up_edits, after_selections))) => {
                if !follow_up_edits.is_empty()
                    && let Err(error) = self
                        .multi_buffer
                        .update(cx, |buffer, cx| buffer.edit(follow_up_edits, metadata, cx))
                {
                    self.abort_session(session_id, &before_selections, &operation, &error, cx);
                    return Err(error);
                }
                self.advance_snapshots(cx);
                after_selections
            }
            Ok(None) => first_selections,
            Err(error) => {
                self.abort_session(session_id, &before_selections, &operation, &error, cx);
                return Err(error);
            }
        };

        let node_id = self.end_transaction(cx);
        if node_id != Some(session_id) {
            self.selection_history.remove_transaction(session_id);
        }
        self.apply_selection_change(after_selections, cx);
        self.finish_transaction(node_id, cx);
        Ok(first_outcome)
    }

    /// 两段式编辑在任一段失败时统一收尾：结束空会话、清除选区记录、恢复编辑前选区并报告错误。
    fn abort_session(
        &mut self,
        session_id: TransactionId,
        before_selections: &SelectionSet,
        operation: &str,
        error: &TextError,
        cx: &mut Context<Self>,
    ) {
        self.end_transaction(cx);
        self.selection_history.remove_transaction(session_id);
        cx.emit(EditorEvent::Error(format!("{operation}失败：{error:#}")));
        self.apply_selection_change(before_selections.clone(), cx);
    }

    /// 编辑后选区由闭包按编辑语义重算的变体（删除、剪切、行移动、输入等特判场景）。
    pub(super) fn change_with_after(
        &mut self,
        before_selections: SelectionSet,
        metadata: TransactionMetadata,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut EditPlan<'_>) -> TextResult<(EditOutcome, SelectionSet)>,
    ) -> TextResult<(EditOutcome, SelectionSet)> {
        let (node_id, outcome) = self.commit_session(before_selections, metadata, cx, f)?;
        self.apply_edit_outcome_with_after(node_id, outcome, cx)
    }

    /// 需要读取提交后投影才能确定选区的编辑变体。
    ///
    /// 行移动等操作的目标行只在源 Buffer 提交后才是权威坐标；
    /// 这里保持「计划 → 直接写入 MultiBuffer → 读取当前快照 → 选区落位」的一条路径，不为此创建临时文本快照。
    pub(super) fn change_with_after_post<P>(
        &mut self,
        before_selections: SelectionSet,
        metadata: TransactionMetadata,
        cx: &mut Context<Self>,
        plan: impl FnOnce(&mut EditPlan<'_>) -> TextResult<(EditOutcome, P)>,
        after: impl FnOnce(P, &MultiBufferSnapshot) -> TextResult<SelectionSet>,
    ) -> TextResult<(EditOutcome, SelectionSet)> {
        let (node_id, (outcome, post_state)) =
            self.commit_session(before_selections, metadata, cx, plan)?;
        let snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        let after_selections = after(post_state, &snapshot)?;
        self.apply_edit_outcome_with_after(node_id, (outcome, after_selections), cx)
    }

    /// 会话化编辑的共享骨架：开启会话并记录 undo 选区（事务开始时记录）→ 闭包编辑（统一 Buffer 通知）→ 提交会话，返回 (节点身份, 编辑结果)。
    ///
    /// 会话元数据（描述与合并策略）由调用方决策，随 `MultiBuffer::edit` 透传到工作区源的历史；
    /// 编辑失败时结束空会话（不产生历史节点）、恢复编辑前选区并回传错误；合并进前节点时清理会话自身的孤儿选区记录。
    fn commit_session<T>(
        &mut self,
        before_selections: SelectionSet,
        metadata: TransactionMetadata,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut EditPlan<'_>) -> TextResult<T>,
    ) -> TextResult<(Option<TransactionId>, T)> {
        let operation = metadata.description().unwrap_or("编辑").to_owned();
        // 编辑前快照是本次事务的局部输入，不进入 Editor 长期状态。
        let before_snapshot = self.display_snapshot(cx).buffer_snapshot().clone();
        let session_id = self.start_transaction(cx)?;
        let mut plan = EditPlan::new(&before_snapshot);
        let outcome = match f(&mut plan) {
            Ok(outcome) => outcome,
            Err(error) => {
                self.end_transaction(cx);
                self.selection_history.remove_transaction(session_id);
                cx.emit(EditorEvent::Error(format!("{operation}失败：{error:#}")));
                self.apply_selection_change(before_selections.clone(), cx);
                return Err(error);
            }
        };
        let edits = plan.into_edits();
        // 编辑映射与提交可能失败（如命中只读 excerpt）：失败必须结束空会话并恢复编辑前选区，否则事务残留会阻塞后续所有编辑。
        let applied = (|| -> TextResult<()> {
            if edits.is_empty() {
                return Ok(());
            }
            self.multi_buffer
                .update(cx, |buffer, cx| buffer.edit(edits, metadata, cx))
        })();
        self.advance_snapshots(cx);
        if let Err(error) = applied {
            self.end_transaction(cx);
            self.selection_history.remove_transaction(session_id);
            cx.emit(EditorEvent::Error(format!("{operation}失败：{error:#}")));
            self.apply_selection_change(before_selections.clone(), cx);
            return Err(error);
        }
        let node_id = self.end_transaction(cx);
        if node_id != Some(session_id) {
            self.selection_history.remove_transaction(session_id);
        }
        Ok((node_id, outcome))
    }

    /// 选择历史预算由文本层编辑日志窗口派生，二者同宽才能保证撤销/重做时文本与选区一起恢复。
    ///
    /// 组合文档取首个源缓冲区的配置；无单源（纯组合）时用文本层默认预算。
    fn selection_history_budget(&self, cx: &App) -> usize {
        self.multi_buffer
            .read(cx)
            .singleton_source()
            .map(|source| {
                source
                    .read(cx)
                    .text_snapshot()
                    .config()
                    .large_file
                    .max_edit_history_entries
            })
            .unwrap_or_else(|| BufferConfig::default().large_file.max_edit_history_entries)
    }

    /// 开启编辑会话并记录 undo 选区。
    ///
    /// Editor 不嵌套会话：zcv-text 会话已开启时视为内部错误。
    fn start_transaction(&mut self, cx: &mut Context<Self>) -> TextResult<TransactionId> {
        let transaction_id = self
            .multi_buffer
            .update(cx, |buffer, cx| buffer.start_transaction(cx))?;
        // 历史记录存源锚点：撤销/重做后 diff 投影可异步重建，选区不依赖重建时机。
        let max_entries = self.selection_history_budget(cx);
        self.selection_history.insert_transaction(
            transaction_id,
            self.anchored_selections(),
            max_entries,
        );
        Ok(transaction_id)
    }

    /// 提交编辑会话；会话内无编辑时返回 `None`（编辑失败路径）。
    fn end_transaction(&mut self, cx: &mut Context<Self>) -> Option<TransactionId> {
        self.multi_buffer
            .update(cx, |buffer, cx| buffer.end_transaction(cx))
    }

    /// 编辑事务结果落位：自动闭合区域推进、redo 选区记录与事件发布。
    ///
    /// 选区以源锚点为单一数据源，编辑后按当前快照解析即自动跟随，不再经 PositionMap 重映射。
    /// 只有 `end_transaction` 返回真实事务身份时才发布 `Edited`；空事务只收尾不发布。
    fn apply_edit_outcome(
        &mut self,
        transaction_id: Option<TransactionId>,
        outcome: EditOutcome,
        cx: &mut Context<Self>,
    ) -> TextResult<EditOutcome> {
        self.finish_transaction(transaction_id, cx);
        Ok(outcome)
    }

    /// 行移动等特判场景：编辑后选区由闭包按行语义重算（「编辑后、重建前」投影坐标），直接锚定落位。
    fn apply_edit_outcome_with_after(
        &mut self,
        transaction_id: Option<TransactionId>,
        outcome: (EditOutcome, SelectionSet),
        cx: &mut Context<Self>,
    ) -> TextResult<(EditOutcome, SelectionSet)> {
        let (outcome, after_selections) = outcome;
        // 编辑后投影坐标直接在当前快照锚定为源锚点；投影重建不改变源，随后解析即忠实落位。
        self.apply_selection_change(after_selections, cx);
        self.finish_transaction(transaction_id, cx);
        Ok((outcome, self.resolved_selections(cx)))
    }

    /// 事务收尾：记录 redo 选区、结束编辑态，并在有真实事务身份时发布唯一编辑事件。
    fn finish_transaction(
        &mut self,
        transaction_id: Option<TransactionId>,
        cx: &mut Context<Self>,
    ) {
        let redo_selections = self.anchored_selections();
        let resolved = self.resolved_selections(cx);
        let snapshot = self.text_snapshot(cx);
        if let Some(transaction_id) = transaction_id
            && let Some(transaction) = self.selection_history.transaction_mut(transaction_id)
        {
            // 事务结束时记录 redo 选区（源锚点）。
            transaction.set_redo(redo_selections);
            transaction.set_redo_source_points(&resolved, &snapshot);
        }
        self.finish_edit(cx);
        if let Some(transaction_id) = transaction_id {
            cx.emit(EditorEvent::Edited { transaction_id });
        }
    }

    fn finish_edit(&mut self, cx: &mut Context<Self>) {
        self.structured_selection_history.clear();
        self.pending_selection = None;
        self.request_autoscroll(cx);
        self.input_layout = None;
        self.blink_manager.update(cx, |blink, cx| {
            blink.pause_blinking(cx);
        });
        cx.notify();
    }

    fn move_selections(
        &mut self,
        direction: MovementDirection,
        motion: impl Into<Motion>,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let motion = motion.into();
        let selections = self.resolved_selections(cx);
        let display_snapshot = self.display_snapshot(cx);
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let base_run = TextRun {
            len: 0,
            font: text_style.font(),
            color: text_style.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let primary_index = selections.primary_index();
        let outcome = selections
            .as_slice()
            .iter()
            .copied()
            .map(|selection| {
                // 非空选区按方向键移动时折叠到选区边缘：左右落在选区两端，上下从两端出发；
                // 词移动、行首尾等仍从 head 出发。
                let base = if extend || selection.is_caret() {
                    selection.head()
                } else {
                    match motion {
                        // 左右方向键与单行上下移动：从选区两端出发。
                        Motion::ByUnit(MovementUnit::Grapheme) | Motion::LineStep => {
                            match direction {
                                MovementDirection::Previous => selection.start(),
                                MovementDirection::Next => selection.end(),
                            }
                        }
                        // 翻页从选区底端出发（move_page_up/down 都基于 end）。
                        Motion::PageStep(_) => selection.end(),
                        _ => selection.head(),
                    }
                };
                // 垂直移动本次使用的目标像素横坐标；移动后持久化到选区。
                let mut vertical_goal: Option<f64> = None;
                let new_head = match motion {
                    Motion::ByUnit(unit) => {
                        // 左右方向键（grapheme 级）移动非空选区：折叠到选区端，不移动。
                        if !extend && !selection.is_caret() && unit == MovementUnit::Grapheme {
                            return Ok(Selection::caret(base).with_goal(None));
                        }
                        // 软换行模式下行首/行尾按显示行边界移动，其余单位走文本边界。
                        if unit == MovementUnit::LineEdge && self.display_snapshot(cx).is_wrapped()
                        {
                            let head = selection.head();
                            return match direction {
                                MovementDirection::Previous => self
                                    .display_snapshot(cx)
                                    .beginning_of_row(head)
                                    .map_err(|error| TextError::InvariantViolation {
                                        location: "Editor::move_selections",
                                        detail: error.to_string(),
                                    }),
                                MovementDirection::Next => self
                                    .display_snapshot(cx)
                                    .end_of_row(head)
                                    .map_err(|error| TextError::InvariantViolation {
                                        location: "Editor::move_selections",
                                        detail: error.to_string(),
                                    }),
                            }
                            .map(|new_head| {
                                // 行内水平移动清除垂直移动遗留的像素目标。
                                (if extend {
                                    selection.with_head(new_head)
                                } else {
                                    Selection::caret(new_head)
                                })
                                .with_goal(None)
                            });
                        }
                        self.display_snapshot(cx)
                            .move_offset(base, direction, unit)?
                    }
                    Motion::LineStep | Motion::PageStep(_) => {
                        let row_step = match motion {
                            Motion::PageStep(row_step) => row_step,
                            _ => 1,
                        };
                        let point =
                            display_snapshot
                                .offset_to_display_point(base)
                                .map_err(|error| TextError::InvariantViolation {
                                    location: "Editor::move_selections",
                                    detail: error.to_string(),
                                })?;
                        // 持久目标是塑形后的像素 x，而非显示列。
                        let goal_x = match selection.goal() {
                            Some(x) => px(x as f32),
                            None => display_snapshot
                                .x_for_display_point(
                                    point,
                                    window.text_system(),
                                    font_size,
                                    &base_run,
                                    cx,
                                )
                                .ok_or_else(|| TextError::InvariantViolation {
                                    location: "Editor::move_selections",
                                    detail: "无法测量当前显示行".into(),
                                })?,
                        };
                        let goal = f64::from(f32::from(goal_x));
                        vertical_goal = Some(goal);
                        let last_row = display_snapshot.line_count().saturating_sub(1);
                        if direction == MovementDirection::Previous
                            && point.row() == DisplayRow::ZERO
                        {
                            return Ok(if extend {
                                selection
                                    .with_head(MultiBufferOffset::ZERO)
                                    .with_goal(Some(goal))
                            } else {
                                Selection::caret(MultiBufferOffset::ZERO).with_goal(Some(goal))
                            });
                        }
                        if direction == MovementDirection::Next && point.row().get() >= last_row {
                            let new_head = self.display_snapshot(cx).buffer_snapshot().len_bytes();
                            return Ok(if extend {
                                selection.with_head(new_head).with_goal(Some(goal))
                            } else {
                                Selection::caret(new_head).with_goal(Some(goal))
                            });
                        }
                        let target_row = match direction {
                            MovementDirection::Previous => {
                                point.row().get().saturating_sub(row_step)
                            }
                            MovementDirection::Next => {
                                point.row().get().saturating_add(row_step).min(last_row)
                            }
                        };
                        let fold_bias = match direction {
                            MovementDirection::Previous => FoldBias::Left,
                            MovementDirection::Next => FoldBias::Right,
                        };
                        let target_row = DisplayRow::new(target_row);
                        let target_column = display_snapshot
                            .display_column_for_x(
                                target_row,
                                goal_x,
                                window.text_system(),
                                font_size,
                                &base_run,
                                cx,
                            )
                            .ok_or_else(|| TextError::InvariantViolation {
                                location: "Editor::move_selections",
                                detail: "无法测量目标显示行".into(),
                            })?;
                        display_snapshot
                            .display_point_to_offset_with_bias(
                                DisplayPoint::new(target_row, target_column),
                                fold_bias,
                            )
                            .map_err(|error| TextError::InvariantViolation {
                                location: "Editor::move_selections",
                                detail: error.to_string(),
                            })?
                    }
                    Motion::DocumentEdge => match direction {
                        MovementDirection::Previous => MultiBufferOffset::ZERO,
                        MovementDirection::Next => {
                            self.display_snapshot(cx).buffer_snapshot().len_bytes()
                        }
                    },
                };
                // 垂直移动保留目标像素 x（即使被行尾钳制）；其余移动清除 goal。
                Ok((if extend {
                    selection.with_head(new_head)
                } else {
                    Selection::caret(new_head)
                })
                .with_goal(vertical_goal))
            })
            .collect::<TextResult<Vec<_>>>()
            .map(|selections| SelectionSet::new_with_primary(selections, primary_index));
        match outcome {
            Ok(selections) => {
                // 普通光标移动结束结构化选择扩展链，避免下次收缩跳回移动前选区。
                self.change_selections(selections, cx);
                if matches!(motion, Motion::PageStep(_)) {
                    let display_snapshot = self.display_snapshot(cx).clone();
                    self.scroll_manager
                        .scroll_page(direction == MovementDirection::Next, &display_snapshot);
                }
                self.request_autoscroll(cx);
                self.input_layout = None;
                cx.notify();
            }
            Err(error) => cx.emit(EditorEvent::Error(format!("选区移动失败：{error:#}"))),
        }
    }

    fn request_autoscroll(&mut self, cx: &App) {
        let head = self.resolved_selections(cx).primary().head();
        let anchor = self
            .display_snapshot(cx)
            .buffer_snapshot()
            .anchor_at(head, Affinity::After);
        self.scroll_manager.request_autoscroll(anchor);
    }

    /// 导航跳转定位：把光标行固定在视口顶部下方指定行数。
    pub(super) fn request_scroll_to_top(&mut self, offset_rows: usize, cx: &App) {
        let head = self.resolved_selections(cx).primary().head();
        let anchor = self
            .display_snapshot(cx)
            .buffer_snapshot()
            .anchor_at(head, Affinity::After);
        self.scroll_manager
            .request_scroll_to_top(anchor, offset_rows);
    }

    /// 当前视口顶部源码锚点，供源码/预览滚动交接读取。
    pub(crate) fn scroll_anchor_multibuffer(&self) -> MultiBufferAnchor {
        self.scroll_manager.scroll_anchor()
    }

    /// 按源码锚点揭示位置，不改动选择。
    pub(crate) fn reveal_scroll_anchor(
        &mut self,
        anchor: MultiBufferAnchor,
        cx: &mut Context<Self>,
    ) {
        self.scroll_manager.request_scroll_to_top(anchor, 0);
        cx.notify();
    }

    /// 显示投影推进入口。
    ///
    /// DisplayMap 是显示投影的唯一推进者；Editor 只驱动它同步，不保存第二份显示快照。
    /// 模型事件、编辑提交与结构重建都只经此入口；
    /// 选区以源锚点保存，解析时直接读 DisplayMap 持有的快照，不需要逐状态重映射。
    fn advance_snapshots(&mut self, cx: &mut Context<Self>) {
        self.advance_snapshots_for_change(false, cx);
    }

    fn advance_snapshots_for_change(&mut self, projection_appended: bool, cx: &mut Context<Self>) {
        // 单文件用该语言的 tab_size，组合文档用全局 tab_size；与显示投影一致。
        self.display_map.update(cx, |map, cx| {
            let snapshot = map.snapshot(cx);
            let tab_width = Self::display_tab_size(snapshot.buffer_snapshot(), cx);
            map.set_tab_width(tab_width, cx);
        });
        let snapshot = self.display_snapshot(cx);
        if snapshot.version() != self.processed_display_version {
            if !projection_appended || !self.search.as_ref().is_some_and(EditorSearch::is_external)
            {
                self.research_after_edit(cx);
            }
            self.scrollbar_marker_state.invalidate();
            let snapshot = self.display_snapshot(cx);
            self.scroll_manager.refresh(&snapshot);
            self.processed_display_version = snapshot.version();
        }
        // 搜索命中是独立于显示拓扑的装饰输入：查询、清空或活动匹配变化时
        // 显示版本可能不变，但装饰必须同步，否则高亮与滚动条标记会陈旧。
        self.sync_search_decorations(cx);
    }

    /// 把 Editor 拥有的匹配锚点解析结果交给显示链投影；输入未变化时 DisplayMap 快速返回。
    fn sync_search_decorations(&mut self, cx: &mut Context<Self>) {
        let search = self
            .search
            .as_ref()
            .and_then(EditorSearch::decoration_input);
        self.display_map
            .update(cx, |map, cx| map.set_search_decorations(search, cx));
    }

    pub(super) fn handle_unfold_all(
        &mut self,
        _: &UnfoldAll,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.unfold_all_ranges(cx);
    }

    /// 展开全部折叠。
    fn unfold_all_ranges(&mut self, cx: &mut Context<Self>) {
        let line_count = self.display_snapshot(cx).buffer_snapshot().line_count();
        if let Ok(line_range) = LineRange::new(Line::ZERO, Line::new(line_count))
            && let Err(error) = self
                .display_map
                .update(cx, |map, cx| map.unfold_lines(line_range, cx))
        {
            cx.emit(EditorEvent::Error(format!("展开折叠失败：{error:#}")));
        }
        self.advance_snapshots(cx);
        cx.notify();
    }

    pub(super) fn handle_move_left(
        &mut self,
        _: &MoveLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::Grapheme,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_right(
        &mut self,
        _: &MoveRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::Grapheme,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_up(
        &mut self,
        _: &MoveUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        self.move_selections(
            MovementDirection::Previous,
            Motion::LineStep,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_down(
        &mut self,
        _: &MoveDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        self.move_selections(MovementDirection::Next, Motion::LineStep, false, window, cx);
    }

    pub(super) fn handle_move_to_previous_word(
        &mut self,
        _: &MoveToPreviousWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::Word,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_to_next_word(
        &mut self,
        _: &MoveToNextWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::Word,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_to_beginning_of_line(
        &mut self,
        _: &MoveToBeginningOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::LineEdge,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_to_end_of_line(
        &mut self,
        _: &MoveToEndOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::LineEdge,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_to_beginning(
        &mut self,
        _: &MoveToBeginning,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        self.move_selections(
            MovementDirection::Previous,
            Motion::DocumentEdge,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_to_end(
        &mut self,
        _: &MoveToEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        self.move_selections(
            MovementDirection::Next,
            Motion::DocumentEdge,
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_page_up(
        &mut self,
        _: &MovePageUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        let Some(row_count) = self.scroll_manager.page_row_count() else {
            return;
        };
        self.move_selections(
            MovementDirection::Previous,
            Motion::PageStep(row_count),
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_move_page_down(
        &mut self,
        _: &MovePageDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.propagate_if_single_line(cx) {
            return;
        }
        let Some(row_count) = self.scroll_manager.page_row_count() else {
            return;
        };
        self.move_selections(
            MovementDirection::Next,
            Motion::PageStep(row_count),
            false,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_left(
        &mut self,
        _: &SelectLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::Grapheme,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_right(
        &mut self,
        _: &SelectRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::Grapheme,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_up(
        &mut self,
        _: &SelectUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            Motion::LineStep,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_down(
        &mut self,
        _: &SelectDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(MovementDirection::Next, Motion::LineStep, true, window, cx);
    }

    pub(super) fn handle_select_to_previous_word(
        &mut self,
        _: &SelectToPreviousWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::Word,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_to_next_word(
        &mut self,
        _: &SelectToNextWord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::Word,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_to_beginning_of_line(
        &mut self,
        _: &SelectToBeginningOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            MovementUnit::LineEdge,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_to_end_of_line(
        &mut self,
        _: &SelectToEndOfLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            MovementUnit::LineEdge,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_to_beginning(
        &mut self,
        _: &SelectToBeginning,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Previous,
            Motion::DocumentEdge,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_to_end(
        &mut self,
        _: &SelectToEnd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_selections(
            MovementDirection::Next,
            Motion::DocumentEdge,
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_page_up(
        &mut self,
        _: &SelectPageUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row_count) = self.scroll_manager.page_row_count() else {
            return;
        };
        self.move_selections(
            MovementDirection::Previous,
            Motion::PageStep(row_count),
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_page_down(
        &mut self,
        _: &SelectPageDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row_count) = self.scroll_manager.page_row_count() else {
            return;
        };
        self.move_selections(
            MovementDirection::Next,
            Motion::PageStep(row_count),
            true,
            window,
            cx,
        );
    }

    pub(super) fn handle_select_all(
        &mut self,
        _: &SelectAll,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = self.display_snapshot(cx).buffer_snapshot().len_bytes();
        self.change_selections(
            SelectionSet::new(vec![Selection::new(MultiBufferOffset::ZERO, end)]),
            cx,
        );
    }

    pub(super) fn handle_select_larger_syntax_node(
        &mut self,
        _: &SelectLargerSyntaxNode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.resolved_selections(cx);
        let expanded = current
            .as_slice()
            .iter()
            .map(|selection| {
                let range = selection.start().get()..selection.end().get();
                self.display_snapshot(cx)
                    .ancestor_range(range)
                    .map(|range| {
                        Selection::new(
                            MultiBufferOffset::new(range.start),
                            MultiBufferOffset::new(range.end),
                        )
                    })
                    .unwrap_or(*selection)
            })
            .collect();
        let expanded = SelectionSet::new_with_primary(expanded, current.primary_index());
        if expanded == current {
            return;
        }
        self.structured_selection_history
            .push(self.anchored_selections());
        self.apply_selection_change(expanded, cx);
    }

    pub(super) fn handle_select_smaller_syntax_node(
        &mut self,
        _: &SelectSmallerSyntaxNode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(previous) = self.structured_selection_history.pop() else {
            return;
        };
        self.restore_anchored_selections(previous, cx);
    }

    /// 键位上下文：Editor 标识 + mode 标签。
    /// keymap 据此按模式选择绑定（如 `Editor && mode == full`），输入框类编辑器（single_line/auto_height）不占用 enter/tab 等键位。
    fn key_context(&self, cx: &Context<Self>) -> KeyContext {
        let mut context = KeyContext::new_with_defaults(cx.platform_info().os);
        context.add("Editor");
        context.set(
            "mode",
            match self.mode {
                EditorMode::SingleLine => "single_line",
                EditorMode::AutoHeight { .. } => "auto_height",
                EditorMode::Full => "full",
            },
        );
        context
    }
}

fn layout_line_width(
    display_snapshot: &DisplaySnapshot,
    row: DisplayRow,
    font: &Font,
    font_size: Pixels,
    window: &mut Window,
) -> Pixels {
    // 显示 chunk 已是无行终止符的单行内容：
    // 逐行消费，不再物化整条投影行后由调用方剥离终止符。
    let mut chunks = display_snapshot.chunks(
        row..DisplayRow::new(row.get() + 1),
        HighlightStyles::default(),
        None,
    );
    let mut text = String::new();
    chunks.for_each_row(|event| {
        if let DisplayRowEvent::Text { chunks, .. } = event {
            for chunk in chunks {
                text.push_str(chunk.text);
            }
        }
    });
    let text_style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: text_style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.into(), font_size, &[run], None)
        .width
}

impl EventEmitter<EditorEvent> for Editor {}

impl gpui::Focusable for Editor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 首次渲染时注册焦点事件（构造函数中没有 Window）
        if !self.blink_manager_initialized {
            cx.on_focus(&self.focus, window, |editor, window, cx| {
                editor.sync_cursor_blinking(window, cx);
            })
            .detach();
            cx.on_blur(&self.focus, window, |editor, window, cx| {
                editor.sync_cursor_blinking(window, cx);
            })
            .detach();
            cx.observe_window_activation(window, |editor, window, cx| {
                editor.sync_cursor_blinking(window, cx);
            })
            .detach();
            self.blink_manager_initialized = true;
        }

        // 弥补焦点或窗口激活先于首次 render 到达的时序缺口。
        self.sync_cursor_blinking(window, cx);

        // 普通 SingleLine / AutoHeight 用于搜索框等 UI 场景，应使用 UI 排版。
        let type_scale = typography_for_window(window, cx);
        let (font, text_size, line_height) = if self.mode == EditorMode::Full {
            (
                typography::content_font(),
                type_scale.content_size(),
                type_scale.content_line(),
            )
        } else {
            (
                typography::ui_font(),
                type_scale.ui_size(),
                type_scale.ui_line(),
            )
        };
        let visible_lines = match self.mode {
            EditorMode::SingleLine => Some(1),
            EditorMode::AutoHeight {
                min_lines,
                max_lines,
            } => {
                let line_count = self.display_snapshot(cx).line_count().max(min_lines);
                Some(max_lines.map_or(line_count, |maximum| line_count.min(maximum)))
            }
            EditorMode::Full => None,
        };

        let colors = *color::current(cx);
        EditorElement::register_actions(
            div()
                .track_focus(&self.focus)
                .key_context(self.key_context(cx))
                .tab_index(0)
                .cursor(CursorStyle::IBeam)
                .w_full()
                .when_some(visible_lines, |element, lines| {
                    element.h(line_height * lines)
                })
                .when(visible_lines.is_none(), |element| element.flex_1().h_full())
                .overflow_hidden()
                .font(font)
                .text_size(text_size)
                .line_height(line_height)
                .text_color(colors.text)
                .relative(),
            cx,
        )
        .child(EditorElement::new(cx.entity()))
        .into_any_element()
    }
}

#[cfg(test)]
#[path = "test/selection_edit_tests.rs"]
mod selection_edit_tests;

#[cfg(test)]
#[path = "test/auto_pair_tests.rs"]
mod auto_pair_tests;

#[cfg(test)]
#[path = "test/jsx_tag_tests.rs"]
mod jsx_tag_tests;

#[cfg(test)]
#[path = "test/language_input_tests.rs"]
mod language_input_tests;

#[cfg(test)]
#[path = "test/search_tests.rs"]
mod search_tests;

mod editing;
mod file_blocks;
mod file_display;
mod input;

use input::AutocloseRegion;
/// 输入法组合会话与展示快照（element 渲染 marked ranges 用）。
pub(super) use input::EditorComposition;
pub(super) use presentation::EditorPresentation;

#[cfg(test)]
#[path = "test/common.rs"]
mod common;

#[cfg(test)]
#[path = "test/actions_tests.rs"]
mod actions_tests;

#[cfg(test)]
#[path = "test/ime_tests.rs"]
mod ime_tests;

#[cfg(test)]
#[path = "test/display_tests.rs"]
mod display_tests;

#[cfg(test)]
#[path = "test/scroll_tests.rs"]
mod scroll_tests;

#[cfg(test)]
#[path = "test/mouse_selection_tests.rs"]
mod mouse_selection_tests;

#[cfg(test)]
#[path = "test/word_scope_tests.rs"]
mod word_scope_tests;

#[cfg(test)]
#[path = "test/cursor_activation_tests.rs"]
mod cursor_activation_tests;

#[cfg(test)]
#[path = "test/conflict_hunk_tests.rs"]
mod conflict_hunk_tests;

/// 编辑事务元数据（供编辑命令与输入共用）。
pub(super) fn edit_metadata(description: &'static str) -> TransactionMetadata {
    TransactionMetadata::new(TransactionSource::Programmatic).with_description(description)
}
