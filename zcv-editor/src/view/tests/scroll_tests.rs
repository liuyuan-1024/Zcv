use std::{cell::Cell, iter, path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    AppContext, Context, Entity, IntoElement, Modifiers, MouseButton, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext, Window, point, px,
    size,
};
use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkKind, DiffHunkStaging};
use zcv_language::LanguageRegistry;
use zcv_multi_buffer::{
    DiffExcerptRanges, DiffFile, DisplayHunk, ExcerptRange, MultiBuffer, MultiBufferOffset,
    MultiBufferRange,
};
use zcv_settings::{SettingsStore, SoftWrapMode, UserSettings};
use zcv_text::{Line, LogicalColumn, Position};

use super::{
    test_support::{
        diff_hunks, focus_editor, inject_editor_diff, scrollbar_geometry, scrolling_text,
        test_buffer, test_file,
    },
    *,
};
use crate::{
    display_map::EditorHunkMarkerKind,
    scroll::ScrollbarThumbState,
    scrollbar::{ScrollbarMarkerKind, marker_geometry},
    selection::SelectionSet,
};

struct EditorInWindow(Entity<Editor>);

impl Render for EditorInWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.0.clone()
    }
}

fn init_settings(cx: &mut TestAppContext, soft_wrap: Option<SoftWrapMode>) {
    let mut settings = UserSettings::default();
    if let Some(mode) = soft_wrap {
        settings.soft_wrap = mode;
    }
    cx.set_global(SettingsStore::new(settings));
}

fn window_editor(
    cx: &mut TestAppContext,
    text: impl Into<String>,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &mut VisualTestContext,
) {
    let buffer = test_buffer(cx, text);
    let (editor, vcx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    vcx.run_until_parked();
    (buffer, editor, vcx)
}

fn numbered_lines(prefix: &str, count: usize) -> String {
    (0..count).map(|row| format!("{prefix} {row}\n")).collect()
}

fn file_buffer(cx: &mut TestAppContext, path: &str, text: String) -> Entity<LanguageBuffer> {
    let source = test_buffer(cx, text);
    source.update(cx, |b, cx| {
        b.file_updated(test_file(PathBuf::from(path)), cx)
    });
    source
}

fn anchor_source_location(
    editor: &Entity<Editor>,
    combined: &Entity<MultiBuffer>,
    cx: &VisualTestContext,
) -> impl PartialEq + std::fmt::Debug + use<> {
    let offset = cx.read_entity(editor, |e, cx| {
        e.display_snapshot(cx)
            .display_point_to_offset(e.scroll_anchor())
            .unwrap()
    });
    cx.read_entity(combined, |b, _| {
        b.location_for_range(MultiBufferRange::new(offset, offset).unwrap())
            .unwrap()
    })
}

fn thumb_center(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> (Point<Pixels>, f32) {
    let (_, thumb_bounds, per_pixel) = scrollbar_geometry(editor, cx);
    let b = thumb_bounds.expect("内容超视口时应有 thumb");
    (
        point(
            b.origin.x + b.size.width * 0.5,
            b.origin.y + b.size.height * 0.5,
        ),
        per_pixel,
    )
}

fn pixel_wheel(
    cx: &mut VisualTestContext,
    pos: Point<Pixels>,
    delta: Point<Pixels>,
    phase: TouchPhase,
) {
    cx.simulate_event(ScrollEvent {
        position: pos,
        delta: ScrollDelta::Pixels(delta),
        touch_phase: phase,
        ..Default::default()
    });
}

#[gpui::test]
fn composite_and_new_file_diff_refresh_scrollbar_markers(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let source = test_buffer(cx, scrolling_text());
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..40, cx)], cx);
    });
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    let track = Bounds::new(point(px(0.), px(0.)), size(px(15.), px(200.)));
    cx.update_entity(&editor, |e, cx| {
        let snapshot = e.display_snapshot(cx);
        e.refresh_scrollbar_markers(snapshot, track, 1., px(20.), cx);
        assert!(e.scrollbar_marker_state.pending_refresh.is_some());
    });
    cx.run_until_parked();
    assert!(cx.read_entity(&editor, |e, _| e.scrollbar_marker_groups()[0].is_some()));

    // 无末尾换行的新文件 diff 应覆盖末行并到达 Git 滚动条标记
    let source = file_buffer(cx, "new.txt", "你好啊\n\n我啊地方\n先试试".to_owned());
    let path = PathBuf::from("new.txt");
    let editor = cx.new(|cx| Editor::for_language_buffer(source.clone(), cx));
    let language_registry = source.read_with(cx, |s, _| s.language_registry());
    let diff = cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                working: source,
                path: path.clone(),
                base_text: None,
                index_text: Some(Arc::from("")),
                language_registry,
                key: 0,
                operations: None,
            },
            cx,
        )
    });
    editor.update(cx, |e, cx| {
        e.set_diff_files(
            vec![DiffFile {
                diff,
                display_path: path,
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let mb = editor.read_with(cx, |e, _| e.multi_buffer());
    assert_eq!(
        mb.update(cx, |b, cx| b.snapshot(cx).diff_hunks_in_lines(3..4).len()),
        1
    );
    assert_eq!(
        editor.read_with(cx, |e, cx| diff_hunks(e, cx)[0].range.clone()),
        0..4
    );

    editor.update(cx, |e, cx| {
        let snapshot = e.display_snapshot(cx);
        e.refresh_scrollbar_markers(snapshot, track, 0., px(20.), cx);
    });
    cx.run_until_parked();
    assert!(editor.read_with(cx, |e, _| {
        e.scrollbar_marker_groups()[0]
            .as_ref()
            .is_some_and(|markers| {
                markers.iter().any(|m| {
                    m.kind
                        == ScrollbarMarkerKind::Git(EditorHunkMarkerKind::Diff(DiffHunkKind::Added))
                        && m.y_range == (px(0.)..px(80.))
                })
            })
    }));
}

#[gpui::test]
fn composite_refresh_and_file_fold_preserve_viewport_anchor(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let first = file_buffer(cx, "first.rs", numbered_lines("first", 40));
    let second = file_buffer(cx, "second.rs", numbered_lines("second", 80));
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..40, cx)], cx);
        b.set_excerpts_for_path(
            vec![ExcerptRange::line_range(second.clone(), 0..80, cx)],
            cx,
        );
    });
    let (editor, cx) = cx.add_window_view({
        let combined = combined.clone();
        move |_, cx| Editor::for_multi_buffer(combined, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();

    let line_height = cx.update(|w, _| w.line_height());
    cx.update_entity(&editor, |e, cx| assert!(e.scroll_to(line_height * 70., cx)));
    let old_location = anchor_source_location(&editor, &combined, cx);

    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 20..70, cx)], cx);
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert_ne!(
        cx.read_entity(&editor, |e, _| e.scroll_anchor().row().get()),
        0
    );
    assert_eq!(anchor_source_location(&editor, &combined, cx), old_location);

    // 折叠后续文件时同样保持视口锚点不变
    let first = file_buffer(cx, "first.rs", numbered_lines("first", 120));
    let second = file_buffer(cx, "second.rs", numbered_lines("second", 120));
    let second_path = cx.read_entity(&second, |b, _| b.file_path().unwrap());
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..120, cx)], cx);
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 0..120, cx)], cx);
    });
    let (editor, cx) = cx.add_window_view({
        let combined = combined.clone();
        move |_, cx| Editor::for_multi_buffer(combined, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.update_entity(&editor, |e, cx| assert!(e.scroll_to(line_height * 60., cx)));
    let old_location = anchor_source_location(&editor, &combined, cx);
    cx.update_entity(&editor, |e, cx| e.toggle_file_fold(&second_path, cx));
    cx.run_until_parked();
    cx.refresh().unwrap();
    assert_eq!(anchor_source_location(&editor, &combined, cx), old_location);
}

#[gpui::test]
fn composite_refresh_keeps_the_viewport_anchored_to_the_file(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let source = file_buffer(cx, "header.rs", numbered_lines("line", 80));
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(
            vec![ExcerptRange::line_range(source.clone(), 0..60, cx)],
            cx,
        );
    });
    let (editor, cx) = cx.add_window_view({
        let combined = combined.clone();
        move |_, cx| Editor::for_multi_buffer(combined, cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();

    let assert_first_text_row = |editor: &Editor, cx: &gpui::App, source_line: usize| {
        let display = editor.display_snapshot(cx);
        let mut rows = display.rows(DisplayRow::ZERO, display.line_count());
        let first = iter::from_fn(|| rows.next())
            .find(|r| r.block().is_none())
            .unwrap();
        assert_eq!(editor.scroll_anchor().row(), first.index());
        assert_eq!(first.excerpt().unwrap().source_start_line(), source_line);
    };
    cx.read_entity(&editor, |e, cx| assert_first_text_row(e, cx, 1));
    cx.update_entity(&combined, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 10..70, cx)], cx);
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.read_entity(&editor, |e, cx| assert_first_text_row(e, cx, 11));
}

#[gpui::test]
fn caret_autoscroll_and_vertical_goal_column_preservation(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let (_, editor, cx) = window_editor(cx, numbered_lines("line", 120));
    focus_editor(&editor, cx);
    for _ in 0..80 {
        cx.dispatch_action(MoveDown);
    }
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let row = e
            .text_snapshot(cx)
            .byte_to_position(e.selections(cx).primary().head())
            .unwrap()
            .line()
            .get();
        assert_eq!(row, 80);
        assert!(
            e.scroll_manager.anchor().row().get() > 0
                && e.scroll_manager.anchor().row().get() <= row
        );
    });

    // 跨短行保留像素列目标
    let (_, editor, cx) = window_editor(
        cx,
        "a long line with enough text\nshort\nanother long line here\n",
    );
    focus_editor(&editor, cx);
    for _ in 0..10 {
        cx.dispatch_action(MoveRight);
    }
    cx.run_until_parked();
    cx.dispatch_action(MoveDown);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let pos = e
            .text_snapshot(cx)
            .byte_to_position(e.selections(cx).primary().head())
            .unwrap();
        assert_eq!(pos.column().get(), "short".len());
        assert!(e.selections(cx).primary().goal().is_some_and(|x| x > 0.0));
    });
    cx.dispatch_action(MoveDown);
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let pos = e
            .text_snapshot(cx)
            .byte_to_position(e.selections(cx).primary().head())
            .unwrap();
        assert_eq!(pos.column().get(), 10);
    });

    // 超出渲染窗口的长行仍保留像素列目标
    init_settings(cx, Some(SoftWrapMode::None));
    let line = "a".repeat(1500);
    let (_, editor, cx) = window_editor(cx, format!("{line}\n{line}"));
    focus_editor(&editor, cx);
    cx.update_entity(&editor, |e, cx| {
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(1400)), cx);
    });
    cx.dispatch_action(MoveDown);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx).primary().head().get()),
        1501 + 1400
    );
    cx.dispatch_action(MoveUp);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx).primary().head().get()),
        1400
    );
}

#[gpui::test]
fn navigation_before_wrap_layout_lands_on_target_row(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let text = (0..120)
        .map(|row| format!("line {row} {}", "x".repeat(250)))
        .collect::<Vec<_>>()
        .join("\n");
    let buffer = test_buffer(cx, text);
    let editor = cx.new(|cx| Editor::for_language_buffer(buffer, cx));
    editor.update(cx, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    let target_offset = cx.read_entity(&editor, |e, cx| {
        e.text_snapshot(cx)
            .position_to_byte(Position::new(Line::new(100), LogicalColumn::ZERO))
            .unwrap()
    });
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).line_count()),
        120
    );
    editor.update(cx, |e, cx| {
        e.select_byte_range(target_offset.get()..target_offset.get(), cx);
        e.request_scroll_to_top(4, cx);
    });

    let editor_in_window = editor.clone();
    cx.add_window_view(move |_, _| EditorInWindow(editor_in_window));
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.read_entity(&editor, |e, cx| {
        let head = e.selections(cx).primary().head();
        let pt = e
            .display_snapshot(cx)
            .offset_to_display_point_with_bias(head, crate::display_map::DisplayBias::Right)
            .unwrap();
        assert_eq!(
            pt.row().get().saturating_sub(e.scroll_anchor().row().get()),
            4
        );
    });
}

#[gpui::test]
fn wheel_input_axis_filtering_and_line_delta_scaling(cx: &mut TestAppContext) {
    // 像素滚轮触发滚动
    init_settings(cx, None);
    let (_, editor, cx) = window_editor(cx, numbered_lines("line", 120));
    pixel_wheel(
        cx,
        point(px(4.), px(4.)),
        point(px(0.), px(-120.)),
        TouchPhase::Moved,
    );
    cx.read_entity(&editor, |e, _| {
        assert!(
            e.scroll_manager.anchor().row() > DisplayRow::ZERO
                || e.scroll_manager.offset().y > px(0.)
        );
    });

    // 手势主轴过滤、反向解锁与 Ended 重置
    init_settings(cx, Some(SoftWrapMode::None));
    let long_text: String = (0..120)
        .map(|r| format!("{r} {}\n", "long content ".repeat(40)))
        .collect();
    let (_, editor, cx) = window_editor(cx, long_text.clone());
    cx.refresh().unwrap();

    let p = point(px(100.), px(100.));
    pixel_wheel(cx, p, point(px(-80.), px(-10.)), TouchPhase::Started);
    pixel_wheel(cx, p, point(px(-30.), px(-5.)), TouchPhase::Moved);
    cx.read_entity(&editor, |e, _| {
        assert!(e.scroll_manager.offset().x > px(0.));
        assert_eq!(e.scroll_top(), px(0.));
    });
    pixel_wheel(cx, p, point(px(-2.), px(-60.)), TouchPhase::Moved);
    assert!(cx.read_entity(&editor, |e, _| e.scroll_top()) > px(0.));

    pixel_wheel(cx, p, point(px(0.), px(0.)), TouchPhase::Ended);
    let (before_x, before_top) = cx.read_entity(&editor, |e, _| {
        (e.scroll_manager.offset().x, e.scroll_top())
    });
    pixel_wheel(cx, p, point(px(0.), px(-40.)), TouchPhase::Moved);
    cx.read_entity(&editor, |e, _| {
        assert_eq!(e.scroll_manager.offset().x, before_x);
        assert!(e.scroll_top() > before_top);
    });

    // 行增量滚轮按字符宽和行高换算
    let (_, editor, cx) = window_editor(cx, long_text);
    cx.refresh().unwrap();
    let (line_height, em_advance) = cx.update(|w, _| {
        let style = w.text_style();
        let font = style.font();
        let size = style.font_size.to_pixels(w.rem_size());
        let em = w
            .text_system()
            .em_advance(w.text_system().resolve_font(&font), size)
            .unwrap();
        (w.line_height(), em)
    });
    cx.simulate_event(ScrollEvent {
        position: p,
        delta: ScrollDelta::Lines(point(-2., -3.)),
        ..Default::default()
    });
    cx.read_entity(&editor, |e, _| {
        assert_eq!(e.scroll_manager.offset().x, em_advance * 2.);
        assert_eq!(e.scroll_top(), line_height * 3.);
    });
}

#[gpui::test]
fn horizontal_scroll_stops_at_content_edge_and_caret_autoscrolls(cx: &mut TestAppContext) {
    init_settings(cx, Some(SoftWrapMode::None));
    let text = "修改 zcv 模块时，请先阅读 zcv/docs/下的所有文档规范。同时查阅**[zed编辑器](https://github.com/zed-industries/zed)**的源码，看看zed是如何实现的，参考zed的实现方式，甚至是直接照搬zed的实现方式。".repeat(4);
    let (_, editor, cx) = window_editor(cx, text.clone());

    pixel_wheel(
        cx,
        point(px(4.), px(4.)),
        point(px(-100_000.), px(0.)),
        TouchPhase::Moved,
    );
    let maximum = cx.read_entity(&editor, |e, _| e.scroll_manager.offset().x);
    assert!(maximum > px(0.));

    pixel_wheel(
        cx,
        point(px(4.), px(4.)),
        point(px(-100_000.), px(0.)),
        TouchPhase::Moved,
    );
    assert_eq!(
        cx.read_entity(&editor, |e, _| e.scroll_manager.offset().x),
        maximum
    );

    cx.update_entity(&editor, |e, cx| {
        let display = e.display_snapshot(cx);
        e.scroll_manager
            .scroll_by(point(px(100_000.), px(0.)), &display);
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(text.len())), cx);
        e.request_autoscroll(cx);
        cx.notify();
    });
    cx.run_until_parked();
    cx.read_entity(&editor, |e, _| {
        let left = e.scroll_manager.offset().x;
        assert!(left > px(0.) && left <= maximum);
        assert!(
            e.pixel_position_of_newest_cursor.unwrap().x + px(2.)
                <= e.last_bounds.unwrap().size.width
        );
    });
}

#[gpui::test]
fn scrollbar_track_click_thumb_drag_and_hover_states(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let (buffer, editor, cx) = window_editor(cx, scrolling_text());

    // 点击轨道跳页并进入拖动态，松开回到 Hovered
    let (track_bounds, _, _) = scrollbar_geometry(&editor, cx);
    assert!(cx.read_entity(&editor, |e, _| e.max_scroll_top()) > Pixels::ZERO);
    let click_pt = point(
        track_bounds.origin.x + px(7.5),
        track_bounds.origin.y + track_bounds.size.height * 0.75,
    );
    cx.simulate_mouse_down(click_pt, MouseButton::Left, Modifiers::default());
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.scrollbar_thumb_state(), ScrollbarThumbState::Dragging);
        assert!(e.scroll_top() > Pixels::ZERO && e.scroll_top() <= e.max_scroll_top());
        assert_eq!(e.selections(cx).primary().head(), MultiBufferOffset::ZERO);
    });
    cx.refresh().unwrap();
    cx.simulate_mouse_up(click_pt, MouseButton::Left, Modifiers::default());
    assert_eq!(
        cx.read_entity(&editor, |e, _| e.scrollbar_thumb_state()),
        ScrollbarThumbState::Hovered
    );

    // 悬停/离焦/拖动三态循环与按 delta 滚动
    let (_, editor, cx) = window_editor(cx, scrolling_text());
    let (center, per_pixel) = thumb_center(&editor, cx);
    cx.simulate_mouse_move(center, None, Modifiers::default());
    assert_eq!(
        cx.read_entity(&editor, |e, _| e.scrollbar_thumb_state()),
        ScrollbarThumbState::Hovered
    );
    cx.simulate_mouse_move(point(px(100.), px(100.)), None, Modifiers::default());
    assert_eq!(
        cx.read_entity(&editor, |e, _| e.scrollbar_thumb_state()),
        ScrollbarThumbState::Idle
    );

    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    cx.refresh().unwrap();
    let scroll_before = cx.read_entity(&editor, |e, _| e.scroll_top());
    cx.simulate_mouse_move(
        point(center.x, center.y + px(50.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.read_entity(&editor, |e, _| {
        let delta = (e.scroll_top() - (scroll_before + px(50.) * per_pixel)).abs() / px(1.);
        assert!(delta < 1.0);
        assert_eq!(e.scrollbar_thumb_state(), ScrollbarThumbState::Dragging);
    });
    cx.refresh().unwrap();
    cx.simulate_mouse_up(
        point(center.x, center.y + px(50.)),
        MouseButton::Left,
        Modifiers::default(),
    );

    // 拖动 thumb 到 marker 位置滚动到该行
    let (buffer2, editor, cx) = window_editor(cx, scrolling_text());
    let _ = buffer;
    inject_editor_diff(
        &editor,
        &buffer2,
        vec![DisplayHunk {
            range: 50..51,
            old_range: 50..51,
            kind: DiffHunkKind::Modified,
            staging: DiffHunkStaging::NoStaging,
        }],
        None,
        cx,
    );
    cx.run_until_parked();
    let (track_bounds, thumb_bounds, per_pixel) = scrollbar_geometry(&editor, cx);
    let thumb_bounds = thumb_bounds.unwrap();
    let markers = marker_geometry(
        [(
            50..51,
            ScrollbarMarkerKind::Git(EditorHunkMarkerKind::Diff(DiffHunkKind::Modified)),
        )],
        track_bounds,
        per_pixel,
        cx.update(|w, _| w.line_height()),
    );
    let track_x = track_bounds.origin.x + px(7.5);
    cx.simulate_mouse_down(
        point(track_x, thumb_bounds.origin.y),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.refresh().unwrap();
    cx.simulate_mouse_move(
        point(track_x, markers[0].y_range.start),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.read_entity(&editor, |e, _| {
        let delta = (e.scroll_top() - markers[0].y_range.start * per_pixel).abs() / px(1.);
        assert!(delta < 1.0);
    });
}

#[gpui::test]
fn composite_scroll_and_redraw_leave_content_snapshots_unchanged(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let combined = cx.new(MultiBuffer::empty);
    for file in 0..10 {
        let text: String = (0..50)
            .map(|r| format!("{file}:{r} 中文\t{}\n", "long words ".repeat(20)))
            .collect();
        let source = file_buffer(cx, &format!("src/file_{file:02}.rs"), text);
        combined.update(cx, |b, cx| {
            b.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..50, cx)], cx)
        });
    }
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::for_multi_buffer(combined, cx));
    editor.update(cx, |e, cx| {
        e.set_soft_wrap_mode(Some(SoftWrap::EditorWidth), cx)
    });
    cx.run_until_parked();
    cx.refresh().unwrap();
    cx.run_until_parked();
    cx.refresh().unwrap();
    let before = cx.read_entity(&editor, |e, cx| e.display_snapshot(cx));
    assert!(before.line_count() > before.buffer_snapshot().line_count());
    for delta in [-120., -8_000., 4_000., -1_000_000., 1_000_000., -240.] {
        pixel_wheel(
            cx,
            point(px(100.), px(100.)),
            point(px(0.), px(delta)),
            TouchPhase::Moved,
        );
        cx.refresh().unwrap();
        cx.run_until_parked();
        cx.read_entity(&editor, |e, cx| {
            let after = e.display_snapshot(cx);
            assert_eq!(after.version(), before.version());
            assert_eq!(
                after.buffer_snapshot().version(),
                before.buffer_snapshot().version()
            );
            assert_eq!(
                after.buffer_snapshot().metadata_version(),
                before.buffer_snapshot().metadata_version()
            );
            assert_eq!(e.file_buffer_ids(cx).len(), 10);
            assert!(e.has_expanded_buffers(cx));
            assert!(!e.is_dirty(cx));
        });
    }
}

#[gpui::test]
fn batch_and_toggle_file_folding_semantics(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let combined = cx.new(MultiBuffer::empty);
    for file in 0..10 {
        let source = file_buffer(cx, &format!("src/{file}.rs"), "one\ntwo\n".to_owned());
        combined.update(cx, |b, cx| {
            b.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..2, cx)], cx)
        });
    }
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined, cx));
    let events = Rc::new(Cell::new(0));
    cx.run_until_parked();
    let observed = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            if matches!(event, EditorEvent::BufferFoldChanged) {
                observed.set(observed.get() + 1);
            }
        })
    });
    let before = cx.read_entity(&editor, |e, cx| e.display_snapshot(cx));
    editor.update(cx, |e, cx| e.set_all_buffers_folded(true, cx));
    cx.run_until_parked();
    assert_eq!(events.get(), 1);
    let folded = cx.read_entity(&editor, |e, cx| e.display_snapshot(cx));
    assert_eq!(folded.version(), before.version() + 1);
    assert_eq!(
        folded.buffer_snapshot().version(),
        before.buffer_snapshot().version()
    );
    assert!(!cx.read_entity(&editor, |e, cx| e.has_expanded_buffers(cx)));
    assert!(cx.read_entity(&editor, |e, _| e.scrollbar_marker_state.should_refresh()));

    // 重复相同策略不发布事件
    editor.update(cx, |e, cx| e.set_all_buffers_folded(true, cx));
    cx.run_until_parked();
    assert_eq!(events.get(), 1);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).version()),
        folded.version()
    );

    editor.update(cx, |e, cx| e.set_all_buffers_folded(false, cx));
    cx.run_until_parked();
    assert_eq!(events.get(), 2);
    assert!(cx.read_entity(&editor, |e, cx| e.has_expanded_buffers(cx)));

    // 混合状态与新增文件切换
    let combined = cx.new(MultiBuffer::empty);
    let s0 = file_buffer(cx, "src/0.rs", "one\ntwo\n".to_owned());
    let s1 = file_buffer(cx, "src/1.rs", "one\ntwo\n".to_owned());
    combined.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(s0.clone(), 0..2, cx)], cx);
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(s1, 0..2, cx)], cx);
    });
    let editor = cx.new(|cx| Editor::for_multi_buffer(combined.clone(), cx));
    let initial_version = cx.read_entity(&s0, |s, _| s.text_snapshot().version());
    let first_path = cx.read_entity(&s0, |s, _| s.file_path().unwrap());
    editor.update(cx, |e, cx| e.toggle_file_fold(&first_path, cx));
    assert!(cx.read_entity(&editor, |e, cx| e.has_expanded_buffers(cx)));
    editor.update(cx, |e, cx| e.toggle_all_buffers_folded(cx));
    assert!(!cx.read_entity(&editor, |e, cx| e.has_expanded_buffers(cx)));

    let added = file_buffer(cx, "src/added.rs", "new file\n".to_owned());
    let added_id = cx.read_entity(&added, |s, _| s.buffer_id());
    combined.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(added, 0..1, cx)], cx)
    });
    editor.update(cx, |e, cx| e.toggle_all_buffers_folded(cx));
    assert!(cx.read_entity(&editor, |e, cx| e.is_buffer_folded(added_id, cx)));
    editor.update(cx, |e, cx| e.toggle_all_buffers_folded(cx));
    cx.read_entity(&editor, |e, cx| {
        assert!(
            e.file_buffer_ids(cx)
                .iter()
                .all(|id| !e.is_buffer_folded(*id, cx))
        );
    });
    assert_eq!(
        s0.read_with(cx, |s, _| s.text_snapshot().version()),
        initial_version
    );

    // 空文档与移除后展开均保持帧稳定
    let empty_editor = cx.new(|cx| Editor::for_multi_buffer(cx.new(MultiBuffer::empty), cx));
    let before_empty = cx.read_entity(&empty_editor, |e, cx| e.display_snapshot(cx).version());
    empty_editor.update(cx, |e, cx| {
        e.set_all_buffers_folded(true, cx);
        e.set_all_buffers_folded(false, cx);
        e.toggle_all_buffers_folded(cx);
    });
    assert_eq!(
        cx.read_entity(&empty_editor, |e, cx| e.display_snapshot(cx).version()),
        before_empty
    );

    let source = file_buffer(cx, "src/a.rs", "line\n".to_owned());
    let multi = cx.new(MultiBuffer::empty);
    multi.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx)
    });
    let editor = cx.new(|cx| Editor::for_multi_buffer(multi.clone(), cx));
    cx.run_until_parked();
    editor.update(cx, |e, cx| {
        e.set_files_folded([PathBuf::from("src/a.rs")], true, cx)
    });
    multi.update(cx, |b, cx| {
        b.remove_excerpts_for_path(std::path::Path::new("src/a.rs"), cx)
    });
    cx.run_until_parked();
    editor.update(cx, |e, cx| {
        e.set_files_folded([PathBuf::from("src/a.rs")], false, cx)
    });
    cx.run_until_parked();
    let version = cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).version());
    for _ in 0..10 {
        editor.update(cx, |e, cx| e.advance_snapshots(cx));
        assert_eq!(
            cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).version()),
            version
        );
    }
}

#[gpui::test]
fn scrolling_does_not_invalidate_outline_but_editing_does(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let text: String = (0..120)
        .map(|row| format!("fn item_{row}() {{}}\n"))
        .collect();
    let (_, editor, cx) = window_editor(cx, text);
    cx.refresh().unwrap();

    let document_changes = Rc::new(Cell::new(0usize));
    let observed = document_changes.clone();
    let _sub = cx.cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &EditorEvent, _| {
            if matches!(event, EditorEvent::DocumentChanged) {
                observed.set(observed.get() + 1);
            }
        })
    });
    let before = cx.read_entity(&editor, |e, cx| e.outline_version(cx));
    for delta in [-120., -8_000., 4_000., -1_000_000.] {
        pixel_wheel(
            cx,
            point(px(100.), px(100.)),
            point(px(0.), px(delta)),
            TouchPhase::Moved,
        );
        cx.refresh().unwrap();
        cx.run_until_parked();
        assert_eq!(
            cx.read_entity(&editor, |e, cx| e.outline_version(cx)),
            before
        );
    }
    assert_eq!(document_changes.get(), 0);

    cx.update_entity(&editor, |e, cx| e.set_text("fn replaced() {}\n", cx));
    cx.run_until_parked();
    assert_ne!(
        cx.read_entity(&editor, |e, cx| e.outline_version(cx)),
        before
    );
    assert!(document_changes.get() >= 1);
}

#[gpui::test]
fn long_input_visible_after_wrap_in_full_and_auto_height(cx: &mut TestAppContext) {
    for auto_height in [false, true] {
        init_settings(cx, Some(SoftWrapMode::EditorWidth));
        let buffer = test_buffer(cx, "");
        let (editor, cx) = cx.add_window_view(move |_, cx| {
            if auto_height {
                Editor::auto_height(2, Some(4), crate::test_support::test_registry(), cx)
            } else {
                Editor::for_language_buffer(buffer, cx)
            }
        });
        cx.simulate_resize(size(px(520.), px(160.)));
        focus_editor(&editor, cx);
        cx.run_until_parked();
        let text = "这是一段连续的标注内容。".repeat(120);
        cx.simulate_input(&text);
        cx.run_until_parked();
        cx.read_entity(&editor, |e, cx| {
            assert_eq!(e.selections(cx).primary().head().get(), text.len());
            assert!(e.max_scroll_top() > px(0.));
            assert!((e.scroll_top() - e.max_scroll_top()).abs() < px(1.));
        });
    }
}

#[gpui::test]
fn scroll_policy_controls_vertical_overscroll_containment(cx: &mut TestAppContext) {
    init_settings(cx, None);
    let (_, full, cx) = window_editor(cx, scrolling_text());
    cx.simulate_resize(size(px(400.), px(120.)));
    cx.run_until_parked();
    assert_eq!(
        ScrollPolicy::for_mode(&EditorMode::Full),
        ScrollPolicy {
            overscroll: OverscrollBehavior::Propagate,
            overlay_scrollbar: false,
        }
    );
    full.read_with(cx, |e, _| {
        assert!(e.max_scroll_top() > px(0.));
        assert!(!e.should_contain_vertical_scroll(px(12.)));
    });

    let (auto, cx) = cx.add_window_view(|_, cx| {
        Editor::auto_height(2, Some(4), Arc::new(LanguageRegistry::new()), cx)
    });
    cx.simulate_resize(size(px(400.), px(120.)));
    cx.run_until_parked();
    auto.read_with(cx, |e, _| {
        assert_eq!(e.max_scroll_top(), px(0.));
        assert!(!e.should_contain_vertical_scroll(px(12.)));
    });
    auto.update(cx, |e, cx| e.set_text("1\n2\n3\n4\n5\n6\n7", cx));
    cx.run_until_parked();
    auto.read_with(cx, |e, _| {
        assert!(e.max_scroll_top() > px(0.));
        assert!(e.should_contain_vertical_scroll(px(12.)));
        assert!(!e.should_contain_vertical_scroll(px(0.)));
    });
}
