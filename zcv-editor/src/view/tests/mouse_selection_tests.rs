//! 鼠标选区手势测试：双击选词、三击选行、拖拽扩展（词/行粒度）、Shift+点击按上次粒度扩展。

use std::{path::PathBuf, time::Duration};

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, Pixels, Point, TestAppContext, VisualTestContext,
    point, px,
};
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, SoftWrapMode, UserSettings};
use zcv_text::{Buffer, BufferConfig};

use super::{
    test_support::{buffer_text, focus_editor, scrolling_text, test_buffer, test_file},
    *,
};
use crate::{
    display_map::{DisplayColumn, DisplayPoint, DisplayRow},
    selection::{Selection, SelectionSet},
    test_support::test_registry,
};

fn b(value: usize) -> MultiBufferOffset {
    MultiBufferOffset::new(value)
}

fn sel(start: usize, end: usize) -> SelectionSet {
    SelectionSet::new(vec![Selection::new(b(start), b(end))])
}

fn window_editor(
    cx: &mut TestAppContext,
    text: impl Into<String>,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &mut VisualTestContext,
) {
    if !cx.update(|cx| cx.has_global::<SettingsStore>()) {
        cx.set_global(SettingsStore::new(UserSettings::default()));
    }
    let buffer = test_buffer(cx, text);
    let (editor, vcx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    vcx.run_until_parked();
    (buffer, editor, vcx)
}

fn begin_at(
    editor: &Entity<Editor>,
    offset: usize,
    clicks: usize,
    extend: bool,
    cx: &mut TestAppContext,
) {
    editor.update(cx, |e, cx| {
        let pt = e
            .display_snapshot(cx)
            .offset_to_display_point_with_bias(b(offset), crate::display_map::DisplayBias::Right)
            .unwrap();
        e.begin_selection(pt, clicks, extend, cx);
    });
}

fn update_at(editor: &Entity<Editor>, offset: usize, cx: &mut TestAppContext) {
    editor.update(cx, |e, cx| {
        let pt = e
            .display_snapshot(cx)
            .offset_to_display_point_with_bias(b(offset), crate::display_map::DisplayBias::Right)
            .unwrap();
        e.update_selection(pt, cx);
    });
}

fn caret_pixel(
    editor: &Entity<Editor>,
    offset: usize,
    cx: &mut VisualTestContext,
) -> Point<Pixels> {
    cx.update_entity(editor, |e, cx| {
        e.set_selections(SelectionSet::caret(b(offset)), cx);
        cx.notify();
    });
    cx.refresh().unwrap();
    cx.read_entity(editor, |e, _| e.pixel_position_of_newest_cursor.unwrap())
}

#[gpui::test]
fn click_granularity_blink_restore_and_caret_boundary_hit_testing(cx: &mut TestAppContext) {
    // 单击落光标 & 闪烁隐藏期间点击重新显示
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_buffer(cx, "hello world");
    let (editor, cx) = cx.add_window_view(move |w, cx| {
        let e = Editor::for_language_buffer(buffer, cx);
        w.focus(&e.focus_handle(), cx);
        e
    });
    cx.update(|w, _| w.activate_window());
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert!(!cx.read_entity(&editor, |e, cx| e.blink_manager.read(cx).visible()));
    begin_at(&editor, 5, 1, false, cx);
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.selections(cx), SelectionSet::caret(b(5)));
        assert!(e.blink_manager.read(cx).visible());
    });

    // 双击选词、三击选行、四击全选
    let (_, editor, cx) = window_editor(cx, "foo_bar baz\n");
    for offset in [3, 7] {
        begin_at(&editor, offset, 2, false, cx);
        assert_eq!(cx.read_entity(&editor, |e, cx| e.selections(cx)), sel(0, 7));
        editor.update(cx, |e, _| e.end_selection());
    }
    let (_, editor, cx) = window_editor(cx, "first line\nsecond line\n");
    begin_at(&editor, 5, 3, false, cx);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(0, 11)
    );
    begin_at(&editor, 13, 3, false, cx);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(11, 23)
    );

    let (_, editor, cx) = window_editor(cx, "one two three");
    begin_at(&editor, 5, 4, false, cx);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(0, 13)
    );

    // 行尾数字/引号与多字节字符就近边界命中
    let text = "version = \"0.9.140\"";
    let (zero_start, quote_start) = (text.rfind('0').unwrap(), text.rfind('"').unwrap());
    let (_, editor, cx) = window_editor(cx, text);
    let (p0, pq, pa) = (
        caret_pixel(&editor, zero_start, cx),
        caret_pixel(&editor, quote_start, cx),
        caret_pixel(&editor, quote_start + 1, cx),
    );
    let (origin, lh) = cx.read_entity(&editor, |e, _| {
        (e.last_bounds.unwrap().origin, e.last_line_height.unwrap())
    });
    for (x, expected) in [
        (origin.x + p0.x + (pq.x - p0.x) * 0.75, quote_start),
        (origin.x + pq.x + (pa.x - pq.x) * 0.25, quote_start),
        (origin.x + pq.x + (pa.x - pq.x) * 0.75, quote_start + 1),
    ] {
        let pt = point(x, origin.y + p0.y + lh * 0.5);
        cx.simulate_mouse_down(pt, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            cx.read_entity(&editor, |e, cx| e.selections(cx).primary().head()),
            b(expected)
        );
        cx.simulate_mouse_up(pt, MouseButton::Left, Modifiers::default());
    }

    let (_, editor, cx) = window_editor(cx, "中a");
    let (before, after) = (
        caret_pixel(&editor, 0, cx),
        caret_pixel(&editor, "中".len(), cx),
    );
    let (origin, lh) = cx.read_entity(&editor, |e, _| {
        (e.last_bounds.unwrap().origin, e.last_line_height.unwrap())
    });
    for (frac, expected) in [(0.25, 0), (0.75, "中".len())] {
        let pt = point(
            origin.x + before.x + (after.x - before.x) * frac,
            origin.y + before.y + lh * 0.5,
        );
        cx.simulate_mouse_down(pt, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            cx.read_entity(&editor, |e, cx| e.selections(cx).primary().head()),
            b(expected)
        );
        cx.simulate_mouse_up(pt, MouseButton::Left, Modifiers::default());
    }
}

#[gpui::test]
fn drag_granularity_pending_commit_edit_cancel_and_shift_extend(cx: &mut TestAppContext) {
    // 字符拖拽、待提交状态直到 end_selection 才落盘
    let (_, editor, cx) = window_editor(cx, "abcdef");
    begin_at(&editor, 2, 1, false, cx);
    update_at(&editor, 5, cx);
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.selections(cx), sel(2, 5));
        assert_eq!(
            e.selections
                .resolve(e.display_snapshot(cx).buffer_snapshot())
                .unwrap(),
            SelectionSet::default()
        );
    });
    update_at(&editor, 3, cx);
    assert_eq!(cx.read_entity(&editor, |e, cx| e.selections(cx)), sel(2, 3));
    editor.update(cx, |e, _| e.end_selection());
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.selections(cx), sel(2, 3));
        assert!(!e.has_pending_selection());
    });

    // 编辑取消未结束的鼠标拖拽，迟到 MouseMove 不能复活旧锚点
    let (buffer, editor, cx) = window_editor(cx, "abcdef");
    focus_editor(&editor, cx);
    begin_at(&editor, 1, 1, false, cx);
    update_at(&editor, 4, cx);
    cx.dispatch_action(Backspace);
    assert_eq!(buffer_text(&buffer, cx), "aef");
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        SelectionSet::caret(b(1))
    );
    update_at(&editor, 3, cx);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        SelectionSet::caret(b(1))
    );

    // 双击词粒度拖拽（含向左反向拖拽锚定词尾）与 Shift 扩展
    let (_, editor, cx) = window_editor(cx, "one two three");
    begin_at(&editor, 1, 2, false, cx);
    for (pos, expected) in [(5, sel(0, 7)), (11, sel(0, 13)), (6, sel(0, 7))] {
        update_at(&editor, pos, cx);
        assert_eq!(cx.read_entity(&editor, |e, cx| e.selections(cx)), expected);
    }
    begin_at(&editor, 10, 2, false, cx);
    update_at(&editor, 5, cx);
    cx.read_entity(&editor, |e, cx| {
        let s = e.selections(cx);
        let p = s.primary();
        assert_eq!((p.tail(), p.head()), (b(13), b(4)));
    });
    begin_at(&editor, 1, 1, false, cx);
    begin_at(&editor, 10, 1, true, cx);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(1, 10)
    );
    begin_at(&editor, 5, 1, true, cx);
    assert_eq!(cx.read_entity(&editor, |e, cx| e.selections(cx)), sel(1, 5));

    begin_at(&editor, 1, 2, false, cx);
    begin_at(&editor, 11, 2, true, cx);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(0, 13)
    );
    begin_at(&editor, 5, 1, true, cx);
    assert_eq!(cx.read_entity(&editor, |e, cx| e.selections(cx)), sel(0, 7));

    // 三击行粒度拖拽
    let (_, editor, cx) = window_editor(cx, "aaa\nbbb\nccc\n");
    begin_at(&editor, 0, 3, false, cx);
    update_at(&editor, 6, cx);
    assert_eq!(cx.read_entity(&editor, |e, cx| e.selections(cx)), sel(0, 8));
    update_at(&editor, 9, cx);
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(0, 12)
    );
}

#[gpui::test]
fn selection_extension_across_folded_placeholder_forward_and_reverse(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let text = "fn main() {\n    let x = 1;\n}\nfn other() {\n    let y = 2;\n}";
    let raw = Buffer::from_text(text.to_owned(), BufferConfig::default()).unwrap();
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw,
            Some(test_file(PathBuf::from("main.rs"))),
            test_registry(),
            cx,
        )
    });
    let (editor, cx) =
        cx.add_window_view(move |_, cx| Editor::from_language_buffer(buffer, EditorMode::Full, cx));
    cx.run_until_parked();

    editor.update(cx, |e, cx| e.toggle_fold_at_line(Line::ZERO, cx));
    begin_at(&editor, 11, 1, false, cx);
    editor.update(cx, |e, cx| {
        e.update_selection(
            DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(11)),
            cx,
        )
    });
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(11, 27)
    );
    editor.update(cx, |e, cx| {
        e.update_selection(
            DisplayPoint::new(DisplayRow::new(1), DisplayColumn::ZERO),
            cx,
        )
    });
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(11, 29)
    );

    // 从折叠占位符右端反向拖拽覆盖隐藏区间
    let (_, editor, cx) = window_editor(cx, "anchor\nhidden one\nafter");
    editor.update(cx, |e, cx| {
        e.display_map
            .update(cx, |m, cx| {
                let s = m.snapshot(cx);
                let buf = s.buffer_snapshot();
                m.fold_range(
                    buf.anchor_at(b(6), Affinity::Before)..buf.anchor_at(b(17), Affinity::After),
                    FoldPlaceholder::default(),
                    cx,
                )
            })
            .unwrap();
        e.begin_selection(
            DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(7)),
            1,
            false,
            cx,
        );
        e.update_selection(
            DisplayPoint::new(DisplayRow::ZERO, DisplayColumn::new(6)),
            cx,
        );
    });
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx)),
        sel(17, 6)
    );
}

#[gpui::test]
fn mouse_element_events_double_click_cross_row_drag_and_autoscroll(cx: &mut TestAppContext) {
    // 1. 事件级双击选词与跨行拖拽
    let (_, editor, cx) = window_editor(cx, "aaaaaa bbbbbb\ncccccc dddddd\n");
    cx.refresh().unwrap();
    let click = point(px(120.), px(2.));
    cx.simulate_event(MouseDownEvent {
        position: click,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    cx.run_until_parked();
    let col = cx.read_entity(&editor, |e, cx| {
        let head = e.selections(cx).primary().head();
        assert!(head > b(0));
        e.text_snapshot(cx)
            .byte_to_position(head)
            .unwrap()
            .column()
            .get()
    });
    cx.simulate_event(MouseDownEvent {
        position: click,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    cx.run_until_parked();
    let (s, e_off) = match col {
        0..=5 => (0, 6),
        6 => (6, 7),
        _ => (7, 13),
    };
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx).primary().range()),
        MultiBufferRange::new(b(s), b(e_off)).unwrap()
    );

    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let lh = cx.read_entity(&editor, |e, _| e.last_line_height.unwrap());
    let drag_to = point(click.x, px(2.) + lh);
    cx.simulate_mouse_move(drag_to, Some(MouseButton::Left), Modifiers::default());
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let r = e.selections(cx).primary().range();
        let snap = e.text_snapshot(cx);
        assert!(
            snap.byte_to_position(r.start()).unwrap().line().get()
                < snap.byte_to_position(r.end()).unwrap().line().get()
        );
    });
    cx.simulate_mouse_up(drag_to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    assert!(cx.read_entity(&editor, |e, cx| !e.selections(cx).primary().is_caret()));

    // 2. 拖出下边界自动滚动、重启拖拽不重放旧定时器、编辑器外拖拽不滚动
    let (_, editor, cx) = window_editor(cx, scrolling_text());
    cx.refresh().unwrap();
    let vh = cx.read_entity(&editor, |e, _| e.last_bounds.unwrap().size.height);
    let drag_below = point(click.x, vh + px(200.));

    // 编辑器外按下拖拽不滚动也不产生选区
    let scroll0 = cx.read_entity(&editor, |e, _| e.scroll_top());
    cx.simulate_mouse_down(
        point(px(400.), px(-50.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_move(
        point(px(400.), vh + px(200.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert_eq!(e.scroll_top(), scroll0);
        assert!(e.selections(cx).primary().is_caret());
    });

    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(drag_below, Some(MouseButton::Left), Modifiers::default());
    let head_before = cx.read_entity(&editor, |e, cx| e.selections(cx).primary().head());
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert!(e.scroll_top() > scroll0);
        assert!(e.selections(cx).primary().head() > head_before);
    });
    cx.simulate_mouse_up(drag_below, MouseButton::Left, Modifiers::default());

    cx.simulate_mouse_down(click, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(drag_below, Some(MouseButton::Left), Modifiers::default());
    let (before, delta) = cx.read_entity(&editor, |e, _| {
        (e.scroll_top(), e.drag_autoscroll.delta().y)
    });
    assert!(delta < px(0.));
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&editor, |e, _| e.scroll_top()),
        before - delta
    );

    // 3. 拖出右边界水平自动滚动
    cx.set_global(SettingsStore::new(UserSettings {
        soft_wrap: SoftWrapMode::None,
        ..UserSettings::default()
    }));
    let (_, editor, cx) = window_editor(cx, "long content ".repeat(300));
    cx.refresh().unwrap();
    let click_h = point(px(120.), px(10.));
    cx.simulate_mouse_down(click_h, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let right = cx.read_entity(&editor, |e, _| e.last_bounds.unwrap().right());
    cx.simulate_mouse_move(
        point(right + px(100.), click_h.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    let head_before = cx.read_entity(&editor, |e, cx| e.selections(cx).primary().head());
    cx.executor().advance_clock(Duration::from_millis(20));
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        assert!(e.scroll_manager.offset().x > px(0.) && e.scroll_top() == px(0.));
        assert!(e.selections(cx).primary().head() > head_before);
    });
}

#[gpui::test]
fn text_context_menu_selection_copy_cancel_and_region_folding(cx: &mut TestAppContext) {
    // 1. 选区内右键保留选区并复制，选区外右键移动光标且 Esc 归还焦点
    let (_, editor, cx) = window_editor(cx, "alpha beta\ngamma delta");
    cx.refresh().unwrap();
    cx.update_entity(&editor, |e, cx| e.set_selections(sel(0, 10), cx));
    cx.simulate_mouse_down(
        point(px(90.), px(4.)),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(cx.read_entity(&editor, |e, _| e.context_menu.is_open()));
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.selections(cx).primary().range()),
        MultiBufferRange::new(b(0), b(10)).unwrap()
    );
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::SelectNext);
    cx.dispatch_action(zcv_actions::menu::Confirm);
    cx.run_until_parked();
    assert!(!cx.read_entity(&editor, |e, _| e.context_menu.is_open()));
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|i| i.text()))
            .as_deref(),
        Some("alpha beta")
    );

    let lh = cx.read_entity(&editor, |e, _| e.last_line_height.unwrap());
    cx.simulate_mouse_down(
        point(px(90.), px(4.) + lh),
        MouseButton::Right,
        Modifiers::default(),
    );
    cx.run_until_parked();
    cx.read_entity(&editor, |e, cx| {
        let s = e.selections(cx);
        let p = s.primary();
        assert!(p.is_caret() && p.head() >= b(11));
    });
    cx.dispatch_action(zcv_actions::menu::Cancel);
    cx.run_until_parked();
    let focus = cx.read_entity(&editor, |e, _| e.focus_handle());
    assert!(!cx.read_entity(&editor, |e, _| e.context_menu.is_open()));
    assert!(cx.update(|w, _| focus.is_focused(w)));

    // 2. 块内右键折叠当前区域与入口行展开
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let raw = Buffer::from_text(
        "fn main() {\n    let x = 1;\n    let y = 2;\n}\nfn tail() {}\n".to_owned(),
        BufferConfig::default(),
    )
    .unwrap();
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw,
            Some(zcv_language::FileHandle::new(
                PathBuf::from("main.rs"),
                zcv_language::FileDiskState::Historic,
            )),
            test_registry(),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view(move |_, cx| Editor::for_language_buffer(buffer, cx));
    cx.run_until_parked();
    cx.refresh().unwrap();
    let initial = cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).line_count());
    let lh = cx.read_entity(&editor, |e, _| e.last_line_height.unwrap());

    for pt in [point(px(90.), px(4.) + lh), point(px(90.), px(4.))] {
        cx.simulate_mouse_down(pt, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        for _ in 0..7 {
            cx.dispatch_action(zcv_actions::menu::SelectNext);
        }
        cx.dispatch_action(zcv_actions::menu::Confirm);
        cx.run_until_parked();
    }
    assert_eq!(
        cx.read_entity(&editor, |e, cx| e.display_snapshot(cx).line_count()),
        initial
    );
}
