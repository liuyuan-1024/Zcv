use std::{path::Path, sync::Arc};

use crate::{syntax_map::SyntaxMap, tree_sitter_utils::ParseCancellation};
use zcv_text::{Buffer, BufferConfig, Line};

/// 按 Rust 文件解析文本，返回 Buffer 与已安装解析结果的语法映射。
pub(crate) fn rust_buffer(text: &str) -> (Buffer, SyntaxMap) {
    parsed_syntax("main.rs", text)
}

/// 按给定路径解析文本，返回 Buffer 与已安装解析结果的语法映射。
pub(crate) fn parsed_syntax(path: &str, text: &str) -> (Buffer, SyntaxMap) {
    parsed_syntax_with_config(path, text, BufferConfig::default())
}

/// 按给定路径与 Buffer 配置解析文本，返回 Buffer 与已安装解析结果的语法映射。
pub(crate) fn parsed_syntax_with_config(
    path: &str,
    text: &str,
    config: BufferConfig,
) -> (Buffer, SyntaxMap) {
    let buffer = Buffer::from_text(text.to_owned(), config).unwrap();
    let snapshot = buffer.snapshot();
    let registry = Arc::new(crate::LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ));
    let mut syntax = SyntaxMap::new(Arc::clone(&registry), &snapshot);
    let first_line = snapshot
        .slice_line(Line::ZERO)
        .unwrap()
        .as_str()
        .trim_end_matches(['\r', '\n'])
        .to_owned();
    syntax.set_language_for_file(Path::new(path), Some(&first_line), &snapshot);
    let parsed = syntax
        .snapshot()
        .reparse(&snapshot, &registry, &ParseCancellation::default())
        .expect("测试解析不应取消");
    assert!(syntax.did_parse(parsed));
    (buffer, syntax)
}
