//! 结构查询的跨语言行为测试。
//!
//! 测试通过公开的 `SyntaxSnapshot` 查询验证坐标、注入层、作用域和折叠边界，不依赖各模块的内部实现细节。

use crate::test_support::parsed_syntax;

/// 测试专用：光标处的最深语法节点。
/// 生产结构化选择只消费 `expand_selection_range`；
/// 单点查询由测试在公开的 `node_ancestors` 上自行组合。
impl crate::SyntaxSnapshot {
    fn node_at(&self, offset: usize, text: &zcv_text::Snapshot) -> Option<crate::SyntaxNode> {
        self.node_ancestors(offset..offset, text).into_iter().next()
    }
}

#[test]
fn syntax_nodes_use_utf8_ranges_and_expand_within_one_layer() {
    let source = "fn 数据() {\n    let 值 = (1 + 2);\n}\n";
    let (buffer, syntax) = parsed_syntax("nodes.rs", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let name_start = source.find("值").unwrap();
    let node = syntax
        .node_at(name_start, &snapshot)
        .expect("Unicode 标识符应有语法节点");

    assert_eq!(&source[node.range.clone()], "值");
    assert_eq!(node.kind, "identifier");
    assert_eq!(node.language, "Rust");
    assert!(node.is_named);
    assert_eq!(node.version, snapshot.version());

    let ancestors = syntax.node_ancestors(name_start..name_start, &snapshot);
    assert_eq!(ancestors.first().map(|node| &node.range), Some(&node.range));
    assert!(ancestors.iter().any(|node| node.kind == "function_item"));

    let expanded = syntax
        .expand_selection_range(name_start..name_start, &snapshot)
        .expect("光标应能先扩展到标识符");
    assert_eq!(&source[expanded], "值");

    let anonymous = syntax
        .node_at(source.find('(').unwrap(), &snapshot)
        .expect("匿名括号节点应可导航");
    assert_eq!(anonymous.kind, "(");
    assert!(!anonymous.is_named);
    let whitespace_offset = source.find('\n').unwrap();
    let whitespace = syntax
        .node_at(whitespace_offset, &snapshot)
        .expect("空白位置应稳定落到包含它的语法根节点");
    assert!(whitespace.range.start <= whitespace_offset);
    assert!(whitespace_offset <= whitespace.range.end);
    assert!(syntax.node_at(source.len(), &snapshot).is_some());
}

#[test]
fn syntax_nodes_prefer_injection_layer_and_do_not_cross_back_to_host() {
    let source = "# 文档\n\n```rust\nfn 初始化() {}\n```\n";
    let (buffer, syntax) = parsed_syntax("README.md", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let name_start = source.find("初始化").unwrap();
    let node = syntax
        .node_at(name_start, &snapshot)
        .expect("围栏内函数名应有语法节点");

    assert_eq!(node.language, "Rust");
    assert_eq!(&source[node.range.clone()], "初始化");
    assert!(
        syntax
            .node_ancestors(name_start..name_start, &snapshot)
            .iter()
            .all(|node| node.language == "Rust")
    );
}

#[test]
fn syntax_nodes_keep_error_nodes_visible_for_incomplete_input() {
    let source = "fn main( {\n";
    let (buffer, syntax) = parsed_syntax("broken.rs", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let brace = source.find('{').unwrap();
    let ancestors = syntax.node_ancestors(brace..brace, &snapshot);

    assert!(ancestors.iter().any(|node| node.is_error));
}

#[test]
fn syntax_selection_reaches_file_root_for_import_and_structures() {
    let source = "use gpui::{\n    AnyElement,\n    AnyView,\n    App,\n};\n\nstruct EditorState {\n    value: usize,\n}\n";
    let (buffer, syntax) = parsed_syntax("selection.rs", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();

    for needle in ["AnyElement", "EditorState"] {
        let mut range = source.find(needle).unwrap()..source.find(needle).unwrap();
        for _ in 0..16 {
            let Some(next) = syntax.expand_selection_range(range.clone(), &snapshot) else {
                break;
            };
            range = next;
        }
        assert_eq!(range, 0..source.len(), "{needle} 应能扩展到文件根节点");
    }
}
