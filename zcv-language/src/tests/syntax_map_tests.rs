use std::time::Duration;

use zcv_text::{
    Buffer, BufferConfig, ByteOffset, CharOffset, Edit, MovementDirection, MovementUnit, TextRange,
    TransactionMetadata,
};

use super::*;
use crate::{
    highlight_cache::HighlightCache,
    test_support::{parsed_syntax, parsed_syntax_with_config, rust_buffer},
};

fn test_registry() -> Arc<LanguageRegistry> {
    Arc::new(LanguageRegistry::with_grammars(
        zcv_grammars::builtin_grammars(),
        zcv_grammars::query,
    ))
}

fn replace_edit(start: usize, end: usize, text: impl Into<Arc<str>>) -> Edit {
    Edit::replace(
        TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap(),
        text,
    )
}

fn buffer_text(buffer: &Buffer) -> String {
    let snap = buffer.snapshot();
    snap.slice_byte_range(ByteOffset::ZERO, snap.len_bytes())
        .unwrap()
        .as_str()
        .to_owned()
}

/// 按给定编辑推进语法映射（插值 + 后台解析 + 安装），返回插值阶段的注入层副本以便对比复用。
fn edit_and_reparse(
    buffer: &mut Buffer,
    syntax: &mut SyntaxMap,
    edits: Vec<Edit>,
) -> Vec<SyntaxLayer> {
    buffer.edit(edits, TransactionMetadata::default()).unwrap();
    let new_snapshot = buffer.snapshot();
    syntax.interpolate(&new_snapshot);
    let interpolated = syntax.snapshot().state.injections.to_vec();
    let parsed = syntax
        .snapshot()
        .reparse(
            &new_snapshot,
            &syntax.registry(),
            &ParseCancellation::default(),
        )
        .expect("测试解析不应取消");
    assert!(syntax.did_parse(parsed));
    interpolated
}

fn find_layer<'a>(layers: &'a [SyntaxLayer], depth: u32, language: &str) -> &'a SyntaxLayer {
    layers
        .iter()
        .find(|layer| layer.depth == depth && layer.language_name() == language)
        .unwrap_or_else(|| panic!("缺少 depth {depth} 的注入层 {language}"))
}

fn layer_range(layer: &SyntaxLayer) -> Range<usize> {
    layer.range.start.offset().get()..layer.range.end.offset().get()
}

fn layer_tree(layer: &SyntaxLayer) -> &tree_sitter::Tree {
    match &layer.content {
        SyntaxLayerContent::Parsed { tree, .. } => tree,
        SyntaxLayerContent::Pending { .. } => panic!("待处理层没有语法树"),
    }
}

fn assert_layer_unchanged(
    layers: &[SyntaxLayer],
    interpolated: &[SyntaxLayer],
    depth: u32,
    lang: &str,
) {
    let current = find_layer(layers, depth, lang);
    let prev = find_layer(interpolated, depth, lang);
    assert_eq!(
        layer_tree(current).changed_ranges(layer_tree(prev)).count(),
        0,
        "{lang} 层不应被重新解析"
    );
}

#[test]
fn input_scope_rules_across_languages_markdown_and_unparsed_trees() {
    // Rust 覆盖边界与配对策略
    let source = "let x = \"ab\"; // comment\n";
    let (buffer, syntax) = parsed_syntax("main.rs", source);
    let (text, tree) = (buffer.snapshot(), syntax.snapshot());
    let str_start = source.find('"').unwrap();
    let inside = tree
        .input_scope_at(ByteOffset::new(str_start + 2), &text)
        .unwrap();
    assert_eq!(inside.override_name(), Some("string"));
    assert!(!inside.pairs().any(|pair| pair.start == "\""));
    for pos in [str_start, str_start + "\"ab\"".len()] {
        assert_eq!(
            tree.input_scope_at(ByteOffset::new(pos), &text)
                .unwrap()
                .override_name(),
            None
        );
    }
    let comment_start = source.find("//").unwrap();
    let comment = tree
        .input_scope_at(ByteOffset::new(comment_start), &text)
        .unwrap();
    assert_eq!(comment.override_name(), Some("comment"));
    assert_eq!(comment.line_comment_prefixes(), &["// ", "/// ", "//! "]);
    assert!(comment.block_comment().is_some());
    assert!(comment.pairs().any(|pair| pair.start == "("));
    assert!(!comment.pairs().any(|pair| pair.start == "r#\""));
    assert_eq!(comment.version(), text.version());
    assert_eq!(comment.parsed_version(), text.version());
    let comment_end = source.find("comment").unwrap() + "comment".len();
    assert_eq!(
        tree.input_scope_at(ByteOffset::new(comment_end), &text)
            .unwrap()
            .override_name(),
        Some("comment")
    );

    // PowerShell 与 Batch 注释/字符串作用域
    for (path, src, comment_marker, string_text, comment_prefix) in [
        (
            "script.ps1",
            "# 注释\n$value = \"文本\"\n",
            "#",
            "文本",
            "# ",
        ),
        (
            "build.cmd",
            "REM 注释\nset \"OUT=dist\"\n",
            "REM",
            "dist",
            "REM ",
        ),
    ] {
        let (buf, syn) = parsed_syntax(path, src);
        let (t, s) = (buf.snapshot(), syn.snapshot());
        let c = s
            .input_scope_at(ByteOffset::new(src.find(comment_marker).unwrap()), &t)
            .unwrap();
        assert_eq!(
            c.override_name(),
            Some("comment"),
            "{path} 应识别注释作用域"
        );
        assert!(c.line_comment_prefixes().contains(&comment_prefix));
        let st = s
            .input_scope_at(ByteOffset::new(src.find(string_text).unwrap() + 1), &t)
            .unwrap();
        assert_eq!(
            st.override_name(),
            Some("string"),
            "{path} 应识别字符串作用域"
        );
        assert!(!st.pairs().any(|pair| pair.start == "\""));
        assert!(st.line_comment_prefixes().is_empty());
    }

    // 未解析树与语法错误下仍返回已知语言作用域
    let buf =
        Buffer::from_text("let x = \"unfinished".to_owned(), BufferConfig::default()).unwrap();
    let t = buf.snapshot();
    let mut syn = SyntaxMap::new(test_registry(), &t);
    syn.set_language_for_file(Path::new("main.rs"), None, &t);
    let unparsed = syn.snapshot();
    let scope = unparsed.input_scope_at(ByteOffset::new(3), &t).unwrap();
    assert_eq!(
        (scope.language_name(), scope.override_name()),
        ("Rust", None)
    );
    let parsed = unparsed
        .reparse(&t, &syn.registry(), &ParseCancellation::default())
        .unwrap();
    assert!(syn.did_parse(parsed));
    let err_snap = syn.snapshot();
    let err_scope = err_snap
        .input_scope_at(ByteOffset::new(t.len_bytes().get() - 1), &t)
        .unwrap();
    assert_eq!(err_scope.version(), t.version());

    // Markdown 列表位置使用宿主作用域
    let (buf, syn) = parsed_syntax("README.md", "- ");
    let (t, s) = (buf.snapshot(), syn.snapshot());
    let md = s.input_scope_at(ByteOffset::new(2), &t).unwrap();
    assert_eq!((md.language_name(), md.override_name()), ("Markdown", None));
    assert_eq!(md.unordered_list(), &["- ", "* ", "+ "]);
    assert_eq!(
        md.match_ordered_list("12. item"),
        Some(crate::OrderedListMatch {
            marker_len: 4,
            continuation: "13. ".to_string(),
            empty_continuation: "1. ".to_string(),
        })
    );
    assert_eq!(md.match_ordered_list("not a list"), None);
    assert!(md.task_list().is_some());

    // Markdown 内 Rust 围栏优先使用注入作用域
    let md_rust = "```rust\nlet x = \"ab\";\n```\n";
    let (buf, syn) = parsed_syntax("README.md", md_rust);
    let (t, s) = (buf.snapshot(), syn.snapshot());
    let injected = s
        .input_scope_at(ByteOffset::new(md_rust.find("ab").unwrap() + 1), &t)
        .unwrap();
    assert_eq!(
        (injected.language_name(), injected.override_name()),
        ("Rust", Some("string"))
    );
    let rust_range = layer_range(find_layer(&s.state.injections, 1, "Rust"));
    assert_eq!(
        s.input_scope_at(ByteOffset::new(rust_range.start), &t)
            .unwrap()
            .language_name(),
        "Rust"
    );
    assert_ne!(
        s.input_scope_at(ByteOffset::new(rust_range.end), &t)
            .unwrap()
            .language_name(),
        "Rust"
    );
}

#[test]
fn word_policy_and_interpolated_scopes_track_versions_and_injections() {
    // JS 代码 / 字符串 / 注释词边界
    let source = "const foo$bar = \"foo.bar\"; // foo-bar\n";
    let (buf, syn) = parsed_syntax("main.js", source);
    let (t, tree) = (buf.snapshot(), syn.snapshot());
    let at = |needle: &str| ByteOffset::new(source.find(needle).unwrap() + 3);
    let (code, string, comment) = (
        tree.input_scope_at(at("foo$bar"), &t).unwrap(),
        tree.input_scope_at(at("foo.bar"), &t).unwrap(),
        tree.input_scope_at(at("foo-bar"), &t).unwrap(),
    );
    assert!(
        code.word_boundary().is_identifier_continue('$')
            && !code.word_boundary().is_identifier_continue('.')
    );
    assert!(
        string.word_boundary().is_identifier_continue('.')
            && !string.word_boundary().is_identifier_continue('$')
    );
    assert!(
        comment.word_boundary().is_identifier_continue('-')
            && !comment.word_boundary().is_identifier_continue('$')
    );

    // 文件末尾注释词边界 + Markdown 围栏与内嵌 HTML script 注入词边界
    let tail = "// foo-bar";
    let (buf, syn) = parsed_syntax("main.js", tail);
    let (t, s) = (buf.snapshot(), syn.snapshot());
    let at_end = s.word_scope_at(ByteOffset::new(tail.len()), &t).unwrap();
    assert_eq!(at_end.override_name(), Some("comment"));
    assert!(at_end.word_boundary().is_identifier_continue('-'));

    for md in [
        "```javascript\nconst x = \"foo.bar\";\n```\n",
        "<script>const x = \"foo.bar\";</script>\n",
    ] {
        let (buf, syn) = parsed_syntax("README.md", md);
        let (t, s) = (buf.snapshot(), syn.snapshot());
        let scope = s
            .input_scope_at(ByteOffset::new(md.find("foo.bar").unwrap() + 3), &t)
            .unwrap();
        assert_eq!(
            (scope.language_name(), scope.override_name()),
            ("JavaScript", Some("string"))
        );
        assert!(scope.word_boundary().is_identifier_continue('.'));
    }

    // 插值阶段保留旧 parsed_version，重解析后切换为新作用域与词边界
    let (mut buf, mut syn) = parsed_syntax("main.js", "const x = ;\n");
    let old_ver = buf.snapshot().version();
    let at = "const x = ".len();
    buf.edit(
        vec![replace_edit(at, at, "\"foo.bar\"")],
        TransactionMetadata::default(),
    )
    .unwrap();
    let text = buf.snapshot();
    syn.interpolate(&text);
    let interp_snap = syn.snapshot();
    let interp = interp_snap
        .input_scope_at(ByteOffset::new(at + 4), &text)
        .unwrap();
    assert_eq!(
        (interp.version(), interp.parsed_version()),
        (text.version(), old_ver)
    );
    assert!(!interp.word_boundary().is_identifier_continue('.'));
    assert_eq!(
        buf.movement_boundary(
            interp.word_boundary(),
            CharOffset::new(at + 1),
            MovementDirection::Next,
            MovementUnit::Word
        )
        .unwrap(),
        CharOffset::new(at + 4)
    );
    let parsed = syn
        .snapshot()
        .reparse(&text, &syn.registry(), &ParseCancellation::default())
        .unwrap();
    assert!(syn.did_parse(parsed));
    let final_snap = syn.snapshot();
    let reparsed = final_snap
        .input_scope_at(ByteOffset::new(at + 4), &text)
        .unwrap();
    assert_eq!(reparsed.parsed_version(), text.version());
    assert!(reparsed.word_boundary().is_identifier_continue('.'));
    assert_eq!(
        buf.movement_boundary(
            reparsed.word_boundary(),
            CharOffset::new(at + 1),
            MovementDirection::Next,
            MovementUnit::Word
        )
        .unwrap(),
        CharOffset::new(at + 8)
    );

    // Rust 插值树标记未重解析，重解析后识别 string 覆盖
    let (mut buf, mut syn) = parsed_syntax("main.rs", "let x = ;\n");
    let old_ver = buf.snapshot().version();
    let at = "let x = ".len();
    buf.edit(
        vec![replace_edit(at, at, "\"ab\"")],
        TransactionMetadata::default(),
    )
    .unwrap();
    let text = buf.snapshot();
    syn.interpolate(&text);
    let interp_snap = syn.snapshot();
    let scope = interp_snap
        .input_scope_at(ByteOffset::new(at + 2), &text)
        .unwrap();
    assert_eq!(
        (scope.version(), scope.parsed_version()),
        (text.version(), old_ver)
    );
    let parsed = syn
        .snapshot()
        .reparse(&text, &syn.registry(), &ParseCancellation::default())
        .expect("新文本应可解析");
    assert!(syn.did_parse(parsed));
    let final_snap = syn.snapshot();
    let parsed_scope = final_snap
        .input_scope_at(ByteOffset::new(at + 2), &text)
        .unwrap();
    assert_eq!(
        (parsed_scope.override_name(), parsed_scope.parsed_version()),
        (Some("string"), text.version())
    );
}

#[test]
fn injection_layers_create_reuse_replace_nest_and_keep_pending() {
    // Go 注释标注 SQL 注入
    let go_src = "package main\nconst query = /* sql */ `SELECT name FROM users`\n";
    let (_, go_syn) = parsed_syntax("main.go", go_src);
    let go_snap = go_syn.snapshot();
    assert_eq!(
        &go_src[layer_range(find_layer(&go_snap.state.injections, 1, "SQL"))],
        "SELECT name FROM users"
    );

    // 未注册语言保留为待处理层
    let (_, unknown_syn) = parsed_syntax("README.md", "```graphql\nquery { user }\n```\n");
    let unknown_snap = unknown_syn.snapshot();
    let pending = unknown_snap
        .state
        .injections
        .iter()
        .find(|l| l.language_name().trim() == "graphql")
        .expect("未注册语言应保留为待处理层而不是被静默丢弃");
    assert!(pending.language().is_none());
    assert!(matches!(
        &pending.content,
        SyntaxLayerContent::Pending { .. }
    ));
    let pr = layer_range(pending);
    assert!(pr.start < pr.end);

    // 兄弟围栏编辑：未受影响层原样保留，受影响层范围更新
    let sibling_src =
        "```rust\nlet a = 1;\n```\n```python\nprint(1)\n```\n```javascript\nconst x = 2;\n```\n";
    let (mut buf, mut syn) = parsed_syntax("README.md", sibling_src);
    assert_eq!(syn.snapshot().state.injections.len(), 3);
    let one = sibling_src.find('1').unwrap();
    let interp = edit_and_reparse(&mut buf, &mut syn, vec![replace_edit(one, one + 1, "42")]);
    let snap = syn.snapshot();
    let layers = snap.state.injections.as_slice();
    assert_eq!(layers.len(), 3);
    assert_layer_unchanged(layers, &interp, 1, "Python");
    assert_layer_unchanged(layers, &interp, 1, "JavaScript");
    assert_eq!(layer_range(find_layer(layers, 1, "Rust")), 8..20);

    // HTML 修改 CSS 时复用的 JS 注入树保持不变
    let html_src = "<style>.item { color: red; }</style><script>let value = 1;</script>";
    let (mut buf, mut syn) = parsed_syntax("index.html", html_src);
    let red = html_src.find("red").unwrap();
    let interp = edit_and_reparse(&mut buf, &mut syn, vec![replace_edit(red, red + 3, "blue")]);
    assert_layer_unchanged(
        syn.snapshot().state.injections.as_slice(),
        &interp,
        1,
        "JavaScript",
    );

    // 围栏语言替换（rust -> python）无重复覆盖
    let fence_src = "```rust\nlet a = 1;\n```\n```python\nprint(1)\n```\n";
    let (mut buf, mut syn) = parsed_syntax("README.md", fence_src);
    let rust = fence_src.find("rust").unwrap();
    edit_and_reparse(
        &mut buf,
        &mut syn,
        vec![replace_edit(rust, rust + 4, "python")],
    );
    let snap = syn.snapshot();
    let layers = snap.state.injections.as_slice();
    assert_eq!(
        layers
            .iter()
            .filter(|l| l.language_name() == "Rust")
            .count(),
        0
    );
    assert_eq!(
        layers
            .iter()
            .filter(|l| l.language_name() == "Python")
            .count(),
        2
    );
    let content_start = buffer_text(&buf).find("let a = 1;").unwrap();
    assert_eq!(
        layers
            .iter()
            .filter(|l| {
                let r = layer_range(l);
                r.start <= content_start && content_start < r.end
            })
            .count(),
        1
    );

    // 围栏语言行尾空白变动不重复收集、树原样保留
    let ws_src = "```rust\nlet a = 1;\n```\n";
    let (mut buf, mut syn) = parsed_syntax("README.md", ws_src);
    let fence_end = ws_src.find("```rust").unwrap() + 7;
    let interp = edit_and_reparse(
        &mut buf,
        &mut syn,
        vec![Edit::insert(ByteOffset::new(fence_end), " ").unwrap()],
    );
    let snap = syn.snapshot();
    let layers = snap.state.injections.as_slice();
    assert_eq!(
        layers
            .iter()
            .filter(|l| l.language_name() == "Rust")
            .count(),
        1
    );
    assert_layer_unchanged(layers, &interp, 1, "Rust");

    // 增量追加与删除围栏块
    let (mut buf, mut syn) = parsed_syntax("README.md", fence_src);
    let end = buf.len_bytes();
    edit_and_reparse(
        &mut buf,
        &mut syn,
        vec![Edit::insert(end, "```javascript\nconst x = 2;\n```\n").unwrap()],
    );
    assert_eq!(syn.snapshot().state.injections.len(), 3);
    assert!(
        syn.snapshot()
            .state
            .injections
            .iter()
            .any(|l| l.language_name() == "JavaScript")
    );
    let all = buffer_text(&buf);
    let py_start = all.find("```python").unwrap();
    let py_end = all.find("```\n```javascript").unwrap() + 3;
    edit_and_reparse(&mut buf, &mut syn, vec![replace_edit(py_start, py_end, "")]);
    let snap = syn.snapshot();
    assert_eq!(snap.state.injections.len(), 2);
    assert!(
        snap.state
            .injections
            .iter()
            .all(|l| l.language_name() != "Python")
    );

    // 嵌套注入（depth 2）仅重收集受影响内层，兄弟层保留
    let nested_src = "```markdown\nHello *world*\n```\n```rust\nlet a = 1;\n```\n";
    let (mut buf, mut syn) = parsed_syntax("README.md", nested_src);
    assert_eq!(syn.snapshot().state.injections.len(), 3);
    find_layer(&syn.snapshot().state.injections, 2, "Markdown Inline");
    let world = nested_src.find("world").unwrap();
    let interp = edit_and_reparse(
        &mut buf,
        &mut syn,
        vec![replace_edit(world, world + 5, "planets")],
    );
    let snap = syn.snapshot();
    let layers = snap.state.injections.as_slice();
    assert_eq!(layers.len(), 3);
    let planets = buffer_text(&buf).find("planets").unwrap();
    let inline_range = layer_range(find_layer(layers, 2, "Markdown Inline"));
    assert!(inline_range.start <= planets && planets < inline_range.end);
    assert_layer_unchanged(layers, &interp, 1, "Rust");
}

#[test]
fn layers_for_range_and_syntax_ancestor_queries() {
    let source =
        "```markdown\nHello *world*\n```\n```rust\nlet a = 1;\n```\n```rust\nlet b = 2;\n```\n";
    let (buf, syn) = parsed_syntax("README.md", source);
    let (snapshot, syntax) = (buf.snapshot(), syn.snapshot());
    let full = 0..snapshot.len_bytes().get();
    let layer_names = |range: Range<usize>| -> Vec<&str> {
        syntax
            .layers_for_range(&snapshot, &range)
            .map(|l| l.language.name())
            .collect()
    };

    let all_names = layer_names(full);
    assert!(all_names.contains(&"Markdown") && all_names.contains(&"Markdown Inline"));
    assert_eq!(all_names.iter().filter(|n| **n == "Rust").count(), 2);

    let world = source.find("*world*").unwrap() + 1;
    let point_hits = layer_names(world..world);
    assert!(point_hits.contains(&"Markdown") && point_hits.contains(&"Markdown Inline"));

    let first_rust = source.find("let a = 1;").unwrap();
    let second_rust = source.rfind("let b = 2;").unwrap();
    assert_eq!(
        layer_names(first_rust..second_rust + 3)
            .iter()
            .filter(|n| **n == "Rust")
            .count(),
        2
    );
    assert_eq!(
        layer_names(second_rust..second_rust + 1)
            .iter()
            .filter(|n| **n == "Rust")
            .count(),
        1
    );

    // 选区向上扩展到最小语法节点及其父节点
    let rust_src = "fn main() { let value = 1; }\n";
    let (buf, syn) = rust_buffer(rust_src);
    let (snapshot, syntax) = (buf.snapshot(), syn.snapshot());
    let caret = rust_src.find("value").unwrap();
    let ident = syntax
        .expand_selection_range(caret..caret, &snapshot)
        .expect("光标应扩展到 identifier");
    assert_eq!(&rust_src[ident.clone()], "value");
    let parent = syntax
        .expand_selection_range(ident, &snapshot)
        .expect("identifier 应继续扩展到父语法节点");
    assert!(parent.len() > "value".len());
}

#[test]
fn incremental_reparse_snapshots_stale_rejection_and_edit_log_eviction() {
    // 不可变状态共享直到插值 + 过期解析结果不能覆盖插值树
    let (mut buf, mut syn) = rust_buffer("fn main() {}\n");
    let (first, second) = (syn.snapshot(), syn.snapshot());
    assert!(Arc::ptr_eq(&first.state, &second.state));
    let old_snap = buf.snapshot();
    buf.edit(
        [Edit::insert(ByteOffset::new(3), "async ").unwrap()],
        TransactionMetadata::default(),
    )
    .unwrap();
    let new_snap = buf.snapshot();
    syn.interpolate(&new_snap);
    let interp = syn.snapshot();
    assert!(!Arc::ptr_eq(&first.state, &interp.state));
    assert_eq!(
        (first.version(), interp.version()),
        (old_snap.version(), new_snap.version())
    );
    let stale = first
        .reparse(&old_snap, &syn.registry(), &ParseCancellation::default())
        .unwrap();
    assert!(!syn.did_parse(stale));
    assert_eq!(syn.snapshot().version(), new_snap.version());

    // 取消的解析不产出可安装快照
    let cancel_buf = Buffer::from_text("fn main() {}\n".to_owned(), Default::default()).unwrap();
    let cancel_snap = cancel_buf.snapshot();
    let mut cancel_syn = SyntaxMap::new(test_registry(), &cancel_snap);
    cancel_syn.set_language_for_file(Path::new("main.rs"), Some("fn main() {}"), &cancel_snap);
    let cancellation = ParseCancellation::default();
    cancellation.cancel();
    assert!(
        cancel_syn
            .snapshot()
            .reparse(&cancel_snap, &cancel_syn.registry(), &cancellation)
            .is_none()
    );

    // 单次及多处 Unicode 增量重解析
    let (mut buf, mut syn) = rust_buffer("fn main() { let value = 1; }\n");
    let start = buffer_text(&buf).find('1').unwrap();
    edit_and_reparse(
        &mut buf,
        &mut syn,
        vec![Edit::insert(ByteOffset::new(start), "\"文本\"").unwrap()],
    );
    let snap = buf.snapshot();
    let syn_snap = syn.snapshot();
    let names = syn_snap.capture_names();
    let spans = syn_snap.highlights(0..snap.len_bytes().get(), &snap, &HighlightCache::new());
    assert!(
        spans
            .iter()
            .any(|s| names[s.capture as usize].as_ref() == "string")
    );
    assert_eq!(syn_snap.version(), snap.version());

    let (mut buf, mut syn) = rust_buffer("fn main() { let x = 1; let y = 2; }\n");
    let src = buffer_text(&buf);
    let (first, second) = (src.find('1').unwrap(), src.find('2').unwrap());
    edit_and_reparse(
        &mut buf,
        &mut syn,
        vec![
            replace_edit(first, first + 1, "\"一\""),
            replace_edit(second, second + 1, "\"二\""),
        ],
    );
    let snap = buf.snapshot();
    let syn_snap = syn.snapshot();
    let names = syn_snap.capture_names();
    let string_count = syn_snap
        .highlights(0..snap.len_bytes().get(), &snap, &HighlightCache::new())
        .iter()
        .filter(|s| names[s.capture as usize].as_ref() == "string")
        .count();
    assert_eq!(string_count, 2);

    // EditLog 裁剪后注入层不丢失且锚点仍能解析
    let mut config = BufferConfig::default();
    config.large_file.max_edit_history_entries = 1;
    let (mut buf, mut syn) = parsed_syntax_with_config(
        "README.md",
        "```rust\nlet a = 1;\n```\n```python\nprint(1)\n```\n",
        config,
    );
    let v0 = buf.version();
    for _ in 0..4 {
        let end = buf.len_bytes();
        buf.edit(
            [Edit::insert(end, "\n").unwrap()],
            TransactionMetadata::default(),
        )
        .unwrap();
    }
    let new_snap = buf.snapshot();
    assert!(new_snap.edits_since(v0).is_err(), "EditLog 应已裁剪");
    syn.interpolate(&new_snap);
    let syn_snap = syn.snapshot();
    assert_eq!(syn_snap.state.injections.len(), 2);
    let python = find_layer(&syn_snap.state.injections, 1, "Python");
    let bytes = layer_bytes(&new_snap, python).expect("锚点应能在裁剪后解析");
    let content = new_snap
        .slice_byte_range(ByteOffset::new(bytes.start), ByteOffset::new(bytes.end))
        .unwrap();
    assert!(content.as_str().contains("print(1)"));
}

#[test]
fn time_sliced_parse_resumes_cancels_and_reports_setup_failure() {
    let language = test_registry()
        .language_for_file(Path::new("main.rs"), None)
        .expect("Rust 语言应可加载");

    // 1ns 预算多次中断恢复，结果与一次性解析等价
    let source: String = (0..500)
        .map(|i| format!("fn function_{i}(value: i32) -> i32 {{\n    let result = value * {i};\n    result\n}}\n\n"))
        .collect();
    let buffer = Buffer::from_text(source, BufferConfig::default()).unwrap();
    let snapshot = buffer.snapshot();
    let cancellation = ParseCancellation::default();
    let single = parse_tree(&language, &snapshot, None, None, &cancellation).unwrap();
    let mut parser = IncrementalParser::new();
    let mut slices = 0usize;
    let sliced = loop {
        slices += 1;
        assert!(slices < 10_000, "分片解析应在有限片数内完成");
        match parser.parse_slice(
            &language,
            &snapshot,
            None,
            None,
            &cancellation,
            Duration::from_nanos(1),
        ) {
            Ok(tree) => break tree,
            Err(ParseError::BudgetExhausted) => continue,
            Err(error) => panic!("分片解析意外失败：{error:?}"),
        }
    };
    assert!(slices > 1, "1ns 预算应产生多次分片，实际 {slices} 片");
    assert_eq!(single.changed_ranges(&sliced).count(), 0);

    // 取消后立即中止 + 越界范围显式报告 Setup 错误
    let small = Buffer::from_text(
        "fn main() { let value = 1; }\n".to_owned(),
        BufferConfig::default(),
    )
    .unwrap();
    let small_snap = small.snapshot();
    let cancel = ParseCancellation::default();
    let mut parser = IncrementalParser::new();
    let _ = parser.parse_slice(
        &language,
        &small_snap,
        None,
        None,
        &cancel,
        Duration::from_nanos(1),
    );
    cancel.cancel();
    assert!(matches!(
        parser.parse_slice(
            &language,
            &small_snap,
            None,
            None,
            &cancel,
            Duration::from_nanos(1)
        ),
        Err(ParseError::Cancelled)
    ));

    let out_of_bounds = 0..small_snap.len_bytes().get() + 1;
    let fresh_cancel = ParseCancellation::default();
    assert!(matches!(
        IncrementalParser::new().parse_slice(
            &language,
            &small_snap,
            None,
            Some(out_of_bounds),
            &fresh_cancel,
            Duration::from_secs(1),
        ),
        Err(ParseError::Setup(_))
    ));
}
