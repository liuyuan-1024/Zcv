use std::{
    iter,
    sync::{Arc, Mutex},
};

use gpui::{AppContext, AvailableSpace, Empty, IntoElement, Styled, TestAppContext, div};

use zcv_multi_buffer::{MultiBufferOffset, MultiBufferSnapshot};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, Line};
use zcv_theme::typography;

use super::{super::*, support::*};
use crate::{
    display_map::{
        DisplayBias, DisplayRowEvent, DisplaySnapshot, FoldPlaceholder,
        test_support::{
            WrapRowKind, new_display_map, project_display_snapshot, projected_line_text,
        },
    },
    element::indent_guides::column_pixels,
    view::{EditorPresentation, SoftWrap},
};

fn buf_snapshot(text: &str) -> MultiBufferSnapshot {
    Buffer::from_text(text.to_owned(), BufferConfig::default())
        .expect("测试 Buffer 应能创建")
        .snapshot()
        .into()
}

fn placeholder_renderer(display: &DisplaySnapshot) -> ChunkRenderer {
    let mut renderer = None;
    let mut chunks = display.chunks(
        DisplayRow::ZERO..DisplayRow::new(display.line_count()),
        HighlightStyles::default(),
        None,
    );
    chunks.for_each_row(|event| {
        if let DisplayRowEvent::Text { chunks, .. } = event {
            for chunk in chunks {
                if let Some(current) = &chunk.renderer {
                    renderer = Some(current.clone());
                }
            }
        }
    });
    renderer.expect("折叠占位符必须携带渲染描述")
}

#[gpui::test]
fn active_line_background_covers_all_soft_wrapped_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let text = "aaaa bbbb cccc dddd eeee ".repeat(3) + "\nshort\n";
            let snapshot = buf_snapshot(&text);
            let text_style = window.text_style();
            let font_size = text_style.font_size.to_pixels(window.rem_size());
            let map = new_display_map(cx, snapshot.clone());
            cx.update_entity(&map, |map, cx| {
                map.set_wrap_width(
                    Some(px(100.)),
                    text_style.font(),
                    font_size,
                    window.text_system(),
                    cx,
                )
            });
            let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
            let dimensions = gutter_dimensions(&display, window);
            let gutter_bounds =
                Bounds::new(point(px(0.), px(0.)), size(dimensions.width, px(200.)));
            let active_lines = BTreeSet::from([Line::ZERO]);
            let text_bounds = Bounds::new(
                point(gutter_bounds.right(), px(0.)),
                size(px(340.), px(200.)),
            );
            let layout = layout_visible_lines(
                display,
                None,
                EditorPresentation::new(&snapshot, None),
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds,
                        text_clip_bounds: text_bounds,
                        gutter: Some((gutter_bounds, dimensions)),
                    },
                    active_lines: &active_lines,
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::ZERO,
                    scroll_offset: point(px(0.), px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );

            let wrapped_rows: Vec<_> = layout
                .lines
                .iter()
                .filter(|line| line.logical_line == Some(Line::ZERO))
                .collect();
            assert!(wrapped_rows.len() > 1, "测试行应拆成多个软换行显示行");
            assert!(wrapped_rows.iter().all(|line| line.active));
            assert!(
                layout
                    .lines
                    .iter()
                    .any(|line| line.logical_line == Some(Line::new(1)) && !line.active),
                "下一逻辑行不应继承活动状态"
            );
            let active_bounds: Vec<_> = layout
                .active_line_background_bounds(
                    gutter_bounds.left(),
                    gutter_bounds.right() + px(340.),
                )
                .collect();
            assert_eq!(active_bounds.len(), wrapped_rows.len());
            assert!(
                active_bounds
                    .windows(2)
                    .all(|b| b[1].top() == b[0].bottom())
            );
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn editor_width_soft_wrap_keeps_mixed_cjk_inside_text_bounds(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            let font = typography::ui_font();
            let font_size = typography::ui_size(cx);
            let font_id = window.text_system().resolve_font(&font);
            let em_advance = window
                .text_system()
                .em_advance(font_id, font_size)
                .expect("UI 字体必须包含拉丁字形");
            for text in [
                "新增 Zcv 架构维护技能并整合可见性清理、架构体检与架构减法流程",
                "补全各语言的括号、缩进、折叠与注入查询文件",
                "修复 SVG 与 Markdown 公式预览的缩放、居中、清晰度、颜色及边界裁剪问题",
            ] {
                let map = new_display_map(cx, buf_snapshot(text));
                for quarter_pixels in 720..=2_400 {
                    let text_width = px(quarter_pixels as f32 / 4.);
                    let text_layout_width = (text_width
                        - wrap_edge_safety(SoftWrap::EditorWidth, em_advance))
                    .max(Pixels::ZERO);
                    let wrap_width = calculate_wrap_width(
                        SoftWrap::EditorWidth,
                        text_layout_width,
                        80,
                        em_advance,
                    );
                    cx.update_entity(&map, |map, cx| {
                        map.set_wrap_width(
                            wrap_width,
                            font.clone(),
                            font_size,
                            window.text_system(),
                            cx,
                        )
                    });
                    let display = cx.update_entity(&map, |map, cx| map.snapshot(cx));
                    let mut cursor = display.rows(DisplayRow::ZERO, display.line_count());
                    let viewport: Vec<_> = iter::from_fn(|| cursor.next()).collect();
                    if quarter_pixels == 720 {
                        assert!(viewport.len() > 1, "窄文本布局区应触发软换行");
                    }

                    let mut wrapped_text = String::new();
                    for row in &viewport {
                        let WrapRowKind::Text {
                            byte_range,
                            projected_line,
                            ..
                        } = row.text_kind().expect("显示行应为文本行");
                        let row_text = projected_line_text(&display, *projected_line)
                            .expect("显示行文本应可解析");
                        let row_text = &row_text.as_ref()[byte_range.clone()];
                        wrapped_text.push_str(row_text);
                        let run = TextRun {
                            len: row_text.len(),
                            font: font.clone(),
                            color: gpui::black(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(
                            row_text.to_owned().into(),
                            font_size,
                            &[run],
                            None,
                        );
                        assert!(
                            shaped.width <= text_layout_width,
                            "软换行行尾不应超出文本布局区：layout_width={}, shaped={}，row={row_text:?}",
                            f32::from(text_layout_width),
                            f32::from(shaped.width),
                        );
                    }
                    assert_eq!(wrapped_text, text, "软换行应保留完整文本及顺序");
                }
            }
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn visible_viewport_gutter_and_indent_guide_layout(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            // 1. 大文本只塑形可见行。
            let large_text: String = (0..10_000).map(|row| format!("line {row}\n")).collect();
            let snapshot = buf_snapshot(&large_text);
            let layout = layout_simple(
                project_display_snapshot(cx, snapshot.clone()),
                &snapshot,
                None,
                SimpleLayoutViewport::new(
                    simple_geometry(0., 800., 100.),
                    5_000,
                    point(px(0.), px(10.)),
                ),
                window,
                cx,
            );
            assert_eq!(
                layout.lines.first().map(|l| l.row),
                Some(DisplayRow::new(5_000))
            );
            assert_eq!(
                layout.lines.last().map(|l| l.row),
                Some(DisplayRow::new(5_006))
            );
            assert_eq!(layout.lines.len(), 7);

            // 2. gutter 与正文共享垂直行，但仅正文水平滚动。
            let snapshot = buf_snapshot("one\ntwo\nthree");
            let dimensions = GutterDimensions {
                crease_width: px(8.),
                left_padding: px(8.),
                right_padding: px(8.),
                width: px(56.),
                margin: px(3.),
            };
            let gutter_bounds =
                Bounds::new(point(px(0.), px(0.)), size(dimensions.width, px(100.)));
            let layout = layout_visible_lines(
                project_display_snapshot(cx, snapshot.clone()),
                None,
                EditorPresentation::new(&snapshot, None),
                None,
                VisibleLineLayoutParams {
                    geometry: EditorGeometry {
                        text_bounds: Bounds::new(point(px(59.), px(0.)), size(px(341.), px(100.))),
                        text_clip_bounds: Bounds::new(
                            point(px(56.), px(0.)),
                            size(px(344.), px(100.)),
                        ),
                        gutter: Some((gutter_bounds, dimensions)),
                    },
                    active_lines: &BTreeSet::from([Line::new(1)]),
                    fold_anchor_lines: &BTreeSet::new(),
                    start_row: DisplayRow::ZERO,
                    scroll_offset: point(px(20.), px(0.)),
                    primary_caret_column: None,
                    line_height: px(20.),
                },
                window,
                cx,
            );
            let gutter = layout.gutter.as_ref().expect("Full Editor 应布局 gutter");
            assert_eq!(layout.lines[0].origin.x, px(39.));
            let first = gutter.rows[0].line_number.as_ref().expect("首行应有行号");
            let second = gutter.rows[1].line_number.as_ref().expect("次行应有行号");
            assert_eq!(first.shaped.text.as_ref(), "1");
            assert_eq!(second.shaped.text.as_ref(), "2");
            assert!(!layout.lines[0].active);
            assert!(layout.lines[1].active);
            assert_eq!(gutter.rows[0].y, layout.lines[0].origin.y);
            assert!(first.x > gutter_bounds.left());
            assert_eq!(layout.text_clip_bounds.left(), gutter_bounds.right());

            // 3. 缩进参考线与正文使用相同的 tab 宽度。
            let text = buf_snapshot("root\n    outer\n        inner\nend");
            let display = project_display_snapshot(cx, text.clone());
            let guides = display
                .buffer_snapshot()
                .indent_guides_in_range(Line::ZERO..Line::new(4), false);
            let layout = layout_simple(
                display,
                &text,
                None,
                SimpleLayoutViewport::new(
                    simple_geometry(60., 320., 100.),
                    0,
                    point(px(0.), px(0.)),
                ),
                window,
                cx,
            );
            let active_index = guides
                .iter()
                .position(|guide| guide.depth == 1)
                .expect("应有第二级缩进");
            let font = window.text_style().font();
            let font_size = window.text_style().font_size.to_pixels(window.rem_size());
            let indent_width = column_pixels(window, &font, font_size, 4);
            let projected = layout_indent_guides(
                &layout,
                &guides,
                &[active_index],
                px(60.),
                px(60.),
                &mut IndentGuideShaper {
                    window: &mut *window,
                    font: &font,
                    font_size,
                },
            );
            assert_eq!(projected.len(), 2);
            let outer = projected
                .iter()
                .find(|g| g.origin.x == px(60.))
                .expect("应有第一级缩进");
            let inner = projected
                .iter()
                .find(|g| g.origin.x == px(60.) + indent_width)
                .expect("应有第二级缩进");
            assert_eq!(outer.length, px(40.));
            assert!(!outer.active);
            assert!(inner.active);
        })
        .expect("测试窗口应保持可用");
}

#[gpui::test]
fn folded_projection_rows_and_cross_fragment_coordinates(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. 多行折叠合并为同一显示行。
    let snapshot = buf_snapshot("anchor\nhidden one\nhidden two\nafter");
    let map = new_display_map(cx, snapshot.clone());
    fold_offsets(&map, 6, 28, FoldPlaceholder::default(), cx);
    cx.add_empty_window().draw(
        point(px(0.), px(0.)),
        size(px(400.), px(100.)),
        |window, cx| {
            let layout = layout_simple(
                map.update(cx, |map, cx| map.snapshot(cx)),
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
            assert_eq!(layout.lines.len(), 2);
            assert_eq!(layout.lines[0].line.text.as_str(), "anchor⋯");
            assert_eq!(layout.lines[1].line.text.as_str(), "after");
            Empty
        },
    );

    // 2. 折叠占位符作为行内元素片段参与跨片段坐标与命中测试。
    let snapshot = buf_snapshot("anchor\nhidden one\nafter");
    let map = new_display_map(cx, snapshot.clone());
    let placeholder = FoldPlaceholder {
        render: Arc::new(|_, _, _| div().w(px(30.)).h(px(10.)).into_any_element()),
        constrain_width: false,
        ..FoldPlaceholder::default()
    };
    fold_offsets(&map, 6, 17, placeholder, cx);
    cx.add_empty_window().draw(
        point(px(0.), px(0.)),
        size(px(400.), px(100.)),
        |window, cx| {
            let layout = layout_simple(
                map.update(cx, |map, cx| map.snapshot(cx)),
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
            let line = &layout.lines[0].line;
            assert_eq!(line.text.as_str(), "anchor⋯");
            assert!(matches!(
                line.fragments.first(),
                Some(LineFragment::Text(_))
            ));
            let (element_size, element_len) = line
                .fragments
                .iter()
                .find_map(|f| match f {
                    LineFragment::Element { size, len, .. } => Some((*size, *len)),
                    LineFragment::Text(_) => None,
                })
                .expect("折叠占位符必须布局成元素片段");
            assert_eq!(element_len, "⋯".len());
            assert_eq!(element_size.width, px(30.));

            let element_start = line.x_for_index(6);
            assert_eq!(line.x_for_index(6 + element_len - 1), element_start);
            assert_eq!(
                line.x_for_index(6 + element_len),
                element_start + element_size.width
            );
            assert_eq!(line.closest_index_for_x(element_start + px(5.)), 6);
            assert_eq!(
                line.closest_index_for_x(element_start + px(25.)),
                6 + element_len
            );
            assert_eq!(
                layout.display_point_for_position(point(
                    layout.lines[0].origin.x + element_start + px(25.),
                    layout.lines[0].origin.y + px(5.),
                )),
                Some(DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(7)))
            );
            assert_eq!(
                layout
                    .display_snapshot
                    .display_point_to_offset(DisplayPoint::new(
                        DisplayRow::ZERO,
                        DisplayColumn::new(7),
                    ))
                    .unwrap(),
                MultiBufferOffset::new(17)
            );
            assert_eq!(
                layout
                    .display_snapshot
                    .display_point_to_offset_with_bias(
                        DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(6)),
                        DisplayBias::Right,
                    )
                    .unwrap(),
                MultiBufferOffset::new(17)
            );
            for index in 0..6 {
                assert_eq!(line.closest_index_for_x(line.x_for_index(index)), index);
            }
            Empty
        },
    );
}

#[gpui::test]
fn inline_element_constrain_width_and_translated_prepaint(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 1. constrain_width 决定元素收到的可用宽度：真=Definite，假=MinContent。
    let mut available = [None; 2];
    for (constrain_width, slot) in [(true, 0usize), (false, 1usize)] {
        let recorded = Arc::new(Mutex::new(None));
        let snapshot = buf_snapshot("anchor\nhidden one\nafter");
        let map = new_display_map(cx, snapshot.clone());
        let placeholder = FoldPlaceholder {
            render: {
                let recorded = recorded.clone();
                Arc::new(move |_, _, _| {
                    RecordingElement {
                        available: recorded.clone(),
                        prepaint_origin: Arc::new(Mutex::new(None)),
                    }
                    .into_any_element()
                })
            },
            constrain_width,
            ..FoldPlaceholder::default()
        };
        fold_offsets(&map, 6, 17, placeholder, cx);
        cx.add_empty_window().draw(
            point(px(0.), px(0.)),
            size(px(400.), px(100.)),
            |window, cx| {
                layout_simple(
                    map.update(cx, |map, cx| map.snapshot(cx)),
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
                Empty
            },
        );
        available[slot] = recorded.lock().expect("可用宽度记录锁不能中毒").take();
    }
    assert!(matches!(
        available[0].expect("元素必须被布局").width,
        AvailableSpace::Definite(_)
    ));
    assert!(matches!(
        available[1].expect("元素必须被布局").width,
        AvailableSpace::MinContent
    ));

    // 2. 平移布局后行内元素 prepaint 原点跟随行原点。
    let recorded = Arc::new(Mutex::new(None));
    let snapshot = buf_snapshot("anchor\nhidden one\nafter");
    let map = new_display_map(cx, snapshot.clone());
    let placeholder = FoldPlaceholder {
        render: {
            let recorded = recorded.clone();
            Arc::new(move |_, _, _| {
                RecordingElement {
                    available: Arc::new(Mutex::new(None)),
                    prepaint_origin: recorded.clone(),
                }
                .into_any_element()
            })
        },
        ..FoldPlaceholder::default()
    };
    fold_offsets(&map, 6, 17, placeholder, cx);
    let mut baseline = None;
    cx.add_empty_window().draw(
        point(px(0.), px(0.)),
        size(px(400.), px(100.)),
        |window, cx| {
            let mut layout = layout_simple(
                map.update(cx, |map, cx| map.snapshot(cx)),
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
            baseline = Some(layout.lines[0].origin.x + layout.lines[0].line.x_for_index(6));
            layout.translate(point(px(-40.), Pixels::ZERO));
            layout.prepaint_line_elements(window, cx);
            Empty
        },
    );
    let moved = recorded.lock().unwrap().expect("折叠元素必须 prepaint").x
        - baseline.expect("行布局必须执行");
    assert!(
        moved > px(-41.) && moved < px(-39.),
        "元素 prepaint 原点必须跟随行原点的水平平移，实际位移 {moved:?}"
    );
}

#[gpui::test]
fn folded_placeholder_width_and_theme(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let window = cx.add_window(|_, _| Empty);
    window
        .update(cx, |_, window, cx| {
            // 1. 实测元素宽度回写后驱动软换行，相同宽度不产生显示编辑。
            let snapshot = buf_snapshot("anchor\nhidden one\ntail");
            let map = new_display_map(cx, snapshot.clone());
            fold_offsets(&map, 6, 17, FoldPlaceholder::default(), cx);
            let renderer_id =
                cx.update_entity(&map, |map, cx| placeholder_renderer(&map.snapshot(cx)).id);
            let text_style = window.text_style();
            let font_size = text_style.font_size.to_pixels(window.rem_size());
            cx.update_entity(&map, |map, cx| {
                map.set_wrap_width(
                    Some(px(120.)),
                    text_style.font(),
                    font_size,
                    window.text_system(),
                    cx,
                )
            });
            let before = cx.update_entity(&map, |map, cx| map.snapshot(cx).line_count());
            assert!(cx.update_entity(&map, |map, cx| {
                map.update_fold_widths([(renderer_id, px(400.))], cx)
            }));
            let after = cx.update_entity(&map, |map, cx| map.snapshot(cx).line_count());
            assert!(after > before, "实测元素宽度必须参与软换行");
            assert!(!cx.update_entity(&map, |map, cx| {
                map.update_fold_widths([(renderer_id, px(400.))], cx)
            }));

            // 2. 省略号占位符渲染色在调用时读取主题。
            let map = new_display_map(cx, snapshot);
            fold_offsets(&map, 6, 17, FoldPlaceholder::ellipsis(), cx);
            let renderer =
                cx.update_entity(&map, |map, cx| placeholder_renderer(&map.snapshot(cx)));
            let colors: Vec<_> = ["dark", "light"]
                .into_iter()
                .map(|theme_id| {
                    zcv_theme::apply_theme(theme_id, cx);
                    let mut element = (renderer.render)(cx);
                    assert!(
                        element.downcast_mut::<gpui::Div>().is_some(),
                        "省略号占位符必须渲染成 Div"
                    );
                    zcv_theme::color::current(cx).text_placeholder
                })
                .collect();
            assert_ne!(colors[0], colors[1], "测试主题必须提供不同的占位符颜色");
        })
        .expect("测试窗口应保持可用");
}
