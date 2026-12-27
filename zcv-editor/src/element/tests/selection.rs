use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext, Empty, TestAppContext};

use zcv_language::{BracketPair, FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig};
use zcv_ui::selection::{BOTTOM_RIGHT, CornerStyle, TOP_LEFT};

use super::{super::*, support::*};
use crate::{
    display_map::test_support::project_display_snapshot,
    element::caret::{cursor_bounds, layout_caret_at_buffer_offset},
    selection::SelectionSet,
    view::EditorPresentation,
};

fn cursor_params(shape: CursorShape) -> CursorLayoutParams {
    CursorLayoutParams {
        line_height: px(20.),
        em_advance: px(8.),
        font_size: px(16.),
        shape,
    }
}

#[test]
fn cursor_shapes_use_character_width_and_row_height() {
    let origin = point(px(10.), px(20.));
    let width = px(12.);
    let height = px(24.);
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
fn multi_line_selection_uses_one_rounded_contour_with_inner_turns(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let snapshot =
                Buffer::from_text("abcdef\nx\nabcde".to_owned(), BufferConfig::default())
                    .expect("测试 Buffer 应能创建")
                    .snapshot();
            let layout = layout_visible_lines(
                project_display_snapshot(cx, snapshot.clone()),
                None,
                EditorPresentation::new(&snapshot.clone().into(), None),
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(point(px(0.), px(0.)), size(px(400.), px(100.))),
                        text_clip_bounds: Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(400.), px(100.)),
                        ),
                        gutter: None,
                    },
                    active_lines: &BTreeSet::new(),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::ZERO,
                    scroll_offset: point(px(0.), px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );
            let selections = SelectionSet::new(vec![crate::selection::Selection::new(
                MultiBufferOffset::new(2),
                MultiBufferOffset::new(12),
            )]);
            let (segments, _) = layout_selections(
                &selections,
                &layout,
                Some(cursor_params(CursorShape::Bar)),
                window,
                cx,
            );
            let segments = segments
                .into_iter()
                .filter(|line| !line.is_empty())
                .map(|mut line| line.remove(0))
                .collect::<Vec<_>>();

            assert_eq!(segments.len(), 3, "连续多行选区应生成三条行片段");
            // 首行携带顶角圆角，末行携带底角圆角，宽度封顶于圆角半径（20 × 0.15）。
            assert_eq!(segments[0].corners[TOP_LEFT].style, CornerStyle::Round);
            assert_eq!(segments[0].corners[TOP_LEFT].width, px(3.));
            assert_eq!(segments[2].corners[BOTTOM_RIGHT].style, CornerStyle::Round);
            assert!(
                segments[0].start_x > segments[1].start_x,
                "首行左边界转入后续行时应形成内凹倒圆角"
            );
            assert!(
                segments[0].end_x > segments[1].end_x && segments[2].end_x > segments[1].end_x,
                "相邻行宽度收缩与扩张应形成两种圆角转折"
            );
            let first_line_width = layout.lines[0].line.x_for_index(layout.lines[0].line.len());
            assert_eq!(
                segments[0].end_x,
                layout.lines[0].origin.x + first_line_width + px(6.),
                "非末行应延伸两个圆角半径"
            );
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn selected_spaces_render_one_dot_each_without_treating_tabs_as_spaces(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let snapshot = Buffer::from_text("a  b\tc".to_owned(), BufferConfig::default())
                .expect("测试 Buffer 应能创建")
                .snapshot();
            let layout = layout_visible_lines(
                project_display_snapshot(cx, snapshot.clone()),
                None,
                EditorPresentation::new(&snapshot.clone().into(), None),
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(point(px(0.), px(0.)), size(px(400.), px(40.))),
                        text_clip_bounds: Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(400.), px(40.)),
                        ),
                        gutter: None,
                    },
                    active_lines: &BTreeSet::new(),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::ZERO,
                    scroll_offset: point(px(0.), px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );

            assert_eq!(layout.lines[0].whitespaces.len(), 2);
            let selected_spaces = SelectionSet::new(vec![crate::selection::Selection::new(
                MultiBufferOffset::new(1),
                MultiBufferOffset::new(3),
            )]);
            let markers =
                layout_selected_whitespace(&selected_spaces, &layout, px(20.), window, cx)
                    .expect("选中的两个空格都应生成圆点标记");
            assert_eq!(markers.symbol.text.as_ref(), "•");
            assert_eq!(markers.origins.len(), 2);
            assert!(markers.origins[0].x < markers.origins[1].x);

            let selected_tab = SelectionSet::new(vec![crate::selection::Selection::new(
                MultiBufferOffset::new(4),
                MultiBufferOffset::new(5),
            )]);
            assert!(
                layout_selected_whitespace(&selected_tab, &layout, px(20.), window, cx,).is_none(),
                "tab 展开的空格不能被误画成多个圆点"
            );
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn caret_outside_visible_rows_is_not_painted_on_viewport_edge(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let snapshot = Buffer::from_text(
                (0..20).map(|_| "x\n").collect::<String>(),
                BufferConfig::default(),
            )
            .expect("测试 Buffer 应能创建")
            .snapshot();
            let presentation = EditorPresentation::new(&snapshot.clone().into(), None);
            let display_snapshot = project_display_snapshot(cx, snapshot.clone());
            let layout = layout_visible_lines(
                display_snapshot,
                None,
                presentation,
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(point(px(0.), px(0.)), size(px(200.), px(40.))),
                        text_clip_bounds: Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(200.), px(40.)),
                        ),
                        gutter: None,
                    },
                    active_lines: &BTreeSet::new(),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::new(10),
                    scroll_offset: point(px(0.), px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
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
    let source_buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建源 Buffer");
    let source = cx.new(move |cx| {
        LanguageBuffer::new(
            source_buffer,
            Some(FileHandle::new(
                PathBuf::from("src/example.rs"),
                FileDiskState::Historic,
            )),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |combined, cx| {
        combined.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..4, cx)], cx)
    });
    cx.run_until_parked();

    let multi_snapshot = cx.update_entity(&combined, |combined, cx| combined.snapshot(cx));
    let multi_text = multi_snapshot.clone();
    let single_text =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建单文件 Buffer");
    let single_snapshot = single_text.snapshot();
    let selection = SelectionSet::new(vec![crate::selection::Selection::new(
        MultiBufferOffset::new(2),
        MultiBufferOffset::new(12),
    )]);

    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let geometry = EditorGeometry {
                text_bounds: Bounds::new(point(px(0.), px(0.)), size(px(400.), px(160.))),
                text_clip_bounds: Bounds::new(point(px(0.), px(0.)), size(px(400.), px(160.))),
                gutter: None,
            };
            let active_lines = BTreeSet::new();
            let fold_anchor_lines = BTreeSet::new();
            let params = |geometry| VisibleLineLayoutParams {
                geometry,
                active_lines: &active_lines,
                fold_anchor_lines: &fold_anchor_lines,
                start_row: DisplayRow::ZERO,
                scroll_offset: point(px(0.), px(0.)),
                primary_caret_column: None,
                line_height: px(20.),
            };
            let single_layout = layout_visible_lines(
                project_display_snapshot(cx, single_snapshot.clone()),
                None,
                EditorPresentation::new(&single_snapshot.clone().into(), None),
                None,
                params(geometry),
                window,
                cx,
            );
            let multi_layout = layout_visible_lines(
                project_display_snapshot(cx, multi_snapshot),
                None,
                EditorPresentation::new(&multi_text, None),
                None,
                params(geometry),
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
                        .map(|fragment| (fragment.start_x, fragment.end_x))
                        .collect::<Vec<_>>(),
                    single_line
                        .iter()
                        .map(|fragment| (fragment.start_x, fragment.end_x))
                        .collect::<Vec<_>>()
                );
            }
            // 角样式也应与单文件一致（合成管线与缓冲形态无关）。
            assert_eq!(
                multi_fragments
                    .iter()
                    .flatten()
                    .map(|fragment| fragment.corners)
                    .collect::<Vec<_>>(),
                single_fragments
                    .iter()
                    .flatten()
                    .map(|fragment| fragment.corners)
                    .collect::<Vec<_>>()
            );
            assert_eq!(multi_carets.len(), single_carets.len());
            let colors = color::current(cx);
            let selection_fragment = single_fragments
                .iter()
                .flatten()
                .find(|fragment| fragment.selection)
                .expect("应有选区片段");
            assert_eq!(selection_fragment.color, colors.editor_selection_background);
            assert_eq!(
                selection_fragment.color.a, colors.editor_selection_background.a,
                "选区保持半透明，使 Git 行背景仍可见"
            );
        })
        .expect("测试窗口应保持可用");
}

/// 水平滚动把整行窗口化后，选区与括号背景必须与光标走同一条
/// 「整行显示列 → 窗口内偏移」换算，不能把整行列直接作用于窗口文本。
#[gpui::test]
fn windowed_selection_geometry_matches_caret(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let snapshot =
                Buffer::from_text(format!("{}\n", "a".repeat(400)), BufferConfig::default())
                    .expect("测试 Buffer 应能创建")
                    .snapshot();
            let text_style = window.text_style();
            let font_size = text_style.font_size.to_pixels(window.rem_size());
            let em_advance = window
                .text_system()
                .em_advance(
                    window.text_system().resolve_font(&text_style.font()),
                    font_size,
                )
                .expect("测试字体必须包含拉丁字形");
            let layout = layout_visible_lines(
                project_display_snapshot(cx, snapshot.clone()),
                None,
                EditorPresentation::new(&snapshot.clone().into(), None),
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(point(px(0.), px(0.)), size(px(300.), px(40.))),
                        text_clip_bounds: Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(300.), px(40.)),
                        ),
                        gutter: None,
                    },
                    active_lines: &BTreeSet::new(),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::ZERO,
                    scroll_offset: point(em_advance * 150., px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );
            assert!(
                layout.lines[0].window_start_column > 0,
                "测试必须真正进入水平窗口化"
            );

            let selections = SelectionSet::new(vec![crate::selection::Selection::new(
                MultiBufferOffset::new(150),
                MultiBufferOffset::new(200),
            )]);
            let (segments, carets) = layout_selections(
                &selections,
                &layout,
                Some(cursor_params(CursorShape::Bar)),
                window,
                cx,
            );
            assert_eq!(carets.len(), 1, "选区活动端必须绘制光标");
            let segment = segments[0].first().expect("选区必须生成行片段");
            let caret = carets[0].quad.bounds.left();
            assert!(
                (segment.end_x - caret).abs() < px(1.),
                "窗口化后选区终点必须与光标 x 一致：segment={:?}, caret={caret:?}",
                segment.end_x,
            );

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
            assert_eq!(quads.len(), 2, "括号两端各生成一个背景矩形");
            let open_caret = layout_caret_at_buffer_offset(
                MultiBufferOffset::new(150),
                crate::display_map::DisplayBias::Right,
                &layout,
                cursor_params(CursorShape::Bar),
                window,
                cx,
            )
            .expect("括号起点光标必须可见");
            assert!(
                (quads[0].bounds.left() - open_caret.quad.bounds.left()).abs() < px(1.),
                "窗口化后括号背景必须与光标 x 一致：quad={:?}, caret={:?}",
                quads[0].bounds.left(),
                open_caret.quad.bounds.left(),
            );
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
            assert!(block_caret.block_text.is_some(), "块光标应重绘被覆盖的字形");
        })
        .expect("测试窗口应保持可用");
}

/// 光标位置是滚动条快速标记：编辑器元素必须在任何文档形态下产出它。
///
/// 这里直接绘制真实 EditorElement 并检查其 prepaint 结果，
/// 覆盖「选择集合 → 显示行 → 轨道标记」的完整接线。
#[gpui::test]
fn editor_element_projects_cursor_marker(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = cx.new(|cx| {
        let buffer = Buffer::from_text("one\ntwo\nthree\n".to_owned(), BufferConfig::default())
            .expect("测试 Buffer 应能创建");
        LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx)
    });
    let editor = cx.new(|cx| {
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
        Editor::for_multi_buffer(multi_buffer, cx)
    });
    let visual = cx.add_empty_window();
    let (_, prepaint) = visual.draw(point(px(0.), px(0.)), size(px(400.), px(300.)), {
        let editor = editor.clone();
        move |_window, _cx| EditorElement::new(editor)
    });
    let scrollbar = prepaint.scrollbar.expect("Full 模式必须布局滚动条");
    assert!(
        !scrollbar.cursor_markers.is_empty(),
        "完整编辑器必须为当前光标产出滚动条快速标记"
    );
}

#[gpui::test]
fn non_whitespace_bounds_skip_indentation_trailing_and_blank_lines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "    alpha   \n   \n  beta  \n";
    let source = cx.new(|cx| {
        let buffer = Buffer::from_text(text.to_owned(), BufferConfig::default())
            .expect("测试 Buffer 应能创建");
        LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx)
    });
    let editor = cx.new(|cx| {
        let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
        Editor::for_multi_buffer(multi_buffer, cx)
    });
    let visual = cx.add_empty_window();
    let (_, prepaint) = visual.draw(point(px(0.), px(0.)), size(px(400.), px(300.)), {
        let editor = editor.clone();
        move |_window, _cx| EditorElement::new(editor)
    });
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
    let first = &layout.lines[0];
    let first_start = first.origin.x + first.line.x_for_index(4);
    let first_end = first.origin.x + first.line.x_for_index(9);
    assert_eq!(shapes[0].index, 0);
    assert!((shapes[0].start_x - first_start).abs() < px(0.5));
    assert!((shapes[0].end_x - first_end).abs() < px(0.5));
    let third = &layout.lines[2];
    let third_start = third.origin.x + third.line.x_for_index(2);
    let third_end = third.origin.x + third.line.x_for_index(6);
    assert_eq!(shapes[1].index, 2);
    assert!((shapes[1].start_x - third_start).abs() < px(0.5));
    assert!((shapes[1].end_x - third_end).abs() < px(0.5));
}
