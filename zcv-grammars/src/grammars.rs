//! 内置 Tree-sitter grammar 编译、查询资产与注册清单。
//!
//! 本 crate 不依赖任何 Zcv 内部 crate，集中拥有 20 个 `tree-sitter-*` 语法解析器与配套的 `.scm` 查询文件：
//! 核心 5 个 crate（6 个语法）始终编入；其余 15 个通过 Cargo feature 控制，供开发期精简编译。

mod queries;

pub use queries::query;

/// 单个内置静态 grammar 构造器。
pub(crate) type GrammarLoader = fn() -> tree_sitter::Language;

/// 返回当前构建启用的全部内置静态 grammar 构造器 `(grammar_name, loader)`。
pub fn builtin_grammars() -> Vec<(&'static str, GrammarLoader)> {
    vec![
        // 核心层：始终静态内置。
        ("rust", || tree_sitter_rust::LANGUAGE.into()),
        ("python", || tree_sitter_python::LANGUAGE.into()),
        ("toml", || tree_sitter_toml_ng::LANGUAGE.into()),
        ("json", || tree_sitter_json::LANGUAGE.into()),
        ("markdown", || tree_sitter_md::LANGUAGE.into()),
        ("markdown_inline", || tree_sitter_md::INLINE_LANGUAGE.into()),
        // 按需层：开发期可通过关闭默认特性跳过编译。
        #[cfg(feature = "lang-typescript")]
        ("typescript", || {
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
        }),
        #[cfg(feature = "lang-typescript")]
        ("tsx", || tree_sitter_typescript::LANGUAGE_TSX.into()),
        #[cfg(feature = "lang-yaml")]
        ("yaml", || tree_sitter_yaml::LANGUAGE.into()),
        #[cfg(feature = "lang-c")]
        ("c", || tree_sitter_c::LANGUAGE.into()),
        #[cfg(feature = "lang-cpp")]
        ("cpp", || tree_sitter_cpp::LANGUAGE.into()),
        #[cfg(feature = "lang-go")]
        ("go", || tree_sitter_go::LANGUAGE.into()),
        #[cfg(feature = "lang-java")]
        ("java", || tree_sitter_java::LANGUAGE.into()),
        #[cfg(feature = "lang-bash")]
        ("bash", || tree_sitter_bash::LANGUAGE.into()),
        #[cfg(feature = "lang-powershell")]
        ("powershell", || tree_sitter_powershell::LANGUAGE.into()),
        #[cfg(feature = "lang-batch")]
        ("batch", || tree_sitter_batch::LANGUAGE.into()),
        #[cfg(feature = "lang-lua")]
        ("lua", || tree_sitter_lua::LANGUAGE.into()),
        #[cfg(feature = "lang-sql")]
        ("sql", || tree_sitter_sequel::LANGUAGE.into()),
        #[cfg(feature = "lang-latex")]
        ("latex", || tree_sitter_latex::LANGUAGE.into()),
        #[cfg(feature = "lang-bibtex")]
        ("bibtex", || tree_sitter_bibtex::LANGUAGE.into()),
        #[cfg(feature = "lang-html")]
        ("html", || tree_sitter_html::LANGUAGE.into()),
        #[cfg(feature = "lang-css")]
        ("css", || tree_sitter_css::LANGUAGE.into()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_grammars_have_compatible_abi_and_expected_count() {
        let grammars = builtin_grammars();
        let expected_count = if cfg!(feature = "all-grammars") {
            22
        } else {
            6
        };
        assert_eq!(grammars.len(), expected_count);
        for (name, loader) in grammars {
            let language = loader();
            let abi = language.abi_version();
            assert!(
                (tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION..=tree_sitter::LANGUAGE_VERSION)
                    .contains(&abi),
                "{name} ABI 版本 {abi} 不兼容（期望 {}..={}）",
                tree_sitter::MIN_COMPATIBLE_LANGUAGE_VERSION,
                tree_sitter::LANGUAGE_VERSION
            );
        }
    }
}
