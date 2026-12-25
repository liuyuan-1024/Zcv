//! 垂直滚动轴：track/thumb 几何与逐帧布局数据。
//!
//! 事件处理与绘制在 EditorElement 中完成；
//! 本模块只负责几何计算，全部公式用 Pixels 模型表达。

use std::{ops::Range, sync::Arc};

use super::{display_map::EditorHunkMarkerKind, scroll::ScrollbarThumbState};
use gpui::{Bounds, Hitbox, HitboxBehavior, Pixels, Point, Size, Task, Window, point, px, size};

/// 滚动轴宽度。
pub(super) const SCROLLBAR_WIDTH: Pixels = px(15.);

/// 轨道宽 − 边框后等分的列数（三列 marker 坐标系；第 0 列显示 git diff）。
const MARKER_COLUMN_COUNT: f32 = 3.0;

/// 轨道左右边框宽度。
const SCROLLBAR_BORDER: Pixels = px(1.);

/// marker 最小高度。
const MIN_MARKER_HEIGHT: Pixels = px(5.);

/// 光标快速标记的固定高度（对齐 `LINE_MARKER_HEIGHT`）。
const CURSOR_MARKER_HEIGHT: Pixels = px(2.);

/// 垂直滚动轴的逐帧布局：track hitbox、thumb 几何与三态。
#[derive(Clone)]
pub(super) struct ScrollbarLayout {
    /// track 命中区域（同时作为绘制边界）。
    pub(super) hitbox: Hitbox,
    /// thumb 边界；内容不高于视口时为 None。
    pub(super) thumb_bounds: Option<Bounds<Pixels>>,
    /// 内容像素 / 轨道像素换算系数 = max_scroll / (track_length − thumb_size)。
    /// 拖动增量与点击跳页共用。
    pub(super) scroll_per_pixel: f32,
    /// 当前三态（每帧由 ScrollManager 的跨帧状态填充，决定绘制颜色）。
    pub(super) thumb_state: ScrollbarThumbState,
    /// 按装饰来源共享的 marker 快照（prepaint 只换引用，paint 顺序消费）。
    pub(super) marker_groups: [Option<Arc<[ScrollbarMarker]>>; 3],
    /// 当前帧光标位置快速标记：满宽短标记，绘制在慢标记之上。
    /// 随帧从光标布局得到，不进入后台缓存，也不随文档规模增长。
    pub(super) cursor_markers: Vec<Bounds<Pixels>>,
}

/// 滚动轴上单个 diff marker：轨道内 y 区间 + 颜色类别。
#[derive(Clone, Debug)]
pub(super) struct ScrollbarMarker {
    pub(super) y_range: Range<Pixels>,
    pub(super) kind: ScrollbarMarkerKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ScrollbarMarkerKind {
    Git(EditorHunkMarkerKind),
    Search,
    Annotation(gpui::Rgba),
}

/// 滚动条慢标记的 editor 拥有缓存（对齐 ScrollbarMarkerState）。
///
/// 标记几何按显示版本与滚动条尺寸缓存，计算在后台执行；
/// EditorElement 只读取缓存并触发刷新，不在渲染帧内做随文档规模增长的派生。
#[derive(Default)]
pub(crate) struct ScrollbarMarkerState {
    /// 已发布标记对应的轨道尺寸。
    scrollbar_size: Size<Pixels>,
    /// 最近一帧观测到的轨道尺寸；在途结果安装时按它校验。
    track_size: Size<Pixels>,
    dirty: bool,
    pub(crate) marker_groups: [Option<Arc<[ScrollbarMarker]>>; 3],
    pub(crate) pending_refresh: Option<Task<()>>,
}

impl ScrollbarMarkerState {
    /// 记录本帧观测到的轨道尺寸；布局在判断是否需要刷新前调用。
    pub(crate) fn observe_track_size(&mut self, scrollbar_size: Size<Pixels>) {
        self.track_size = scrollbar_size;
    }

    /// 轨道尺寸变化或显示版本失效时重新计算；刷新任务在途时不重复排队。
    pub(crate) fn should_refresh(&self) -> bool {
        self.pending_refresh.is_none() && (self.scrollbar_size != self.track_size || self.dirty)
    }

    /// 显示版本或标记输入变化：下次布局重新计算。
    pub(crate) fn invalidate(&mut self) {
        self.dirty = true;
    }

    pub(crate) fn begin_refresh(&mut self, task: Task<()>) {
        self.dirty = false;
        self.pending_refresh = Some(task);
    }

    /// 安装后台算出的标记；计算期间显示版本或轨道尺寸已变化时丢弃过期结果。
    pub(crate) fn finish_refresh(
        &mut self,
        scrollbar_size: Size<Pixels>,
        version: u64,
        current_version: u64,
        marker_groups: [Option<Arc<[ScrollbarMarker]>>; 3],
    ) {
        self.pending_refresh = None;
        if version != current_version || scrollbar_size != self.track_size {
            // 保持 dirty，使下一次布局基于最新显示版本与轨道尺寸重新计算。
            self.dirty = true;
            return;
        }
        self.scrollbar_size = scrollbar_size;
        self.marker_groups = marker_groups;
    }
}

impl ScrollbarLayout {
    /// 由 track 边界与滚动状态构造布局。Full 模式下 track hitbox 恒创建。
    pub(super) fn new(
        track_bounds: Bounds<Pixels>,
        max_scroll: Pixels,
        scroll_top: Pixels,
        thumb_state: ScrollbarThumbState,
        window: &mut Window,
    ) -> Self {
        let hitbox = window.insert_hitbox(track_bounds, HitboxBehavior::Normal);
        let (thumb_bounds, scroll_per_pixel) = thumb_geometry(track_bounds, max_scroll, scroll_top)
            .map_or((None, 0.0), |(bounds, scale)| (Some(bounds), scale));
        Self {
            hitbox,
            thumb_bounds,
            scroll_per_pixel,
            thumb_state,
            marker_groups: [None, None, None],
            cursor_markers: Vec::new(),
        }
    }

    /// 指针是否落在 thumb 上（悬停与释放判定）。
    pub(super) fn thumb_hovered(&self, position: &Point<Pixels>) -> bool {
        self.thumb_bounds
            .is_some_and(|bounds| bounds.contains(position))
    }
}

/// 纯几何：由轨道边界、内容高度与滚动位置推导 thumb 与换算系数。
///
/// 共享 [`zcv_ui::thumb_geometry`] 的垂直轨道结果，只补充轨道原点的边界换算。
pub(super) fn thumb_geometry(
    track_bounds: Bounds<Pixels>,
    max_scroll: Pixels,
    scroll_top: Pixels,
) -> Option<(Bounds<Pixels>, f32)> {
    let (thumb_size, thumb_position, scroll_per_pixel) =
        zcv_ui::thumb_geometry(track_bounds.size.height, max_scroll, scroll_top)?;
    let thumb_bounds = Bounds {
        origin: point(
            track_bounds.origin.x,
            track_bounds.origin.y + thumb_position,
        ),
        size: size(track_bounds.size.width, thumb_size),
    };
    Some((thumb_bounds, scroll_per_pixel))
}

/// 纯几何：显示行区间列表 → 轨道内 marker 区间列表。
///
/// 公式：
/// - content_y = row × line_height；track_y = track.top + content_y / scroll_per_pixel
/// - **绝对定位**：marker 表示行在文档中的位置（与 thumb 同一坐标系，不随滚动变化），拖动 thumb 到 marker 处即精确滚动到该行
/// - scroll_per_pixel = 0（内容不溢出视口）时 content_y 即轨道坐标（轨道高 == 视口高）
/// - 高度夹到 [MIN_MARKER_HEIGHT, ∞)；相邻同色区间间隙 ≤ 1px 时合并
/// - 与轨道 y 区间不相交的 marker 丢弃（只画可见段）
pub(super) fn marker_geometry(
    row_ranges: impl IntoIterator<Item = (Range<usize>, ScrollbarMarkerKind)>,
    track_bounds: Bounds<Pixels>,
    scroll_per_pixel: f32,
    line_height: Pixels,
) -> Vec<ScrollbarMarker> {
    let to_track_y = |content_y: Pixels| -> Pixels {
        if scroll_per_pixel > 0.0 {
            track_bounds.top() + content_y * (1.0 / scroll_per_pixel)
        } else {
            track_bounds.top() + content_y
        }
    };
    let row_to_px = |row: usize| line_height * row;
    let markers: Vec<ScrollbarMarker> = row_ranges
        .into_iter()
        .filter_map(|(range, kind)| {
            let start_y = to_track_y(row_to_px(range.start));
            let mut end_y = to_track_y(row_to_px(range.end));
            // 单行（或 0 宽）hunk 至少 MIN_MARKER_HEIGHT 高，保证可见。
            if end_y - start_y < MIN_MARKER_HEIGHT {
                end_y = start_y + MIN_MARKER_HEIGHT;
            }
            (end_y > track_bounds.top() && start_y < track_bounds.bottom()).then_some(
                ScrollbarMarker {
                    y_range: start_y..end_y,
                    kind,
                },
            )
        })
        .collect();
    // 相邻同色且间隙 ≤ 1px 的 marker 合并成一段。
    let mut merged: Vec<ScrollbarMarker> = Vec::new();
    for marker in markers {
        if let Some(last) = merged.last_mut()
            && last.kind == marker.kind
            && marker.y_range.start <= last.y_range.end + px(1.)
        {
            last.y_range.end = last.y_range.end.max(marker.y_range.end);
        } else {
            merged.push(marker);
        }
    }
    merged
}

/// 纯几何：当前帧光标显示行列表 → 轨道内满宽短标记。
///
/// 与 [`marker_geometry`] 共用「行 → 内容 y → 轨道 y」的绝对定位公式；
/// 单条固定 [`CURSOR_MARKER_HEIGHT`] 高，不随文档规模变化，也不参与慢标记缓存。
/// 落在轨道外的光标直接丢弃，只画可见段。
pub(super) fn cursor_marker_geometry(
    rows: impl IntoIterator<Item = usize>,
    track_bounds: Bounds<Pixels>,
    scroll_per_pixel: f32,
    line_height: Pixels,
) -> Vec<Bounds<Pixels>> {
    let to_track_y = |content_y: Pixels| -> Pixels {
        if scroll_per_pixel > 0.0 {
            track_bounds.top() + content_y * (1.0 / scroll_per_pixel)
        } else {
            track_bounds.top() + content_y
        }
    };
    rows.into_iter()
        .filter_map(|row| {
            let y = to_track_y(line_height * row);
            let bottom = y + CURSOR_MARKER_HEIGHT;
            (bottom > track_bounds.top() && y < track_bounds.bottom()).then(|| {
                Bounds::from_corners(
                    point(track_bounds.left() + SCROLLBAR_BORDER, y),
                    point(track_bounds.right(), bottom),
                )
            })
        })
        .collect()
}

/// 返回 marker 列的横向区间：轨道左边 + 1px 边框起，按列等分轨道宽度。
pub(super) fn marker_column_x_range_at(
    track_bounds: Bounds<Pixels>,
    column: usize,
) -> Range<Pixels> {
    let width = (track_bounds.size.width - SCROLLBAR_BORDER) * (1.0 / MARKER_COLUMN_COUNT);
    let start = track_bounds.left() + SCROLLBAR_BORDER + width * column as f32;
    start..(start + width.floor())
}

#[cfg(test)]
#[path = "tests/scrollbar_tests.rs"]
mod tests;
