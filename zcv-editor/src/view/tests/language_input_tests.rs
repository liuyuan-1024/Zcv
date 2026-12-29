//! 逐语言代表性输入行为测试（代码、字符串、注释与注入语境）。

use gpui::TestAppContext;
use zcv_settings::{SettingsStore, UserSettings};

use super::jsx_tag_tests::{editor_with_state, state_text, type_text};
use super::test_support::buffer_text;

#[gpui::test]
fn language_scopes_apply_expected_auto_pair_policies(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let cases: &[(&str, &str, &str, &str)] = &[
        // 代码语境：自动闭合括号对
        (
            "test.rs",
            "fn main() { let x = ˇ }\n",
            "(",
            "fn main() { let x = (ˇ) }\n",
        ),
        ("test.c", "int x = ˇ;\n", "(", "int x = (ˇ);\n"),
        ("test.cpp", "int x = ˇ;\n", "(", "int x = (ˇ);\n"),
        (
            "test.go",
            "func f() { x := ˇ }\n",
            "(",
            "func f() { x := (ˇ) }\n",
        ),
        ("test.py", "x = ˇ\n", "(", "x = (ˇ)\n"),
        ("test.sh", "x=ˇ\n", "(", "x=(ˇ)\n"),
        ("test.json", "{\"a\": ˇ}", "[", "{\"a\": [ˇ]}"),
        ("test.yaml", "a: ˇ\n", "[", "a: [ˇ]\n"),
        ("test.css", "a { color: ˇ }\n", "(", "a { color: (ˇ) }\n"),
        ("test.html", "<p>ˇ </p>\n", "(", "<p>(ˇ) </p>\n"),
        ("test.js", "const x = ˇ;\n", "(", "const x = (ˇ);\n"),
        ("test.jsx", "const x = ˇ;\n", "(", "const x = (ˇ);\n"),
        ("test.ts", "const x = ˇ;\n", "(", "const x = (ˇ);\n"),
        ("test.tsx", "const x = ˇ;\n", "(", "const x = (ˇ);\n"),
        ("test.md", "ˇ\n", "(", "(ˇ)\n"),
        // 字符串语境：禁用同引号自动闭合
        (
            "test.rs",
            "let s = \"aˇb\";\n",
            "\"",
            "let s = \"a\"ˇb\";\n",
        ),
        (
            "test.c",
            "char *s = \"aˇb\";\n",
            "\"",
            "char *s = \"a\"ˇb\";\n",
        ),
        (
            "test.cpp",
            "char *s = \"aˇb\";\n",
            "\"",
            "char *s = \"a\"ˇb\";\n",
        ),
        ("test.go", "s := \"aˇb\"\n", "\"", "s := \"a\"ˇb\"\n"),
        ("test.py", "s = \"aˇb\"\n", "\"", "s = \"a\"ˇb\"\n"),
        ("test.sh", "x=\"aˇb\"\n", "\"", "x=\"a\"ˇb\"\n"),
        ("test.json", "{\"a\": \"xˇy\"}", "\"", "{\"a\": \"x\"ˇy\"}"),
        ("test.yaml", "a: \"xˇy\"\n", "\"", "a: \"x\"ˇy\"\n"),
        (
            "test.css",
            "a { content: \"xˇy\"; }\n",
            "\"",
            "a { content: \"x\"ˇy\"; }\n",
        ),
        (
            "test.html",
            "<p title=\"xˇy\">\n",
            "\"",
            "<p title=\"x\"ˇy\">\n",
        ),
        (
            "test.js",
            "const s = \"aˇb\";\n",
            "\"",
            "const s = \"a\"ˇb\";\n",
        ),
        (
            "test.jsx",
            "const s = \"aˇb\";\n",
            "\"",
            "const s = \"a\"ˇb\";\n",
        ),
        (
            "test.ts",
            "const s = \"aˇb\";\n",
            "\"",
            "const s = \"a\"ˇb\";\n",
        ),
        (
            "test.tsx",
            "const s = \"aˇb\";\n",
            "\"",
            "const s = \"a\"ˇb\";\n",
        ),
        // 注释语境：保留括号配对
        ("test.rs", "// ˇ\n", "(", "// (ˇ)\n"),
        ("test.c", "// ˇ\n", "(", "// (ˇ)\n"),
        ("test.cpp", "// ˇ\n", "(", "// (ˇ)\n"),
        ("test.go", "// ˇ\n", "(", "// (ˇ)\n"),
        ("test.py", "# ˇ\n", "(", "# (ˇ)\n"),
        ("test.sh", "# ˇ\n", "(", "# (ˇ)\n"),
        ("test.yaml", "# ˇ\n", "{", "# {ˇ}\n"),
        ("test.css", "/* ˇ */\n", "(", "/* (ˇ) */\n"),
        ("test.html", "<!-- ˇ -->\n", "(", "<!-- (ˇ) -->\n"),
        ("test.js", "// ˇ\n", "(", "// (ˇ)\n"),
        ("test.jsx", "// ˇ\n", "(", "// (ˇ)\n"),
        ("test.ts", "// ˇ\n", "(", "// (ˇ)\n"),
        ("test.tsx", "// ˇ\n", "(", "// (ˇ)\n"),
        // Markdown 注入 Rust 代码块使用内层语言配对
        (
            "test.md",
            "```rust\nlet x = ˇ\n```\n",
            "(",
            "```rust\nlet x = (ˇ)\n```\n",
        ),
    ];
    for &(path, before, input, after) in cases {
        let (buffer, editor, cx) = editor_with_state(cx, path, before);
        cx.run_until_parked();
        type_text(&editor, cx, input);
        assert_eq!(
            buffer_text(&buffer, cx),
            after.replace('ˇ', ""),
            "文本不一致：{path} {before:?}"
        );
        assert_eq!(
            state_text(&editor, cx),
            after,
            "光标不一致：{path} {before:?}"
        );
    }
}
