use std::collections::HashSet;

use super::*;

fn test_registry() -> LanguageRegistry {
    LanguageRegistry::with_grammars(zcv_grammars::builtin_grammars(), zcv_grammars::query)
}

fn has_registered_grammar(registry: &LanguageRegistry, name: &str) -> bool {
    registry
        .grammars
        .read()
        .expect("grammar 注册表读锁不应中毒")
        .contains_key(name)
}

#[test]
fn detects_languages_by_suffix_and_first_line() {
    let registry = test_registry();
    for (path, expected) in [
        ("main.rs", "Rust"),
        ("view.tsx", "TSX"),
        ("settings.reference.jsonc", "JSON"),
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

    for (first_line, expected) in [
        ("#!/usr/bin/env bash", "Shell"),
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
fn unknown_files_fall_back_to_plain_text() {
    let registry = test_registry();
    for path in [
        "main.dart",
        "main.ex",
        "main.hs",
        "query.graphql",
        ".gitignore",
        "Makefile",
        "archive.unknown_ext",
        "notes.txt",
    ] {
        let language = registry.language_for_file(Path::new(path), None).unwrap();
        assert_eq!(language.name(), "纯文本", "{path} 应回落为纯文本");
        assert!(language.grammar().is_none());
        assert!(language.highlights().is_none());
    }
}

#[test]
fn javascript_family_compiles_declared_query_layers() {
    let registry = test_registry();
    for (path, expected_captures) in [
        ("view.jsx", &["variable", "tag.jsx"][..]),
        ("main.ts", &["variable", "type"][..]),
        ("view.tsx", &["variable", "tag.jsx", "type"][..]),
    ] {
        let language = registry.language_for_file(Path::new(path), None).unwrap();
        let captures = language.highlights().unwrap().capture_names();
        for capture in expected_captures {
            assert!(captures.contains(capture), "{path} 缺少 `{capture}`");
        }
        assert!(language.injections().is_some());
    }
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
                        "{} 必须声明 capture",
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
fn word_boundary_metadata_works_without_loading_grammars() {
    let registry = test_registry();
    let js_boundary = registry.word_boundary_for_file(Path::new("main.js"), None);
    let rust_boundary = registry.word_boundary_for_file(Path::new("main.rs"), None);
    assert!(js_boundary.is_identifier_continue('$') && js_boundary.is_identifier_continue('#'));
    assert!(!rust_boundary.is_identifier_continue('$'));
    assert!(
        registry
            .loaded_languages
            .lock()
            .expect("语言缓存锁不应中毒")
            .is_empty(),
        "纯元信息词边界查询不应触发语言装配或查询编译"
    );

    let js = registry
        .language_for_file(Path::new("main.js"), None)
        .unwrap();
    let rust = registry
        .language_for_file(Path::new("main.rs"), None)
        .unwrap();
    assert!(js.word_boundary().is_identifier_continue('$'));
    assert!(js.word_boundary().is_identifier_continue('#'));
    assert!(!rust.word_boundary().is_identifier_continue('$'));
    assert!(rust.word_boundary().is_identifier_continue('_'));
}

#[test]
fn registry_without_grammars_retains_metadata_and_reloads_when_grammar_registered() {
    let registry = LanguageRegistry::with_grammars([], zcv_grammars::query);
    let without = registry
        .language_for_file(Path::new("main.rs"), None)
        .unwrap();
    assert_eq!(without.name(), "Rust");
    assert!(without.grammar().is_none() && without.highlights().is_none());

    let (_, rust_loader) = zcv_grammars::builtin_grammars()
        .into_iter()
        .find(|(name, _)| *name == "rust")
        .expect("内置 grammar 清单应包含 rust");
    registry.register_static_grammar("rust", rust_loader);
    let with = registry
        .language_for_file(Path::new("main.rs"), None)
        .unwrap();
    assert_eq!(with.name(), "Rust");
    assert!(with.grammar().is_some() && with.highlights().is_some());
    assert!(!Arc::ptr_eq(&without, &with));
}
