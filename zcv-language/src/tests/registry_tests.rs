use std::collections::HashSet;

use super::*;

fn test_registry() -> LanguageRegistry {
    LanguageRegistry::with_grammars(zcv_grammars::builtin_grammars(), zcv_grammars::query)
}

#[test]
fn detects_rust_and_tsx_with_distinct_grammars() {
    let registry = test_registry();
    assert_eq!(
        registry
            .language_for_file(Path::new("main.rs"), None)
            .unwrap()
            .name(),
        "Rust"
    );
    assert_eq!(
        registry
            .language_for_file(Path::new("view.tsx"), None)
            .unwrap()
            .name(),
        "TSX"
    );
}

#[test]
fn jsonc_uses_json_language() {
    assert_eq!(
        test_registry()
            .language_for_file(Path::new("settings.reference.jsonc"), None)
            .unwrap()
            .name(),
        "JSON"
    );
}

#[test]
fn detects_baseline_languages_by_suffix() {
    let registry = test_registry();
    for (path, expected) in [
        ("main.c", "C"),
        ("main.cpp", "C++"),
        ("main.hpp", "C++"),
        ("main.go", "Go"),
        ("init.lua", "Lua"),
        ("query.sql", "SQL"),
        ("script.ps1", "PowerShell"),
        ("module.psm1", "PowerShell"),
        ("module.psd1", "PowerShell"),
        ("build.bat", "Batch"),
        ("build.cmd", "Batch"),
    ] {
        assert_eq!(
            registry
                .language_for_file(Path::new(path), None)
                .unwrap()
                .name(),
            expected,
            "{path} 应识别为 {expected}"
        );
    }
}

#[test]
fn detects_baseline_script_languages_from_first_line() {
    let registry = test_registry();
    for (first_line, expected) in [
        ("#!/usr/bin/env lua5.4", "Lua"),
        ("//usr/bin/env go run $0 $@; exit", "Go"),
        ("#!/usr/bin/env pwsh", "PowerShell"),
    ] {
        assert_eq!(
            registry
                .language_for_file(Path::new("script"), Some(first_line))
                .unwrap()
                .name(),
            expected,
            "`{first_line}` 应识别为 {expected}"
        );
    }
}

#[test]
fn reuses_loaded_language_and_compiled_queries() {
    let registry = test_registry();
    let first = registry
        .language_for_file(Path::new("main.rs"), None)
        .unwrap();
    let second = registry
        .language_for_file(Path::new("lib.rs"), None)
        .unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(Arc::ptr_eq(
        first.highlights().unwrap(),
        second.highlights().unwrap()
    ));
}

#[test]
fn detects_shell_from_shebang() {
    assert_eq!(
        test_registry()
            .language_for_file(Path::new("script"), Some("#!/usr/bin/env bash"))
            .unwrap()
            .name(),
        "Shell"
    );
}

#[test]
fn unknown_files_fall_back_to_plain_text() {
    let registry = test_registry();
    // 未支持的语言后缀也必须明确回落为纯文本，不能注册成缺少 grammar 的半支持语言。
    for path in ["main.dart", "main.ex", "main.hs", "query.graphql"] {
        let language = registry.language_for_file(Path::new(path), None).unwrap();
        assert_eq!(language.name(), "纯文本", "{path} 尚未提供完整语言规格");
        assert!(language.grammar().is_none());
    }

    // .gitignore 等无扩展名文件与未知后缀都以纯文本兜底，语言名始终可显示。
    assert_eq!(
        registry
            .language_for_file(Path::new(".gitignore"), None)
            .unwrap()
            .name(),
        "纯文本"
    );
    assert_eq!(
        registry
            .language_for_file(Path::new("Makefile"), None)
            .unwrap()
            .name(),
        "纯文本"
    );
    assert_eq!(
        registry
            .language_for_file(Path::new("archive.unknown_ext"), None)
            .unwrap()
            .name(),
        "纯文本"
    );
    // .txt 显式匹配 Plain Text；无语法树语言不产出高亮查询。
    let plain = registry
        .language_for_file(Path::new("notes.txt"), None)
        .unwrap();
    assert_eq!(plain.name(), "纯文本");
    assert!(plain.highlights().is_none(), "纯文本语言不应有高亮查询");
}

#[test]
fn javascript_family_compiles_declared_query_layers() {
    let registry = test_registry();
    let jsx = registry
        .language_for_file(Path::new("view.jsx"), None)
        .unwrap();
    assert!(
        jsx.highlights()
            .unwrap()
            .capture_names()
            .contains(&"variable")
    );
    assert!(
        jsx.highlights()
            .unwrap()
            .capture_names()
            .contains(&"tag.jsx")
    );
    assert!(jsx.injections().is_some());

    let typescript = registry
        .language_for_file(Path::new("main.ts"), None)
        .unwrap();
    assert!(
        typescript
            .highlights()
            .unwrap()
            .capture_names()
            .contains(&"variable")
    );
    assert!(
        typescript
            .highlights()
            .unwrap()
            .capture_names()
            .contains(&"type")
    );
    assert!(typescript.injections().is_some());

    let tsx = registry
        .language_for_file(Path::new("view.tsx"), None)
        .unwrap();
    assert!(
        tsx.highlights()
            .unwrap()
            .capture_names()
            .contains(&"variable")
    );
    assert!(
        tsx.highlights()
            .unwrap()
            .capture_names()
            .contains(&"tag.jsx")
    );
    assert!(tsx.highlights().unwrap().capture_names().contains(&"type"));
    assert!(tsx.injections().is_some());
}

fn has_registered_grammar(registry: &LanguageRegistry, name: &str) -> bool {
    registry
        .grammars
        .read()
        .expect("grammar 注册表读锁不应中毒")
        .contains_key(name)
}

#[test]
fn outline_queries_are_optional_and_use_the_declared_capture_contract() {
    let registry = test_registry();
    for (path, expected) in [
        ("main.rs", true),
        ("main.py", true),
        ("main.js", true),
        ("main.jsx", true),
        ("main.ts", true),
        ("main.tsx", true),
        ("main.go", false),
        ("main.c", false),
        ("main.cpp", false),
        ("README.md", true),
        ("main.tex", has_registered_grammar(&registry, "latex")),
        ("index.html", has_registered_grammar(&registry, "html")),
        ("notes.txt", false),
    ] {
        let language = registry.language_for_file(Path::new(path), None).unwrap();
        assert_eq!(
            language.outline().is_some(),
            expected,
            "{path} 大纲查询能力错误"
        );
        if let Some(query) = language.outline() {
            assert!(query.capture_names().iter().all(|name| {
                matches!(
                    *name,
                    "item" | "name" | "context" | "context.extra" | "annotation" | "open" | "close"
                )
            }));
        }
    }
}

#[test]
fn builtin_language_specs_are_complete_unique_and_reachable() {
    let registry = test_registry();
    let mut plain_text_count = 0;
    let mut names = HashSet::new();
    let mut suffixes = HashSet::new();
    for spec in &registry.languages {
        assert!(
            names.insert(spec.name.to_ascii_lowercase()),
            "语言名 `{}` 不能重复",
            spec.name
        );
        for suffix in spec.matcher.suffixes {
            assert!(
                suffixes.insert(suffix.to_ascii_lowercase()),
                "文件后缀 `{suffix}` 不能由多个语言规格声明"
            );
        }
        assert!(
            !spec.matcher.suffixes.is_empty()
                || spec.matcher.first_line_pattern.is_some()
                || spec.injection_alias.is_some(),
            "{} 必须能通过文件、首行或注入别名到达",
            spec.name
        );

        let language = registry.load(spec);
        match spec.support {
            LanguageSupport::PlainText => {
                plain_text_count += 1;
                assert!(language.grammar().is_none());
                assert!(language.highlights().is_none());
            }
            LanguageSupport::TreeSitter { grammar_name, .. } => {
                if has_registered_grammar(&registry, grammar_name) {
                    assert!(
                        language.grammar().is_some(),
                        "{} 必须加载 grammar",
                        spec.name
                    );
                    assert!(
                        language.highlights().is_some(),
                        "{} 必须加载高亮查询",
                        spec.name
                    );
                    assert!(
                        !language.capture_names().is_empty(),
                        "{} 的高亮查询必须声明 capture",
                        spec.name
                    );
                    if !spec.matcher.suffixes.is_empty()
                        || spec.matcher.first_line_pattern.is_some()
                    {
                        assert!(
                            language.brackets().is_some(),
                            "{} 必须提供括号查询",
                            spec.name
                        );
                        assert!(
                            language.indents().is_some(),
                            "{} 必须提供缩进查询",
                            spec.name
                        );
                        assert!(language.folds().is_some(), "{} 必须提供折叠查询", spec.name);
                    }
                } else {
                    assert!(
                        language.grammar().is_none(),
                        "未注册 grammar `{grammar_name}` 时 {} 不应构造语法树",
                        spec.name
                    );
                    assert!(language.highlights().is_none());
                }
            }
        }
    }
    assert_eq!(plain_text_count, 1, "注册表只能有一个纯文本兜底规格");
}

#[test]
fn languages_declare_their_extra_word_characters() {
    let registry = test_registry();
    let javascript = registry
        .language_for_file(Path::new("main.js"), None)
        .unwrap();
    assert!(
        javascript.word_boundary().is_identifier_continue('$'),
        "JavaScript 应把 $ 视为词字符"
    );
    assert!(
        javascript.word_boundary().is_identifier_continue('#'),
        "JavaScript 应把 # 视为词字符"
    );
    let rust = registry
        .language_for_file(Path::new("main.rs"), None)
        .unwrap();
    assert!(
        !rust.word_boundary().is_identifier_continue('$'),
        "Rust 不应把 $ 视为词字符"
    );
    assert!(
        rust.word_boundary().is_identifier_continue('_'),
        "下划线始终是词字符"
    );
}

#[test]
fn word_boundary_for_file_does_not_load_grammar_or_compile_queries() {
    let registry = test_registry();
    let js_boundary = registry.word_boundary_for_file(Path::new("main.js"), None);
    assert!(js_boundary.is_identifier_continue('$'));
    assert!(js_boundary.is_identifier_continue('#'));

    let rust_boundary = registry.word_boundary_for_file(Path::new("main.rs"), None);
    assert!(!rust_boundary.is_identifier_continue('$'));

    assert!(
        registry
            .loaded_languages
            .lock()
            .expect("语言缓存锁不应中毒")
            .is_empty(),
        "纯元信息词边界查询不应触发语言装配或查询编译"
    );
}

#[test]
fn registry_without_grammars_retains_metadata_and_reloads_when_grammar_registered() {
    let registry = LanguageRegistry::with_grammars([], zcv_grammars::query);
    let rust_without_grammar = registry
        .language_for_file(Path::new("main.rs"), None)
        .unwrap();
    assert_eq!(rust_without_grammar.name(), "Rust");
    assert!(rust_without_grammar.grammar().is_none());
    assert!(rust_without_grammar.highlights().is_none());

    let (_, rust_loader) = zcv_grammars::builtin_grammars()
        .into_iter()
        .find(|(name, _)| *name == "rust")
        .expect("内置 grammar 清单应包含 rust");
    registry.register_static_grammar("rust", rust_loader);
    let rust_with_grammar = registry
        .language_for_file(Path::new("main.rs"), None)
        .unwrap();
    assert_eq!(rust_with_grammar.name(), "Rust");
    assert!(rust_with_grammar.grammar().is_some());
    assert!(rust_with_grammar.highlights().is_some());
    assert!(!Arc::ptr_eq(&rust_without_grammar, &rust_with_grammar));
}
