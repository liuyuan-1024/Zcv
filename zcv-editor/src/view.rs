//! Editor View 的跨帧状态与交互。

use std::{
    cell::RefCell,
    collections::BTreeSet,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Font,
    IntoElement, KeyContext, Pixels, Point, Render, Styled, Subscription, Task, TextRun,
    TouchPhase, WeakEntity, Window, div, point, prelude::*, px,
};
use zcv_actions::{
    AddAnnotation, Backspace, Copy, Cut, Delete, DeleteToBeginningOfLine, DeleteToEndOfLine,
    DeleteToNextWordEnd, DeleteToPreviousWordStart, DeployDocumentFind, DeployDocumentReplace,
    Indent, Newline, OpenExcerpts, Outdent, Paste, Redo, SelectAll, ToggleComments, Undo,
    UnfoldAll,
};
#[cfg(test)]
use zcv_actions::{
    MoveDown, MoveLeft, MovePageDown, MovePageUp, MoveRight, MoveToBeginning, MoveToEnd,
    MoveToEndOfLine, MoveToNextWord, MoveToPreviousWord, MoveUp, SelectPageDown, SelectPageUp,
    SelectRight, SelectToBeginning, SelectToEnd, SelectToNextWord,
};
use zcv_language::{AutoClosePair, BracketPair, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{
    DiffExcerptRanges, DiffFile, ExcerptLocation, MultiBuffer, MultiBufferAnchor, MultiBufferEvent,
    MultiBufferOffset, MultiBufferSnapshot, PathOrder,
};
use zcv_settings::{CursorShape, SettingsStore, SoftWrapMode};
use zcv_text::{
    Affinity, Buffer, BufferConfig, BufferId, BufferVersion, Line, LineRange, LogicalColumn,
    Position, TextError, TextResult, TransactionId, TransactionMergePolicy, TransactionMetadata,
    TransactionSource,
};
use zcv_theme::{color, typography};
use zcv_ui::{
    BlinkManager, ContextMenu, ContextMenuEntry, ContextMenuHost, DragAutoscroll, ScrollableHandle,
    Scrollbar,
};
use zcv_workspace::{ResolvedFilePath, append_path_menu_entries, typography_for_window};

use crate::scrollbar::{ScrollbarMarker, ScrollbarMarkerState};

use super::{
    cursor_animation::{CursorAnimation, CursorViewport},
    display_map::{
        ChunkRendererId, DisplayBias, DisplayMap, DisplayPoint, DisplayRow, DisplayRowEvent,
        DisplaySnapshot, EditorHunk, FoldPlaceholder, HighlightStyles, HunkControlTarget,
    },
    element::{EditorElement, EditorFrameCache, EditorInputLayout},
    file_display::FileDisplayLayout,
    scroll::{
        OverscrollBehavior, ScrollManager, ScrollPolicy, ScrollViewport, ScrollbarThumbState,
    },
    selection::{
        EditOutcome, EditPlan, Selection, SelectionHistory, SelectionSet, replace_selections,
    },
};

mod annotations;
mod comments;
mod editing;
mod file_blocks;
mod file_display;
mod git_diff;
mod indent_guides;
mod input;
mod jsx_tag_auto_close;
mod mouse;
mod navigation;
mod presentation;
mod scroll;
mod search;
mod syntax;

use input::AutocloseRegion;
use mouse::{MouseSelectMode, PendingSelection};
use scroll::LineWidthCache;

/// 输入法组合会话与展示快照（element 渲染 marked ranges 用）。
pub(super) use input::EditorComposition;

pub(super) use presentation::EditorPresentation;

pub(crate) use annotations::{AnnotationNavigationScope, AnnotationSummary};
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
    /// 单文件编辑器关联的磁盘文件已被删除。
    FileDeleted,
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
    /// 用户主动滚动导致视口位置发生变化（光标自动滚动与被动同步不发射）。
    Scrolled,
    /// 用户主动操作失败，由宿主工作区负责展示。
    Error(String),
}

/// 源文件中未投影的行，零起始、右端不含。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExcerptGap {
    pub start: usize,
    pub end: usize,
    pub total: usize,
}

/// Editor 负责把控件定位到 hunk 右上角，具体按钮与操作由宿主视图提供。
pub trait DiffHunkDelegate {
    fn render_excerpt_controls(
        &self,
        _excerpt: &zcv_multi_buffer::ExcerptSnapshot,
        _gap: ExcerptGap,
        _row: usize,
        _snapshot: &MultiBufferSnapshot,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    fn render_hunk_controls(
        &self,
        _target: &HunkControlTarget,
        _row: usize,
        _line_height: Pixels,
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

    /// 文件头右侧扩展控件（紧邻「打开文件」按钮左侧）。
    fn render_file_header_end_controls(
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

/// 当前帧文本目标与光标的渲染状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CursorState {
    /// 不在真实文本上（如非文本文件块）：不渲染选区、光标与当前行高亮。
    NoTextTarget,
    /// 在真实文本上但未聚焦或窗口失活：保留非空选区高亮，不显示光标与当前行高亮。
    Unfocused,
    /// 存在活动光标但当前处于闪烁熄灭期：保留当前行高亮与光标动画，本帧不绘制 caret。
    BlinkedOff,
    /// 存在活动光标且本帧可见。
    Visible,
}

/// 一帧渲染使用的只读编辑器快照。
///
/// 聚合显示快照、占位显示快照、滚动锚点与显示选项；
/// 渲染层从同一份快照读取，不在布局过程中分别读取 `Editor` 字段。
/// 可丢弃、可重建，不是新的文档模型；由 [`Editor::snapshot`] 按当前帧派生。
#[derive(Clone)]
pub struct EditorSnapshot {
    display_snapshot: DisplaySnapshot,
    placeholder_display_snapshot: Option<DisplaySnapshot>,
    mode: EditorMode,
    shows_gutter: bool,
    soft_wrap: SoftWrap,
    preferred_line_length: usize,
    scroll_anchor: DisplayPoint,
    scroll_offset: Point<Pixels>,
    cursor_state: CursorState,
}

impl EditorSnapshot {
    pub(crate) fn display_snapshot(&self) -> &DisplaySnapshot {
        &self.display_snapshot
    }

    pub(crate) fn placeholder_display_snapshot(&self) -> Option<&DisplaySnapshot> {
        self.placeholder_display_snapshot.as_ref()
    }

    pub fn mode(&self) -> &EditorMode {
        &self.mode
    }

    pub(crate) fn shows_gutter(&self) -> bool {
        self.shows_gutter
    }

    pub fn soft_wrap(&self) -> SoftWrap {
        self.soft_wrap
    }

    pub fn preferred_line_length(&self) -> usize {
        self.preferred_line_length
    }

    pub(crate) fn scroll_anchor(&self) -> DisplayPoint {
        self.scroll_anchor
    }

    pub(crate) fn scroll_offset(&self) -> Point<Pixels> {
        self.scroll_offset
    }

    /// 当前帧交互目标是否落在真实文本上。
    pub(crate) fn has_active_text_target(&self) -> bool {
        self.cursor_state != CursorState::NoTextTarget
    }

    /// 当前帧是否存在活动光标（与闪烁周期无关）。
    pub(crate) fn has_cursor(&self) -> bool {
        matches!(
            self.cursor_state,
            CursorState::BlinkedOff | CursorState::Visible
        )
    }

    /// 当前帧是否应绘制光标。
    pub(crate) fn show_cursor(&self) -> bool {
        self.cursor_state == CursorState::Visible
    }

    /// 返回可见范围内应高亮的当前逻辑行集合；与活动光标强绑定，无光标时为空。
    pub(crate) fn active_lines_in_range(
        &self,
        selections: &SelectionSet,
        visible: Option<&Range<Line>>,
    ) -> BTreeSet<Line> {
        if !self.has_cursor() {
            return BTreeSet::new();
        }
        let Some(visible) = visible else {
            return BTreeSet::new();
        };
        let snapshot = self.display_snapshot.buffer_snapshot();
        let mut lines = BTreeSet::new();
        for selection in selections.as_slice() {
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
        lines
    }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorMode {
    SingleLine,
    AutoHeight {
        min_lines: usize,
        max_lines: Option<usize>,
    },
    Full,
}

#[derive(Clone)]
struct EditorScrollHandle(WeakEntity<Editor>);

impl ScrollableHandle for EditorScrollHandle {
    fn max_offset(&self, cx: &App) -> Point<Pixels> {
        self.0
            .read_with(cx, |editor, _| point(Pixels::ZERO, editor.max_scroll_top()))
            .unwrap_or_default()
    }

    fn offset(&self, cx: &App) -> Point<Pixels> {
        self.0
            .read_with(cx, |editor, _| point(Pixels::ZERO, -editor.scroll_top()))
            .unwrap_or_default()
    }

    fn set_offset(&self, offset: Point<Pixels>, cx: &mut App) {
        let _ = self.0.update(cx, |editor, cx| {
            editor.scroll_to((-offset.y).max(Pixels::ZERO), cx);
        });
    }
}

/// 软换行模式；仅编辑器内部与测试使用，外部宿主通过设置决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoftWrap {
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

/// `DiffLayout::Split` 模式下左栏（Base）的只读选区（显示行 + 渲染行字节偏移），不参与编辑事务。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SplitLeftSelection {
    pub(crate) anchor: (usize, usize),
    pub(crate) head: (usize, usize),
}

impl SplitLeftSelection {
    pub(crate) fn ordered_non_empty(self) -> Option<((usize, usize), (usize, usize))> {
        if self.anchor == self.head {
            return None;
        }
        if self.anchor <= self.head {
            Some((self.anchor, self.head))
        } else {
            Some((self.head, self.anchor))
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
    /// 输入控件可指定自身换行方式，其余视图随全局设置。
    soft_wrap_override: Option<SoftWrap>,
    cursor_shape: CursorShape,
    preferred_line_length: usize,
    file_diff_task: Option<Task<()>>,
    file_git_subscriptions: Option<[Subscription; 2]>,
    file_conflict_set: Option<(Entity<zcv_project::ConflictSet>, Subscription)>,
    diff_hunk_delegate: Option<Arc<dyn DiffHunkDelegate>>,
    hovered_diff_hunk: Option<usize>,
    /// 鼠标是否位于 gutter 内；只有进入或离开时需要刷新折叠指示。
    gutter_hovered: bool,
    gutter_hovered_row: Option<DisplayRow>,
    /// 拖拽选择自动滚动的越界状态；由 16ms 定时器持续消费，与拖动事件频率解耦。
    drag_autoscroll: DragAutoscroll,
    /// 当前手势的自动滚动计时任务；手势结束或 Editor 销毁时取消。
    drag_autoscroll_task: Option<Task<()>>,
    /// 自动滚动后等待新布局命中测试的指针位置。
    pending_drag_hit_test: Option<Point<Pixels>>,
    /// 待完成的异步 JSX/TSX 标签自动闭合请求；随 Editor 拥有并销毁。
    pending_jsx_autoclose: Option<jsx_tag_auto_close::PendingJsxTagAutoclose>,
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
    /// 渲染帧派生缓存（可见行文本塑形、高亮切片与可折叠行）；按版本与样式自动失效。
    frame_cache: Rc<RefCell<EditorFrameCache>>,
    scroll_policy: ScrollPolicy,
    overlay_scrollbar: Option<Scrollbar<EditorScrollHandle>>,
    /// 正文与文件头右键菜单的浮层宿主；菜单状态归 Editor 所有。
    annotations: annotations::AnnotationView,
    context_menu: ContextMenuHost,
    /// `DiffLayout::Split` 模式下左栏（Base）的只读选区与拖拽标记。
    split_left_selection: Option<SplitLeftSelection>,
    split_left_dragging: bool,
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

    pub(crate) fn is_read_only(&self, cx: &App) -> bool {
        !self.has_active_text_target(cx) || self.multi_buffer.read(cx).is_read_only()
    }

    pub fn excerpt_location(&self, cx: &App) -> Option<ExcerptLocation> {
        if self.active_file_block.is_some() {
            return None;
        }
        let range = self.resolved_selections(cx).primary().range();
        self.multi_buffer.read(cx).location_for_range(range)
    }

    pub fn is_buffer_folded(&self, buffer_id: BufferId, cx: &App) -> bool {
        if !self.display_map.read(cx).has_folded_files() {
            return false;
        }
        self.display_snapshot(cx)
            .buffer_snapshot()
            .file_path_for_buffer(buffer_id)
            .is_some_and(|path| self.is_file_folded(path, cx))
    }

    pub fn set_path_order(&mut self, order: PathOrder, cx: &mut Context<Self>) {
        self.multi_buffer
            .update(cx, |buffer, cx| buffer.set_path_order(order, cx));
        self.advance_snapshots(cx);
    }

    pub fn is_file_folded(&self, path: &Path, cx: &App) -> bool {
        self.display_map.read(cx).is_file_folded(path)
    }

    pub fn set_file_folded(&mut self, path: &Path, folded: bool, cx: &mut Context<Self>) {
        self.set_files_folded([path.to_path_buf()], folded, cx);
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

    pub fn set_files_folded(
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
    pub(crate) fn toggle_all_buffers_folded(&mut self, cx: &mut Context<Self>) {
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
    pub fn soft_wrap(&self, cx: &App) -> SoftWrap {
        if self.mode == EditorMode::SingleLine {
            return SoftWrap::None;
        }
        self.soft_wrap_override
            .unwrap_or_else(|| SettingsStore::soft_wrap(cx).into())
    }

    pub fn cursor_shape(&self) -> CursorShape {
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

    pub fn preferred_line_length(&self) -> usize {
        self.preferred_line_length
    }

    pub fn mode(&self) -> &EditorMode {
        &self.mode
    }

    /// 当前差异布局模式（`Unified` 上下对照 / `Split` 左右对比）。
    pub fn diff_layout(&self, cx: &App) -> crate::DiffLayout {
        self.display_map.read(cx).diff_layout()
    }

    /// 切换差异布局模式，原地复用同一个 `MultiBuffer` 与 `Editor` 并推进显示快照。
    pub fn set_diff_layout(&mut self, layout: crate::DiffLayout, cx: &mut Context<Self>) -> bool {
        let changed = self
            .display_map
            .update(cx, |map, cx| map.set_diff_layout(layout, cx));
        if changed {
            self.split_left_selection = None;
            self.split_left_dragging = false;
            self.advance_snapshots(cx);
            self.input_layout = None;
            cx.notify();
        }
        changed
    }

    pub(crate) fn split_left_selection(&self) -> Option<SplitLeftSelection> {
        self.split_left_selection
    }

    pub(crate) fn is_split_left_dragging(&self) -> bool {
        self.split_left_dragging
    }

    pub(crate) fn clear_split_left_selection(&mut self, cx: &mut Context<Self>) {
        if self.split_left_selection.take().is_some() || self.split_left_dragging {
            self.split_left_dragging = false;
            cx.notify();
        }
    }

    pub(crate) fn begin_split_left_selection(
        &mut self,
        pos: (usize, usize),
        line_len: usize,
        click_count: usize,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        if click_count >= 2 {
            self.split_left_selection = Some(SplitLeftSelection {
                anchor: (pos.0, 0),
                head: (pos.0, line_len),
            });
            self.split_left_dragging = false;
        } else if extend && let Some(current) = self.split_left_selection {
            self.split_left_selection = Some(SplitLeftSelection {
                anchor: current.anchor,
                head: pos,
            });
            self.split_left_dragging = true;
        } else {
            self.split_left_selection = Some(SplitLeftSelection {
                anchor: pos,
                head: pos,
            });
            self.split_left_dragging = true;
        }
        cx.notify();
    }

    pub(crate) fn update_split_left_selection(
        &mut self,
        pos: (usize, usize),
        cx: &mut Context<Self>,
    ) {
        if !self.split_left_dragging {
            return;
        }
        if let Some(sel) = &mut self.split_left_selection
            && sel.head != pos
        {
            sel.head = pos;
            cx.notify();
        }
    }

    pub(crate) fn end_split_left_selection(&mut self) {
        self.split_left_dragging = false;
    }

    /// 提取 `Split` 左栏只读选区对应的基线原始文本（供 `Cmd+C` 复制）。
    pub(crate) fn selected_split_left_text(&self, cx: &App) -> Option<String> {
        let (start, end) = self.split_left_selection?.ordered_non_empty()?;
        let snapshot = self.display_snapshot(cx);
        snapshot
            .split_layout()?
            .extract_left_text(snapshot.buffer_snapshot(), start, end)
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
            if matches!(self.mode, EditorMode::AutoHeight { .. }) {
                cx.notify();
            }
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

    pub(crate) fn resize_blocks(
        &mut self,
        heights: std::collections::HashMap<crate::custom_blocks::CustomBlockId, usize>,
        cx: &mut Context<Self>,
    ) -> bool {
        let changed = self
            .display_map
            .update(cx, |map, cx| map.resize_blocks(heights, cx));
        self.advance_snapshots(cx);
        changed
    }

    pub(crate) fn file_path(&self, cx: &App) -> Option<PathBuf> {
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

    pub(crate) fn active_buffer(&self, cx: &App) -> Option<(Entity<LanguageBuffer>, bool)> {
        let offset = self.resolved_selections(cx).primary().head();
        self.multi_buffer.read(cx).buffer_at(offset)
    }

    pub(crate) fn language_name(&self, cx: &App) -> Option<&'static str> {
        // 组合文档按光标所在 excerpt 的源语言显示。
        let offset = self.resolved_selections(cx).primary().head();
        self.multi_buffer.read(cx).language_at(offset, cx)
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

    /// 向上补入上下文时以原窗口首行作为屏幕位置参考，包括视口顶部落在标题的情况。
    pub fn expand_diff_context(
        &mut self,
        path: &Path,
        ranges: DiffExcerptRanges,
        reference: Option<MultiBufferOffset>,
        cx: &mut Context<Self>,
    ) {
        let before = self.display_snapshot(cx);
        let top = self.scroll_manager.scroll_top();
        let reference =
            reference.map(|offset| before.buffer_snapshot().anchor_at(offset, Affinity::After));
        if self.update_diff_excerpt_ranges(path, ranges, None, cx)
            && let Some(anchor) = reference
        {
            let after = self.display_snapshot(cx);
            self.scroll_manager
                .preserve_row(top, anchor, &before, &after);
        }
    }

    /// 应用 Git diff 视图装配的新 excerpts，并按事件提供的工作区范围局部同步。
    pub fn update_diff_excerpt_ranges(
        &mut self,
        source_path: &Path,
        excerpt_ranges: DiffExcerptRanges,
        changed_range: Option<Range<zcv_text::Anchor>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let updated = self.multi_buffer.update(cx, |buffer, cx| {
            buffer.update_diff_excerpt_ranges(source_path, excerpt_ranges, changed_range, cx)
        });
        self.reset_after_diff_injection(updated, cx);
        updated
    }

    /// 移除指定源路径的 diff。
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

    /// 当前已挂接 diff 的源路径集合（按组合文档顺序）。
    pub(crate) fn diff_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.multi_buffer.read(cx).diff_paths(cx)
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

    pub(crate) fn set_gutter_hover(
        &mut self,
        hovered: bool,
        row: Option<DisplayRow>,
        cx: &mut Context<Self>,
    ) {
        if self.gutter_hovered != hovered || self.gutter_hovered_row != row {
            self.gutter_hovered = hovered;
            self.gutter_hovered_row = row;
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
            Some(cx.new(|cx| DisplayMap::new(buffer.snapshot(), cx)))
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
    pub(crate) fn navigate_to_line_column(
        &mut self,
        line: usize,
        column: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        let snapshot = self.text_snapshot(cx);
        let Some(offset) = Self::navigation_offset(&snapshot, line, column) else {
            return false;
        };
        self.change_selections(SelectionSet::caret(offset), cx);
        self.request_scroll_to_top(NAVIGATION_TOP_OFFSET, cx);
        true
    }

    /// 选区变更样板：结束组合会话、重锚定选区、请求自动滚动并清空 IME 布局缓存。
    pub(super) fn change_selections(&mut self, selections: SelectionSet, cx: &mut Context<Self>) {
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
        self.pending_jsx_autoclose = None;
        self.composition = None;
        self.set_selections(selections, cx);
        self.request_autoscroll(cx);
        self.input_layout = None;
    }

    pub fn text_snapshot(&self, cx: &App) -> MultiBufferSnapshot {
        self.display_snapshot(cx).buffer_snapshot().clone()
    }

    /// 当前显示快照；唯一权威由 `display_map` 实体持有，Editor 不缓存第二份。
    pub(crate) fn display_snapshot(&self, cx: &App) -> DisplaySnapshot {
        self.display_map.read(cx).cached_snapshot()
    }

    /// 构造一帧渲染使用的只读快照；渲染层从它读取显示状态、光标可见性与滚动/显示选项。
    pub fn snapshot(&self, window: &Window, cx: &App) -> EditorSnapshot {
        // 只读 Editor 保留稳定可见的光标；可编辑 Editor 由 BlinkManager 控制闪烁。
        let cursor_state = if !self.has_active_text_target(cx) {
            CursorState::NoTextTarget
        } else if !(window.is_window_active() && self.focus.is_focused(window)) {
            CursorState::Unfocused
        } else if self.is_read_only(cx) || self.blink_manager.read(cx).visible() {
            CursorState::Visible
        } else {
            CursorState::BlinkedOff
        };
        EditorSnapshot {
            display_snapshot: self.display_snapshot(cx),
            placeholder_display_snapshot: self.placeholder_snapshot_if_empty(cx),
            mode: self.mode().clone(),
            shows_gutter: self.shows_gutter(cx),
            soft_wrap: self.soft_wrap(cx),
            preferred_line_length: self.preferred_line_length(),
            scroll_anchor: self.scroll_manager.anchor(),
            scroll_offset: self.scroll_manager.offset(),
            cursor_state,
        }
    }

    /// 当前缓存的滚动条标记分组（index 0 = diff，index 1 = search）。
    pub(crate) fn frame_cache(&self) -> Rc<RefCell<EditorFrameCache>> {
        Rc::clone(&self.frame_cache)
    }

    pub(crate) fn scrollbar_marker_groups(&self) -> [Option<Arc<[ScrollbarMarker]>>; 3] {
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

    /// 用已锚定的选区替换当前选择；结束鼠标手势。
    ///
    /// 供 undo/redo 等持有源锚点选区、又不能从偏移重新锚定的调用方使用。
    pub(super) fn replace_anchored_selections(
        &mut self,
        selections: SelectionSet<MultiBufferAnchor>,
        cx: &mut Context<Self>,
    ) {
        self.active_file_block = None;
        self.break_undo_group();
        self.composition = None;
        self.pending_selection = None;
        self.selections = selections;
        // undo/redo 同样属于选择落地：按当前快照收敛自动闭合区域。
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
        // Deleted 片段显示修订文本中的真实行号；单文件文档由组合行转 1 起始显示。
        let Some(line) = multi_snapshot.display_source_line(point.line()) else {
            return String::new();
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
        self.mode == EditorMode::Full && !self.has_only_file_blocks(cx)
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

    fn from_language_buffer(
        language_buffer: Entity<LanguageBuffer>,
        mode: EditorMode,
        cx: &mut Context<Self>,
    ) -> Self {
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(language_buffer, cx));
        Self::new(multi_buffer, mode, cx)
    }

    fn new(multi_buffer: Entity<MultiBuffer>, mode: EditorMode, cx: &mut Context<Self>) -> Self {
        // 在一次底层 Buffer 更新中建立订阅并取得同版本组合快照，关闭初始化期间的漏读窗口。
        let (multi_buffer_subscription, snapshot) =
            multi_buffer.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
        let last_dirty = snapshot.is_dirty();
        let display_map = cx.new(|cx| {
            let mut map = DisplayMap::new(snapshot.clone(), cx);
            map.set_multi_buffer(multi_buffer.clone(), multi_buffer_subscription, cx);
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
                editor.sync_annotations(cx);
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
                    | MultiBufferEvent::MetadataChanged => {
                        cx.emit(EditorEvent::DocumentChanged);
                    }
                    MultiBufferEvent::Reparsed(_) => {
                        editor.poll_pending_jsx_autoclose(cx);
                        cx.emit(EditorEvent::DocumentChanged);
                    }
                    MultiBufferEvent::FileChanged => {
                        cx.emit(EditorEvent::PathChanged);
                        cx.emit(EditorEvent::DocumentChanged);
                    }
                    MultiBufferEvent::FileDeleted => {
                        cx.emit(EditorEvent::FileDeleted);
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

        let show_indent_guides = (mode == EditorMode::SingleLine).then_some(false);
        let focus = cx.focus_handle();
        let context_menu = ContextMenuHost::new(focus.clone(), cx.entity_id());
        let scroll_policy = ScrollPolicy::for_mode(&mode);
        let this = Self {
            multi_buffer,
            last_dirty,
            display_map,
            processed_display_version: display_snapshot.version(),
            scroll_policy,
            overlay_scrollbar: scroll_policy
                .overlay_scrollbar
                .then(|| Scrollbar::vertical(EditorScrollHandle(cx.weak_entity()), cx.entity_id())),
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
            bracket_pair_cache: None,
            scroll_manager: ScrollManager::default(),
            file_diff_task: None,
            file_git_subscriptions: None,
            file_conflict_set: None,
            diff_hunk_delegate: None,
            drag_autoscroll: DragAutoscroll::default(),
            drag_autoscroll_task: None,
            pending_drag_hit_test: None,
            pending_jsx_autoclose: None,
            search: None,
            composition: None,
            input_layout: None,
            pixel_position_of_newest_cursor: None,
            last_bounds: None,
            last_line_height: None,
            focus,
            blink_manager,
            blink_manager_initialized: false,
            cursor_animation: CursorAnimation::default(),
            cursor_animation_enabled: settings.cursor_animation_enabled,
            soft_wrap_override: None,
            cursor_shape: settings.cursor_shape,
            preferred_line_length: settings.preferred_line_length,
            hovered_diff_hunk: None,
            gutter_hovered: false,
            gutter_hovered_row: None,
            mouse_select_mode: MouseSelectMode::Character,
            pending_selection: None,
            autoclose_regions: Vec::new(),
            line_width_cache: None,
            scrollbar_marker_state: ScrollbarMarkerState::default(),
            frame_cache: Rc::default(),
            annotations: Default::default(),
            context_menu,
            split_left_selection: None,
            split_left_dragging: false,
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
        self.pending_selection = None;
        self.request_autoscroll(cx);
        self.input_layout = None;
        self.blink_manager.update(cx, |blink, cx| {
            blink.pause_blinking(cx);
        });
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
        let snapshot = self.display_map.update(cx, |map, cx| map.snapshot(cx));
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
        // 搜索命中与行内标注都是独立于显示拓扑的装饰输入：
        // 状态变化时显示版本可能不变，但装饰必须同步，否则高亮与滚动条标记会陈旧。
        self.sync_search_decorations(cx);
        self.sync_annotation_decorations(cx);
        let after_decoration_version = self.display_snapshot(cx).version();
        if after_decoration_version != self.processed_display_version {
            self.scrollbar_marker_state.invalidate();
            self.processed_display_version = after_decoration_version;
        }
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

    pub(crate) fn should_contain_vertical_scroll(&self, delta_y: Pixels) -> bool {
        self.scroll_policy.overscroll == OverscrollBehavior::ContainVertical
            && self.max_scroll_top() > Pixels::ZERO
            && delta_y != Pixels::ZERO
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

impl Editor {
    fn deploy_context_menu(
        &mut self,
        menu: Entity<ContextMenu>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu.deploy_at_position(
            menu,
            position,
            |view| &mut view.context_menu,
            window,
            cx,
        );
    }

    pub(crate) fn deploy_text_context_menu(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let read_only = self.is_read_only(cx);
        let is_empty = self.text_snapshot(cx).len_bytes().get() == 0;
        let has_selection = self
            .resolved_selections(cx)
            .as_slice()
            .iter()
            .any(|selection| !selection.is_caret());
        let can_copy = if self.mode == EditorMode::SingleLine {
            has_selection
        } else {
            !is_empty
        };
        let can_annotate = self.annotations.project.is_some();
        let can_cut = !read_only && can_copy;
        let can_paste = !read_only
            && cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .is_some_and(|text| !text.is_empty());
        let can_select_all = !is_empty;
        let is_full_mode = self.mode == EditorMode::Full;
        let fold_target = is_full_mode
            .then(|| self.context_menu_fold_target(cx))
            .flatten();
        let editor_focus = self.focus.clone();
        let weak = cx.weak_entity();

        let menu = ContextMenu::build(window, cx, move |menu, _, _cx| {
            let mut menu = menu.context(editor_focus);
            if can_annotate {
                menu = menu.entry(editor_menu_action(
                    &weak,
                    if has_selection {
                        "添加标注"
                    } else {
                        "在此行添加标注"
                    },
                    AddAnnotation,
                    Editor::add_annotation,
                ));
            }
            let mut menu = menu
                .entry(
                    editor_menu_action(&weak, "剪切", Cut, Editor::handle_cut).disabled(!can_cut),
                )
                .entry(
                    editor_menu_action(&weak, "复制", Copy, Editor::handle_copy)
                        .disabled(!can_copy),
                )
                .entry(
                    editor_menu_action(&weak, "粘贴", Paste, Editor::handle_paste)
                        .disabled(!can_paste),
                )
                .separator()
                .entry(
                    editor_menu_action(&weak, "全选", SelectAll, Editor::handle_select_all)
                        .disabled(!can_select_all),
                );

            if is_full_mode {
                let (fold_label, fold_line) = match fold_target {
                    Some((line, true)) => ("展开当前区域", Some(line)),
                    Some((line, false)) => ("折叠当前区域", Some(line)),
                    None => ("折叠当前区域", None),
                };
                let toggle_fold_weak = weak.clone();
                menu = menu
                    .separator()
                    .entry(
                        editor_menu_action(
                            &weak,
                            "切换行注释",
                            ToggleComments,
                            Editor::handle_toggle_comments,
                        )
                        .disabled(read_only),
                    )
                    .entry(ContextMenuEntry::action("查找", DeployDocumentFind))
                    .entry(
                        ContextMenuEntry::action("替换", DeployDocumentReplace).disabled(read_only),
                    )
                    .separator()
                    .entry(
                        ContextMenuEntry::new(fold_label)
                            .disabled(fold_line.is_none())
                            .handler(move |_, _, cx| {
                                if let Some(line) = fold_line {
                                    let _ = toggle_fold_weak.update(cx, |editor, cx| {
                                        editor.toggle_fold_at_line(line, cx);
                                    });
                                }
                            }),
                    )
                    .entry(editor_menu_action(
                        &weak,
                        "展开全部折叠",
                        UnfoldAll,
                        Editor::handle_unfold_all,
                    ));
            }
            menu
        });

        self.deploy_context_menu(menu, position, window, cx);
    }

    /// 查找主光标所在位置对应的可折叠/可展开入口行，返回 `(入口行, 当前是否已折叠)`。
    fn context_menu_fold_target(&self, cx: &App) -> Option<(Line, bool)> {
        let display_snapshot = self.display_snapshot(cx);
        let buffer_snapshot = display_snapshot.buffer_snapshot();
        let cursor_offset = self.resolved_selections(cx).primary().head();
        let cursor_line = buffer_snapshot.byte_to_line(cursor_offset).ok()?;
        if display_snapshot.is_fold_anchor_line(cursor_line) {
            return Some((cursor_line, true));
        }
        if display_snapshot.crease_at_line(cursor_line).is_some() {
            return Some((cursor_line, false));
        }
        // 光标落在代码块内部时，向上查找包含当前光标的最内层可折叠入口行。
        for row in (0..cursor_line.get()).rev() {
            let line = Line::new(row);
            if let Some(crease) = display_snapshot.crease_at_line(line) {
                let range = crease.range();
                if let (Ok(Some(start)), Ok(Some(end))) = (
                    buffer_snapshot.projected_anchor_offset(&range.start),
                    buffer_snapshot.projected_anchor_offset(&range.end),
                ) && start <= cursor_offset
                    && cursor_offset <= end
                {
                    return Some((line, false));
                }
            }
        }
        None
    }

    pub(crate) fn deploy_file_header_context_menu(
        &mut self,
        path: &Path,
        display_path: &Path,
        start: zcv_text::ByteOffset,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = ResolvedFilePath::from_parts(path, display_path) else {
            return;
        };
        let open_path = path.to_path_buf();
        let weak = cx.weak_entity();
        let menu = ContextMenu::build(window, cx, move |menu, _, cx| {
            let open_entry =
                ContextMenuEntry::action_handler("打开文件", OpenExcerpts, move |_, _, cx| {
                    let _ = weak.update(cx, |_, cx| {
                        cx.emit(EditorEvent::OpenExcerptsRequested {
                            locations: vec![ExcerptLocation {
                                path: open_path.clone(),
                                source_range: zcv_text::TextRange::new(start, start)
                                    .expect("同点源范围必须有效"),
                            }],
                            split: false,
                        });
                    });
                });
            let menu = menu.entry(open_entry).separator();
            append_path_menu_entries(menu, target, cx)
        });
        self.deploy_context_menu(menu, position, window, cx);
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
        .children(self.overlay_scrollbar.as_ref().map(Scrollbar::overlay))
        .children(self.context_menu.render_right_click(window))
        .into_any_element()
    }
}

/// 编辑事务元数据（供编辑命令与输入共用）。
pub(super) fn edit_metadata(description: &'static str) -> TransactionMetadata {
    TransactionMetadata::new(TransactionSource::Programmatic).with_description(description)
}

fn editor_menu_action<A: gpui::Action + Clone + 'static>(
    weak: &gpui::WeakEntity<Editor>,
    label: &'static str,
    action: A,
    handler: fn(&mut Editor, &A, &mut Window, &mut Context<Editor>),
) -> ContextMenuEntry {
    let weak = weak.clone();
    let dispatch = action.clone();
    ContextMenuEntry::action_handler(label, action, move |_, window, cx| {
        let _ = weak.update(cx, |editor, cx| handler(editor, &dispatch, window, cx));
    })
}

#[cfg(test)]
mod tests;
