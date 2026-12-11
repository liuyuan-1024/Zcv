//! 鼠标选区手势测试：双击选词、三击选行、拖拽扩展（词/行粒度）、Shift+点击按上次粒度扩展。
//!
//! 主路径通过显示点驱动 Editor 的 begin/update/end selection；
//! 偏移辅助函数只负责构造稳定的测试坐标，另有两个事件级冒烟测试验证 element.rs 的事件接线。

use gpui::{Modifiers, MouseButton, MouseDownEvent, TestAppContext, point, px};
use std::{path::PathBuf, time::Duration};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{MultiBufferOffset, MultiBufferRange};
use zcv_text::{Buffer, BufferConfig};

use super::test_support::{buffer_text, focus_editor, scrolling_text, test_buffer, test_file};
use super::*;
use crate::{
    display_map::{DisplayColumn, DisplayPoint, DisplayRow},
    selection::{Selection, SelectionSet},
};
use zcv_settings::{SettingsStore, SoftWrapMode, UserSettings};

/// 字节偏移构造辅助（测试文本均为 ASCII，字节数即字符数）。
fn b(value: usize) -> MultiBufferOffset {
    MultiBufferOffset::new(value)
}

fn begin_selection_at_offset(
    editor: &Entity<Editor>,
    offset: MultiBufferOffset,
    click_count: usize,
    extend: bool,
    cx: &mut TestAppContext,
) {
    editor.update(cx, |editor, cx| {
        let display_point = editor
            .display_snapshot(cx)
            .offset_to_display_point_with_bias(offset, crate::display_map::DisplayBias::Right)
            .expect("测试选区偏移应能映射到显示点");
        editor.begin_selection(display_point, click_count, extend, cx);
    });
}

fn update_selection_at_offset(
    editor: &Entity<Editor>,
    offset: MultiBufferOffset,
    cx: &mut TestAppContext,
) {
    editor.update(cx, |editor, cx| {
        let display_point = editor
            .display_snapshot(cx)
            .offset_to_display_point_with_bias(offset, crate::display_map::DisplayBias::Right)
            .expect("测试选区偏移应能映射到显示点");
        editor.update_selection(display_point, cx);
    });
}

fn selections(selection: Selection) -> SelectionSet {
    SelectionSet::new(vec![selection])
}

#[gpui::test]
fn single_click_places_a_caret(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "hello world");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    begin_selection_at_offset(&editor, b(5), 1, false, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.selections(cx), selections(Selection::caret(b(5))));
    });
}

#[gpui::test]
fn clicking_while_cursor_is_blink_hidden_shows_the_new_caret(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "hello world");
    let (editor, cx) = cx.add_window_view(move |window, cx| {
        let editor = Editor::for_language_buffer(buffer, cx);
        window.focus(&editor.focus_handle(), cx);
        editor
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert!(!editor.blink_manager.read(cx).visible());
    });

    begin_selection_at_offset(&editor, b(5), 1, false, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.selections(cx), SelectionSet::caret(b(5)));
        assert!(editor.blink_manager.read(cx).visible());
    });
}

#[gpui::test]
fn clicking_last_digit_and_closing_quote_uses_nearest_caret_boundary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "version = \"0.9.140\"";
    let zero_start = text.rfind('0').unwrap();
    let quote_start = text.rfind('"').unwrap();
    let buffer = test_buffer(cx, text);
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    let caret_at = |offset, cx: &mut TestAppContext| {
        cx.update_entity(&editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(b(offset)), cx);
            cx.notify();
        });
        cx.refresh().expect("测试窗口应可刷新");
        cx.read_entity(&editor, |editor, _| {
            editor
                .pixel_position_of_newest_cursor
                .expect("光标应有布局位置")
        })
    };
    let before_zero = caret_at(zero_start, cx);
    let before_quote = caret_at(quote_start, cx);
    let after_quote = caret_at(quote_start + 1, cx);
    let (origin, line_height) = cx.read_entity(&editor, |editor, _| {
        (
            editor.last_bounds.expect("渲染后应有编辑器范围").origin,
            editor.last_line_height.expect("渲染后应有行高"),
        )
    });
    let click_zero = point(
        origin.x + before_zero.x + (before_quote.x - before_zero.x) * 0.75,
        origin.y + before_zero.y + line_height * 0.5,
    );
    cx.simulate_mouse_down(click_zero, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            b(quote_start),
            "点击末尾 0 的右半部分时，光标应停在 0 后"
        );
    });
    cx.simulate_mouse_up(click_zero, MouseButton::Left, Modifiers::default());

    let click_quote = point(
        origin.x + before_quote.x + (after_quote.x - before_quote.x) * 0.25,
        origin.y + before_quote.y + line_height * 0.5,
    );

    cx.simulate_mouse_down(click_quote, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            b(quote_start),
            "点击紧邻末尾 0 的右引号时，光标应停在右引号前"
        );
    });
    cx.simulate_mouse_up(click_quote, MouseButton::Left, Modifiers::default());

    let click_after_quote = point(
        origin.x + before_quote.x + (after_quote.x - before_quote.x) * 0.75,
        origin.y + before_quote.y + line_height * 0.5,
    );
    cx.simulate_mouse_down(click_after_quote, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            b(quote_start + 1),
            "点击行末引号的右半部分时，光标应停在引号后"
        );
    });
}

#[gpui::test]
fn clicking_multibyte_character_uses_visible_caret_boundaries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "中a");
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(buffer, cx));
    cx.run_until_parked();

    let caret_at = |offset, cx: &mut TestAppContext| {
        cx.update_entity(&editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(b(offset)), cx);
            cx.notify();
        });
        cx.refresh().expect("测试窗口应可刷新");
        cx.read_entity(&editor, |editor, _| {
            editor
                .pixel_position_of_newest_cursor
                .expect("光标应有布局位置")
        })
    };
    let before = caret_at(0, cx);
    let after = caret_at("中".len(), cx);
    let (origin, line_height) = cx.read_entity(&editor, |editor, _| {
        (
            editor.last_bounds.expect("渲染后应有编辑器范围").origin,
            editor.last_line_height.expect("渲染后应有行高"),
        )
    });

    for (fraction, expected) in [(0.25, 0), (0.75, "中".len())] {
        let click = point(
            origin.x + before.x + (after.x - before.x) * fraction,
            origin.y + before.y + line_height * 0.5,
        );
        cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.read_entity(&editor, |editor, cx| {
            assert_eq!(editor.selections(cx).primary().head(), b(expected));
        });
        cx.simulate_mouse_up(click, MouseButton::Left, Modifiers::default());
    }
}

#[gpui::test]
fn pending_selection_commits_only_when_mouse_gesture_ends(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abcdef");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    begin_selection_at_offset(&editor, b(2), 1, false, cx);
    update_selection_at_offset(&editor, b(5), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(2), b(5)))
        );
        assert_eq!(
            editor
                .selections
                .resolve(editor.display_snapshot(cx).buffer_snapshot())
                .unwrap(),
            SelectionSet::default(),
        );
    });
    editor.update(cx, |editor, _| editor.end_selection());
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(2), b(5)))
        );
        assert!(!editor.has_pending_selection());
    });
}

#[gpui::test]
fn double_click_selects_the_whole_word(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "foo_bar baz\n");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    // 双击词内部：选中整个标识符（下划线属于词字符）。
    begin_selection_at_offset(&editor, b(3), 2, false, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(7)))
        );
    });
    editor.update(cx, |editor, _| editor.end_selection());

    // 双击词尾（紧贴空格）：仍选中整个词。
    begin_selection_at_offset(&editor, b(7), 2, false, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(7)))
        );
    });
}

#[gpui::test]
fn triple_click_selects_the_whole_line(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "first line\nsecond line\n");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    // 三击第一行：整行含行尾换行符（first line 共 10 字符 + \n）。
    begin_selection_at_offset(&editor, b(5), 3, false, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(11)))
        );
    });

    // 三击第二行：11..23。
    begin_selection_at_offset(&editor, b(13), 3, false, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(11), b(23)))
        );
    });
}

#[gpui::test]
fn quadruple_click_selects_all(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "one two three");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    begin_selection_at_offset(&editor, b(5), 4, false, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(13)))
        );
    });
}

#[gpui::test]
fn dragging_with_character_granularity_selects_a_range(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "hello world");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    // 单击后向右拖：anchor 固定在按下点，head 跟随鼠标。
    begin_selection_at_offset(&editor, b(0), 1, false, cx);
    update_selection_at_offset(&editor, b(5), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(5)))
        );
    });
    // 反向拖回：选区收缩，anchor 不变。
    update_selection_at_offset(&editor, b(2), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(2)))
        );
    });
    // 松开后选区保持。
    editor.update(cx, |editor, _| editor.end_selection());
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(2)))
        );
    });
}

#[gpui::test]
fn editing_cancels_a_pending_mouse_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "abcdef");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    focus_editor(&editor, cx);
    begin_selection_at_offset(&editor, b(1), 1, false, cx);
    update_selection_at_offset(&editor, b(4), cx);
    cx.dispatch_action(Backspace);

    assert_eq!(buffer_text(&buffer, cx), "aef");
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.selections(cx), selections(Selection::caret(b(1))));
    });

    // 即使 MouseUp 遗失，编辑后迟到的 dragging MouseMove 也不能用旧锚点复活选区。
    update_selection_at_offset(&editor, b(3), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(editor.selections(cx), selections(Selection::caret(b(1))));
    });
}

#[gpui::test]
fn double_click_drag_selects_whole_words(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "one two three");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    // 双击 "one"：选中 0..3。
    begin_selection_at_offset(&editor, b(1), 2, false, cx);
    // 拖到 "two" 内部：整词吸附，选区扩展到 0..7（含空格）。
    update_selection_at_offset(&editor, b(5), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(7)))
        );
    });
    // 拖到 "three" 内部：0..13。
    update_selection_at_offset(&editor, b(11), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(13)))
        );
    });
    // 反向拖回 "two"：选区收缩到词尾边界。
    update_selection_at_offset(&editor, b(6), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(7)))
        );
    });
}

#[gpui::test]
fn triple_click_drag_selects_whole_lines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "aaa\nbbb\nccc\n");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    // 三击第一行：0..4（含换行）。
    begin_selection_at_offset(&editor, b(0), 3, false, cx);
    // 拖到 "bbb"：整行纳入，0..8。
    update_selection_at_offset(&editor, b(6), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(8)))
        );
    });
    // 拖到 "ccc"：0..12。
    update_selection_at_offset(&editor, b(9), cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(12)))
        );
    });
}

#[gpui::test]
fn dragging_leftwards_anchors_against_the_original_word_end(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "one two three");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    // 双击 "three"：8..13，anchor 在词首。
    begin_selection_at_offset(&editor, b(10), 2, false, cx);
    // 向左拖到 "two"：选区锚定原词右端 13，head 在 "two" 词首 4。
    update_selection_at_offset(&editor, b(5), cx);
    cx.read_entity(&editor, |editor, cx| {
        let selections = editor.selections(cx);
        let selection = selections.primary();
        assert_eq!(
            selection.range(),
            MultiBufferRange::new(b(4), b(13)).unwrap()
        );
        assert_eq!(selection.tail(), b(13));
        assert_eq!(selection.head(), b(4));
    });
}

#[gpui::test]
fn shift_click_extends_selection_from_the_anchor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "one two three");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    // 单击 "one" 内部：caret 1。
    begin_selection_at_offset(&editor, b(1), 1, false, cx);
    // Shift+单击 "three" 内部：从锚点 1 扩展到 10。
    begin_selection_at_offset(&editor, b(10), 1, true, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(1), b(10)))
        );
    });
    // 再 Shift+单击回中间：head 移回，选区收缩。
    begin_selection_at_offset(&editor, b(5), 1, true, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(1), b(5)))
        );
    });
}

#[gpui::test]
fn selection_extension_crosses_folded_placeholder_and_continues(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let raw_buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw_buffer,
            Some(test_file(PathBuf::from("main.rs"))),
            std::sync::Arc::new(zcv_language::LanguageRegistry::new()),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx)
    });
    cx.run_until_parked();

    editor.update(cx, |editor, cx| editor.toggle_fold_at_line(Line::ZERO, cx));
    begin_selection_at_offset(&editor, MultiBufferOffset::new(11), 1, false, cx);

    // 显示层的占位符只有一个显示列，但右偏置必须把它解析为整个折叠源范围。
    editor.update(cx, |editor, cx| {
        editor.update_selection(
            DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(11)),
            cx,
        );
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(
                MultiBufferOffset::new(11),
                MultiBufferOffset::new(27)
            ))
        );
    });

    // 选中占位符后继续扩展，活动端不能停在折叠终点。
    editor.update(cx, |editor, cx| {
        editor.update_selection(
            DisplayPoint::new(DisplayRow::new(1), DisplayColumn::ZERO),
            cx,
        );
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(
                MultiBufferOffset::new(11),
                MultiBufferOffset::new(29)
            ))
        );
    });
}

#[gpui::test]
fn reverse_drag_from_fold_placeholder_end_selects_the_hidden_range(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "anchor\nhidden one\nafter");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    editor.update(cx, |editor, cx| {
        editor
            .display_map
            .update(cx, |map, cx| {
                let display = map.snapshot(cx);
                let snapshot = display.buffer_snapshot();
                let range = snapshot.anchor_at(b(6), Affinity::Before)
                    ..snapshot.anchor_at(b(17), Affinity::After);
                map.fold_range(range, FoldPlaceholder::default(), cx)
            })
            .expect("测试范围应能折叠");
    });

    editor.update(cx, |editor, cx| {
        editor.begin_selection(
            DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(7)),
            1,
            false,
            cx,
        );
        editor.update_selection(
            DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(6)),
            cx,
        );
    });
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(17), b(6)))
        );
    });
}

#[gpui::test]
fn shift_double_click_extends_by_word_granularity(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "one two three");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();

    // 双击 "one"：0..3，记住词粒度。
    begin_selection_at_offset(&editor, b(1), 2, false, cx);
    // Shift+双击 "three"：按上次词粒度扩展，0..13。
    begin_selection_at_offset(&editor, b(11), 2, true, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(13)))
        );
    });
    // 词粒度仍在：Shift+单击 "two" 也按整词扩展。
    begin_selection_at_offset(&editor, b(5), 1, true, cx);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx),
            selections(Selection::new(b(0), b(7)))
        );
    });
}

#[gpui::test]
fn mouse_events_drive_double_click_through_the_element(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "aaaaaa bbbbbb\ncccccc dddddd\n");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    // 文本区在 gutter 右侧：点击一个安全坐标，先单击读回命中列，
    // 规避对 gutter 宽度与字宽的几何依赖。
    let click = point(px(120.), px(2.));
    cx.simulate_event(MouseDownEvent {
        position: click,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    cx.run_until_parked();
    let clicked_offset =
        cx.read_entity(&editor, |editor, cx| editor.selections(cx).primary().head());
    assert!(clicked_offset > b(0), "点击应命中文本区而非 gutter");
    let clicked_column = cx.read_entity(&editor, |editor, cx| {
        editor
            .render_snapshot(cx)
            .byte_to_position(clicked_offset)
            .expect("光标应有效")
            .column()
            .get()
    });

    // 同一位置双击：选中光标所在词（行 0 为 "aaaaaa bbbbbb"，两 6 字符词）。
    cx.simulate_event(MouseDownEvent {
        position: click,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        let (expected_start, expected_end) = match clicked_column {
            0..=5 => (0, 6),
            6 => (6, 7),
            _ => (7, 13),
        };
        let selections = editor.selections(cx);
        let selection = selections.primary();
        assert_eq!(
            selection.range(),
            MultiBufferRange::new(b(expected_start), b(expected_end)).unwrap(),
            "双击应选中命中列所在词"
        );
    });
}

#[gpui::test]
fn mouse_dragging_expands_selection_across_rows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "aaaaaa bbbbbb\ncccccc dddddd\n");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    // 单击行 0，再按住左键拖到行 1：选区跨行。
    let click = point(px(120.), px(2.));
    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let line_height = cx.read_entity(&editor, |editor, _| {
        editor.last_line_height.expect("渲染后应有行高")
    });
    let drag_to = point(click.x, px(2.) + line_height);
    cx.simulate_mouse_move(drag_to, Some(MouseButton::Left), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        let selections = editor.selections(cx);
        let selection = selections.primary();
        let range = selection.range();
        assert!(range.start() < range.end(), "拖拽应产生非空选区");
        let start_row = editor
            .render_snapshot(cx)
            .byte_to_position(range.start())
            .expect("选区起点应有效")
            .line()
            .get();
        let end_row = editor
            .render_snapshot(cx)
            .byte_to_position(range.end())
            .expect("选区终点应有效")
            .line()
            .get();
        assert!(start_row < end_row, "拖拽跨行应产生跨行选区");
    });

    // 松开：选区保持。
    cx.simulate_mouse_up(drag_to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        let range = editor.selections(cx).primary().range();
        assert!(range.start() < range.end());
    });
}

#[gpui::test]
fn mouse_dragging_below_viewport_autoscrolls_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, scrolling_text());
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    // 单击第一行，再按住左键拖到视口下方远处：
    // 视口自动滚动、选区持续扩展。
    let click = point(px(120.), px(2.));
    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let scroll_top_before = cx.read_entity(&editor, |editor, _| editor.scroll_top());
    let viewport_height = cx.read_entity(&editor, |editor, _| {
        editor.last_bounds.expect("渲染后应有视口尺寸").size.height
    });
    let drag_to = point(click.x, viewport_height + px(200.));
    cx.simulate_mouse_move(drag_to, Some(MouseButton::Left), Modifiers::default());
    let head_before_tick =
        cx.read_entity(&editor, |editor, cx| editor.selections(cx).primary().head());
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert!(
            editor.scroll_top() > scroll_top_before,
            "拖出视口下边缘应触发自动滚动"
        );
        assert!(
            editor.selections(cx).primary().range().start()
                < editor.selections(cx).primary().range().end()
        );
        assert!(
            editor.selections(cx).primary().head() > head_before_tick,
            "指针不再移动时，自动滚动也应延伸选区"
        );
    });
}

#[gpui::test]
fn restarted_drag_does_not_replay_the_previous_autoscroll_tick(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, scrolling_text());
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(buffer, cx));
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    let click = point(px(120.), px(2.));
    let viewport_height = cx.read_entity(&editor, |editor, _| {
        editor.last_bounds.expect("渲染后应有视口尺寸").size.height
    });
    let drag_to = point(click.x, viewport_height + px(200.));
    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(drag_to, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(drag_to, MouseButton::Left, Modifiers::default());

    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(drag_to, Some(MouseButton::Left), Modifiers::default());
    let (before, delta) = cx.read_entity(&editor, |editor, _| {
        (editor.scroll_top(), editor.drag_autoscroll.delta().y)
    });
    assert!(delta < px(0.), "视口下方拖拽必须产生滚动量");
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();
    let after = cx.read_entity(&editor, |editor, _| editor.scroll_top());
    assert_eq!(after, before - delta, "旧手势的定时器不能增加本次滚动量");
}

#[gpui::test]
fn mouse_dragging_beyond_right_edge_autoscrolls_horizontally(cx: &mut TestAppContext) {
    let settings = UserSettings {
        soft_wrap: SoftWrapMode::None,
        ..UserSettings::default()
    };
    cx.set_global(SettingsStore::new(settings));
    let buffer = test_buffer(cx, "long content ".repeat(300));
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(buffer, cx));
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    let click = point(px(120.), px(10.));
    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let right = cx.read_entity(&editor, |editor, _| {
        editor.last_bounds.expect("渲染后应有视口尺寸").right()
    });
    cx.simulate_mouse_move(
        point(right + px(100.), click.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let head_before_tick =
        cx.read_entity(&editor, |editor, cx| editor.selections(cx).primary().head());
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();

    cx.read_entity(&editor, |editor, cx| {
        assert!(editor.scroll_manager.offset().x > px(0.));
        assert_eq!(editor.scroll_top(), px(0.));
        assert!(
            editor.selections(cx).primary().head() > head_before_tick,
            "水平自动滚动时，指针静止也应延伸选区"
        );
    });
}

#[gpui::test]
fn dragging_outside_editor_does_not_scroll_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, scrolling_text());
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    // 在编辑器命中区之外按下并拖拽（模拟其他面板如终端的拖拽手势）：
    // 编辑器不应滚动、不应产生选区。
    let outside = point(px(400.), px(-50.));
    cx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let scroll_top_before = cx.read_entity(&editor, |editor, _| editor.scroll_top());
    let viewport_height = cx.read_entity(&editor, |editor, _| {
        editor.last_bounds.expect("渲染后应有视口尺寸").size.height
    });
    cx.simulate_mouse_move(
        point(px(400.), viewport_height + px(200.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.scroll_top(),
            scroll_top_before,
            "编辑器外拖拽不应滚动编辑器"
        );
        assert!(
            editor.selections(cx).primary().is_caret(),
            "编辑器外拖拽不应产生选区"
        );
    });
}

#[gpui::test]
fn text_right_click_opens_context_menu_and_preserves_existing_selection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "alpha beta\ngamma delta");
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    // 先选中第一行全部内容，再在第一行上右键：应保留原选区并部署菜单。
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::new(vec![Selection::new(b(0), b(10))]), cx);
    });
    let line0_click = point(px(90.), px(4.));
    cx.simulate_mouse_down(line0_click, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();

    assert!(cx.read_entity(&editor, |editor, _| editor.context_menu.is_open()));
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().range(),
            MultiBufferRange::new(b(0), b(10)).unwrap(),
            "在已有选区内部右键应保留选区"
        );
    });

    // 菜单顺序：0=剪切，1=复制，2=粘贴...；选择复制后应把选区文本写入剪贴板并关闭菜单。
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    assert!(!cx.read_entity(&editor, |editor, _| editor.context_menu.is_open()));
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("alpha beta".to_owned())
    );

    // 在第二行（选区外）右键：应将光标移到第二行并弹出菜单，Esc 关闭并归还焦点。
    let line_height = cx.read_entity(&editor, |editor, _| {
        editor.last_line_height.expect("渲染后应有行高")
    });
    let line1_click = point(px(90.), px(4.) + line_height);
    cx.simulate_mouse_down(line1_click, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    assert!(cx.read_entity(&editor, |editor, _| editor.context_menu.is_open()));
    cx.read_entity(&editor, |editor, cx| {
        let selections = editor.selections(cx);
        let primary = selections.primary();
        assert!(primary.is_caret(), "选区外右键应将选区折叠为点击处光标");
        assert!(primary.head() >= b(11), "选区外右键光标应落到第二行");
    });

    cx.dispatch_action(zcv_actions::menu::Cancel);
    cx.run_until_parked();
    assert!(!cx.read_entity(&editor, |editor, _| editor.context_menu.is_open()));
    let editor_focus = cx.read_entity(&editor, |editor, _| editor.focus_handle());
    assert!(
        cx.update(|window, _| editor_focus.is_focused(window)),
        "关闭正文右键菜单后焦点应归还给编辑器"
    );
}

#[gpui::test]
fn text_context_menu_folds_and_unfolds_current_region_from_inside_block(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "fn main() {\n    let x = 1;\n    let y = 2;\n}\nfn tail() {}\n";
    let raw = Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建 Buffer");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw,
            Some(zcv_language::FileHandle::new(
                PathBuf::from("main.rs"),
                zcv_language::FileDiskState::Historic,
            )),
            Arc::new(zcv_language::LanguageRegistry::new()),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();
    cx.refresh().expect("测试窗口应可刷新");

    let initial_lines = cx.read_entity(&editor, |editor, cx| {
        editor.display_snapshot(cx).line_count()
    });
    let line_height = cx.read_entity(&editor, |editor, _| {
        editor.last_line_height.expect("渲染后应有行高")
    });

    // 在函数体内部（第 2 行 "    let x = 1;"）右键并选择“折叠当前区域”。
    // 菜单启用项（剪贴板为空，粘贴禁用）：0=剪切，1=复制，2=全选，3=切换行注释，4=查找，5=替换，6=折叠当前区域，7=展开全部折叠。
    let inside_block = point(px(90.), px(4.) + line_height);
    cx.simulate_mouse_down(inside_block, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    for _ in 0..7 {
        cx.dispatch_action(zcv_actions::menu::SelectNext);
    }
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();

    let folded_lines = cx.read_entity(&editor, |editor, cx| {
        editor.display_snapshot(cx).line_count()
    });
    assert!(
        folded_lines < initial_lines,
        "从函数体内部触发“折叠当前区域”应折叠包含它的代码块"
    );

    // 折叠后光标位于折叠入口行；再次右键选择“展开当前区域”应恢复全部显示行。
    let header_line = point(px(90.), px(4.));
    cx.simulate_mouse_down(header_line, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    for _ in 0..7 {
        cx.dispatch_action(zcv_actions::menu::SelectNext);
    }
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();

    let unfolded_lines = cx.read_entity(&editor, |editor, cx| {
        editor.display_snapshot(cx).line_count()
    });
    assert_eq!(
        unfolded_lines, initial_lines,
        "触发“展开当前区域”应恢复折叠前的行数"
    );
}
