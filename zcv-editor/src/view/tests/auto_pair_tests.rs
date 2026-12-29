//! 自动闭合配对行为测试：自动补全闭合符、跳过已存在闭合符、包裹选区、退格删除整对与撤销回放。

use std::path::PathBuf;

use gpui::{
    AppContext, BorrowAppContext, Entity, EntityInputHandler, TestAppContext, VisualTestContext,
};
use zcv_actions::Backspace;
use zcv_language::LanguageBuffer;
use zcv_multi_buffer::{ExcerptRange, MultiBuffer, MultiBufferOffset, MultiBufferRange};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig};

use super::{
    Editor,
    test_support::{buffer_text, test_file},
};
use crate::{
    selection::{Selection, SelectionSet},
    test_support::test_registry,
};

fn ensure_default_settings(cx: &mut TestAppContext) {
    if !cx.update(|cx| cx.has_global::<SettingsStore>()) {
        cx.set_global(SettingsStore::new(UserSettings::default()));
    }
}

fn new_lang_buffer(
    cx: &mut TestAppContext,
    path: Option<&str>,
    text: &str,
) -> Entity<LanguageBuffer> {
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("测试 Buffer 应能创建");
    let file = path.map(|p| test_file(PathBuf::from(p)));
    cx.new(move |cx| LanguageBuffer::new(buffer, file, test_registry(), cx))
}

fn editor_with_opt_path<'a>(
    cx: &'a mut TestAppContext,
    path: Option<&str>,
    text: &str,
    selections: SelectionSet,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    ensure_default_settings(cx);
    let language_buffer = new_lang_buffer(cx, path, text);
    let (editor, vcx) = cx.add_window_view({
        let language_buffer = language_buffer.clone();
        move |_, cx| {
            let mut editor = Editor::for_language_buffer(language_buffer, cx);
            editor.set_selections(selections, cx);
            editor
        }
    });
    (language_buffer, editor, vcx)
}

fn editor_with_path<'a>(
    cx: &'a mut TestAppContext,
    path: &str,
    text: &str,
    cursor: usize,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    editor_with_opt_path(
        cx,
        Some(path),
        text,
        SelectionSet::caret(MultiBufferOffset::new(cursor)),
    )
}

fn editor_with_rust<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    cursor: usize,
) -> (
    Entity<LanguageBuffer>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    editor_with_path(cx, "test.rs", text, cursor)
}

fn composite_editor<'a>(
    cx: &'a mut TestAppContext,
    specs: &[(Option<&str>, &str)],
    carets: &[usize],
) -> (
    Vec<Entity<LanguageBuffer>>,
    Entity<Editor>,
    &'a mut VisualTestContext,
) {
    ensure_default_settings(cx);
    let sources: Vec<_> = specs
        .iter()
        .map(|(path, text)| new_lang_buffer(cx, *path, text))
        .collect();
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        for source in &sources {
            let len = source.read(cx).text_snapshot().len_bytes();
            buffer.set_excerpts_for_path(
                vec![ExcerptRange::new(
                    source.clone(),
                    MultiBufferRange::new(MultiBufferOffset::ZERO, len)
                        .unwrap()
                        .into(),
                    Vec::new(),
                )],
                cx,
            );
        }
    });
    let selections = SelectionSet::new(
        carets
            .iter()
            .map(|&offset| Selection::caret(MultiBufferOffset::new(offset)))
            .collect(),
    );
    let (editor, vcx) = cx.add_window_view(move |_, cx| {
        let mut editor = Editor::for_multi_buffer(combined, cx);
        editor.set_selections(selections, cx);
        editor
    });
    vcx.run_until_parked();
    (sources, editor, vcx)
}

fn primary_head(editor: &Entity<Editor>, cx: &VisualTestContext) -> MultiBufferOffset {
    cx.read_entity(editor, |editor, cx| editor.selections(cx).primary().head())
}

fn selection_heads(editor: &Entity<Editor>, cx: &VisualTestContext) -> Vec<usize> {
    cx.read_entity(editor, |editor, cx| {
        editor
            .selections(cx)
            .as_slice()
            .iter()
            .map(|s| s.head().get())
            .collect()
    })
}

fn type_text(editor: &Entity<Editor>, cx: &mut VisualTestContext, text: &str) {
    cx.update_entity(editor, |editor, cx| editor.replace_text(None, text, cx));
}

fn backspace(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| {
            editor.handle_backspace(&Backspace, window, cx)
        });
    });
}

fn assert_state(
    buffer: &Entity<LanguageBuffer>,
    editor: &Entity<Editor>,
    cx: &VisualTestContext,
    expected_text: &str,
    expected_head: usize,
) {
    assert_eq!(buffer_text(buffer, cx), expected_text);
    assert_eq!(
        primary_head(editor, cx),
        MultiBufferOffset::new(expected_head)
    );
}

fn assert_newline_roundtrip(
    buffer: &Entity<LanguageBuffer>,
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    original: &str,
    expected: &str,
    before: usize,
    after: usize,
) {
    cx.update_entity(editor, |editor, cx| editor.insert_newline(cx));
    assert_state(buffer, editor, cx, expected, after);
    assert!(cx.read_entity(editor, |editor, cx| {
        editor.selections(cx).primary().is_caret()
    }));
    cx.update_entity(editor, |editor, cx| editor.undo(cx));
    assert_state(buffer, editor, cx, original, before);
    cx.update_entity(editor, |editor, cx| editor.redo(cx));
    assert_state(buffer, editor, cx, expected, after);
}

fn check_newline_cases(cx: &mut TestAppContext, path: &str, cases: &[(&str, usize, &str, usize)]) {
    for &(source, cursor, expected, after) in cases {
        let (buffer, editor, vcx) = editor_with_path(cx, path, source, cursor);
        vcx.run_until_parked();
        assert_newline_roundtrip(&buffer, &editor, vcx, source, expected, cursor, after);
    }
}

#[gpui::test]
fn each_composite_selection_uses_its_source_language_pairs(cx: &mut TestAppContext) {
    let (sources, editor, cx) =
        composite_editor(cx, &[(None, "x "), (Some("test.rs"), "y ")], &[1, 4]);
    let [plain, rust] = sources.as_slice() else {
        unreachable!()
    };

    type_text(&editor, cx, "(");
    assert_eq!(buffer_text(plain, cx), "x( ");
    assert_eq!(buffer_text(rust, cx), "y() ");
    assert_eq!(selection_heads(&editor, cx), vec![2, 6]);

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(plain, cx), "x ");
    assert_eq!(buffer_text(rust, cx), "y ");
    assert_eq!(selection_heads(&editor, cx), vec![1, 4]);
}

#[gpui::test]
fn composite_rust_selections_use_each_sources_current_scope(cx: &mut TestAppContext) {
    let (sources, editor, cx) = composite_editor(
        cx,
        &[(Some("a.rs"), "x  "), (Some("b.rs"), "\"ab\"")],
        &[2, 6],
    );
    let [first, second] = sources.as_slice() else {
        unreachable!()
    };

    type_text(&editor, cx, "\"");
    assert_eq!(buffer_text(first, cx), "x \"\" ");
    assert_eq!(buffer_text(second, cx), "\"a\"b\"");
    assert_eq!(selection_heads(&editor, cx), vec![3, 9]);

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(first, cx), "x  ");
    assert_eq!(buffer_text(second, cx), "\"ab\"");
    assert_eq!(selection_heads(&editor, cx), vec![2, 6]);
}

#[gpui::test]
fn rust_string_disables_quote_pair_but_comment_keeps_brackets(cx: &mut TestAppContext) {
    let original = "let s = \"ab\"; // ";
    let quote_pos = original.find("ab").unwrap() + 1;
    let (buffer, editor, cx) = editor_with_rust(cx, original, quote_pos);
    cx.run_until_parked();

    type_text(&editor, cx, "\"");
    assert_state(&buffer, &editor, cx, "let s = \"a\"b\"; // ", quote_pos + 1);
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_state(&buffer, &editor, cx, original, quote_pos);

    let comment_pos = original.find("// ").unwrap() + 3;
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(comment_pos)), cx);
    });
    type_text(&editor, cx, "(");
    assert_eq!(buffer_text(&buffer, cx), "let s = \"ab\"; // ()");
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), original);
}

#[gpui::test]
fn quote_pair_and_injection_scope_restore_on_undo(cx: &mut TestAppContext) {
    let cases = [
        ("test.rs", "let x = ;", 8, "let x = \"\";"),
        (
            "README.md",
            "```rust\nlet x = ;\n```\n",
            16,
            "```rust\nlet x = \"\";\n```\n",
        ),
        (
            "main.js",
            "const value = \"ab\";",
            16,
            "const value = \"a\"b\";",
        ),
        (
            "main.tsx",
            "const value = \"ab\";",
            16,
            "const value = \"a\"b\";",
        ),
    ];
    for (path, source, at, expected) in cases {
        let (buffer, editor, cx) = editor_with_path(cx, path, source, at);
        cx.run_until_parked();
        type_text(&editor, cx, "\"");
        assert_state(&buffer, &editor, cx, expected, at + 1);
        cx.update_entity(&editor, |editor, cx| editor.undo(cx));
        assert_state(&buffer, &editor, cx, source, at);
    }
}

#[gpui::test]
fn rust_multicharacter_start_autocloses_and_skips_close(cx: &mut TestAppContext) {
    let (buffer, editor, cx) = editor_with_rust(cx, "", 0);
    for ch in ["r", "#", "\""] {
        type_text(&editor, cx, ch);
    }
    assert_state(&buffer, &editor, cx, "r#\"\"#", 3);
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_state(&buffer, &editor, cx, "r#", 2);

    let (buffer, editor, cx) = editor_with_rust(cx, "", 0);
    type_text(&editor, cx, "r#\"");
    assert_state(&buffer, &editor, cx, "r#\"\"#", 3);
    type_text(&editor, cx, "\"#");
    assert_state(&buffer, &editor, cx, "r#\"\"#", 5);
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_state(&buffer, &editor, cx, "", 0);
}

#[gpui::test]
fn rapid_input_then_parse_install_uses_current_string_scope(cx: &mut TestAppContext) {
    let source = "let x = ;";
    let at = source.find(';').unwrap();
    let (buffer, editor, cx) = editor_with_rust(cx, source, at);
    type_text(&editor, cx, "\"");
    type_text(&editor, cx, "a");
    assert_state(&buffer, &editor, cx, "let x = \"a\";", at + 2);

    cx.run_until_parked();
    cx.update_entity(&editor, |editor, cx| {
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(at + 1)), cx);
    });
    type_text(&editor, cx, "\"");
    assert_state(&buffer, &editor, cx, "let x = \"\"a\";", at + 2);
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_state(&buffer, &editor, cx, "let x = \"a\";", at + 1);
}

#[gpui::test]
fn newline_continues_rust_comments_and_respects_boundaries(cx: &mut TestAppContext) {
    check_newline_cases(
        cx,
        "test.rs",
        &[
            ("// item", 7, "// item\n// ", 11),
            ("/// item", 8, "/// item\n/// ", 13),
            ("/* item */", 7, "/* item\n * \n */", 11),
            ("// item", 1, "/\n/ item", 2),
            ("/* */", 2, "/*\n * \n */", 6),
            ("/* */", 5, "/* */\n", 6),
        ],
    );
}

#[gpui::test]
fn css_and_html_without_documentation_policy_do_not_continue_block_comments(
    cx: &mut TestAppContext,
) {
    check_newline_cases(cx, "theme.css", &[("/* item */", 7, "/* item\n */", 8)]);
    check_newline_cases(
        cx,
        "index.html",
        &[("<!-- item -->", 9, "<!-- item\n -->", 10)],
    );
}

#[gpui::test]
fn markdown_list_and_injection_newline_rules(cx: &mut TestAppContext) {
    check_newline_cases(
        cx,
        "README.md",
        &[
            ("- ", 2, "", 0),
            ("- item", 6, "- item\n- ", 9),
            ("1. item", 7, "1. item\n2. ", 11),
            ("- [x] item", 10, "- [x] item\n- [ ] ", 17),
            ("- item", 4, "- it\n- em", 7),
            ("1. item", 5, "1. it\n2. em", 9),
            ("- [x] item", 8, "- [x] it\n- [ ] em", 15),
            ("- 你好", 5, "- 你\n- 好", 8),
            ("  - item", 6, "  - it\n  - em", 11),
            ("```rust\n- item\n```", 12, "```rust\n- it\nem\n```", 13),
            ("- [ ] ", 6, "", 0),
            ("3. ", 3, "", 0),
            ("  - [x] ", 8, "- [ ] ", 6),
            ("  3. ", 5, "1. ", 3),
            (
                "```rust\n// item\n```\n",
                15,
                "```rust\n// item\n// \n```\n",
                19,
            ),
        ],
    );
}

#[gpui::test]
fn newline_between_brackets_replaces_selection_with_one_transaction(cx: &mut TestAppContext) {
    let (buffer, editor, cx) = editor_with_opt_path(
        cx,
        Some("test.rs"),
        "{ x }",
        SelectionSet::new(vec![Selection::new(
            MultiBufferOffset::new(2),
            MultiBufferOffset::new(3),
        )]),
    );
    cx.run_until_parked();
    assert_newline_roundtrip(&buffer, &editor, cx, "{ x }", "{ \n    \n }", 3, 7);
}

#[gpui::test]
fn newline_applies_two_comment_scopes_in_one_undo_step(cx: &mut TestAppContext) {
    let source = "// a\n// b";
    let expected = "// a\n// \n// b\n// ";
    let (buffer, editor, cx) = editor_with_opt_path(
        cx,
        Some("test.rs"),
        source,
        SelectionSet::new(vec![
            Selection::caret(MultiBufferOffset::new(4)),
            Selection::caret(MultiBufferOffset::new(9)),
        ]),
    );
    cx.run_until_parked();

    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    assert_eq!(buffer_text(&buffer, cx), expected);
    assert_eq!(selection_heads(&editor, cx), vec![8, 17]);

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), source);
    assert_eq!(selection_heads(&editor, cx), vec![4, 9]);

    cx.update_entity(&editor, |editor, cx| editor.redo(cx));
    assert_eq!(buffer_text(&buffer, cx), expected);
    assert_eq!(selection_heads(&editor, cx), vec![8, 17]);
}

#[gpui::test]
fn markdown_nested_empty_list_item_unindents_and_read_only_newline_is_ignored(
    cx: &mut TestAppContext,
) {
    let (buffer, editor, cx) = editor_with_path(cx, "README.md", "  - ", 4);
    cx.run_until_parked();
    assert_newline_roundtrip(&buffer, &editor, cx, "  - ", "- ", 4, 2);

    let read_only = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    cx.update_entity(&read_only, |combined, cx| {
        combined.set_excerpts_for_path(
            vec![ExcerptRange::new(
                buffer.clone(),
                MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(2))
                    .unwrap()
                    .into(),
                Vec::new(),
            )],
            cx,
        );
    });
    let read_only_editor = cx.new(move |cx| {
        let mut editor = Editor::for_multi_buffer(read_only, cx);
        editor.set_selections(SelectionSet::caret(MultiBufferOffset::new(2)), cx);
        editor
    });
    for op in [Editor::insert_newline, Editor::undo, Editor::redo] {
        cx.update_entity(&read_only_editor, op);
        assert_state(&buffer, &read_only_editor, cx, "- ", 2);
    }
}

#[gpui::test]
fn newline_settings_can_disable_comment_and_list_continuation(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(SettingsStore::new(UserSettings::default()));
        cx.update_global::<SettingsStore, _>(|settings, _| {
            settings
                .set_user_settings(
                    r#"{
                        "extend_comment_on_newline": false,
                        "extend_list_on_newline": false,
                        "auto_indent": "none"
                    }"#,
                )
                .expect("测试设置应能加载");
        });
    });

    check_newline_cases(
        cx,
        "test.rs",
        &[
            ("// item", 7, "// item\n", 8),
            ("fn main() {", 11, "fn main() {\n", 12),
            ("{}", 1, "{\n}", 2),
        ],
    );
    check_newline_cases(cx, "README.md", &[("- item", 6, "- item\n", 7)]);
}

#[gpui::test]
fn newline_during_ime_composition_and_incomplete_tree(cx: &mut TestAppContext) {
    let (buffer, editor, cx) = editor_with_rust(cx, "// item", 7);
    cx.update(|window, app| {
        editor.update(app, |editor, cx| {
            editor.replace_and_mark_text_in_range(None, "中", None, window, cx);
        });
    });
    assert_newline_roundtrip(
        &buffer,
        &editor,
        cx,
        "// item中",
        "// item中\n",
        "// item中".len(),
        "// item中\n".len(),
    );

    let source = "// item(\nfn main(\n";
    let (buffer, editor, cx) = editor_with_rust(cx, source, 8);
    assert_newline_roundtrip(
        &buffer,
        &editor,
        cx,
        source,
        "// item(\n// \nfn main(\n",
        8,
        "// item(\n// ".len(),
    );
}

#[gpui::test]
fn tsx_newline_only_bracket_rules(cx: &mut TestAppContext) {
    check_newline_cases(
        cx,
        "view.tsx",
        &[
            ("<main></main>", 6, "<main>\n  \n</main>", 9),
            ("<main>  </main>", 7, "<main> \n  \n </main>", 10),
            ("<main>\n</main>", 7, "<main>\n\n  </main>", 10),
        ],
    );
}

#[gpui::test]
fn newline_at_composite_excerpt_boundary_does_not_borrow_next_scope(cx: &mut TestAppContext) {
    let (sources, editor, cx) = composite_editor(
        cx,
        &[
            (Some("README.md"), "- item"),
            (Some("z.rs"), "fn main() {}"),
        ],
        &[7],
    );
    let [markdown, rust] = sources.as_slice() else {
        unreachable!()
    };

    assert_eq!(primary_head(&editor, cx), MultiBufferOffset::new(7));
    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    assert_eq!(
        cx.read_entity(&editor, |editor, cx| {
            String::from_utf8(editor.display_snapshot(cx).buffer_snapshot().text_bytes())
                .expect("组合快照应保持 UTF-8")
        }),
        "- item\n\nfn main() {}"
    );
    assert_eq!(primary_head(&editor, cx), MultiBufferOffset::new(8));

    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(markdown, cx), "- item");
    assert_eq!(buffer_text(rust, cx), "fn main() {}");
    assert_eq!(primary_head(&editor, cx), MultiBufferOffset::new(7));

    cx.update_entity(&editor, |editor, cx| editor.redo(cx));
    assert_eq!(buffer_text(markdown, cx), "- item");
    assert_eq!(buffer_text(rust, cx), "\nfn main() {}");
    assert_eq!(primary_head(&editor, cx), MultiBufferOffset::new(8));
}

#[gpui::test]
fn ime_preedit_quote_does_not_create_an_autoclose_pair(cx: &mut TestAppContext) {
    let source = "let x = ;";
    let (buffer, editor, cx) = editor_with_rust(cx, source, 8);
    cx.update(|window, app| {
        editor.update(app, |editor, cx| {
            editor.replace_and_mark_text_in_range(None, "\"", None, window, cx);
            editor.unmark_text(window, cx);
        });
    });
    assert_state(&buffer, &editor, cx, "let x = \";", 9);
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_state(&buffer, &editor, cx, source, 8);
}

#[gpui::test]
fn basic_autoclose_skip_and_boundary_rules(cx: &mut TestAppContext) {
    // 补全并跳过闭合符
    let (buffer, editor, cx) = editor_with_rust(cx, "ab", 2);
    type_text(&editor, cx, "(");
    assert_state(&buffer, &editor, cx, "ab()", 3);
    type_text(&editor, cx, ")");
    assert_state(&buffer, &editor, cx, "ab()", 4);

    // 内部输入后仍可跳过闭合符
    let (buffer, editor, cx) = editor_with_rust(cx, "ab", 2);
    type_text(&editor, cx, "(");
    type_text(&editor, cx, "x");
    assert_state(&buffer, &editor, cx, "ab(x)", 4);
    type_text(&editor, cx, ")");
    assert_state(&buffer, &editor, cx, "ab(x)", 5);

    // 嵌套配对按最内层优先跳过
    let (buffer, editor, cx) = editor_with_rust(cx, "ab", 2);
    type_text(&editor, cx, "(");
    type_text(&editor, cx, "(");
    assert_state(&buffer, &editor, cx, "ab(())", 4);
    type_text(&editor, cx, ")");
    type_text(&editor, cx, ")");
    assert_state(&buffer, &editor, cx, "ab(())", 6);

    // 单步边界规则：词后单引号不闭合、空白后双引号闭合、标识符前括号不闭合、无语言原样插入
    for (path, text, cursor, input, expected, head) in [
        (Some("test.rs"), "ab", 2, "'", "ab'", 3),
        (Some("test.rs"), "a ", 2, "\"", "a \"\"", 3),
        (Some("test.rs"), "ab", 1, "(", "a(b", 2),
        (None, "ab", 2, "(", "ab(", 3),
    ] {
        let (buffer, editor, cx) = editor_with_opt_path(
            cx,
            path,
            text,
            SelectionSet::caret(MultiBufferOffset::new(cursor)),
        );
        type_text(&editor, cx, input);
        assert_state(&buffer, &editor, cx, expected, head);
    }
}

#[gpui::test]
fn surround_backspace_undo_and_multi_cursor_autoclose(cx: &mut TestAppContext) {
    // 包裹选区
    let (buffer, editor, cx) = editor_with_opt_path(
        cx,
        Some("test.rs"),
        "abc",
        SelectionSet::new(vec![Selection::new(
            MultiBufferOffset::new(0),
            MultiBufferOffset::new(3),
        )]),
    );
    type_text(&editor, cx, "(");
    assert_eq!(buffer_text(&buffer, cx), "(abc)");
    cx.read_entity(&editor, |editor, cx| {
        let range = editor.selections(cx).primary().range();
        assert_eq!(
            (range.start(), range.end()),
            (MultiBufferOffset::new(1), MultiBufferOffset::new(4))
        );
    });

    // 空配对退格整对删除 & 含内容配对分两步删除
    let (buffer, editor, cx) = editor_with_rust(cx, "ab", 2);
    type_text(&editor, cx, "(");
    backspace(&editor, cx);
    assert_state(&buffer, &editor, cx, "ab", 2);

    type_text(&editor, cx, "(");
    type_text(&editor, cx, "x");
    backspace(&editor, cx);
    assert_state(&buffer, &editor, cx, "ab()", 3);
    backspace(&editor, cx);
    assert_state(&buffer, &editor, cx, "ab", 2);

    // 撤销后区域仍保持有效
    type_text(&editor, cx, "(");
    type_text(&editor, cx, "x");
    cx.update_entity(&editor, |editor, cx| editor.undo(cx));
    assert_eq!(buffer_text(&buffer, cx), "ab()");
    type_text(&editor, cx, ")");
    assert_state(&buffer, &editor, cx, "ab()", 4);

    // 多光标分别自动闭合
    let (buffer, editor, cx) = editor_with_opt_path(
        cx,
        Some("test.rs"),
        "ab ",
        SelectionSet::new_with_primary(
            vec![
                Selection::caret(MultiBufferOffset::new(2)),
                Selection::caret(MultiBufferOffset::new(3)),
            ],
            0,
        ),
    );
    type_text(&editor, cx, "(");
    assert_eq!(buffer_text(&buffer, cx), "ab() ()");
    assert_eq!(selection_heads(&editor, cx), vec![3, 6]);
}

#[gpui::test]
fn newline_inside_bracket_and_quote_pairs(cx: &mut TestAppContext) {
    // 自动补全的括号对内换行
    let (buffer, editor, cx) = editor_with_rust(cx, "ab", 2);
    type_text(&editor, cx, "{");
    assert_eq!(buffer_text(&buffer, cx), "ab{}");
    cx.run_until_parked();
    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    assert_state(&buffer, &editor, cx, "ab{\n    \n}", 8);

    // 引号对内换行不补空行
    let (buffer, editor, cx) = editor_with_rust(cx, "a ", 2);
    type_text(&editor, cx, "\"");
    assert_eq!(buffer_text(&buffer, cx), "a \"\"");
    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    assert_state(&buffer, &editor, cx, "a \"\n\"", 4);

    // 手写括号对同样触发
    let (buffer, editor, cx) = editor_with_rust(cx, "ab{}", 3);
    cx.run_until_parked();
    cx.update_entity(&editor, |editor, cx| editor.insert_newline(cx));
    assert_state(&buffer, &editor, cx, "ab{\n    \n}", 8);
}

#[gpui::test]
fn autoclose_regions_stay_bounded_and_drop_invalid_entries(cx: &mut TestAppContext) {
    let (buffer, editor, cx) = editor_with_rust(cx, "ab", 2);

    for _ in 0..4 {
        type_text(&editor, cx, "(");
    }
    assert_eq!(buffer_text(&buffer, cx), "ab(((())))");
    cx.read_entity(&editor, |editor, _| {
        assert_eq!(editor.autoclose_regions.len(), 4);
    });

    for expected in (0..4).rev() {
        type_text(&editor, cx, ")");
        cx.read_entity(&editor, |editor, _| {
            assert_eq!(editor.autoclose_regions.len(), expected);
        });
    }
    assert_eq!(buffer_text(&buffer, cx), "ab(((())))");

    for _ in 0..16 {
        type_text(&editor, cx, "(");
        type_text(&editor, cx, ")");
    }
    cx.read_entity(&editor, |editor, _| {
        assert!(editor.autoclose_regions.len() <= 1);
    });
}
