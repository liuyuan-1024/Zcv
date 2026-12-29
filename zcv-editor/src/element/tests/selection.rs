use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext, Empty, TestAppContext};

use zcv_language::{BracketPair, LanguageRegistry};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferSnapshot};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig};
use zcv_ui::selection::{BOTTOM_RIGHT, CornerStyle, TOP_LEFT};

use super::{super::*, support::*};
use crate::{
    display_map::test_support::project_display_snapshot,
    element::caret::{cursor_bounds, layout_caret_at_buffer_offset},
    selection::{Selection, SelectionSet},
};

fn cursor_params(shape: CursorShape) -> CursorLayoutParams {
    CursorLayoutParams {
        line_height: px(20.),
        em_advance: px(8.),
        font_size: px(16.),
        shape,
    }
}

fn buf_snapshot(text: &str) -> MultiBufferSnapshot {
    Buffer::from_text(text.to_owned(), BufferConfig::default())
        .expect("测试 Buffer 应能创建")
        .snapshot()
        .into()
}

fn sel(start: usize, end: usize) -> SelectionSet {
    SelectionSet::new(vec![Selection::new(
        MultiBufferOffset::new(start),
        MultiBufferOffset::new(end),
    )])
}

fn draw_singleton_editor(text: &str, cx: &mut TestAppContext) -> PrepaintState {
    let source = lang_buffer(None, text, Arc::new(LanguageRegistry::new()), cx);
    let editor = cx.new(|cx| {
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
        Editor::for_multi_buffer(multi_buffer, cx)
    });
    let (_, prepaint) = cx.add_empty_window().draw(
        point(px(0.), px(0.)),
        size(px(400.), px(300.)),
        move |_, _| EditorElement::new(editor.clone()),
    );
    prepaint
}

#[test]
fn cursor_shapes_use_character_width_and_row_height() {
    let origin = point(px(10.), px(20.));
    let (width, height) = (px(12.), px(24.));
    assert_eq!(
        cursor_bounds(CursorShape::Bar, origin, width, height),
        Bounds::new(origin, size(px(2.), height))
    );
    for shape in [CursorShape::Block, CursorShape::Hollow] {
        assert_eq!(
            cursor_bounds(shape, origin, width, height),
            Bounds::new(origin, size(width, height))
        );
    }
    assert_eq!(
        cursor_bounds(CursorShape::Underline, origin, width, height),
        Bounds::new(point(px(10.), px(42.)), size(width, px(2.)))
    );
}

#[gpui::test]
fn selection_contour_whitespace_and_offscreen_caret(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            // 1. 连续多行选区：顶/底圆角、内凹转折、非末行延伸两个圆角半径。
            let snapshot = buf_snapshot("abcdef\nx\nabcde");
            let layout = layout_simple(
                project_display_snapshot(cx, snapshot.clone()),
                &snapshot,
                None,
                SimpleLayoutViewport::new(
                    simple_geometry(0., 400., 100.),
                    0,
                    point(px(0.), px(0.)),
                ),
                window,
                cx,
            );
            let (segments, _) = layout_selections(
                &sel(2, 12),
                &layout,
                Some(cursor_params(CursorShape::Bar)),
                window,
                cx,
            );
            let segments: Vec<_> = segments
                .into_iter()
                .filter(|line| !line.is_empty())
                .map(|mut line| line.remove(0))
                .collect();
            assert_eq!(segments.len(), 3);
            assert_eq!(segments[0].corners[TOP_LEFT].style, CornerStyle::Round);
            assert_eq!(segments[0].corners[TOP_LEFT].width, px(3.));
            assert_eq!(segments[2].corners[BOTTOM_RIGHT].style, CornerStyle::Round);
            assert!(segments[0].start_x > segments[1].start_x);
            assert!(segments[0].end_x > segments[1].end_x && segments[2].end_x > segments[1].end_x);
            let first_line_width = layout.lines[0].line.x_for_index(layout.lines[0].line.len());
            assert_eq!(
                segments[0].end_x,
                layout.lines[0].origin.x + first_line_width + px(6.)
            );

            // 2. 选中空格绘制圆点，不把 tab 展开误画为圆点。
            let snapshot = buf_snapshot("a  b\tc");
            let layout = layout_simple(
                project_display_snapshot(cx, snapshot.clone()),
                &snapshot,
                None,
                SimpleLayoutViewport::new(simple_geometry(0., 400., 40.), 0, point(px(0.), px(0.))),
                window,
                cx,
            );
            assert_eq!(layout.lines[0].whitespaces.len(), 2);
            let markers = layout_selected_whitespace(&sel(1, 3), &layout, px(20.), window, cx)
                .expect("选中的两个空格都应生成圆点标记");
            assert_eq!(markers.symbol.text.as_ref(), "•");
            assert_eq!(markers.origins.len(), 2);
            assert!(markers.origins[0].x < markers.origins[1].x);
            assert!(
                layout_selected_whitespace(&sel(4, 5), &layout, px(20.), window, cx).is_none(),
                "tab 展开的空格不能被误画成多个圆点"
            );

            // 3. 视口外的光标不绘制在边缘。
            let snapshot = buf_snapshot(&(0..20).map(|_| "x\n").collect::<String>());
            let layout = layout_simple(
                project_display_snapshot(cx, snapshot.clone()),
                &snapshot,
                None,
                SimpleLayoutViewport::new(
                    simple_geometry(0., 200., 40.),
                    10,
                    point(px(0.), px(0.)),
                ),
                window,
                cx,
            );
            let (_, carets) = layout_selections(
                &SelectionSet::caret(MultiBufferOffset::ZERO),
                &layout,
                Some(cursor_params(CursorShape::Bar)),
                window,
                cx,
            );
            assert!(carets.is_empty());
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn multibuffer_excerpt_uses_the_same_text_selection_geometry_as_a_single_buffer(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "abcdef\nx\nabcde\n";
    let source = lang_buffer(
        Some(PathBuf::from("src/example.rs")),
        text,
        Arc::new(LanguageRegistry::new()),
        cx,
    );
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..4, cx)], cx)
    });
    cx.run_until_parked();

    let multi_snapshot = combined.update(cx, |combined, cx| combined.snapshot(cx));
    let single_snapshot = buf_snapshot(text);
    let selection = sel(2, 12);

    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let geometry = simple_geometry(0., 400., 160.);
            let single_layout = layout_simple(
                project_display_snapshot(cx, single_snapshot.clone()),
                &single_snapshot,
                None,
                SimpleLayoutViewport::new(geometry, 0, point(px(0.), px(0.))),
                window,
                cx,
            );
            let multi_layout = layout_simple(
                project_display_snapshot(cx, multi_snapshot.clone()),
                &multi_snapshot,
                None,
                SimpleLayoutViewport::new(geometry, 0, point(px(0.), px(0.))),
                window,
                cx,
            );

            let (single_segments, single_carets) = layout_selections(
                &selection,
                &single_layout,
                Some(cursor_params(CursorShape::Bar)),
                window,
                cx,
            );
            let (multi_segments, multi_carets) = layout_selections(
                &selection,
                &multi_layout,
                Some(cursor_params(CursorShape::Bar)),
                window,
                cx,
            );
            let single_fragments =
                layout_background_fragments(&single_layout, &single_segments, cx);
            let multi_fragments = layout_background_fragments(&multi_layout, &multi_segments, cx);

            assert_eq!(multi_fragments.len(), single_fragments.len());
            for (multi_line, single_line) in multi_fragments.iter().zip(&single_fragments) {
                assert_eq!(
                    multi_line
                        .iter()
                        .map(|f| (f.start_x, f.end_x))
                        .collect::<Vec<_>>(),
                    single_line
                        .iter()
                        .map(|f| (f.start_x, f.end_x))
                        .collect::<Vec<_>>()
                );
            }
            assert_eq!(
                multi_fragments
                    .iter()
                    .flatten()
                    .map(|f| f.corners)
                    .collect::<Vec<_>>(),
                single_fragments
                    .iter()
                    .flatten()
                    .map(|f| f.corners)
                    .collect::<Vec<_>>()
            );
            assert_eq!(multi_carets.len(), single_carets.len());
            let colors = color::current(cx);
            let selection_fragment = single_fragments
                .iter()
                .flatten()
                .find(|f| f.selection)
                .expect("应有选区片段");
            assert_eq!(selection_fragment.color, colors.editor_selection_background);
            assert_eq!(
                selection_fragment.color.a,
                colors.editor_selection_background.a
            );
        })
        .expect("测试窗口应保持可用");
}

/// 水平滚动把整行窗口化后，选区与括号背景必须与光标走同一条窗口内偏移换算。
#[gpui::test]
fn windowed_selection_geometry_matches_caret(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let snapshot = buf_snapshot(&format!("{}\n", "a".repeat(400)));
            let text_style = window.text_style();
            let font_size = text_style.font_size.to_pixels(window.rem_size());
            let em_advance = window
                .text_system()
                .em_advance(
                    window.text_system().resolve_font(&text_style.font()),
                    font_size,
                )
                .unwrap();
            let layout = layout_simple(
                project_display_snapshot(cx, snapshot.clone()),
                &snapshot,
                None,
                SimpleLayoutViewport::new(
                    simple_geometry(0., 300., 40.),
                    0,
                    point(em_advance * 150., px(0.)),
                ),
                window,
                cx,
            );
            assert!(layout.lines[0].window_start_column > 0);

            let (segments, carets) = layout_selections(
                &sel(150, 200),
                &layout,
                Some(cursor_params(CursorShape::Bar)),
                window,
                cx,
            );
            assert_eq!(carets.len(), 1);
            let segment = segments[0].first().expect("选区必须生成行片段");
            assert!((segment.end_x - carets[0].quad.bounds.left()).abs() < px(1.));

            let mut quads = Vec::new();
            layout_bracket_pair(
                BracketPair {
                    open: 150..151,
                    close: 151..152,
                    newline_only: false,
                },
                &layout,
                px(20.),
                &mut quads,
                cx,
            );
            assert_eq!(quads.len(), 2);
            let open_caret = layout_caret_at_buffer_offset(
                MultiBufferOffset::new(150),
                crate::display_map::DisplayBias::Right,
                &layout,
                cursor_params(CursorShape::Bar),
                window,
                cx,
            )
            .expect("括号起点光标必须可见");
            assert!((quads[0].bounds.left() - open_caret.quad.bounds.left()).abs() < px(1.));

            let block_caret = layout_caret_at_buffer_offset(
                MultiBufferOffset::new(150),
                crate::display_map::DisplayBias::Right,
                &layout,
                cursor_params(CursorShape::Block),
                window,
                cx,
            )
            .expect("块光标应与普通光标共用显示定位");
            assert!(block_caret.quad.bounds.size.width > CARET_WIDTH);
            assert!(block_caret.block_text.is_some());
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn editor_element_cursor_marker_and_non_whitespace_bounds(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 完整编辑器为当前光标产出滚动条快速标记。
    let prepaint = draw_singleton_editor("one\ntwo\nthree\n", cx);
    let scrollbar = prepaint.scrollbar.expect("Full 模式必须布局滚动条");
    assert!(!scrollbar.cursor_markers.is_empty());

    // 2. 非空白标注区间跳过缩进、尾随空白和纯空白行。
    let text = "    alpha   \n   \n  beta  \n";
    let prepaint = draw_singleton_editor(text, cx);
    let layout = &prepaint.layout;
    let range = layout
        .display_snapshot
        .project_text_range(
            zcv_multi_buffer::MultiBufferRange::new(
                MultiBufferOffset::ZERO,
                MultiBufferOffset::new(text.len()),
            )
            .unwrap(),
        )
        .unwrap();
    let mut shapes = Vec::new();
    for part in range {
        selection::layout_projected_non_whitespace_shapes(
            part,
            layout,
            layout.line_height,
            &mut shapes,
        );
    }
    assert_eq!(shapes.len(), 2, "纯空白行与末行行首不应产生标注区间");
    for (shape, (line_idx, start_byte, end_byte)) in shapes.iter().zip([(0, 4, 9), (2, 2, 6)]) {
        let line = &layout.lines[line_idx];
        assert_eq!(shape.index, line_idx);
        assert!(
            (shape.start_x - (line.origin.x + line.line.x_for_index(start_byte))).abs() < px(0.5)
        );
        assert!((shape.end_x - (line.origin.x + line.line.x_for_index(end_byte))).abs() < px(0.5));
    }
}
