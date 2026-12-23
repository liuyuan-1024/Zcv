//! 编译期内置静态 grammar 注册表。
//!
//! 将 `tree-sitter-*` crate 依赖集中在此模块，与 `available_languages` 中的语言元信息及 `.scm` 查询资产彻底解耦；
//! 非核心语言通过 Cargo feature 按需编译。

use crate::LanguageRegistry;

/// 注册当前构建启用的全部内置静态 grammar。
pub(crate) fn register_builtin_grammars(registry: &LanguageRegistry) {
    // 核心层：始终静态内置。
    registry.register_static_grammar("rust", || tree_sitter_rust::LANGUAGE.into());
    registry.register_static_grammar("python", || tree_sitter_python::LANGUAGE.into());
    registry.register_static_grammar("typescript", || {
        tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
    });
    registry.register_static_grammar("tsx", || tree_sitter_typescript::LANGUAGE_TSX.into());
    registry.register_static_grammar("toml", || tree_sitter_toml_ng::LANGUAGE.into());
    registry.register_static_grammar("json", || tree_sitter_json::LANGUAGE.into());
    registry.register_static_grammar("yaml", || tree_sitter_yaml::LANGUAGE.into());
    registry.register_static_grammar("markdown", || tree_sitter_md::LANGUAGE.into());
    registry.register_static_grammar("markdown_inline", || tree_sitter_md::INLINE_LANGUAGE.into());

    // 按需层：开发期可通过关闭默认特性跳过编译；阶段 2 将迁至平台原生动态库。
    #[cfg(feature = "lang-c")]
    registry.register_static_grammar("c", || tree_sitter_c::LANGUAGE.into());
    #[cfg(feature = "lang-cpp")]
    registry.register_static_grammar("cpp", || tree_sitter_cpp::LANGUAGE.into());
    #[cfg(feature = "lang-go")]
    registry.register_static_grammar("go", || tree_sitter_go::LANGUAGE.into());
    #[cfg(feature = "lang-java")]
    registry.register_static_grammar("java", || tree_sitter_java::LANGUAGE.into());
    #[cfg(feature = "lang-bash")]
    registry.register_static_grammar("bash", || tree_sitter_bash::LANGUAGE.into());
    #[cfg(feature = "lang-powershell")]
    registry.register_static_grammar("powershell", || tree_sitter_powershell::LANGUAGE.into());
    #[cfg(feature = "lang-batch")]
    registry.register_static_grammar("batch", || tree_sitter_batch::LANGUAGE.into());
    #[cfg(feature = "lang-lua")]
    registry.register_static_grammar("lua", || tree_sitter_lua::LANGUAGE.into());
    #[cfg(feature = "lang-sql")]
    registry.register_static_grammar("sql", || tree_sitter_sequel::LANGUAGE.into());
    #[cfg(feature = "lang-latex")]
    registry.register_static_grammar("latex", || tree_sitter_latex::LANGUAGE.into());
    #[cfg(feature = "lang-bibtex")]
    registry.register_static_grammar("bibtex", || tree_sitter_bibtex::LANGUAGE.into());
    #[cfg(feature = "lang-html")]
    registry.register_static_grammar("html", || tree_sitter_html::LANGUAGE.into());
    #[cfg(feature = "lang-css")]
    registry.register_static_grammar("css", || tree_sitter_css::LANGUAGE.into());
}
