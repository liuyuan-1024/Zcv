use gpui::{AppContext, TestAppContext};
use zcv_actions::{Redo, ToggleComments, Undo};
use zcv_language::{FileDiskState, FileHandle};
use zcv_settings::{SettingsStore, UserSettings};

use super::{test_support::*, *};

fn language_editor<'a>(
    cx: &'a mut TestAppContext,
    path: &str,
    text: &str,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut gpui::VisualTestContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let raw = Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建 Buffer");
    let buffer = cx.new(|cx| {
        LanguageBuffer::new(
            raw,
            Some(FileHandle::new(
                PathBuf::from(path),
                FileDiskState::Historic,
            )),
            crate::test_support::test_registry(),
            cx,
        )
    });
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();
    focus_editor(&editor, cx);
    (buffer, editor, cx)
}

#[gpui::test]
fn rust_line_comments_toggle_with_common_indent_and_preserve_caret(cx: &mut TestAppContext) {
    let text = "fn main() {\n    let a = 1;\n\n        let b = 2;\n}\n";
    let (buffer, editor, cx) = language_editor(cx, "main.rs", text);

    // 单行切换并检查光标保位 + 单次撤销/重做
    let cursor_at_a = text.find("a = 1").unwrap();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(cursor_at_a)), cx);
    });
    cx.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, cx),
        "fn main() {\n    // let a = 1;\n\n        let b = 2;\n}\n"
    );
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(cursor_at_a + 3),
            "插入 `// ` 后光标应紧跟在原字符前"
        );
    });

    // 再按一次恢复原文与原光标位置
    cx.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, cx), text);
    cx.read_entity(&editor, |editor, cx| {
        assert_eq!(
            editor.selections(cx).primary().head(),
            MultiBufferOffset::new(cursor_at_a)
        );
    });

    // 多行跨空行与不同缩进：按最小公共缩进（4 空格）对齐插入，跳过纯空行
    let start = text.find("    let a").unwrap();
    let end = text.find("let b = 2;").unwrap() + "let b = 2;".len();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(start),
                MultiBufferOffset::new(end),
            )]),
            cx,
        );
    });
    cx.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, cx),
        "fn main() {\n    // let a = 1;\n\n    //     let b = 2;\n}\n"
    );

    // 一次撤销恢复多行注释
    cx.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, cx), text);
    cx.dispatch_action(Redo);
    assert_eq!(
        buffer_text(&buffer, cx),
        "fn main() {\n    // let a = 1;\n\n    //     let b = 2;\n}\n"
    );

    // 再按一次统一取消注释
    cx.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, cx), text);
}

#[gpui::test]
fn rust_doc_comments_are_wrapped_rather_than_stripped_and_string_caret_still_toggles(
    cx: &mut TestAppContext,
) {
    let text = "/// doc line\n//! inner doc\n//tight\nlet s = \"hello world\";\n";
    let (buffer, editor, cx) = language_editor(cx, "lib.rs", text);

    // 选中文档注释两行：保留 `///` 与 `//!`，在其外层套 `// `
    let doc_end = text.find("//tight").unwrap();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::ZERO,
                MultiBufferOffset::new(doc_end),
            )]),
            cx,
        );
    });
    cx.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, cx),
        "// /// doc line\n// //! inner doc\n//tight\nlet s = \"hello world\";\n"
    );
    cx.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, cx), text);

    // 无空格的 `//tight` 也能正确取消注释
    let tight_pos = text.find("tight").unwrap();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(tight_pos)), cx);
    });
    cx.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, cx),
        "/// doc line\n//! inner doc\ntight\nlet s = \"hello world\";\n"
    );

    // 光标停在字符串字面量内部：仍应按 Rust 行注释整行
    let string_pos = buffer_text(&buffer, cx).find("world").unwrap();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(string_pos)), cx);
    });
    cx.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, cx),
        "/// doc line\n//! inner doc\ntight\n// let s = \"hello world\";\n"
    );
}

#[gpui::test]
fn python_html_css_and_tsx_use_language_and_scope_comment_policies(cx: &mut TestAppContext) {
    // Python `# `
    {
        let (py_buf, py_editor, py_cx) = language_editor(cx, "app.py", "def f():\n    return 1\n");
        py_cx.update_entity(&py_editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(14)), cx);
        });
        py_cx.dispatch_action(ToggleComments);
        assert_eq!(buffer_text(&py_buf, py_cx), "def f():\n    # return 1\n");
        py_cx.dispatch_action(ToggleComments);
        assert_eq!(buffer_text(&py_buf, py_cx), "def f():\n    return 1\n");
    }

    // TOML `# `
    {
        let (toml_buf, toml_editor, toml_cx) =
            language_editor(cx, "Cargo.toml", "[package]\nname = \"zcv\"\n");
        toml_cx.update_entity(&toml_editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(12)), cx);
        });
        toml_cx.dispatch_action(ToggleComments);
        assert_eq!(
            buffer_text(&toml_buf, toml_cx),
            "[package]\n# name = \"zcv\"\n"
        );
        toml_cx.dispatch_action(ToggleComments);
        assert_eq!(
            buffer_text(&toml_buf, toml_cx),
            "[package]\nname = \"zcv\"\n"
        );
    }

    // HTML 块注释 + 内嵌 `<script>` 行注释
    {
        let html = "<div>hello</div>\n<script>\nconst x = 1;\n</script>\n";
        let (html_buf, html_editor, html_cx) = language_editor(cx, "index.html", html);
        html_cx.update_entity(&html_editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(5)), cx);
        });
        html_cx.dispatch_action(ToggleComments);
        assert_eq!(
            buffer_text(&html_buf, html_cx),
            "<!-- <div>hello</div> -->\n<script>\nconst x = 1;\n</script>\n"
        );
        html_cx.dispatch_action(ToggleComments);
        assert_eq!(buffer_text(&html_buf, html_cx), html);

        let script_pos = html.find("const x").unwrap();
        html_cx.update_entity(&html_editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(script_pos)), cx);
        });
        html_cx.dispatch_action(ToggleComments);
        assert_eq!(
            buffer_text(&html_buf, html_cx),
            "<div>hello</div>\n<script>\n// const x = 1;\n</script>\n"
        );
    }

    // CSS `/* ... */`
    {
        let (css_buf, css_editor, css_cx) =
            language_editor(cx, "app.css", "body {\n  color: red;\n}\n");
        css_cx.update_entity(&css_editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(10)), cx);
        });
        css_cx.dispatch_action(ToggleComments);
        assert_eq!(
            buffer_text(&css_buf, css_cx),
            "body {\n  /* color: red; */\n}\n"
        );
        css_cx.dispatch_action(ToggleComments);
        assert_eq!(buffer_text(&css_buf, css_cx), "body {\n  color: red;\n}\n");
    }

    // TSX `element` 作用域使用 `{/* ... */}`
    {
        let tsx = "export function App() {\n  return (\n    <div>\n      <span>hi</span>\n    </div>\n  );\n}\n";
        let (tsx_buf, tsx_editor, tsx_cx) = language_editor(cx, "App.tsx", tsx);
        let span_pos = tsx.find("<span>").unwrap() + 1;
        tsx_cx.update_entity(&tsx_editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(span_pos)), cx);
        });
        tsx_cx.dispatch_action(ToggleComments);
        assert_eq!(
            buffer_text(&tsx_buf, tsx_cx),
            "export function App() {\n  return (\n    <div>\n      {/* <span>hi</span> */}\n    </div>\n  );\n}\n"
        );
        tsx_cx.dispatch_action(ToggleComments);
        assert_eq!(buffer_text(&tsx_buf, tsx_cx), tsx);
    }
}

#[gpui::test]
fn plain_text_and_single_line_editor_ignore_toggle_comments(cx: &mut TestAppContext) {
    {
        let (txt_buf, txt_editor, txt_cx) = language_editor(cx, "notes.txt", "plain text\n");
        txt_cx.update_entity(&txt_editor, |editor, cx| {
            editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
        });
        txt_cx.dispatch_action(ToggleComments);
        assert_eq!(buffer_text(&txt_buf, txt_cx), "plain text\n");
    }

    let (single, single_cx) = cx.add_window_view(|_, cx| {
        let mut editor = Editor::single_line(Arc::new(LanguageRegistry::new()), cx);
        editor.set_text("let x = 1;", cx);
        editor
    });
    focus_editor(&single, single_cx);
    single_cx.dispatch_action(ToggleComments);
    assert_eq!(
        single_cx.read_entity(&single, |editor, cx| editor.text(cx)),
        "let x = 1;"
    );
}

#[gpui::test]
fn toggle_comments_handles_crlf_source_without_stray_cr(cx: &mut TestAppContext) {
    let (buffer, editor, cx) = language_editor(cx, "main.rs", "let a = 1;\r\nlet b = 2;\r\n");
    cx.update_entity(&editor, |editor, cx| {
        let len = editor.text(cx).len();
        editor.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(0),
                MultiBufferOffset::new(len),
            )]),
            cx,
        );
    });
    cx.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, cx), "// let a = 1;\n// let b = 2;\n");
    cx.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, cx), "let a = 1;\nlet b = 2;\n");
}
