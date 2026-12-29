use gpui::{EntityInputHandler, TestAppContext, VisualTestContext, px, size};
use zcv_multi_buffer::MultiBufferOffset;
use zcv_settings::{SettingsStore, UserSettings};

use super::test_support::{buffer_text, test_buffer, test_file_buffer};
use super::*;
use crate::selection::SelectionSet;

fn ime_editor<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    selections: Option<SelectionSet>,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    let buffer = test_buffer(cx, text);
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| {
            let mut editor = Editor::for_language_buffer(buffer, cx);
            if let Some(selections) = selections {
                editor.set_selections(selections, cx);
            }
            editor
        }
    });
    (buffer, editor, cx)
}

fn with_ime<R>(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    f: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> R,
) -> R {
    cx.update(|window, app| editor.update(app, |editor, cx| f(editor, window, cx)))
}

#[gpui::test]
fn ime_composition_lifecycle_undo_and_utf16_ranges(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // marked text 更新、UTF-16 范围与 unmark 结束组合。
    let (buffer, editor, visual) = ime_editor(
        cx,
        "ab",
        Some(SelectionSet::caret(MultiBufferOffset::new(1))),
    );
    with_ime(&editor, visual, |e, w, cx| {
        e.replace_and_mark_text_in_range(None, "中文😀", Some(2..2), w, cx);
    });
    visual.refresh().unwrap();
    visual.run_until_parked();
    assert_eq!(buffer_text(&buffer, visual), "a中文😀b");
    with_ime(&editor, visual, |e, w, cx| {
        let marked = e.marked_text_range(w, cx).expect("应存在 marked range");
        let selected = e
            .selected_text_range(false, w, cx)
            .expect("应存在 composition 相对选区");
        assert_eq!(marked, 1..5);
        assert_eq!(selected.range, 3..3);
        assert!(
            e.bounds_for_range(marked.end..marked.end, Bounds::default(), w, cx)
                .is_some()
        );
        e.unmark_text(w, cx);
    });
    assert_eq!(buffer_text(&buffer, visual), "a中文😀b");
    visual.read_entity(&editor, |e, cx| {
        assert!(e.composition.is_none());
        assert_eq!(e.selections(cx).primary().head(), MultiBufferOffset::new(7));
    });

    // 候选词更新合并为单步 undo/redo。
    let (buffer, editor, visual) = ime_editor(
        cx,
        "ab",
        Some(SelectionSet::caret(MultiBufferOffset::new(1))),
    );
    with_ime(&editor, visual, |e, w, cx| {
        for text in ["z", "zh", "中"] {
            e.replace_and_mark_text_in_range(None, text, None, w, cx);
        }
        e.unmark_text(w, cx);
    });
    assert_eq!(buffer_text(&buffer, visual), "a中b");
    visual.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), "ab");
    assert_eq!(
        visual.read_entity(&editor, |e, cx| e.selections(cx)),
        SelectionSet::caret(MultiBufferOffset::new(1))
    );
    visual.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&buffer, visual), "a中b");
    assert_eq!(
        visual.read_entity(&editor, |e, cx| e.selections(cx)),
        SelectionSet::caret(MultiBufferOffset::new(4))
    );

    // 相对 UTF-16 范围替换 marked 子区间并单步撤销。
    let (buffer, editor, visual) = ime_editor(cx, "", None);
    with_ime(&editor, visual, |e, w, cx| {
        e.replace_and_mark_text_in_range(None, "a😀b", None, w, cx);
        e.replace_and_mark_text_in_range(Some(1..3), "中", None, w, cx);
    });
    assert_eq!(buffer_text(&buffer, visual), "a中b");
    with_ime(&editor, visual, |e, w, cx| {
        assert_eq!(e.marked_text_range(w, cx), Some(1..2));
        e.unmark_text(w, cx);
    });
    visual.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), "");

    // 取消组合输入与已提交文本的 UTF-16 范围替换。
    let (buffer, editor, visual) = ime_editor(cx, "a😀b", None);
    with_ime(&editor, visual, |e, w, cx| {
        e.replace_and_mark_text_in_range(None, "候选", None, w, cx);
        e.replace_text_in_range(None, "", w, cx);
        assert!(e.composition.is_none());
        e.replace_text_in_range(Some(1..3), "你", w, cx);
    });
    assert_eq!(buffer_text(&buffer, visual), "a你b");
    assert_eq!(
        visual.read_entity(&editor, |e, cx| e.selections(cx).primary().head()),
        MultiBufferOffset::new(4)
    );
}

#[gpui::test]
fn ime_multi_cursor_syntax_highlighting_and_bounds_cache(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 多光标同步更新并追踪主光标 marked range。
    let initial = SelectionSet::new_with_primary(
        vec![
            Selection::caret(MultiBufferOffset::new(1)),
            Selection::caret(MultiBufferOffset::new(4)),
        ],
        1,
    );
    let (buffer, editor, visual) = ime_editor(cx, "ab cd", Some(initial.clone()));
    with_ime(&editor, visual, |e, w, cx| {
        e.replace_and_mark_text_in_range(None, "中", None, w, cx);
        assert_eq!(e.composition.as_ref().unwrap().ranges.len(), 2);
        assert_eq!(e.marked_text_range(w, cx), Some(5..6));
        e.replace_and_mark_text_in_range(None, "文", None, w, cx);
        e.unmark_text(w, cx);
    });
    assert_eq!(buffer_text(&buffer, visual), "a文b c文d");
    visual.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), "ab cd");
    assert_eq!(
        visual.read_entity(&editor, |e, cx| e.selections(cx)),
        initial
    );

    // 候选词留在语法高亮管线内。
    let source = "fn main() { let value = \"\"; }";
    let insertion = source.find("\"\"").unwrap() + 1;
    let language_buffer = test_file_buffer(cx, "main.rs", source);
    let (editor, visual) = cx.add_window_view(move |_, cx| {
        let mut e = Editor::for_language_buffer(language_buffer, cx);
        e.set_selections(SelectionSet::caret(MultiBufferOffset::new(insertion)), cx);
        e
    });
    visual.run_until_parked();
    with_ime(&editor, visual, |e, w, cx| {
        e.replace_and_mark_text_in_range(None, "中文", None, w, cx);
    });
    visual.run_until_parked();
    visual.read_entity(&editor, |e, cx| {
        let comp = e.composition.as_ref().unwrap();
        let marked = &comp.ranges[comp.primary_index];
        let snap = e.display_snapshot(cx).buffer_snapshot().clone();
        let start = snap
            .projected_anchor_offset(&marked.start)
            .unwrap()
            .unwrap()
            .get();
        let end = snap
            .projected_anchor_offset(&marked.end)
            .unwrap()
            .unwrap()
            .get();
        let names = snap.capture_names();
        assert!(snap.highlights(0..snap.len_bytes().get()).iter().any(|h| {
            names[h.capture as usize].as_ref() == "string"
                && h.range.start <= start
                && h.range.end >= end
        }));
    });

    // 组合输入和滚动导致布局失效后，IME 候选框几何仍可回退到缓存光标位置。
    let text: String = (0..40).map(|row| format!("line {row}\n")).collect();
    let (_, editor, visual) = ime_editor(cx, &text, None);
    let element_bounds = Bounds::new(point(px(100.), px(200.)), size(px(500.), px(300.)));
    let caret_bounds = Bounds::new(point(px(124.), px(260.)), size(px(2.), px(20.)));
    with_ime(&editor, visual, |e, w, cx| {
        e.set_ime_caret_geometry(element_bounds, Some(caret_bounds));
        e.replace_and_mark_text_in_range(None, "中文", Some(2..2), w, cx);
        assert!(e.input_layout.is_none());
        assert_eq!(
            e.bounds_for_range(2..2, element_bounds, w, cx),
            Some(caret_bounds)
        );
        e.prepare_scroll_viewport(size(px(100.), px(100.)), px(200.), px(20.), px(0.), cx);
        assert!(e.scroll_by(point(px(0.), px(-60.)), cx));
        assert_eq!(
            e.bounds_for_range(2..2, element_bounds, w, cx),
            Some(caret_bounds)
        );
    });
}
