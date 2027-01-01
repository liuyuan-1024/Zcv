//! Editor 视图滚动状态。

use crate::{FileBlockId, custom_blocks::CustomBlockId, file_blocks::FileBlock};
use zcv_multi_buffer::MultiBufferAnchor;

use gpui::{OngoingScroll, Pixels, Point, TouchPhase, point, px};
use zcv_text::Affinity;

use super::display_map::{DisplayBias, DisplayColumn, DisplayPoint, DisplayRow, DisplaySnapshot};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ScrollViewport {
    line_count: usize,
    width: Pixels,
    height: Pixels,
    content_width: Pixels,
    line_height: Pixels,
    /// 覆盖在正文顶部的悬浮区域；自动滚动必须把目标行放到它下方。
    top_inset: Pixels,
}

/// 垂直滚轮触底或触顶时的冒泡策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OverscrollBehavior {
    /// 到达边界后允许继续向外层滚动容器冒泡。
    Propagate,
    /// 只要存在可滚溢出内容，边界处仍吸收垂直滚轮事件不穿透外层。
    ContainVertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScrollPolicy {
    pub(crate) overscroll: OverscrollBehavior,
    pub(crate) overlay_scrollbar: bool,
}

impl ScrollPolicy {
    pub(crate) fn for_mode(mode: &crate::view::EditorMode) -> Self {
        match mode {
            crate::view::EditorMode::AutoHeight { .. } => Self {
                overscroll: OverscrollBehavior::ContainVertical,
                overlay_scrollbar: true,
            },
            crate::view::EditorMode::SingleLine | crate::view::EditorMode::Full => Self {
                overscroll: OverscrollBehavior::Propagate,
                overlay_scrollbar: false,
            },
        }
    }
}

/// 垂直滚动轴 thumb 的三态。
///
/// 状态跨帧持久存于 ScrollManager（滚动状态归属 Editor），每帧由 EditorElement 读取决定绘制颜色与事件分支。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ScrollbarThumbState {
    #[default]
    Idle,
    Hovered,
    Dragging,
}

/// 长期滚动位置：组合锚点 + 锚点行内像素余量。
///
/// 显示行与像素位置在消费时按当前 DisplaySnapshot 解析；不长期保存 DisplayPoint。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ScrollAnchor {
    pub(super) anchor: MultiBufferAnchor,
    file_block: Option<(FileBlockId, usize)>,
    pub(super) offset: Point<Pixels>,
}

impl ScrollAnchor {
    fn new() -> Self {
        Self {
            anchor: MultiBufferAnchor::Min,
            file_block: None,
            offset: point(px(0.0), px(0.0)),
        }
    }
}

/// 待应用的自动滚动请求。
///
/// 目标以组合锚点保存，显示点（DisplayPoint）在应用时按当前布局换算：
/// 软换行宽度在首帧布局时才确定，提前换算会把换行前的显示行号固化进请求，导致长行文件导航时滚动不到位。
#[derive(Debug, Clone, Copy, PartialEq)]
enum PendingAutoscroll {
    /// 最小滚动：目标行进出视口才滚动（正常编辑跟随）。
    Fit(MultiBufferAnchor, DisplayBias),
    FileBlock(FileBlockId),
    FitCustomBlock(CustomBlockId),
    /// 顶部相对定位：目标行固定在视口顶部下方指定行数（导航跳转）。
    TopRelative {
        anchor: MultiBufferAnchor,
        offset_rows: usize,
    },
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ScrollManager {
    /// 权威长期位置。
    anchor: ScrollAnchor,
    /// 当前帧派生显示点；由锚点按快照解析，供不持有快照的读取方（布局、滚动条几何）使用。
    display_point: DisplayPoint,
    viewport: Option<ScrollViewport>,
    pending_autoscroll: Option<PendingAutoscroll>,
    /// 本次自动滚动请求的水平部分待布局后钳制（垂直部分已在布局前应用）。
    pending_horizontal_autoscroll: bool,
    thumb_state: ScrollbarThumbState,
    /// 与 gpui 滚动容器共用的滚轮手势主轴状态。
    ongoing_scroll: OngoingScroll,
}

impl ScrollViewport {
    /// 构造视口度量；行数与尺寸做下限保护。
    pub(crate) fn new(
        line_count: usize,
        width: Pixels,
        height: Pixels,
        content_width: Pixels,
        line_height: Pixels,
        top_inset: Pixels,
    ) -> Self {
        let height = height.max(Pixels::ZERO);
        Self {
            line_count: line_count.max(1),
            width: width.max(Pixels::ZERO),
            height,
            content_width: content_width.max(Pixels::ZERO),
            line_height,
            top_inset: top_inset.max(Pixels::ZERO).min(height),
        }
    }
}

impl ScrollManager {
    /// 当前帧派生显示点。
    pub(super) fn anchor(&self) -> DisplayPoint {
        self.display_point
    }

    /// 视口顶部对应的长期源码锚点（位置权威）。
    pub(super) fn scroll_anchor(&self) -> MultiBufferAnchor {
        self.anchor.anchor
    }

    pub(super) fn offset(&self) -> Point<Pixels> {
        self.anchor.offset
    }

    /// 按当前快照从权威锚点重新解析派生显示点。
    pub(super) fn refresh(&mut self, snapshot: &DisplaySnapshot) {
        if let Some((id, row_offset)) = self.anchor.file_block {
            if let Some(row) = snapshot.row_for_file_block(id) {
                self.display_point =
                    DisplayPoint::new(DisplayRow::new(row.get() + row_offset), DisplayColumn::ZERO);
                return;
            }
            self.anchor.file_block = None;
        }
        if let Some(point) =
            resolve_display_point(snapshot, &self.anchor.anchor, DisplayBias::Right)
        {
            self.display_point = point;
        }
    }
    pub(super) fn preserve_row(
        &mut self,
        top: Pixels,
        anchor: MultiBufferAnchor,
        before: &DisplaySnapshot,
        after: &DisplaySnapshot,
    ) {
        let Some(viewport) = &mut self.viewport else {
            return;
        };
        let Some(old) = resolve_display_point(before, &anchor, DisplayBias::Right) else {
            return;
        };
        let Some(new) = resolve_display_point(after, &anchor, DisplayBias::Right) else {
            return;
        };
        let height = viewport.line_height;
        viewport.line_count = after.line_count().max(1);
        let top = top + height * new.row().get() - height * old.row().get();
        self.scroll_to(top, after);
    }

    /// 捕获当前视口相对某个源码锚点的精确像素位置，供拓扑变换（如双模式切换）后零漂移恢复。
    pub(super) fn capture_preservation(
        &self,
        snapshot: &DisplaySnapshot,
    ) -> Option<(MultiBufferAnchor, Pixels, usize)> {
        let anchor = self.anchor.anchor;
        let old_row = resolve_display_point(snapshot, &anchor, DisplayBias::Right)?
            .row()
            .get();
        Some((anchor, self.scroll_top(), old_row))
    }

    /// 按源码锚点在变换前后的显示行差值平移 `scroll_top`，严格保持该锚点在视口中的垂直像素位置不变。
    pub(super) fn apply_preservation(
        &mut self,
        anchor: MultiBufferAnchor,
        old_top: Pixels,
        old_anchor_row: usize,
        snapshot: &DisplaySnapshot,
    ) {
        let Some(new_row) = resolve_display_point(snapshot, &anchor, DisplayBias::Right)
            .map(|point| point.row().get())
        else {
            return;
        };
        if let Some(viewport) = &mut self.viewport {
            let line_height = viewport.line_height;
            viewport.line_count = snapshot.line_count().max(1);
            let row_delta = new_row as isize - old_anchor_row as isize;
            let target_top = (old_top + line_height * row_delta as f32).max(Pixels::ZERO);
            self.scroll_to(target_top, snapshot);
        } else {
            self.anchor.anchor = anchor;
            self.anchor.file_block = None;
            self.display_point = DisplayPoint::new(DisplayRow::new(new_row), DisplayColumn::ZERO);
        }
    }

    /// 内容种类改变时沿同一文件身份迁移现有滚动状态，不生成导航请求。
    pub(super) fn reconcile_file_display(
        &mut self,
        previous: &[FileBlock],
        current: &[FileBlock],
        snapshot: &DisplaySnapshot,
    ) {
        let text = snapshot.buffer_snapshot();
        let replacement = |id: FileBlockId| {
            let path = &previous
                .iter()
                .find(|block| block.id == id)?
                .properties
                .path;
            let excerpt = text.excerpts().find(|excerpt| excerpt.path() == path)?;
            Some((
                path,
                text.anchor_at(excerpt.output_range().start(), Affinity::Before),
            ))
        };
        if let Some((id, _)) = self.anchor.file_block {
            if !current.iter().any(|block| block.id == id) {
                if let Some((path, anchor)) = replacement(id)
                    && text.source_path_for_anchor(&self.anchor.anchor) != Some(path.as_path())
                {
                    self.anchor.anchor = anchor;
                }
                self.anchor.file_block = None;
            }
        } else if let Some(path) = text.source_path_for_anchor(&self.anchor.anchor)
            && let Some(block) = current.iter().find(|block| block.properties.path == path)
        {
            self.anchor.file_block = Some((block.id, 0));
        }
        if let Some(PendingAutoscroll::FileBlock(id)) = self.pending_autoscroll
            && !current.iter().any(|block| block.id == id)
        {
            self.pending_autoscroll =
                replacement(id).map(|(_, anchor)| PendingAutoscroll::TopRelative {
                    anchor,
                    offset_rows: 0,
                });
        }
        self.refresh(snapshot);
    }

    pub(super) fn update_viewport(
        &mut self,
        viewport: ScrollViewport,
        snapshot: &DisplaySnapshot,
    ) -> bool {
        if viewport.line_height <= Pixels::ZERO {
            return false;
        }
        self.viewport = Some(viewport);

        let old_anchor = self.anchor;
        let old_point = self.display_point;
        self.set_scroll_left(self.anchor.offset.x);
        self.set_scroll_top(self.scroll_top(), snapshot);
        self.anchor != old_anchor || self.display_point != old_point
    }

    pub(super) fn scroll_by(&mut self, delta: Point<Pixels>, snapshot: &DisplaySnapshot) -> bool {
        let old_anchor = self.anchor;
        let old_point = self.display_point;
        self.pending_autoscroll = None;
        self.pending_horizontal_autoscroll = false;

        self.set_scroll_left(self.anchor.offset.x - delta.x);
        self.set_scroll_top(self.scroll_top() - delta.y, snapshot);

        self.anchor != old_anchor || self.display_point != old_point
    }

    /// 按滚轮手势的主轴过滤像素增量。
    ///
    /// 手势规则由 gpui 统一提供，与滚动容器使用同一实现；
    /// 行增量不经此过滤，直接按内容度量换算成像素后滚动。
    pub(super) fn filter_scroll_delta(
        &mut self,
        delta: &mut Point<Pixels>,
        touch_phase: TouchPhase,
    ) {
        self.ongoing_scroll.filter(delta, touch_phase);
    }

    pub(super) fn request_autoscroll(&mut self, anchor: MultiBufferAnchor, bias: DisplayBias) {
        self.pending_autoscroll = Some(PendingAutoscroll::Fit(anchor, bias));
    }

    /// 顶部相对定位：目标锚点固定在视口顶部下方指定行数。
    pub(super) fn request_scroll_to_top(&mut self, anchor: MultiBufferAnchor, offset_rows: usize) {
        self.pending_autoscroll = Some(PendingAutoscroll::TopRelative {
            anchor,
            offset_rows,
        });
    }

    pub(super) fn reveal_custom_block(&mut self, id: CustomBlockId) {
        self.pending_autoscroll = Some(PendingAutoscroll::FitCustomBlock(id));
    }
    pub(crate) fn request_file_block(&mut self, id: FileBlockId) {
        self.pending_autoscroll = Some(PendingAutoscroll::FileBlock(id));
    }

    /// 应用待自动滚动的垂直部分；目标显示点由锚点按当前布局快照解析。
    fn apply_autoscroll(&mut self, pending: PendingAutoscroll, snapshot: &DisplaySnapshot) {
        match pending {
            PendingAutoscroll::FitCustomBlock(id) => {
                if let Some((row, height, measured)) = snapshot.custom_block_info(id) {
                    self.ensure_rows_visible(row, height, snapshot);
                    if !measured {
                        self.pending_autoscroll = Some(PendingAutoscroll::FitCustomBlock(id));
                    }
                }
            }
            PendingAutoscroll::FileBlock(id) => {
                if let (Some(viewport), Some(row)) =
                    (self.viewport, snapshot.row_for_file_block(id))
                {
                    self.set_scroll_top(viewport.line_height * row.get(), snapshot);
                }
            }
            PendingAutoscroll::Fit(anchor, bias) => {
                if let Some(point) = resolve_display_point(snapshot, &anchor, bias) {
                    self.ensure_visible(point, snapshot);
                }
            }
            PendingAutoscroll::TopRelative {
                anchor,
                offset_rows,
            } => {
                let Some(viewport) = self.viewport else {
                    return;
                };
                let Some(point) = resolve_display_point(snapshot, &anchor, DisplayBias::Right)
                else {
                    return;
                };
                let row_top = viewport.line_height * point.row().get();
                self.set_scroll_top(
                    row_top - viewport.top_inset - viewport.line_height * offset_rows,
                    snapshot,
                );
            }
        }
    }

    pub(super) fn page_row_count(&self) -> Option<usize> {
        let viewport = self.viewport?;
        let visible_rows = (viewport.height / viewport.line_height).floor() as usize;
        Some(visible_rows.saturating_sub(1).max(1))
    }

    pub(super) fn scroll_page(&mut self, down: bool, snapshot: &DisplaySnapshot) -> bool {
        let viewport = match self.viewport {
            Some(viewport) => viewport,
            None => return false,
        };
        let distance = viewport.line_height * self.page_row_count().unwrap_or(1);
        let delta = if down {
            point(Pixels::ZERO, -distance)
        } else {
            point(Pixels::ZERO, distance)
        };
        self.scroll_by(delta, snapshot)
    }

    /// 可见区顶部滚动量（像素）。
    pub(super) fn scroll_top(&self) -> Pixels {
        let Some(viewport) = self.viewport else {
            return self.anchor.offset.y;
        };
        viewport.line_height * self.display_point.row().get() + self.anchor.offset.y
    }

    /// 可滚动上界：内容总高 − 视口高；未设置视口时为 0。
    pub(super) fn max_scroll_top(&self) -> Pixels {
        self.viewport.map_or(Pixels::ZERO, |viewport| {
            (viewport.line_height * viewport.line_count - viewport.height).max(Pixels::ZERO)
        })
    }

    /// 绝对滚动到指定顶部位置：清除待自动滚动，钳制到 [0, max_scroll_top]。
    /// 返回是否发生变化（供 Editor 包装层决定是否 notify）。
    pub(super) fn scroll_to(&mut self, scroll_top: Pixels, snapshot: &DisplaySnapshot) -> bool {
        let old_anchor = self.anchor;
        let old_point = self.display_point;
        self.pending_autoscroll = None;
        self.pending_horizontal_autoscroll = false;
        self.set_scroll_top(scroll_top, snapshot);
        self.anchor != old_anchor || self.display_point != old_point
    }

    /// 滚动轴 thumb 当前三态。
    pub(super) fn thumb_state(&self) -> ScrollbarThumbState {
        self.thumb_state
    }

    /// 置悬停态，返回是否发生变化。
    pub(super) fn set_thumb_hovered(&mut self) -> bool {
        self.update_thumb_state(ScrollbarThumbState::Hovered)
    }

    /// 置拖动态，返回是否发生变化。
    pub(super) fn set_thumb_dragged(&mut self) -> bool {
        self.update_thumb_state(ScrollbarThumbState::Dragging)
    }

    /// 复位为 Idle，返回是否发生变化。
    pub(super) fn reset_thumb_state(&mut self) -> bool {
        self.update_thumb_state(ScrollbarThumbState::Idle)
    }

    /// 布局前调用：消费待自动滚动点并只应用垂直部分（光标行进出视口的锚点修正）。
    ///
    /// 异步折行期间先按临时快照定位，实测结果到达后再从同一锚点定位。
    /// 垂直部分只依赖光标行与视口几何，不依赖布局；在布局前应用可让首遍布局即为最终布局。
    pub(super) fn apply_pending_autoscroll_vertical(&mut self, snapshot: &DisplaySnapshot) -> bool {
        // 视口未就绪（首帧布局前）时保留请求，由布局时的 update_viewport 设置视口后再次应用；
        // 否则 take 会吞掉请求导致导航定位丢失。
        if self.viewport.is_none() {
            return false;
        }
        let Some(pending) = self.pending_autoscroll else {
            return false;
        };
        // 插值快照只保证行映射可用。用户主动滚动仍会取消尚未完成的请求。
        if !snapshot.is_rewrapping() {
            self.pending_autoscroll = None;
        }
        // 本次请求的水平部分留给布局后钳制（需要光标像素坐标）。
        self.pending_horizontal_autoscroll = true;
        let old_anchor = self.anchor;
        let old_point = self.display_point;
        self.apply_autoscroll(pending, snapshot);
        self.anchor != old_anchor || self.display_point != old_point
    }

    /// 布局后调用：若本次有自动滚动请求则做水平钳制（光标 x 进出视口时平移），返回是否变化。
    ///
    /// 水平滚动只改变 offset.x，调用方对已算好的布局做平移而非重排；
    /// 手动滚动已清除请求，不会误触发。
    pub(super) fn complete_autoscroll_horizontal(
        &mut self,
        caret_left: Option<Pixels>,
        caret_right: Option<Pixels>,
    ) -> bool {
        if !self.pending_horizontal_autoscroll {
            return false;
        }
        self.pending_horizontal_autoscroll = false;
        let old_offset = self.anchor.offset;
        if let (Some(viewport), Some(caret_left), Some(caret_right)) =
            (self.viewport, caret_left, caret_right)
        {
            let visible_left = self.anchor.offset.x;
            let visible_right = self.anchor.offset.x + viewport.width;
            if caret_left < visible_left {
                self.set_scroll_left(caret_left);
            } else if caret_right > visible_right {
                self.set_scroll_left(caret_right - viewport.width);
            }
        }
        self.anchor.offset != old_offset
    }

    fn ensure_visible(&mut self, point: DisplayPoint, snapshot: &DisplaySnapshot) {
        self.ensure_rows_visible(point.row(), 1, snapshot);
    }
    fn ensure_rows_visible(&mut self, row: DisplayRow, rows: usize, snapshot: &DisplaySnapshot) {
        let Some(viewport) = self.viewport else {
            return;
        };
        let scroll_top = self.scroll_top();
        let row_top = viewport.line_height * row.get();
        let row_bottom =
            row_top + (viewport.line_height * rows).min(viewport.height - viewport.top_inset);
        let viewport_top = scroll_top + viewport.top_inset;
        let viewport_bottom = scroll_top + viewport.height;

        if row_top < viewport_top {
            self.set_scroll_top(row_top - viewport.top_inset, snapshot);
        } else if row_bottom > viewport_bottom {
            self.set_scroll_top(row_bottom - viewport.height, snapshot);
        }
    }

    fn set_scroll_left(&mut self, scroll_left: Pixels) {
        let maximum = self
            .viewport
            .map(|viewport| (viewport.content_width - viewport.width).max(Pixels::ZERO));
        self.anchor.offset.x = match maximum {
            Some(maximum) => scroll_left.max(Pixels::ZERO).min(maximum),
            None => scroll_left.max(Pixels::ZERO),
        };
    }

    fn set_scroll_top(&mut self, scroll_top: Pixels, snapshot: &DisplaySnapshot) {
        let Some(viewport) = self.viewport else {
            self.anchor.offset.y = scroll_top.max(Pixels::ZERO);
            return;
        };
        let content_height = viewport.line_height * viewport.line_count;
        let maximum = (content_height - viewport.height).max(Pixels::ZERO);
        let scroll_top = scroll_top.max(Pixels::ZERO).min(maximum);
        let row = ((scroll_top / viewport.line_height).floor() as usize)
            .min(viewport.line_count.saturating_sub(1));
        self.set_anchor_row(DisplayRow::new(row), snapshot);
        self.anchor.offset.y = scroll_top - viewport.line_height * row;
    }

    /// 把视口顶部锚定到指定显示行：更新派生显示点，并用快照把该行起点重新锚定为组合锚点。
    fn set_anchor_row(&mut self, row: DisplayRow, snapshot: &DisplaySnapshot) {
        let display_point = DisplayPoint::new(row, DisplayColumn::ZERO);
        self.display_point = display_point;
        if let Some((id, header, anchor)) = snapshot.file_block_at_row(row) {
            self.anchor.file_block = Some((id, row.get() - header.get()));
            self.anchor.anchor = anchor;
            return;
        }
        self.anchor.file_block = None;
        let offset = snapshot
            .display_point_to_offset(display_point)
            .unwrap_or(zcv_multi_buffer::MultiBufferOffset::ZERO);
        self.anchor.anchor = snapshot
            .buffer_snapshot()
            .anchor_at(offset, Affinity::Before);
    }

    fn update_thumb_state(&mut self, state: ScrollbarThumbState) -> bool {
        if self.thumb_state != state {
            self.thumb_state = state;
            true
        } else {
            false
        }
    }
}

impl Default for ScrollManager {
    fn default() -> Self {
        Self {
            anchor: ScrollAnchor::new(),
            display_point: DisplayPoint::ZERO,
            viewport: None,
            pending_autoscroll: None,
            pending_horizontal_autoscroll: false,
            thumb_state: ScrollbarThumbState::Idle,
            ongoing_scroll: OngoingScroll::default(),
        }
    }
}

/// 把组合锚点按当前快照与侧向解析为显示点。
fn resolve_display_point(
    snapshot: &DisplaySnapshot,
    anchor: &MultiBufferAnchor,
    bias: DisplayBias,
) -> Option<DisplayPoint> {
    let offset = snapshot.buffer_snapshot().anchor_offset(anchor).ok()?;
    snapshot
        .offset_to_display_point_with_bias(offset, bias)
        .ok()
}
