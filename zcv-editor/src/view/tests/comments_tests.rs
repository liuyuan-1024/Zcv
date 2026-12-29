use gpui::{AppContext, TestAppContext, VisualTestContext};
use zcv_actions::{Redo, ToggleComments, Undo};
use zcv_settings::{SettingsStore, UserSettings};

use super::{test_support::*, *};

fn language_editor<'a>(
    cx: &'a mut TestAppContext,
    path: &str,
    text: &str,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let buffer = test_file_buffer(cx, path, text);
    let (editor, cx) = cx.add_window_view({
        let buffer = buffer.clone();
        move |_, cx| Editor::for_language_buffer(buffer, cx)
    });
    cx.run_until_parked();
    focus_editor(&editor, cx);
    (buffer, editor, cx)
}

fn select_range(editor: &Entity<Editor>, cx: &mut VisualTestContext, start: usize, end: usize) {
    cx.update_entity(editor, |e, cx| {
        e.set_selections(
            SelectionSet::new(vec![Selection::new(
                MultiBufferOffset::new(start),
                MultiBufferOffset::new(end),
            )]),
            cx,
        );
    });
}

#[gpui::test]
fn rust_line_and_doc_comments_toggle_with_indent_caret_and_undo(cx: &mut TestAppContext) {
    let text = "fn main() {\n    let a = 1;\n\n        let b = 2;\n}\n";
    let (buffer, editor, visual) = language_editor(cx, "main.rs", text);

    // 单行切换：光标保位与往返恢复。
    let cursor_at_a = text.find("a = 1").unwrap();
    select_range(&editor, visual, cursor_at_a, cursor_at_a);
    visual.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, visual),
        "fn main() {\n    // let a = 1;\n\n        let b = 2;\n}\n"
    );
    assert_eq!(
        visual.read_entity(&editor, |e, cx| e.selections(cx).primary().head()),
        MultiBufferOffset::new(cursor_at_a + 3),
        "插入 `// ` 后光标应紧跟在原字符前"
    );
    visual.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, visual), text);
    assert_eq!(
        visual.read_entity(&editor, |e, cx| e.selections(cx).primary().head()),
        MultiBufferOffset::new(cursor_at_a)
    );

    // 多行跨空行与不同缩进：按最小公共缩进对齐插入、跳过空行，并支持单次撤销/重做。
    let start = text.find("    let a").unwrap();
    let end = text.find("let b = 2;").unwrap() + "let b = 2;".len();
    let commented = "fn main() {\n    // let a = 1;\n\n    //     let b = 2;\n}\n";
    select_range(&editor, visual, start, end);
    visual.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, visual), commented);
    visual.dispatch_action(Undo);
    assert_eq!(buffer_text(&buffer, visual), text);
    visual.dispatch_action(Redo);
    assert_eq!(buffer_text(&buffer, visual), commented);
    visual.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, visual), text);

    // 文档注释套外层 `// `，无空格 `//tight` 可取消，字符串内光标仍按行注释整行。
    let doc = "/// doc line\n//! inner doc\n//tight\nlet s = \"hello world\";\n";
    let (buffer, editor, visual) = language_editor(cx, "lib.rs", doc);
    select_range(&editor, visual, 0, doc.find("//tight").unwrap());
    visual.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, visual),
        "// /// doc line\n// //! inner doc\n//tight\nlet s = \"hello world\";\n"
    );
    visual.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buffer, visual), doc);

    let tight = doc.find("tight").unwrap();
    select_range(&editor, visual, tight, tight);
    visual.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, visual),
        "/// doc line\n//! inner doc\ntight\nlet s = \"hello world\";\n"
    );
    let world = buffer_text(&buffer, visual).find("world").unwrap();
    select_range(&editor, visual, world, world);
    visual.dispatch_action(ToggleComments);
    assert_eq!(
        buffer_text(&buffer, visual),
        "/// doc line\n//! inner doc\ntight\n// let s = \"hello world\";\n"
    );
}

#[gpui::test]
fn language_scope_comment_policies_plain_text_and_crlf(cx: &mut TestAppContext) {
    // 各语言与嵌套语境往返切换。
    let html = "<div>hello</div>\n<script>\nconst x = 1;\n</script>\n";
    let tsx = "export function App() {\n  return (\n    <div>\n      <span>hi</span>\n    </div>\n  );\n}\n";
    let cases = [
        (
            "app.py",
            "def f():\n    return 1\n",
            14,
            "def f():\n    # return 1\n",
        ),
        (
            "Cargo.toml",
            "[package]\nname = \"zcv\"\n",
            12,
            "[package]\n# name = \"zcv\"\n",
        ),
        (
            "index.html",
            html,
            5,
            "<!-- <div>hello</div> -->\n<script>\nconst x = 1;\n</script>\n",
        ),
        (
            "index.html",
            html,
            html.find("const x").unwrap(),
            "<div>hello</div>\n<script>\n// const x = 1;\n</script>\n",
        ),
        (
            "app.css",
            "body {\n  color: red;\n}\n",
            10,
            "body {\n  /* color: red; */\n}\n",
        ),
        (
            "App.tsx",
            tsx,
            tsx.find("<span>").unwrap() + 1,
            "export function App() {\n  return (\n    <div>\n      {/* <span>hi</span> */}\n    </div>\n  );\n}\n",
        ),
    ];
    for (path, text, at, commented) in cases {
        let (buf, editor, visual) = language_editor(cx, path, text);
        select_range(&editor, visual, at, at);
        visual.dispatch_action(ToggleComments);
        assert_eq!(buffer_text(&buf, visual), commented, "{path}");
        visual.dispatch_action(ToggleComments);
        assert_eq!(buffer_text(&buf, visual), text, "{path}");
    }

    // 纯文本与单行编辑器忽略切换注释。
    let (buf, editor, visual) = language_editor(cx, "notes.txt", "plain text\n");
    select_range(&editor, visual, 2, 2);
    visual.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buf, visual), "plain text\n");

    let (single, visual) = cx.add_window_view(|_, cx| {
        let mut e = Editor::single_line(Arc::new(LanguageRegistry::new()), cx);
        e.set_text("let x = 1;", cx);
        e
    });
    focus_editor(&single, visual);
    visual.dispatch_action(ToggleComments);
    assert_eq!(
        visual.read_entity(&single, |e, cx| e.text(cx)),
        "let x = 1;"
    );

    // CRLF 源码切换注释不残留游离 `\r`。
    let (buf, editor, visual) = language_editor(cx, "main.rs", "let a = 1;\r\nlet b = 2;\r\n");
    let len = visual.read_entity(&editor, |e, cx| e.text(cx).len());
    select_range(&editor, visual, 0, len);
    visual.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buf, visual), "// let a = 1;\n// let b = 2;\n");
    visual.dispatch_action(ToggleComments);
    assert_eq!(buffer_text(&buf, visual), "let a = 1;\nlet b = 2;\n");
}
