//! Editor 的逐帧布局状态、绘制生命周期与输入接入。

mod annotations;
mod caret;
mod diff;
mod file_header;
mod frame_cache;
mod gutter;
mod header;
mod indent_guides;
mod input;
mod scrollbar;
mod selection;
mod split;
mod sticky_scope;
mod text;

pub(crate) use frame_cache::EditorFrameCache;

use core::panic::Location;
use std::{
    cell::RefCell, collections::BTreeSet, mem, ops::Range, rc::Rc, sync::Arc, time::Instant,
};

use gpui::{
    AnyElement, App, Bounds, ContentMask, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId, PaintQuad,
    Pixels, Point, Rgba, ShapedLine, Size, Style, TextAlign, TextRun, Window, fill, point, px,
    relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use zcv_buffer_diff::{DiffHunkKind, DiffHunkStaging};
use zcv_multi_buffer::DiffRowStatus;
use zcv_settings::{CursorShape, IndentGuideSettings, SettingsStore};
use zcv_text::Line;
use zcv_theme::color;
use zcv_ui::{
    Divider,
    selection::{Corner, paint_selection_segment, selection_corner_radius},
};

use super::{
    display_map::{
        ChunkRenderer, ChunkRendererId, DiffDecorationSnapshot, DisplayBlock, DisplayColumn,
        DisplayPoint, DisplayRange, DisplayRow, DisplaySnapshot, EditorHunkMarkerKind,
        FILE_HEADER_HEIGHT, HighlightStyles, RenderedWhitespace, display_column_for_byte,
    },
    gutter::{GutterDimensions, GutterLayout},
    scroll::ScrollbarThumbState,
    scrollbar::{
        SCROLLBAR_WIDTH, ScrollbarLayout, ScrollbarMarkerKind, cursor_marker_geometry,
        marker_column_x_range_at,
    },
    view::{Editor, EditorMode},
};
use crate::cursor_animation::CursorViewport;
use annotations::{layout_annotations, paint_text_highlights};
use caret::layout_primary_caret;
use diff::{
    build_diff_hunk_controls, editor_hunk_background_color, editor_hunk_marker_color,
    paint_hollow_block_edges, row_diff_background_color,
};
use gutter::{GutterPaintData, GutterPrepaint, paint_gutter, prepaint_gutter};
use header::{build_sticky_buffer_header, layout_block_elements, prepaint_block_elements};
use indent_guides::{IndentGuideShaper, layout_indent_guides, paint_indent_guides};
use scrollbar::layout_scrollbar;
use selection::{
    layout_background_fragments, layout_bracket_pair, layout_selected_whitespace, layout_selections,
};
use sticky_scope::{StickyScopeBuildParams, StickyScopeLayout, build_sticky_scope};
use text::{
    calculate_wrap_width, inline_background_color, layout_visible_lines_from_viewport,
    source_ranges_bounds, visible_display_row_range, wrap_edge_safety,
};

const CARET_WIDTH: Pixels = px(2.);

/// 实测宽度或块高度回写后重跑 prepaint 的最大次数。
///
/// 元素实测宽度与自适应块高度在正常一次回写后即收敛；
/// 该上限只保证极端情况下（例如回写同时触发滚动、改变了可见窗口）
/// 不会无限递归，与 prepaint 深度上限同义。
const MAX_LAYOUT_WRITEBACK_PASSES: usize = 2;

pub(super) struct EditorElement {
    editor: Entity<Editor>,
    /// 本次元素实例已因实测宽度或自适应块高度回写重跑 prepaint 的次数。
    layout_writeback_pass: usize,
}

impl EditorElement {
    pub(super) fn new(editor: Entity<Editor>) -> Self {
        Self {
            editor,
            layout_writeback_pass: 0,
        }
    }
}

/// 显示行的一个片段：普通文本，或折叠占位符替换出的元素。
///
/// 元素片段占用占位符文本的字节长度 `len` 与它实际布局出的宽度 `size.width`；
/// 两者分别参与字节坐标映射与像素布局，和 `LineFragment` 契约一致。
enum LineFragment {
    Text(Arc<ShapedLine>),
    Element {
        /// 稳定身份；渲染层在 prepaint 后按它把实测宽度回写显示层。
        id: ChunkRendererId,
        element: RefCell<Option<AnyElement>>,
        size: Size<Pixels>,
        len: usize,
        /// 相对行原点的偏移；x 由前序片段宽度累加，y 为行内垂直居中。
        offset: Point<Pixels>,
    },
}

/// 一行的片段序列与完整文本。
///
/// `text` 包含元素占用的占位符文本，使字节坐标、选区与命中测试的索引空间连续；
/// 文本片段各自塑形，元素片段按实际渲染宽度占位。
struct FragmentedLine {
    fragments: Vec<LineFragment>,
    text: String,
}

impl FragmentedLine {
    fn len(&self) -> usize {
        self.text.len()
    }

    fn font_id_for_index(&self, index: usize) -> Option<gpui::FontId> {
        let mut start = 0;
        for fragment in &self.fragments {
            match fragment {
                LineFragment::Text(line) => {
                    let end = start + line.len();
                    if index < end {
                        return line.font_id_for_index(index - start);
                    }
                    start = end;
                }
                LineFragment::Element { len, .. } => start += len,
            }
        }
        None
    }

    /// 完整行文本内第 `index` 字节的 x 坐标（相对行原点）。
    ///
    /// 落在元素内部的索引吸附到元素起点，和 `x_for_index` 一致。
    fn x_for_index(&self, index: usize) -> Pixels {
        let mut x = Pixels::ZERO;
        let mut start = 0usize;
        for fragment in &self.fragments {
            match fragment {
                LineFragment::Text(line) => {
                    let end = start + line.len();
                    if index < end {
                        return x + line.x_for_index(index - start);
                    }
                    x += line.width;
                    start = end;
                }
                LineFragment::Element { len, size, .. } => {
                    let end = start + len;
                    if index < end {
                        return x;
                    }
                    x += size.width;
                    start = end;
                }
            }
        }
        x
    }

    /// 行内 x 坐标最近的光标边界在完整行文本中的字节位置。
    ///
    /// 折叠占位符内部没有可编辑边界，按元素的实际像素宽度吸附到两端。
    fn closest_index_for_x(&self, x: Pixels) -> usize {
        let mut start_x = Pixels::ZERO;
        let mut start = 0usize;
        for fragment in &self.fragments {
            match fragment {
                LineFragment::Text(line) => {
                    let end_x = start_x + line.width;
                    if x < end_x {
                        let local_x = x - start_x;
                        let Some(left) = line.index_for_x(local_x) else {
                            return start + line.len();
                        };
                        let left_x = line.x_for_index(left);
                        let mut right = left;
                        for grapheme in self.text[start + left..start + line.len()].graphemes(true)
                        {
                            right += grapheme.len();
                            if line.x_for_index(right) > left_x {
                                break;
                            }
                        }
                        let midpoint = left_x + (line.x_for_index(right) - left_x) * 0.5;
                        return start + if local_x < midpoint { left } else { right };
                    }
                    start_x = end_x;
                    start += line.len();
                }
                LineFragment::Element { len, size, .. } => {
                    let end_x = start_x + size.width;
                    if x < end_x {
                        return start
                            + if x - start_x < size.width * 0.5 {
                                0
                            } else {
                                *len
                            };
                    }
                    start_x = end_x;
                    start += len;
                }
            }
        }
        start
    }
}

/// 组装一行时的输入片段：连续文本（含 runs）或折叠占位符元素。
enum RowPiece {
    Text {
        text: String,
        runs: Vec<TextRun>,
    },
    Element {
        renderer: ChunkRenderer,
        text: String,
    },
}

/// 把累积的连续文本片段推入行片段序列。
fn flush_text_piece(pieces: &mut Vec<RowPiece>, text: &mut String, runs: &mut Vec<TextRun>) {
    if text.is_empty() && runs.is_empty() {
        return;
    }
    pieces.push(RowPiece::Text {
        text: mem::take(text),
        runs: mem::take(runs),
    });
}

struct LayoutLine {
    row: DisplayRow,
    logical_line: Option<Line>,
    /// 该显示行所属的逻辑行是否包含光标或选区端点。
    active: bool,
    origin: Point<Pixels>,
    line: FragmentedLine,
    backgrounds: LineBackgrounds,
    whitespaces: Vec<RenderedWhitespace>,
    global_utf16_start: usize,
    /// 行文本起点在完整显示行中的显示列；水平窗口化时用于逆算命中位置。
    window_start_column: usize,
    /// 该显示行所属的 git diff 类型与暂存语义（内容背景用；wrap 续行同样标注）。
    git_diff: Option<DiffRowStatus>,
    /// placeholder 提示行：命中测试不映射到 placeholder buffer（空 buffer 唯一合法坐标是 0）。
    is_placeholder: bool,
}

/// 当前行索引空间中的背景范围；层级为文本样式 → 搜索高亮 → 词级差异 → 选区。
#[derive(Default)]
struct LineBackgrounds {
    diffs: Vec<(Range<usize>, Rgba)>,
    highlights: Vec<(Range<usize>, Rgba)>,
    runs: Vec<(Range<usize>, Rgba)>,
    selections: Vec<Range<usize>>,
}

impl LineBackgrounds {
    fn ranges(&self) -> impl Iterator<Item = &(Range<usize>, Rgba)> {
        self.diffs.iter().chain(&self.highlights).chain(&self.runs)
    }

    fn contrast_color_at(&self, byte: usize, style: ContrastStyle) -> Option<Hsla> {
        if style.editor_background.a < 1.0 {
            return None;
        }
        inline_background_color(
            self.highlights
                .iter()
                .filter_map(|(range, color)| range.contains(&byte).then_some(*color)),
            self.diffs
                .iter()
                .filter_map(|(range, color)| range.contains(&byte).then_some(*color)),
            self.selections
                .iter()
                .filter(|range| range.contains(&byte))
                .map(|_| style.selection_background),
        )
        .map(|color| style.editor_background.blend(color).into())
    }
}

#[derive(Clone, Copy)]
struct ContrastStyle {
    editor_background: Rgba,
    selection_background: Rgba,
    minimum: f32,
}

impl LayoutLine {
    /// 绘制本行的文本片段与折叠元素。
    ///
    /// 文本片段塑形失败只跳过该片段；元素必须在本帧 prepaint 阶段已经 prepaint。
    fn paint(&self, line_height: Pixels, window: &mut Window, cx: &mut App) -> bool {
        let origin = self.origin;
        let mut x = origin.x;
        let mut painted = true;
        for fragment in &self.line.fragments {
            match fragment {
                LineFragment::Text(line) => {
                    if line
                        .paint(
                            point(x, origin.y),
                            line_height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        )
                        .is_err()
                    {
                        painted = false;
                    }
                    x += line.width;
                }
                LineFragment::Element { element, size, .. } => {
                    if let Some(mut element) = element.borrow_mut().take() {
                        element.paint(window, cx);
                    }
                    x += size.width;
                }
            }
        }
        painted
    }
}

#[derive(Clone)]
struct LayoutBlock {
    row: DisplayRow,
    height: usize,
    origin: Point<Pixels>,
    block: DisplayBlock,
}

#[derive(Clone)]
struct IndentGuideLayout {
    origin: Point<Pixels>,
    length: Pixels,
    active: bool,
    settings: IndentGuideSettings,
}

struct EditorLayout {
    lines: Vec<LayoutLine>,
    blocks: Vec<LayoutBlock>,
    indent_guides: Vec<IndentGuideLayout>,
    gutter: Option<GutterLayout>,
    /// 文件标题和 excerpt 分界块覆盖 gutter；正文仍裁剪在 text_clip_bounds 内。
    block_clip_bounds: Bounds<Pixels>,
    text_clip_bounds: Bounds<Pixels>,
    line_height: Pixels,
    display_snapshot: DisplaySnapshot,
}

impl EditorLayout {
    /// 平移所有行的原点（水平自动滚动时复用本帧布局，避免整帧重排）。
    fn translate(&mut self, delta: Point<Pixels>) {
        for line in &mut self.lines {
            line.origin += delta;
        }
        for block in &mut self.blocks {
            block.origin += point(Pixels::ZERO, delta.y);
        }
        if let Some(gutter) = &mut self.gutter {
            for row in &mut gutter.rows {
                row.y += delta.y;
            }
        }
    }

    /// 在行原点最终确定后，把折叠占位符元素 prepaint 到行坐标。
    ///
    /// 元素必须在 `translate` 之后 prepaint，才能跟随水平自动滚动的整帧平移。
    fn prepaint_line_elements(&mut self, window: &mut Window, cx: &mut App) {
        for line in &mut self.lines {
            let origin = line.origin;
            for fragment in &mut line.line.fragments {
                if let LineFragment::Element {
                    element, offset, ..
                } = fragment
                {
                    let mut element = element.borrow_mut();
                    let Some(element) = element.as_mut() else {
                        continue;
                    };
                    let _ = element.prepaint_at(
                        point(origin.x + offset.x, origin.y + offset.y),
                        window,
                        cx,
                    );
                }
            }
        }
    }

    /// 返回当前视口内活动显示行的整行背景范围。
    fn active_line_background_bounds(
        &self,
        start_x: Pixels,
        end_x: Pixels,
    ) -> impl Iterator<Item = Bounds<Pixels>> + '_ {
        self.lines
            .iter()
            .filter(|line| line.active)
            .map(move |line| {
                Bounds::from_corners(
                    point(start_x, line.origin.y),
                    point(end_x, line.origin.y + self.line_height),
                )
            })
    }
}

#[derive(Clone, Copy)]
pub(super) struct EditorGeometry {
    pub(super) text_bounds: Bounds<Pixels>,
    pub(super) text_clip_bounds: Bounds<Pixels>,
    pub(super) gutter: Option<(Bounds<Pixels>, GutterDimensions)>,
}

pub(super) struct VisibleLineLayoutParams<'a> {
    pub(super) geometry: EditorGeometry,
    pub(super) active_lines: &'a BTreeSet<Line>,
    /// 折叠入口行集合（crease 折叠态判断：已折叠 anchor 行显示展开箭头）。
    pub(super) fold_anchor_lines: &'a BTreeSet<Line>,
    pub(super) start_row: DisplayRow,
    pub(super) scroll_offset: Point<Pixels>,
    /// 主光标的完整显示列。
    /// 未换行时，窗口化必须覆盖待自动滚动的光标，否则命中测试只能看到当前水平窗口的末尾，无法把视口带到真实光标位置。
    pub(super) primary_caret_column: Option<usize>,
    pub(super) line_height: Pixels,
}

impl EditorLayout {
    /// 将像素位置转换成最终的显示坐标。
    ///
    /// `LayoutLine` 的文本可能只是完整显示行的一个窗口，也可能包含换行假缩进、Tab 展开或折叠占位符。
    /// 因此这里不能把 shaped 文本的字节位置当作源文本列；
    /// 显示层负责把 shaped 文本中的命中位置还原成完整 display-column。
    fn display_point_at(&self, position: Point<Pixels>) -> Option<(&LayoutLine, DisplayPoint)> {
        let first = self.lines.first()?;
        let last = self.lines.last()?;
        let line = if position.y <= first.origin.y {
            first
        } else if position.y >= last.origin.y + self.line_height {
            last
        } else {
            self.lines
                .iter()
                .find(|line| position.y < line.origin.y + self.line_height)
                .unwrap_or(last)
        };
        let byte_index = line.line.closest_index_for_x(position.x - line.origin.x);
        let column = display_column_for_byte(
            &line.line.text,
            line.window_start_column,
            byte_index,
            self.display_snapshot.tab_width_at(line.row).get(),
        );
        Some((
            line,
            DisplayPoint::new(line.row, DisplayColumn::new(column)),
        ))
    }

    fn display_point_for_position(&self, position: Point<Pixels>) -> Option<DisplayPoint> {
        let (line, display_point) = self.display_point_at(position)?;
        (!line.is_placeholder).then_some(display_point)
    }
}

/// IME 候选框命中测试：持有一帧布局的 Arc 引用，避免每帧深拷贝整表布局。
#[derive(Clone)]
pub(super) struct EditorInputLayout {
    layout: Rc<EditorLayout>,
}

impl EditorInputLayout {
    fn from_layout(layout: &Rc<EditorLayout>) -> Self {
        Self {
            layout: Rc::clone(layout),
        }
    }

    /// 把一帧布局内的窗口坐标换算成显示坐标（命中测试/拖拽端点复用同一映射）。
    pub(super) fn display_point_for_position(
        &self,
        position: Point<Pixels>,
    ) -> Option<DisplayPoint> {
        self.layout.display_point_for_position(position)
    }

    pub(super) fn utf16_index_for_point(&self, point: Point<Pixels>) -> Option<usize> {
        let lines = &self.layout.lines;
        let line_height = self.layout.line_height;
        let first = lines.first()?;
        let last = lines.last()?;
        let line = if point.y <= first.origin.y {
            first
        } else if point.y >= last.origin.y + line_height {
            last
        } else {
            lines
                .iter()
                .find(|line| point.y < line.origin.y + line_height)
                .unwrap_or(last)
        };
        let byte = line.line.closest_index_for_x(point.x - line.origin.x);
        Some(line.global_utf16_start + line.line.text[..byte].encode_utf16().count())
    }
}

#[derive(Clone, Copy)]
struct CursorLayoutParams {
    line_height: Pixels,
    em_advance: Pixels,
    font_size: Pixels,
    shape: CursorShape,
}

struct CursorPaint {
    quad: PaintQuad,
    block_text: Option<(ShapedLine, Point<Pixels>)>,
    animated_bounds: Option<Bounds<Pixels>>,
}

pub(super) struct PrepaintState {
    layout: Rc<EditorLayout>,
    /// 每行一个背景片段表（选区 + run 背景合成，互不重叠，一次绘制）。
    background_fragments: Vec<Vec<BackgroundFragment>>,
    bracket_matches: Vec<PaintQuad>,
    selected_whitespace: Option<SelectedWhitespaceMarkers>,
    carets: Vec<CursorPaint>,
    ime_caret_bounds: Option<Bounds<Pixels>>,
    hitbox: Hitbox,
    gutter: Option<GutterPrepaint>,
    /// 由宿主提供内容、Editor 定位到 hunk 右上角并按整块悬停显隐的操作栏。
    diff_hunk_controls: Vec<DiffHunkControls>,
    /// 折叠占位符点击 hitbox（合并行占位符段；点击展开）。
    placeholder_hitboxes: Arc<Vec<(Hitbox, Line)>>,
    /// hunk 竖条范围与状态色（竖条色不随展开变化；已暂存仅描边，行背景按行状态另行绘制）。
    hunk_strips: Arc<Vec<(Range<usize>, DiffHunkKind, DiffHunkStaging)>>,
    /// 展开的未暂存（hollow）连续块：边框按块边界合并绘制，颜色取块首 / 末行的行背景色。
    hollow_blocks: Arc<Vec<Range<usize>>>,
    editor_hunk_parts: Arc<Vec<(Range<usize>, DiffHunkKind, EditorHunkMarkerKind)>>,
    scrollbar: Option<ScrollbarLayout>,
    split_pane: Option<Rc<split::SplitPanePrepaint>>,
    block_elements: Vec<AnyElement>,
    sticky_scope: Option<StickyScopeLayout>,
    sticky_buffer_header: Option<AnyElement>,
    scrolled_from_top: bool,
    /// 字符宽：行增量滚动的水平换算基准。
    em_advance: Pixels,
}

struct DiffHunkControls {
    hunk_index: usize,
    hover_bounds: Bounds<Pixels>,
    control_bounds: Option<Bounds<Pixels>>,
    element: Option<AnyElement>,
}

/// 合成后的背景片段：一行内互不重叠的着色区间。
#[derive(Debug)]
struct BackgroundFragment {
    start_x: Pixels,
    end_x: Pixels,
    color: Rgba,
    /// 是否选区源；其余片段可由词级差异或文本样式背景产生。
    selection: bool,
    corners: [Corner; 4],
}

impl BackgroundFragment {
    /// 全直角片段直接画矩形；带角样式的选区片段按四角规则构建轮廓路径。
    fn paint(&self, y: Pixels, line_height: Pixels, corner_radius: Pixels, window: &mut Window) {
        paint_selection_segment(
            Bounds::from_corners(point(self.start_x, y), point(self.end_x, y + line_height)),
            self.corners,
            corner_radius,
            self.color.into(),
            window,
        );
    }
}

struct SelectedWhitespaceMarkers {
    symbol: ShapedLine,
    origins: Vec<Point<Pixels>>,
    line_height: Pixels,
}

impl SelectedWhitespaceMarkers {
    fn paint(&self, window: &mut Window, cx: &mut App) {
        for origin in &self.origins {
            if self
                .symbol
                .paint(*origin, self.line_height, TextAlign::Left, None, window, cx)
                .is_err()
            {}
        }
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let line_height = window.line_height();
        let text_style = window.text_style();
        let font = text_style.font();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        // 用上一帧的渲染快照计算文本区域宽度；
        // wrap 生效后行数变化会让 gutter 位数在下一帧自动修正，不影响正确性。
        let (mut render_snapshot, presentation, selections) = {
            let editor = self.editor.read(cx);
            (
                editor.snapshot(window, cx),
                editor.presentation(cx),
                editor.selections(cx),
            )
        };
        let display_snapshot = render_snapshot.display_snapshot().clone();
        let shows_gutter = render_snapshot.shows_gutter();
        let soft_wrap = render_snapshot.soft_wrap();
        let mode = render_snapshot.mode().clone();
        let preferred_line_length = render_snapshot.preferred_line_length();
        // 匹配括号按 (光标, buffer 版本, 语法版本) 缓存，滚动/纯重绘帧不重跑 tree-sitter 查询。
        // 在 read 块之后执行：缓存写入需要可变借用，read 块内的引用类型已在块内克隆。
        let matching_bracket_pair = self
            .editor
            .update(cx, |editor, cx| editor.matching_bracket_pair(cx));
        let gutter_dimensions = shows_gutter.then(|| {
            gutter_dimensions(&display_snapshot, window)
                .with_annotation_slot(self.editor.read(cx).can_annotate())
        });
        // 滚动轴让位：Full 模式下文本区右缘收窄一个滚动轴宽度。
        let scrollbar_width = if mode == EditorMode::Full {
            SCROLLBAR_WIDTH
        } else {
            Pixels::ZERO
        };
        let text_right = bounds.right() - scrollbar_width;
        let is_split =
            display_snapshot.diff_layout() == crate::DiffLayout::Split && mode == EditorMode::Full;
        let (pane_left, split_geometry) = if is_split {
            let left_gutter_dimensions = gutter_dimensions
                .unwrap_or_else(|| self::gutter_dimensions(&display_snapshot, window));
            let geom = split::SplitPaneGeometry::compute(
                bounds,
                text_right,
                scrollbar_width,
                left_gutter_dimensions,
            );
            (geom.right_bounds.left(), Some(geom))
        } else {
            (bounds.left(), None)
        };
        let gutter_bounds = gutter_dimensions.map(|dimensions| Bounds {
            origin: point(pane_left, bounds.top()),
            size: size(dimensions.width, bounds.size.height),
        });
        let text_left =
            pane_left + gutter_dimensions.map_or(Pixels::ZERO, GutterDimensions::full_width);
        let text_clip_left =
            pane_left + gutter_dimensions.map_or(Pixels::ZERO, |dimensions| dimensions.width);
        let font_id = window.text_system().resolve_font(&font);
        let em_advance = window
            .text_system()
            .em_advance(font_id, font_size)
            .expect("编辑器字体必须包含拉丁字形");
        let wrap_edge_safety = wrap_edge_safety(soft_wrap, em_advance);
        // 右侧余量属于编辑器的布局几何，而非换行器的临时扣减。
        // 绘制仍可覆盖完整文本区，避免边缘字形被裁剪；
        // 换行、滚动和行背景则共同以缩减后的文本布局区为准。
        let text_layout_right = (text_right - wrap_edge_safety).max(text_left);
        let text_bounds = Bounds {
            origin: point(text_left, bounds.top()),
            size: size(
                (text_layout_right - text_left).max(Pixels::ZERO),
                bounds.size.height,
            ),
        };
        let scrollbar_bounds = Bounds {
            origin: point(text_right, bounds.top()),
            size: size(scrollbar_width, bounds.size.height),
        };
        let geometry = EditorGeometry {
            text_bounds,
            text_clip_bounds: Bounds {
                origin: point(text_clip_left, bounds.top()),
                size: size(
                    (text_right - text_clip_left).max(Pixels::ZERO),
                    bounds.size.height,
                ),
            },
            gutter: gutter_bounds.zip(gutter_dimensions),
        };
        let wrap_width = calculate_wrap_width(
            soft_wrap,
            text_bounds.size.width,
            preferred_line_length,
            em_advance,
        );
        // 设置换行宽度（变化才重排），随后从最新渲染快照读取显示拓扑供本帧布局使用。
        let display_snapshot = self.editor.update(cx, |editor, cx| {
            editor.set_wrap_width(wrap_width, font.clone(), font_size, cx);
            editor.resize_single_default_page(bounds.size.height, line_height, cx);
            render_snapshot = editor.snapshot(window, cx);
            render_snapshot.display_snapshot().clone()
        });
        let content_width = if display_snapshot.is_wrapped() {
            text_bounds.size.width
        } else {
            self.editor.update(cx, |editor, cx| {
                let longest_row = editor.longest_display_row(cx);
                editor.longest_line_width(longest_row, font.clone(), font_size, window, cx)
            }) + CARET_WIDTH
        };
        let sticky_header_height = display_snapshot
            .sticky_buffer_header(DisplayRow::ZERO)
            .map_or(Pixels::ZERO, |_| line_height * FILE_HEADER_HEIGHT as f32);
        self.editor.update(cx, |editor, cx| {
            editor.prepare_scroll_viewport(
                text_bounds.size,
                content_width,
                line_height,
                sticky_header_height,
                cx,
            );
            // 垂直自动滚动在布局前应用：光标行进出视口的锚点修正只依赖行与视口几何，提前消费后首遍布局即为最终布局，光标移动帧不再整帧重排。
            editor.apply_pending_autoscroll_vertical(cx);
        });
        let (start_row, scroll_offset) = {
            let render_snapshot = self.editor.read(cx).snapshot(window, cx);
            (
                render_snapshot.scroll_anchor().row(),
                render_snapshot.scroll_offset(),
            )
        };
        let visible_rows = visible_display_row_range(
            start_row,
            display_snapshot.line_count(),
            text_bounds.size.height,
            scroll_offset.y,
            line_height,
        );
        // placeholder 也经同一显示快照管线；本帧先由显示游标取得源范围，
        // 随后重新从同一快照起点创建布局游标，两个消费方都按顺序推进。
        let placeholder = render_snapshot.placeholder_display_snapshot().cloned();
        let layout_snapshot = placeholder.as_ref().unwrap_or(&display_snapshot);
        let selection_ranges = if placeholder.is_some() {
            Vec::new()
        } else {
            selections
                .as_slice()
                .iter()
                .filter(|selection| !selection.is_caret())
                .filter_map(|selection| layout_snapshot.project_text_range(selection.range()).ok())
                .flatten()
                .collect()
        };
        let layout_visible_rows = visible_display_row_range(
            start_row,
            layout_snapshot.line_count(),
            text_bounds.size.height,
            scroll_offset.y,
            line_height,
        );
        let primary_caret_column = layout_snapshot
            .selection_head_display_point(*selections.primary())
            .ok()
            .map(|point| point.column().get());
        let visible_source_ranges = {
            let block_rows =
                layout_snapshot.block_row_range_for_display_rows(layout_visible_rows.clone());
            if block_rows.is_empty() {
                Vec::new()
            } else {
                layout_snapshot
                    .chunks(block_rows, HighlightStyles::default(), None)
                    .source_line_ranges()
            }
        };
        let visible_source_lines = source_ranges_bounds(&visible_source_ranges);
        let active_lines =
            render_snapshot.active_lines_in_range(&selections, visible_source_lines.as_ref());
        let fold_anchor_lines: BTreeSet<Line> = visible_source_lines
            .clone()
            .map(|range| {
                display_snapshot
                    .fold_anchor_lines_in_range(range)
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
        // diff 与搜索装饰由显示链按显示版本投影；本帧只取当前视口的行范围。
        let diff_decorations = display_snapshot.diff_decorations_for_viewport(visible_rows.clone());
        let search_decorations = display_snapshot.search_decorations();
        let hunk_render = diff_decorations.rendering_for_viewport(visible_rows.clone());
        let fold_query_range = visible_source_lines.clone();
        let guide_query_range = visible_source_lines.clone();
        let frame_cache_handle = self.editor.read(cx).frame_cache();
        let (mut layout, foldable_lines, split_pane) =
            {
                let mut frame_cache = frame_cache_handle.borrow_mut();
                if self.layout_writeback_pass == 0 {
                    frame_cache.begin_frame(font_size, window.scale_factor());
                }
                let mut layout = layout_visible_lines_from_viewport(
                    VisibleViewport {
                        display_snapshot: layout_snapshot,
                        diff_decorations: &diff_decorations,
                        placeholder_mode: placeholder.is_some(),
                        visible_source_ranges,
                        visible_source_lines,
                        selection_ranges,
                        minimum_contrast_for_highlights:
                            SettingsStore::minimum_contrast_for_highlights(cx),
                    },
                    presentation.clone(),
                    search_decorations.as_deref(),
                    VisibleLineLayoutParams {
                        geometry,
                        active_lines: &active_lines,
                        fold_anchor_lines: &fold_anchor_lines,
                        start_row,
                        scroll_offset,
                        primary_caret_column,
                        line_height,
                    },
                    &mut frame_cache,
                    window,
                    cx,
                );
                if is_split {
                    // Split 模式下跨栏块（文件头、片段展开分隔条、默认页面、行内标注）全宽覆盖左栏 + 流桥 + 右栏。
                    layout.block_clip_bounds = Bounds::new(
                        bounds.origin,
                        size(
                            (text_right - bounds.left()).max(Pixels::ZERO),
                            bounds.size.height,
                        ),
                    );
                    for block in &mut layout.blocks {
                        block.origin.x = layout.block_clip_bounds.left();
                    }
                }
                let left_selection = self.editor.read(cx).split_left_selection();
                let split_pane = split_geometry
                    .and_then(|split_geom| {
                        split::layout_split_pane(
                            split::SplitPaneLayoutParams {
                                display_snapshot: &display_snapshot,
                                geometry: split_geom,
                                visible_rows: visible_rows.clone(),
                                start_row,
                                scroll_offset,
                                line_height,
                                left_selection,
                                minimum_contrast_for_highlights:
                                    SettingsStore::minimum_contrast_for_highlights(cx),
                            },
                            &mut frame_cache,
                            window,
                            cx,
                        )
                    })
                    .map(Rc::new);
                let cursor_line = layout_snapshot
                    .buffer_snapshot()
                    .byte_to_line(selections.primary().head())
                    .ok();
                let gutter_hovered = layout
                    .gutter
                    .as_ref()
                    .is_some_and(|gutter| gutter.bounds.contains(&window.mouse_position()));
                let visible_cursor_line = cursor_line.filter(|line| {
                    layout.gutter.as_ref().is_some_and(|gutter| {
                        gutter.rows.iter().any(|row| row.logical_line == *line)
                    })
                });
                let foldable_lines = frame_cache.foldable_lines(
                    display_snapshot.version(),
                    gutter_hovered,
                    fold_query_range,
                    visible_cursor_line,
                    |hovered_range| {
                        if gutter_hovered {
                            hovered_range.map_or_else(BTreeSet::new, |range| {
                                display_snapshot.foldable_lines_in_range(range.clone())
                            })
                        } else {
                            display_snapshot.foldable_lines_at_lines(visible_cursor_line)
                        }
                    },
                );
                (layout, foldable_lines, split_pane)
            };
        if let Some(gutter) = &mut layout.gutter {
            for row in &mut gutter.rows {
                if row.line_number.is_some() && row.crease != Some(true) {
                    row.crease = foldable_lines.contains(&row.logical_line).then_some(false);
                }
            }
        }
        let cursor_shape = self.editor.read(cx).cursor_shape();
        let cursor_params = CursorLayoutParams {
            line_height,
            em_advance,
            font_size,
            shape: cursor_shape,
        };
        let mut ime_caret_bounds = layout_primary_caret(&selections, &layout, cursor_params);
        // 水平自动滚动：光标 x 进出视口时只平移本帧布局（水平滚动是均匀平移），不再整帧重排。
        let scrolled_horizontal = self.editor.update(cx, |editor, _| {
            let scroll_offset = editor.scroll_offset();
            editor.complete_autoscroll_horizontal(
                ime_caret_bounds.map(|caret| caret.left() - text_bounds.left() + scroll_offset.x),
                ime_caret_bounds.map(|caret| caret.right() - text_bounds.left() + scroll_offset.x),
            )
        });
        if scrolled_horizontal {
            let new_scroll_offset = self.editor.read(cx).scroll_offset();
            // 内容原点 = text_left - scroll_offset.x：滚动增大时内容向左平移。
            let delta = point(scroll_offset.x - new_scroll_offset.x, Pixels::ZERO);
            layout.translate(delta);
            ime_caret_bounds = ime_caret_bounds.map(|bounds| bounds + delta);
        }
        // 占位符元素按最终行原点 prepaint，随后由 paint 阶段绘制。
        layout.prepaint_line_elements(window, cx);
        // 行内元素实测宽度回写显示层：渲染层不保存宽度权威，折叠层按 id 持有它。
        // 宽度变化会改变软换行拓扑，必须用更新后的显示快照重新布局本帧；
        // 元素实测宽度是元素与占位符文本的纯函数，与换行宽度无关，因此至多重跑一次即收敛。
        let widths = layout
            .lines
            .iter()
            .flat_map(|line| line.line.fragments.iter())
            .filter_map(|fragment| match fragment {
                LineFragment::Element { id, size, .. } => Some((*id, size.width)),
                LineFragment::Text(_) => None,
            });
        let widths_changed = self
            .editor
            .update(cx, |editor, cx| editor.update_renderer_widths(widths, cx));
        if widths_changed && self.layout_writeback_pass < MAX_LAYOUT_WRITEBACK_PASSES {
            self.layout_writeback_pass += 1;
            return self.prepaint(None, _inspector_id, bounds, _request_layout, window, cx);
        }
        let sticky_buffer_header = display_snapshot.sticky_buffer_header(start_row);
        let sticky_source_row = sticky_buffer_header
            .as_ref()
            .map(|header| header.source_row);
        let (laid_out_blocks, resized_blocks) =
            layout_block_elements(&layout, sticky_source_row, &self.editor, window, cx);
        let block_height_changed = if resized_blocks.is_empty() {
            false
        } else {
            self.editor
                .update(cx, |editor, cx| editor.resize_blocks(resized_blocks, cx))
        };
        if block_height_changed && self.layout_writeback_pass < MAX_LAYOUT_WRITEBACK_PASSES {
            self.layout_writeback_pass += 1;
            return self.prepaint(None, _inspector_id, bounds, _request_layout, window, cx);
        }
        let block_elements = prepaint_block_elements(laid_out_blocks, window, cx);
        let (sticky_buffer_header, sticky_header_bottom) =
            if let Some(sticky) = sticky_buffer_header {
                let (element, origin_y) = build_sticky_buffer_header(
                    &layout,
                    sticky,
                    start_row,
                    scroll_offset,
                    &self.editor,
                    window,
                    cx,
                );
                (
                    Some(element),
                    Some(origin_y + line_height * FILE_HEADER_HEIGHT as f32),
                )
            } else {
                (None, None)
            };
        let sticky_scope = if mode == EditorMode::Full && placeholder.is_none() {
            build_sticky_scope(
                &layout,
                StickyScopeBuildParams {
                    start_row,
                    scroll_offset_y: scroll_offset.y,
                    sticky_header_bottom,
                    gutter_dimensions,
                    font: font.clone(),
                    font_size,
                },
                &self.editor,
                window,
                cx,
            )
        } else {
            None
        };
        let sticky_top_height = sticky_header_height
            + sticky_scope
                .as_ref()
                .map_or(Pixels::ZERO, |scope| scope.visible_height);
        if placeholder.is_none() {
            let guides = guide_query_range
                .clone()
                .map(|rows| self.editor.read(cx).indent_guides(rows, cx))
                .unwrap_or_default();
            let active_indices = self.editor.update(cx, |editor, cx| {
                editor.active_indent_guide_indices(&guides, cx)
            });
            let scroll_x = self.editor.read(cx).scroll_offset().x;
            layout.indent_guides = layout_indent_guides(
                &layout,
                &guides,
                &active_indices,
                text_bounds.left() - scroll_x,
                text_bounds.left(),
                &mut IndentGuideShaper {
                    window: &mut *window,
                    font: &font,
                    font_size,
                },
            );
        }
        let layout = Rc::new(layout);
        let input_layout = EditorInputLayout::from_layout(&layout);
        self.editor.update(cx, |editor, cx| {
            editor.resolve_pending_drag_hit_test(&input_layout, cx);
        });
        let selections = self.editor.read(cx).selections(cx);
        let selected_whitespace =
            layout_selected_whitespace(&selections, &layout, line_height, window, cx);
        // 所有背景源逐行合成为互不重叠的片段；无活动光标时不布局 caret、也不驱动光标动画。
        let (selection_segments, mut carets) = if render_snapshot.has_active_text_target() {
            layout_selections(
                &selections,
                &layout,
                render_snapshot.has_cursor().then_some(cursor_params),
                window,
                cx,
            )
        } else {
            (vec![Vec::new(); layout.lines.len()], Vec::new())
        };
        let animate_caret = selections.len() == 1
            && carets.len() == 1
            && matches!(cursor_shape, CursorShape::Bar | CursorShape::Block)
            && !cx.reduce_motion()
            && self.editor.read(cx).cursor_animation_enabled();
        if animate_caret {
            let offset = selections.primary().head();
            let bounds = carets[0].quad.bounds;
            let viewport_bounds = layout.text_clip_bounds;
            carets[0].animated_bounds = self.editor.update(cx, |editor, _| {
                let viewport = CursorViewport {
                    text_bounds: viewport_bounds,
                    scroll: editor.scroll_offset(),
                    line_height,
                    em_advance,
                };
                editor.update_cursor_animation(offset, bounds, viewport, Instant::now())
            });
            if carets[0].animated_bounds.is_some() {
                window.request_animation_frame();
            }
        } else {
            self.editor
                .update(cx, |editor, _| editor.clear_cursor_animation());
        }
        let background_fragments = layout_background_fragments(&layout, &selection_segments, cx);
        let mut bracket_matches = Vec::new();
        if let Some(pair) = matching_bracket_pair {
            layout_bracket_pair(pair, &layout, line_height, &mut bracket_matches, cx);
        }
        // hunk 竖条范围与状态色（竖条不随展开变化；行背景按行状态另行绘制）。
        let hunk_strips = Arc::new(hunk_render.strips.clone());
        let gutter = prepaint_gutter(
            &layout,
            &diff_decorations,
            &hunk_render,
            &self.editor,
            window,
            cx,
        );
        // 折叠占位符点击 hitbox：直接取占位符元素片段的实测像素范围。
        // 与元素绘制同源，水平窗口裁剪时不会再用整行合并字节去近似窗口文本。
        let placeholder_hitboxes = {
            let mut hitboxes = Vec::new();
            for line in &layout.lines {
                for fragment in &line.line.fragments {
                    let LineFragment::Element { offset, size, .. } = fragment else {
                        continue;
                    };
                    hitboxes.push((
                        window.insert_hitbox(
                            Bounds::from_corners(
                                point(line.origin.x + offset.x, line.origin.y),
                                point(
                                    line.origin.x + offset.x + size.width,
                                    line.origin.y + line_height,
                                ),
                            ),
                            HitboxBehavior::BlockMouse,
                        ),
                        line.logical_line.expect("折叠合并行必须携带逻辑行"),
                    ));
                }
            }
            Arc::new(hitboxes)
        };
        let diff_hunk_controls = build_diff_hunk_controls(
            &layout,
            &diff_decorations.visible_controls(&visible_rows),
            sticky_top_height,
            &self.editor,
            window,
            cx,
        );
        let mut scrollbar = layout_scrollbar(&mode, scrollbar_bounds, &self.editor, cx, window);
        // 标记缓存随显示版本失效；这里按当前轨道几何触发后台刷新，渲染帧只读缓存。
        if let Some(scrollbar) = &scrollbar {
            self.editor.update(cx, |editor, cx| {
                editor.refresh_scrollbar_markers(
                    display_snapshot.clone(),
                    scrollbar.hitbox.bounds,
                    scrollbar.scroll_per_pixel,
                    line_height,
                    cx,
                );
            });
        }
        // 光标位置是逐帧快速标记：直接从选择集合解析显示行，不走后台慢标记缓存；
        // 光标滚出视口时标记仍停在其文档位置，而不是随可见行消失。
        if let Some(scrollbar) = &mut scrollbar {
            let rows = selections
                .as_slice()
                .iter()
                .copied()
                .filter_map(|selection| {
                    layout
                        .display_snapshot
                        .selection_head_display_point(selection)
                        .ok()
                        .map(|point| point.row().get())
                });
            scrollbar.cursor_markers = cursor_marker_geometry(
                rows,
                scrollbar.hitbox.bounds,
                scrollbar.scroll_per_pixel,
                line_height,
            );
        }

        // 整行差异背景范围（内容区与 gutter 共用；未展开的修改/删除 hunk 只由竖条/三角提示）。
        let hollow_blocks = Arc::new(hunk_render.hollow_blocks.clone());
        PrepaintState {
            layout,
            background_fragments,
            bracket_matches,
            selected_whitespace,
            carets: if render_snapshot.show_cursor() {
                carets
            } else {
                Vec::new()
            },
            ime_caret_bounds,
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            gutter,
            diff_hunk_controls,
            placeholder_hitboxes,
            hunk_strips,
            hollow_blocks,
            editor_hunk_parts: Arc::new(hunk_render.editor_hunk_parts.clone()),
            scrollbar,
            split_pane,
            block_elements,
            sticky_scope,
            sticky_buffer_header,
            scrolled_from_top: mode == EditorMode::Full
                && (start_row > DisplayRow::ZERO || scroll_offset.y > px(0.5)),
            em_advance,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.editor.read(cx).focus_handle();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        let can_annotate = self.editor.read(cx).can_annotate();
        let (annotation_paints, marked_lines) =
            layout_annotations(&self.editor, &prepaint.layout, window, cx);
        self.register_mouse_and_scroll_handlers(
            prepaint,
            &focus,
            can_annotate,
            marked_lines,
            window,
            cx,
        );
        if let Some(split_pane) = &prepaint.split_pane {
            split::paint_split_pane(split_pane, window, cx);
        }
        paint_gutter(
            &mut prepaint.gutter,
            GutterPaintData {
                layout: &prepaint.layout,
                hunk_strips: &prepaint.hunk_strips,
                hollow_blocks: &prepaint.hollow_blocks,
                editor_hunk_parts: &prepaint.editor_hunk_parts,
                can_annotate,
                annotation_paints: &annotation_paints,
            },
            window,
            cx,
        );
        // 折叠占位符可点击：hover 时手型光标。
        for (hitbox, _) in prepaint.placeholder_hitboxes.iter() {
            if hitbox.is_hovered(window) {
                window.set_cursor_style(CursorStyle::PointingHand, hitbox);
            }
        }
        // 文件 header 与 excerpt 分隔块使用独立的整编辑器裁剪区，并在 gutter 之后绘制以覆盖行号区域。
        window.with_content_mask(
            Some(ContentMask {
                bounds: prepaint.layout.block_clip_bounds,
            }),
            |window| {
                for block in &mut prepaint.block_elements {
                    block.paint(window, cx);
                }
            },
        );
        window.with_content_mask(
            Some(ContentMask {
                bounds: prepaint.layout.text_clip_bounds,
            }),
            |window| {
                // git diff 整行背景只画展开态行（未展开的 hunk 只由 gutter 竖条提示）。
                let diff_colors = color::current(cx);
                for line in &prepaint.layout.lines {
                    for (rows, content_kind, _marker_kind) in prepaint.editor_hunk_parts.iter() {
                        if rows.contains(&line.row.get()) {
                            let bounds = Bounds::from_corners(
                                point(prepaint.layout.text_clip_bounds.left(), line.origin.y),
                                point(
                                    prepaint.layout.text_clip_bounds.right(),
                                    line.origin.y + prepaint.layout.line_height,
                                ),
                            );
                            window.paint_quad(fill(
                                bounds,
                                editor_hunk_background_color(diff_colors, *content_kind),
                            ));
                        }
                    }
                    let diff_layout = prepaint.layout.display_snapshot.diff_layout();
                    let Some(background) = line.git_diff.and_then(|status| {
                        row_diff_background_color(diff_colors, status, diff_layout)
                    }) else {
                        continue;
                    };
                    let bounds = Bounds::from_corners(
                        point(prepaint.layout.text_clip_bounds.left(), line.origin.y),
                        point(
                            prepaint.layout.text_clip_bounds.right(),
                            line.origin.y + prepaint.layout.line_height,
                        ),
                    );
                    window.paint_quad(fill(bounds, background));
                }
                // hollow 块的水平边框按连续行区间合并绘制，避免相邻行边框叠加成逐行网格。
                for block in prepaint.hollow_blocks.iter() {
                    paint_hollow_block_edges(
                        window,
                        &prepaint.layout.lines,
                        block,
                        prepaint.layout.line_height,
                        prepaint.layout.text_clip_bounds.left(),
                        prepaint.layout.text_clip_bounds.right(),
                        diff_colors,
                    );
                }
                // 词级差异、选区与 run 背景共用行片段几何，逐段合成后绘制。
                paint_text_highlights(&annotation_paints, &prepaint.layout, window);
                paint_indent_guides(&prepaint.layout.indent_guides, window, cx);
                // 选区片段在前、其余背景在后，维持原有绘制层级。
                let line_height = prepaint.layout.line_height;
                let corner_radius = selection_corner_radius(line_height);
                for (ix, line) in prepaint.layout.lines.iter().enumerate() {
                    for fragment in prepaint.background_fragments[ix]
                        .iter()
                        .filter(|fragment| fragment.selection)
                    {
                        fragment.paint(line.origin.y, line_height, corner_radius, window);
                    }
                }
                for bracket_match in prepaint.bracket_matches.drain(..) {
                    window.paint_quad(bracket_match);
                }
                for (ix, line) in prepaint.layout.lines.iter().enumerate() {
                    for fragment in prepaint.background_fragments[ix]
                        .iter()
                        .filter(|fragment| !fragment.selection)
                    {
                        fragment.paint(line.origin.y, line_height, corner_radius, window);
                    }
                }
                // 文本片段各自绘制，折叠占位符元素在 prepaint 阶段已就位。
                let line_height = prepaint.layout.line_height;
                for line in &prepaint.layout.lines {
                    // 单个字形绘制失败只跳过该行，不能让整个窗口崩溃。
                    let _ = line.paint(line_height, window, cx);
                }
                if let Some(markers) = &prepaint.selected_whitespace {
                    markers.paint(window, cx);
                }
                for caret in prepaint.carets.drain(..) {
                    let target_origin = caret.quad.bounds.origin;
                    let mut quad = caret.quad;
                    if let Some(bounds) = caret.animated_bounds {
                        quad.bounds = bounds;
                    }
                    let delta = point(
                        quad.bounds.origin.x - target_origin.x,
                        quad.bounds.origin.y - target_origin.y,
                    );
                    window.paint_quad(quad);
                    if let Some((text, origin)) = caret.block_text {
                        let origin = point(origin.x + delta.x, origin.y + delta.y);
                        let _ = text.paint(origin, line_height, TextAlign::Left, None, window, cx);
                    }
                }
                for controls in &mut prepaint.diff_hunk_controls {
                    if let Some(element) = &mut controls.element {
                        element.paint(window, cx);
                    }
                }
            },
        );
        // 仅在滚离顶部时绘制视口顶缘背景色渐隐，停在第 1 行时避免遮挡首行光标与当前行高亮；
        // 绘制在正文之上、粘性作用域与悬浮文件头之下，使其与粘性头部自然衔接。
        if prepaint.scrolled_from_top {
            Divider::paint_top_fade(
                prepaint.layout.block_clip_bounds,
                color::current(cx).canvas,
                window,
            );
        }
        // 粘性作用域绘制在正文与 diff 操作栏之上、粘性文件头之下，按自身裁剪框裁切，避免被下一个文件头顶出时越过文件头顶部。
        if let Some(scope) = &mut prepaint.sticky_scope {
            window.with_content_mask(
                Some(ContentMask {
                    bounds: scope.clip_bounds,
                }),
                |window| {
                    scope.element.paint(window, cx);
                },
            );
        }
        // 悬浮文件标题最后覆盖正文和 gutter；卡片自身不透明且带轻量阴影，四周留白保持透明以便下方 diff 色条与代码自然流过。
        window.with_content_mask(
            Some(ContentMask {
                bounds: prepaint.layout.block_clip_bounds,
            }),
            |window| {
                if let Some(header) = &mut prepaint.sticky_buffer_header {
                    header.paint(window, cx);
                }
            },
        );
        if let Some(scrollbar) = &prepaint.scrollbar {
            let colors = color::current(cx);
            // 轨道背景位于 marker 与 thumb 下方；默认主题使用透明色。
            window.paint_quad(fill(
                scrollbar.hitbox.bounds,
                colors.scrollbar_track_background,
            ));
            // marker 图层位于 track 之上、thumb 之下；Git diff、搜索结果与标注分别占用独立列。
            for marker in scrollbar
                .marker_groups
                .iter()
                .flatten()
                .flat_map(|markers| markers.iter())
            {
                let column_x = marker_column_x_range_at(
                    scrollbar.hitbox.bounds,
                    match marker.kind {
                        ScrollbarMarkerKind::Git(_) => 0,
                        ScrollbarMarkerKind::Search => 1,
                        ScrollbarMarkerKind::Annotation(_) => 2,
                    },
                );
                let marker_color = match marker.kind {
                    ScrollbarMarkerKind::Git(marker_kind) => {
                        editor_hunk_marker_color(colors, marker_kind)
                    }
                    ScrollbarMarkerKind::Search => colors.search_match_background,
                    ScrollbarMarkerKind::Annotation(color) => color,
                };
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(column_x.start, marker.y_range.start),
                        point(column_x.end, marker.y_range.end),
                    ),
                    marker_color,
                ));
            }
            // 光标位置快速标记：满宽短标记，覆盖在慢标记之上（对齐 fast markers）。
            for bounds in &scrollbar.cursor_markers {
                window.paint_quad(fill(*bounds, colors.editor_cursor));
            }
            if let Some(thumb_bounds) = scrollbar.thumb_bounds {
                let thumb_color = match scrollbar.thumb_state {
                    ScrollbarThumbState::Dragging => colors.scrollbar_thumb_active_background,
                    ScrollbarThumbState::Hovered => colors.scrollbar_thumb_hover_background,
                    ScrollbarThumbState::Idle => colors.scrollbar_thumb_background,
                };
                window.paint_quad(fill(thumb_bounds, thumb_color));
                // 拖动中整窗用 Arrow（指针可能已移出轨道），否则仅轨道内 Arrow。
                if scrollbar.thumb_state == ScrollbarThumbState::Dragging {
                    window.set_window_cursor_style(CursorStyle::Arrow);
                } else {
                    window.set_cursor_style(CursorStyle::Arrow, &scrollbar.hitbox);
                }
            }
        }
        let input_layout = EditorInputLayout::from_layout(&prepaint.layout);
        self.editor.update(cx, |editor, _| {
            editor.set_input_layout(input_layout);
            editor.set_ime_caret_geometry(bounds, prepaint.ime_caret_bounds);
        });
    }
}

struct VisibleViewport<'a> {
    display_snapshot: &'a DisplaySnapshot,
    diff_decorations: &'a DiffDecorationSnapshot,
    placeholder_mode: bool,
    visible_source_ranges: Vec<Range<Line>>,
    visible_source_lines: Option<Range<Line>>,
    selection_ranges: Vec<DisplayRange>,
    minimum_contrast_for_highlights: f32,
}

pub(crate) fn gutter_dimensions(
    display_snapshot: &DisplaySnapshot,
    window: &mut Window,
) -> GutterDimensions {
    let text_style = window.text_style();
    let font_size = text_style.font_size.to_pixels(window.rem_size());
    let digits = "0000000000";
    let run = TextRun {
        len: digits.len(),
        font: text_style.font(),
        color: text_style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped_digits = window
        .text_system()
        .shape_line(digits.into(), font_size, &[run], None);
    GutterDimensions::line_numbers_only(
        display_snapshot.buffer_snapshot().line_count(),
        shaped_digits.width / digits.len() as f32,
        shaped_digits.descent,
    )
}

#[cfg(test)]
#[path = "element/tests/mod.rs"]
mod tests;
