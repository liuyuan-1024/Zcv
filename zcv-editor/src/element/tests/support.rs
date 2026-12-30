//! 编辑器元素布局的测试夹具与测试专用访问器。
//!
//! 生产命中测试只消费显示坐标的逆向映射；
//! 源偏移到窗口像素位置的正向映射仅供测试计算点击坐标使用。

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use gpui::{AppContext as _, AvailableSpace, Entity, TestAppContext};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{MultiBufferOffset, MultiBufferSnapshot};
use zcv_settings::UserSettings;
use zcv_text::{Affinity, Buffer, BufferConfig};

use super::super::caret::local_byte_for_display_point;
use super::super::*;
use crate::{
    display_map::{DisplayMap, DisplaySnapshot, FoldPlaceholder, SearchDecorationSnapshot},
    view::EditorPresentation,
};

impl EditorInputLayout {
    /// 源偏移在当前帧布局中的窗口像素位置。
    pub(crate) fn caret_position_for_offset(
        &self,
        offset: MultiBufferOffset,
    ) -> Option<Point<Pixels>> {
        let display_point = self
            .layout
            .display_snapshot
            .offset_to_display_point_with_bias(offset, crate::display_map::DisplayBias::Right)
            .ok()?;
        let line = self
            .layout
            .lines
            .iter()
            .find(|line| line.row == display_point.row())?;
        let local_byte =
            local_byte_for_display_point(line, display_point, &self.layout.display_snapshot);
        Some(point(
            line.origin.x + line.line.x_for_index(local_byte),
            line.origin.y,
        ))
    }

    /// 当前帧布局的行高。
    pub(crate) fn line_height(&self) -> Pixels {
        self.layout.line_height
    }
}

pub(super) fn simple_geometry(origin_x: f32, width: f32, height: f32) -> EditorGeometry {
    let bounds = Bounds::new(point(px(origin_x), px(0.)), size(px(width), px(height)));
    EditorGeometry {
        text_bounds: bounds,
        text_clip_bounds: bounds,
        gutter: None,
    }
}

pub(super) struct SimpleLayoutViewport {
    geometry: EditorGeometry,
    start_row: usize,
    scroll_offset: Point<Pixels>,
}

impl SimpleLayoutViewport {
    pub(super) fn new(
        geometry: EditorGeometry,
        start_row: usize,
        scroll_offset: Point<Pixels>,
    ) -> Self {
        Self {
            geometry,
            start_row,
            scroll_offset,
        }
    }
}

pub(super) fn layout_simple(
    display: DisplaySnapshot,
    text: &MultiBufferSnapshot,
    search_decorations: Option<&SearchDecorationSnapshot>,
    viewport: SimpleLayoutViewport,
    window: &mut Window,
    cx: &mut App,
) -> EditorLayout {
    let SimpleLayoutViewport {
        geometry,
        start_row,
        scroll_offset,
    } = viewport;
    layout_visible_lines(
        display,
        None,
        EditorPresentation::new(text, None),
        search_decorations,
        VisibleLineLayoutParams {
            geometry,
            active_lines: &BTreeSet::new(),
            fold_anchor_lines: &BTreeSet::new(),
            start_row: DisplayRow::new(start_row),
            scroll_offset,
            primary_caret_column: None,
            line_height: px(20.),
        },
        window,
        cx,
    )
}

pub(super) fn lang_buffer(
    path: Option<PathBuf>,
    text: &str,
    registry: Arc<LanguageRegistry>,
    cx: &mut TestAppContext,
) -> Entity<LanguageBuffer> {
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建 Buffer");
    cx.new(move |cx| {
        LanguageBuffer::new(
            buffer,
            path.map(|p| FileHandle::new(p, FileDiskState::Historic)),
            registry,
            cx,
        )
    })
}

pub(super) fn fold_offsets(
    map: &Entity<DisplayMap>,
    start: usize,
    end: usize,
    placeholder: FoldPlaceholder,
    cx: &mut impl gpui::AppContext,
) {
    cx.update_entity(map, |map, cx| {
        let range = {
            let display = map.snapshot(cx);
            let snapshot = display.buffer_snapshot();
            snapshot.anchor_at(MultiBufferOffset::new(start), Affinity::Before)
                ..snapshot.anchor_at(MultiBufferOffset::new(end), Affinity::After)
        };
        map.fold_range(range, placeholder, cx)
    })
    .expect("折叠应成功");
}

pub(super) fn layout_visible_lines(
    display_snapshot: DisplaySnapshot,
    placeholder: Option<DisplaySnapshot>,
    presentation: EditorPresentation,
    search_decorations: Option<&SearchDecorationSnapshot>,
    params: VisibleLineLayoutParams<'_>,
    window: &mut Window,
    cx: &mut App,
) -> EditorLayout {
    let placeholder_mode = placeholder.is_some();
    let display_snapshot = placeholder.as_ref().unwrap_or(&display_snapshot);
    let line_count = display_snapshot.line_count();
    let start = params.start_row.get().min(line_count.saturating_sub(1));
    let visible_count = ((params.geometry.text_bounds.size.height + params.scroll_offset.y)
        / params.line_height)
        .ceil() as usize
        + 1;
    let visible_source_ranges = display_snapshot
        .chunks(
            DisplayRow::new(start)
                ..DisplayRow::new(start + visible_count.min(line_count.saturating_sub(start))),
            HighlightStyles::default(),
            None,
        )
        .source_line_ranges();
    let visible_source_lines = source_ranges_bounds(&visible_source_ranges);
    let diff_decorations = display_snapshot.diff_decorations_for_viewport(
        start..start + visible_count.min(line_count.saturating_sub(start)),
    );
    let mut frame_cache = crate::element::EditorFrameCache::default();
    frame_cache.begin_frame(
        window.text_style().font_size.to_pixels(window.rem_size()),
        window.scale_factor(),
    );
    layout_visible_lines_from_viewport(
        VisibleViewport {
            display_snapshot,
            diff_decorations: &diff_decorations,
            placeholder_mode,
            visible_source_ranges,
            visible_source_lines,
            selection_ranges: Vec::new(),
            minimum_contrast_for_highlights: UserSettings::default()
                .minimum_contrast_for_highlights,
        },
        presentation,
        search_decorations,
        params,
        &mut frame_cache,
        window,
        cx,
    )
}

/// 记录 gpui 布局阶段的可用宽度与 prepaint 原点的测试元素。
pub(super) struct RecordingElement {
    pub(super) available: Arc<Mutex<Option<Size<AvailableSpace>>>>,
    pub(super) prepaint_origin: Arc<Mutex<Option<Point<Pixels>>>>,
}

impl Element for RecordingElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, ()) {
        let available = self.available.clone();
        let layout_id =
            window.request_measured_layout(Style::default(), move |_known, space, _window, _cx| {
                *available.lock().expect("可用宽度记录锁不能中毒") = Some(space);
                size(px(10.), px(10.))
            });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
        *self
            .prepaint_origin
            .lock()
            .expect("prepaint 原点记录锁不能中毒") = Some(bounds.origin);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }
}
