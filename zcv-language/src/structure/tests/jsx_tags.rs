//! 结构查询的跨语言行为测试。
//!
//! 测试通过公开的 `SyntaxSnapshot` 查询验证坐标、注入层、作用域和折叠边界，不依赖各模块的内部实现细节。

use crate::JsxTagCloseQuery;
use zcv_text::{ByteOffset, Edit, TransactionMetadata};

#[test]
fn tsx_tag_autoclose_detects_zed_open_tag_cases() {
    let cases: &[(&str, usize, JsxTagCloseQuery)] = &[
        ("<div>", 5, JsxTagCloseQuery::Close("</div>".into())),
        ("<div><div>", 10, JsxTagCloseQuery::Close("</div>".into())),
        (
            "<div><div></div>",
            10,
            JsxTagCloseQuery::Close("</div>".into()),
        ),
        ("</div>", 6, JsxTagCloseQuery::NotNeeded),
        ("const n = a>", 12, JsxTagCloseQuery::NotNeeded),
        ("<>", 2, JsxTagCloseQuery::Close("</>".into())),
        (
            "<Component.Foo>",
            15,
            JsxTagCloseQuery::Close("</Component.Foo>".into()),
        ),
        ("<!DOCTYPE html>", 15, JsxTagCloseQuery::NotNeeded),
        ("<!-- comment -->", 16, JsxTagCloseQuery::NotNeeded),
    ];
    for (source, offset, expected) in cases {
        let (buffer, syntax) = crate::test_support::parsed_syntax("view.tsx", source);
        let snapshot = buffer.snapshot();
        let close = syntax
            .snapshot()
            .jsx_tag_close_at(ByteOffset::new(*offset), &snapshot);
        assert_eq!(close, *expected, "样例 {source:?}");
    }
}

#[test]
fn jsx_tag_close_does_not_guess_without_a_current_parse() {
    let (mut buffer, mut syntax) = crate::test_support::parsed_syntax("view.tsx", "<div");
    // 输入 `>` 时只把旧树插值到新文本版本，不执行真正的增量解析。
    buffer
        .edit(
            [Edit::insert(ByteOffset::new(4), ">".to_string()).unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
    let snapshot = buffer.snapshot();
    syntax.interpolate(&snapshot);
    let syntax_snapshot = syntax.snapshot();
    let scope = syntax_snapshot
        .input_scope_at(ByteOffset::new(4), &snapshot)
        .expect("插值树仍应返回当前语言政策");
    assert_ne!(
        scope.version(),
        scope.parsed_version(),
        "插值树仍应记录尚未重新解析"
    );
    assert_eq!(
        syntax_snapshot.jsx_tag_close_at(ByteOffset::new(5), &snapshot),
        JsxTagCloseQuery::PendingParse,
        "插值树尚未完成当前版本解析时应明确返回 PendingParse"
    );
}
