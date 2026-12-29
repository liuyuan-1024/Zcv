//! JSX/TSX 标签自动闭合行为测试。

use gpui::{AppContext, Entity, EntityInputHandler, TestAppContext, VisualTestContext};
use zcv_actions::Backspace;
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

use super::Editor;
use super::test_support::{buffer_text, test_file_buffer};
use crate::selection::{Selection, SelectionSet};

const CARET: char = 'ˇ';

fn parse_state(marked: &str) -> (String, Vec<MultiBufferOffset>) {
    let mut text = String::new();
    let mut carets = Vec::new();
    for ch in marked.chars() {
        if ch == CARET {
            carets.push(MultiBufferOffset::new(text.len()));
        } else {
            text.push(ch);
        }
    }
    (text, carets)
}

pub(super) fn editor_with_state<'a>(
    cx: &'a mut TestAppContext,
    path: &'static str,
    marked: &str,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    let (text, carets) = parse_state(marked);
    let language_buffer = test_file_buffer(cx, path, text);
    let selections =
        SelectionSet::new_with_primary(carets.into_iter().map(Selection::caret).collect(), 0);
    let (editor, cx) = cx.add_window_view({
        let language_buffer = language_buffer.clone();
        move |_, cx| {
            let mut editor = Editor::for_language_buffer(language_buffer, cx);
            editor.set_selections(selections, cx);
            editor
        }
    });
    (language_buffer, editor, cx)
}

pub(super) fn state_text(editor: &Entity<Editor>, cx: &VisualTestContext) -> String {
    cx.read_entity(editor, |editor, cx| {
        let snapshot = editor.display_snapshot(cx).buffer_snapshot().clone();
        let mut carets = vec![false; snapshot.len_bytes().get() + 1];
        for selection in editor.selections(cx).as_slice() {
            if selection.is_caret() && selection.head().get() < carets.len() {
                carets[selection.head().get()] = true;
            }
        }
        let text = snapshot
            .text_for_range(
                MultiBufferRange::new(MultiBufferOffset::ZERO, snapshot.len_bytes()).unwrap(),
            )
            .unwrap();
        let mut marked = String::new();
        for (offset, ch) in text.char_indices() {
            if carets[offset] {
                marked.push(CARET);
            }
            marked.push(ch);
        }
        if carets[text.len()] {
            marked.push(CARET);
        }
        marked
    })
}

pub(super) fn type_text(editor: &Entity<Editor>, cx: &mut VisualTestContext, text: &str) {
    cx.update_entity(editor, |editor, cx| editor.replace_text(None, text, cx));
}

fn backspace(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.handle_backspace(&Backspace, window, cx)
        });
    });
}

fn check_case(cx: &mut TestAppContext, path: &'static str, before: &str, input: &str, after: &str) {
    let (buffer, editor, cx) = editor_with_state(cx, path, before);
    cx.run_until_parked();
    type_text(&editor, cx, input);
    cx.run_until_parked();
    assert_eq!(
        buffer_text(&buffer, cx),
        after.replace(CARET, ""),
        "文本不一致：{path} {before}"
    );
    assert_eq!(
        state_text(&editor, cx),
        after,
        "光标不一致：{path} {before}"
    );
}

/// 构造后台解析尚未完成的编辑器，使紧随其后的 `>` 确定性进入 `PendingParse` 异步路径。
fn async_editor_with_state<'a>(
    cx: &'a mut TestAppContext,
    marked: &str,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
    usize,
) {
    let prefix = "const _pad = <div />;\n".repeat(4000);
    let prefix_len = prefix.len();
    let (buffer, editor, cx) = editor_with_state(cx, "test.tsx", &format!("{prefix}{marked}"));
    (buffer, editor, cx, prefix_len)
}

fn buffer_tail(buffer: &Entity<LanguageBuffer>, cx: &VisualTestContext, prefix: usize) -> String {
    buffer_text(buffer, cx)[prefix..].to_owned()
}

fn state_tail(editor: &Entity<Editor>, cx: &VisualTestContext, prefix: usize) -> String {
    state_text(editor, cx)[prefix..].to_owned()
}

fn composite_tsx_editor<'a>(
    cx: &'a mut TestAppContext,
    first_text: &str,
    second_text: &str,
    carets: [usize; 2],
) -> (
    Entity<LanguageBuffer>,
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    let first = test_file_buffer(cx, "a.tsx", first_text);
    let second = test_file_buffer(cx, "b.tsx", second_text);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |mb, cx| {
        for (buf, len) in [
            (first.clone(), first_text.len()),
            (second.clone(), second_text.len()),
        ] {
            mb.set_excerpts_for_path(
                vec![ExcerptRange::new(
                    buf,
                    MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(len))
                        .unwrap()
                        .into(),
                    Vec::new(),
                )],
                cx,
            );
        }
    });
    let (editor, cx) = cx.add_window_view({
        let combined = combined.clone();
        move |_, cx| {
            let mut editor = Editor::for_multi_buffer(combined, cx);
            editor.set_selections(
                SelectionSet::new(
                    carets
                        .into_iter()
                        .map(|o| Selection::caret(MultiBufferOffset::new(o)))
                        .collect(),
                ),
                cx,
            );
            editor
        }
    });
    (first, second, editor, cx)
}

#[gpui::test]
fn tsx_and_jsx_tag_autoclose_cases(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let cases = [
        ("test.tsx", "<divˇ", ">", "<div>ˇ</div>"),
        (
            "test.tsx",
            "<div><divˇ</div>",
            ">",
            "<div><div>ˇ</div></div>",
        ),
        (
            "test.tsx",
            "<div><divˇ</div></div>",
            ">",
            "<div><div>ˇ</div></div>",
        ),
        ("test.tsx", "</divˇ", ">", "</div>ˇ"),
        (
            "test.tsx",
            "<div attr={</div>}ˇ",
            ">",
            "<div attr={</div>}>ˇ</div>",
        ),
        (
            "test.tsx",
            "<div><divˇ{</div>}</div>",
            ">",
            "<div><div>ˇ</div>{</div>}</div>",
        ),
        ("test.tsx", "<div attr={1 ˇ", ">", "<div attr={1 >ˇ"),
        (
            "test.tsx",
            "<div><divˇ</div></span>",
            ">",
            "<div><div>ˇ</div></div></span>",
        ),
        (
            "test.tsx",
            "<div>{<divˇ}</div>",
            ">",
            "<div>{<div>ˇ</div>}</div>",
        ),
        (
            "test.tsx",
            "<div>{<divˇ</div>}</div>",
            ">",
            "<div>{<div>ˇ</div>}</div>",
        ),
        ("test.tsx", "<ˇ", ">", "<>ˇ</>"),
        (
            "test.tsx",
            "<Component<T> attr={boolean_value}ˇ",
            ">",
            "<Component<T> attr={boolean_value}>ˇ</Component>",
        ),
        ("test.tsx", "<!DOCTYPE htmlˇ", ">", "<!DOCTYPE html>ˇ"),
        ("test.tsx", "<!-- comment --ˇ", ">", "<!-- comment -->ˇ"),
        (
            "test.tsx",
            "<Component.Fooˇ",
            ">",
            "<Component.Foo>ˇ</Component.Foo>",
        ),
        ("test.tsx", "<divˇfoobar", ">", "<div>ˇ</div>foobar"),
        ("test.tsx", "<div>ˇ", "</div>", "<div></div>ˇ"),
        ("test.tsx", "const n = aˇ", ">", "const n = a>ˇ"),
        ("test.ts", "a = bˇ", ">", "a = b>ˇ"),
        ("test.jsx", "<divˇ", ">", "<div>ˇ</div>"),
        ("self.jsx", "<div /ˇ", ">", "<div />ˇ"),
    ];
    for (path, before, input, after) in cases {
        check_case(cx, path, before, input, after);
    }

    // 多光标同时自动闭合。
    let (buffer, editor, visual) = editor_with_state(cx, "test.tsx", "<divˇ\n<spanˇ");
    visual.run_until_parked();
    type_text(&editor, visual, ">");
    visual.run_until_parked();
    assert_eq!(buffer_text(&buffer, visual), "<div></div>\n<span></span>");
}

#[gpui::test]
fn tsx_tag_autoclose_undo_repeat_backspace_ime_and_readonly(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 单步 undo/redo + 重复输入不叠加 + 退格仅删刚输入的 `>`。
    let (buffer, editor, visual) = editor_with_state(cx, "test.tsx", "<divˇ");
    visual.run_until_parked();
    type_text(&editor, visual, ">");
    visual.run_until_parked();
    assert_eq!(buffer_text(&buffer, visual), "<div></div>");
    visual.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), "<div");
    assert_eq!(state_text(&editor, visual), "<divˇ");
    visual.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&buffer, visual), "<div></div>");
    assert_eq!(state_text(&editor, visual), "<div>ˇ</div>");
    // 退格仅删 `>`，再重新测试重复输入不叠加。
    backspace(&editor, visual);
    assert_eq!(buffer_text(&buffer, visual), "<div</div>");

    let (buffer, editor, visual) = editor_with_state(cx, "test.tsx", "<divˇ");
    visual.run_until_parked();
    type_text(&editor, visual, ">");
    visual.run_until_parked();
    type_text(&editor, visual, ">");
    visual.run_until_parked();
    assert_eq!(buffer_text(&buffer, visual), "<div>></div>");

    // IME 组合输入期间不触发自动闭合。
    let (buffer, editor, visual) = editor_with_state(cx, "test.tsx", "<divˇ");
    visual.run_until_parked();
    visual.update(|window, app| {
        editor.update(app, |e, cx| {
            e.replace_and_mark_text_in_range(None, ">", None, window, cx);
            e.unmark_text(window, cx);
        });
    });
    assert_eq!(buffer_text(&buffer, visual), "<div>");

    // 只读 excerpt 拒绝自动闭合。
    let (buffer, _, visual) = editor_with_state(cx, "test.tsx", "<divˇ");
    visual.run_until_parked();
    let combined = visual.new(MultiBuffer::empty_tree_ordered_read_only);
    visual.update_entity(&combined, |mb, cx| {
        mb.set_excerpts_for_path(
            vec![ExcerptRange::new(
                buffer.clone(),
                MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(4))
                    .unwrap()
                    .into(),
                Vec::new(),
            )],
            cx,
        );
    });
    let ro = visual.new({
        let combined = combined.clone();
        move |cx| {
            let mut e = Editor::for_multi_buffer(combined, cx);
            e.set_selections(SelectionSet::caret(MultiBufferOffset::new(4)), cx);
            e
        }
    });
    visual.run_until_parked();
    visual.update_entity(&ro, |e, cx| e.replace_text(None, ">", cx));
    assert_eq!(buffer_text(&buffer, visual), "<div");
}

#[gpui::test]
fn tsx_tag_autoclose_composite_document_excerpts_and_undo(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 双 excerpt 均触发自动闭合。
    let (first, second, editor, visual) = composite_tsx_editor(cx, "<div ", "<span ", [4, 11]);
    visual.run_until_parked();
    type_text(&editor, visual, ">");
    visual.run_until_parked();
    assert_eq!(buffer_text(&first, visual), "<div></div> ");
    assert_eq!(buffer_text(&second, visual), "<span></span> ");

    // 仅子集 excerpt 触发闭合时仍合并为单步 undo/redo。
    let (first, second, editor, visual) =
        composite_tsx_editor(cx, "<div ", "<span></span>", [4, 12]);
    type_text(&editor, visual, ">");
    visual.run_until_parked();
    assert_eq!(buffer_text(&first, visual), "<div></div> ");
    assert_eq!(buffer_text(&second, visual), "<span>></span>");
    visual.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&first, visual), "<div ");
    assert_eq!(buffer_text(&second, visual), "<span></span>");
    visual.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&first, visual), "<div></div> ");
    assert_eq!(buffer_text(&second, visual), "<span>></span>");
}

#[gpui::test]
fn tsx_tag_autoclose_async_parse_completion_and_cancellation(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));

    // 异步解析完成后自动补全并合并为单步 undo/redo。
    let (buffer, editor, visual, prefix) = async_editor_with_state(cx, "<divˇ");
    type_text(&editor, visual, ">");
    assert_eq!(buffer_tail(&buffer, visual, prefix), "<div>");
    visual.run_until_parked();
    assert_eq!(buffer_tail(&buffer, visual, prefix), "<div></div>");
    assert_eq!(state_tail(&editor, visual, prefix), "<div>ˇ</div>");
    visual.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_tail(&buffer, visual, prefix), "<div");
    assert_eq!(state_tail(&editor, visual, prefix), "<divˇ");
    visual.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_tail(&buffer, visual, prefix), "<div></div>");
    assert_eq!(state_tail(&editor, visual, prefix), "<div>ˇ</div>");

    // 异步多光标单步 undo/redo。
    let (buffer, editor, visual) = editor_with_state(cx, "test.tsx", "<divˇ\n<spanˇ");
    type_text(&editor, visual, ">");
    visual.run_until_parked();
    assert_eq!(buffer_text(&buffer, visual), "<div></div>\n<span></span>");
    visual.update_entity(&editor, |e, cx| e.undo(cx));
    assert_eq!(buffer_text(&buffer, visual), "<div\n<span");
    visual.update_entity(&editor, |e, cx| e.redo(cx));
    assert_eq!(buffer_text(&buffer, visual), "<div></div>\n<span></span>");

    // 待定异步请求被继续输入、退格、移动光标、撤销、外部编辑取消，或被重叠请求覆盖。
    enum Interrupt {
        Type(&'static str),
        Backspace,
        MoveCursor,
        Undo,
        ExternalEdit,
        Overlap,
    }
    let cancel_cases = [
        (Interrupt::Type("x"), "<div>x"),
        (Interrupt::Backspace, "<div"),
        (Interrupt::MoveCursor, "<div>"),
        (Interrupt::Undo, "<div"),
        (Interrupt::ExternalEdit, " <div>"),
        (Interrupt::Overlap, "<div><span></span>"),
    ];
    for (action, expected) in cancel_cases {
        let (buffer, editor, visual, prefix) = async_editor_with_state(cx, "<divˇ");
        type_text(&editor, visual, ">");
        assert_eq!(buffer_tail(&buffer, visual, prefix), "<div>");
        match action {
            Interrupt::Type(s) => type_text(&editor, visual, s),
            Interrupt::Backspace => backspace(&editor, visual),
            Interrupt::MoveCursor => visual.update_entity(&editor, |e, cx| {
                e.set_selections(SelectionSet::caret(MultiBufferOffset::ZERO), cx);
            }),
            Interrupt::Undo => visual.update_entity(&editor, |e, cx| e.undo(cx)),
            Interrupt::ExternalEdit => visual.update_entity(&buffer, |b, cx| {
                b.edit(
                    [Edit::insert(ByteOffset::new(prefix), " ").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
            }),
            Interrupt::Overlap => {
                type_text(&editor, visual, "<span");
                type_text(&editor, visual, ">");
            }
        }
        visual.run_until_parked();
        assert_eq!(buffer_tail(&buffer, visual, prefix), expected);
    }

    // 编辑器关闭时丢弃待定请求。
    let buffer = test_file_buffer(cx, "test.tsx", "<div");
    let editor = cx.new({
        let buffer = buffer.clone();
        move |cx| {
            let mut e = Editor::for_language_buffer(buffer, cx);
            e.set_selections(SelectionSet::caret(MultiBufferOffset::new(4)), cx);
            e
        }
    });
    cx.update_entity(&editor, |e, cx| e.replace_text(None, ">", cx));
    drop(editor);
    cx.run_until_parked();
    assert_eq!(buffer_text(&buffer, cx), "<div>");
}
