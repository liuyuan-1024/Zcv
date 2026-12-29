use crate::test_support::parsed_syntax;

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
    assert_eq!(ancestors.first().map(|n| &n.range), Some(&node.range));
    assert!(ancestors.iter().any(|n| n.kind == "function_item"));

    let expanded = syntax
        .expand_selection_range(name_start..name_start, &snapshot)
        .unwrap();
    assert_eq!(&source[expanded], "值");

    let anonymous = syntax
        .node_at(source.find('(').unwrap(), &snapshot)
        .unwrap();
    assert_eq!(anonymous.kind, "(");
    assert!(!anonymous.is_named);
    let ws = source.find('\n').unwrap();
    let whitespace = syntax.node_at(ws, &snapshot).unwrap();
    assert!(whitespace.range.start <= ws && ws <= whitespace.range.end);
    assert!(syntax.node_at(source.len(), &snapshot).is_some());
}

#[test]
fn syntax_nodes_prefer_injection_layer_and_keep_error_nodes() {
    let md = "# 文档\n\n```rust\nfn 初始化() {}\n```\n";
    let (buffer, syntax) = parsed_syntax("README.md", md);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();
    let start = md.find("初始化").unwrap();
    let node = syntax
        .node_at(start, &snapshot)
        .expect("围栏内函数名应有语法节点");
    assert_eq!(node.language, "Rust");
    assert_eq!(&md[node.range.clone()], "初始化");
    assert!(
        syntax
            .node_ancestors(start..start, &snapshot)
            .iter()
            .all(|n| n.language == "Rust")
    );

    let broken = "fn main( {\n";
    let (buffer, syntax) = parsed_syntax("broken.rs", broken);
    let snapshot = buffer.snapshot();
    let brace = broken.find('{').unwrap();
    assert!(
        syntax
            .snapshot()
            .node_ancestors(brace..brace, &snapshot)
            .iter()
            .any(|n| n.is_error)
    );
}

#[test]
fn syntax_selection_reaches_file_root_for_import_and_structures() {
    let source = "use gpui::{\n    AnyElement,\n    AnyView,\n    App,\n};\n\nstruct EditorState {\n    value: usize,\n}\n";
    let (buffer, syntax) = parsed_syntax("selection.rs", source);
    let snapshot = buffer.snapshot();
    let syntax = syntax.snapshot();

    for needle in ["AnyElement", "EditorState"] {
        let pos = source.find(needle).unwrap();
        let mut range = pos..pos;
        for _ in 0..16 {
            let Some(next) = syntax.expand_selection_range(range.clone(), &snapshot) else {
                break;
            };
            range = next;
        }
        assert_eq!(range, 0..source.len(), "{needle} 应能扩展到文件根节点");
    }
}
