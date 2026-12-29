use zcv_text::ByteOffset;

use super::super::NewlineIndent;
use crate::test_support::{parsed_syntax, rust_buffer};

#[test]
fn languages_expose_bracket_indent_and_fold_structure() {
    for (path, source, open, close, expect_fold) in [
        (
            "main.rs",
            "struct Demo { value: i32 }\nfn main() { let x = (1 + 2); }\n",
            "(",
            ")",
            false,
        ),
        (
            "script.ps1",
            "function Test {\n  Get-Process\n}\n",
            "{",
            "}",
            true,
        ),
        (
            "build.cmd",
            "if exist \"src\" (\n  echo found\n)\n",
            "(",
            ")",
            true,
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
                .any(|p| &source[p.open.clone()] == open && &source[p.close.clone()] == close),
            "{path} 应识别块括号"
        );
        assert!(
            !syntax.indent_ranges(full.clone(), &snapshot).is_empty(),
            "{path} 应提供缩进"
        );
        if expect_fold {
            assert!(
                !syntax.fold_ranges(full, &snapshot).is_empty(),
                "{path} 应提供块折叠"
            );
        }
    }
}

#[test]
fn tsx_brackets_preserve_newline_only_metadata() {
    let source = "<main><section></section></main>";
    let (buffer, syntax) = parsed_syntax("view.tsx", source);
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

    for (needle, additional_levels) in [("build(", 1), ("build()", 0)] {
        let offset = source.find(needle).unwrap() + needle.len();
        assert_eq!(
            syntax
                .suggested_newline_indent(ByteOffset::new(offset), &snapshot)
                .unwrap(),
            NewlineIndent {
                base_indent: "    ".to_owned(),
                additional_levels,
            }
        );
    }
}
