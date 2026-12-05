//! 结构查询的跨语言行为测试。
//!
//! 测试通过公开的 `SyntaxSnapshot` 查询验证坐标、注入层、作用域和折叠边界，不依赖各模块的内部实现细节。

use zcv_text::ByteOffset;

use super::super::NewlineIndent;
use crate::test_support::{parsed_syntax, rust_buffer};

#[test]
fn rust_syntax_snapshot_exposes_zed_structure_queries() {
    let source = "struct Demo { value: i32 }\nfn main() { let x = (1 + 2); }\n";
    let (buffer, syntax) = rust_buffer(source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let full = 0..snapshot.len_bytes().get();

    let brackets = syntax.bracket_pairs(full.clone(), &snapshot);
    assert!(
        brackets.iter().any(|pair| {
            &source[pair.open.clone()] == "(" && &source[pair.close.clone()] == ")"
        })
    );

    assert!(!syntax.indent_ranges(full, &snapshot).is_empty());
}

#[test]
fn powershell_and_batch_scripts_expose_block_structure() {
    for (path, source, open, close) in [
        (
            "script.ps1",
            "function Test {\n  Get-Process\n}\n",
            "{",
            "}",
        ),
        (
            "build.cmd",
            "if exist \"src\" (\n  echo found\n)\n",
            "(",
            ")",
        ),
    ] {
        let (buffer, syntax) = parsed_syntax(path, source);
        let snapshot = buffer.snapshot();
        let syntax = syntax.snapshot();
        let full = 0..snapshot.len_bytes().get();
        assert!(
            syntax
                .bracket_pairs(full.clone(), &snapshot)
                .iter()
                .any(|pair| {
                    &source[pair.open.clone()] == open && &source[pair.close.clone()] == close
                }),
            "{path} 应识别块括号"
        );
        assert!(
            !syntax.indent_ranges(full.clone(), &snapshot).is_empty(),
            "{path} 应提供块缩进"
        );
        assert!(
            !syntax.fold_ranges(full, &snapshot).is_empty(),
            "{path} 应提供块折叠"
        );
    }
}

#[test]
fn tsx_brackets_preserve_newline_only_metadata() {
    let source = "<main><section></section></main>";
    let (buffer, syntax) = crate::test_support::parsed_syntax("view.tsx", source);
    let snapshot = buffer.snapshot();
    let pairs = syntax
        .snapshot()
        .bracket_pairs(0..snapshot.len_bytes().get(), &snapshot);
    assert!(pairs.iter().any(|pair| {
        pair.newline_only
            && &source[pair.open.clone()] == "<main>"
            && &source[pair.close.clone()] == "</main>"
    }));
}

#[test]
fn rust_newline_indent_is_computed_in_the_language_layer() {
    let source = "fn main() {\n    build()\n}";
    let (buffer, syntax) = rust_buffer(source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let after_open_paren = source.find("build(").unwrap() + "build(".len();
    let after_closed_call = source.find("build()").unwrap() + "build()".len();

    assert_eq!(
        syntax
            .suggested_newline_indent(ByteOffset::new(after_open_paren), &snapshot)
            .unwrap(),
        NewlineIndent {
            base_indent: "    ".to_owned(),
            additional_levels: 1,
        }
    );
    assert_eq!(
        syntax
            .suggested_newline_indent(ByteOffset::new(after_closed_call), &snapshot)
            .unwrap(),
        NewlineIndent {
            base_indent: "    ".to_owned(),
            additional_levels: 0,
        }
    );
}
