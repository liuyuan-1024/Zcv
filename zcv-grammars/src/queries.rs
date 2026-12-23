//! 内置语言的 Tree-sitter 查询资产（`.scm`）。

/// 按语言查询目录名与查询文件名返回内置 `.scm` 源码。
pub fn query(language: &str, file: &str) -> Option<&'static str> {
    match (language, file) {
        ("bash", "brackets.scm") => Some(include_str!("../queries/bash/brackets.scm")),
        ("bash", "folds.scm") => Some(include_str!("../queries/bash/folds.scm")),
        ("bash", "highlights.scm") => Some(include_str!("../queries/bash/highlights.scm")),
        ("bash", "indents.scm") => Some(include_str!("../queries/bash/indents.scm")),
        ("bash", "overrides.scm") => Some(include_str!("../queries/bash/overrides.scm")),
        ("batch", "brackets.scm") => Some(include_str!("../queries/batch/brackets.scm")),
        ("batch", "folds.scm") => Some(include_str!("../queries/batch/folds.scm")),
        ("batch", "highlights.scm") => Some(include_str!("../queries/batch/highlights.scm")),
        ("batch", "indents.scm") => Some(include_str!("../queries/batch/indents.scm")),
        ("batch", "overrides.scm") => Some(include_str!("../queries/batch/overrides.scm")),
        ("bibtex", "brackets.scm") => Some(include_str!("../queries/bibtex/brackets.scm")),
        ("bibtex", "folds.scm") => Some(include_str!("../queries/bibtex/folds.scm")),
        ("bibtex", "highlights.scm") => Some(include_str!("../queries/bibtex/highlights.scm")),
        ("bibtex", "indents.scm") => Some(include_str!("../queries/bibtex/indents.scm")),
        ("bibtex", "overrides.scm") => Some(include_str!("../queries/bibtex/overrides.scm")),
        ("c", "brackets.scm") => Some(include_str!("../queries/c/brackets.scm")),
        ("c", "folds.scm") => Some(include_str!("../queries/c/folds.scm")),
        ("c", "highlights.scm") => Some(include_str!("../queries/c/highlights.scm")),
        ("c", "indents.scm") => Some(include_str!("../queries/c/indents.scm")),
        ("c", "injections.scm") => Some(include_str!("../queries/c/injections.scm")),
        ("c", "overrides.scm") => Some(include_str!("../queries/c/overrides.scm")),
        ("cpp", "brackets.scm") => Some(include_str!("../queries/cpp/brackets.scm")),
        ("cpp", "folds.scm") => Some(include_str!("../queries/cpp/folds.scm")),
        ("cpp", "highlights.scm") => Some(include_str!("../queries/cpp/highlights.scm")),
        ("cpp", "indents.scm") => Some(include_str!("../queries/cpp/indents.scm")),
        ("cpp", "injections.scm") => Some(include_str!("../queries/cpp/injections.scm")),
        ("cpp", "overrides.scm") => Some(include_str!("../queries/cpp/overrides.scm")),
        ("css", "brackets.scm") => Some(include_str!("../queries/css/brackets.scm")),
        ("css", "folds.scm") => Some(include_str!("../queries/css/folds.scm")),
        ("css", "highlights.scm") => Some(include_str!("../queries/css/highlights.scm")),
        ("css", "indents.scm") => Some(include_str!("../queries/css/indents.scm")),
        ("css", "overrides.scm") => Some(include_str!("../queries/css/overrides.scm")),
        ("go", "brackets.scm") => Some(include_str!("../queries/go/brackets.scm")),
        ("go", "folds.scm") => Some(include_str!("../queries/go/folds.scm")),
        ("go", "highlights.scm") => Some(include_str!("../queries/go/highlights.scm")),
        ("go", "indents.scm") => Some(include_str!("../queries/go/indents.scm")),
        ("go", "injections.scm") => Some(include_str!("../queries/go/injections.scm")),
        ("go", "overrides.scm") => Some(include_str!("../queries/go/overrides.scm")),
        ("html", "brackets.scm") => Some(include_str!("../queries/html/brackets.scm")),
        ("html", "folds.scm") => Some(include_str!("../queries/html/folds.scm")),
        ("html", "highlights.scm") => Some(include_str!("../queries/html/highlights.scm")),
        ("html", "indents.scm") => Some(include_str!("../queries/html/indents.scm")),
        ("html", "injections.scm") => Some(include_str!("../queries/html/injections.scm")),
        ("html", "outline.scm") => Some(include_str!("../queries/html/outline.scm")),
        ("html", "overrides.scm") => Some(include_str!("../queries/html/overrides.scm")),
        ("java", "brackets.scm") => Some(include_str!("../queries/java/brackets.scm")),
        ("java", "folds.scm") => Some(include_str!("../queries/java/folds.scm")),
        ("java", "highlights.scm") => Some(include_str!("../queries/java/highlights.scm")),
        ("java", "indents.scm") => Some(include_str!("../queries/java/indents.scm")),
        ("javascript", "brackets.scm") => Some(include_str!("../queries/javascript/brackets.scm")),
        ("javascript", "folds.scm") => Some(include_str!("../queries/javascript/folds.scm")),
        ("javascript", "highlights.scm") => {
            Some(include_str!("../queries/javascript/highlights.scm"))
        }
        ("javascript", "indents.scm") => Some(include_str!("../queries/javascript/indents.scm")),
        ("javascript", "injections.scm") => {
            Some(include_str!("../queries/javascript/injections.scm"))
        }
        ("javascript", "outline.scm") => Some(include_str!("../queries/javascript/outline.scm")),
        ("javascript", "overrides.scm") => {
            Some(include_str!("../queries/javascript/overrides.scm"))
        }
        ("json", "brackets.scm") => Some(include_str!("../queries/json/brackets.scm")),
        ("json", "folds.scm") => Some(include_str!("../queries/json/folds.scm")),
        ("json", "highlights.scm") => Some(include_str!("../queries/json/highlights.scm")),
        ("json", "indents.scm") => Some(include_str!("../queries/json/indents.scm")),
        ("json", "overrides.scm") => Some(include_str!("../queries/json/overrides.scm")),
        ("jsx", "brackets.scm") => Some(include_str!("../queries/jsx/brackets.scm")),
        ("jsx", "folds.scm") => Some(include_str!("../queries/jsx/folds.scm")),
        ("jsx", "indents.scm") => Some(include_str!("../queries/jsx/indents.scm")),
        ("jsx", "injections.scm") => Some(include_str!("../queries/jsx/injections.scm")),
        ("jsx", "outline.scm") => Some(include_str!("../queries/jsx/outline.scm")),
        ("jsx", "overrides.scm") => Some(include_str!("../queries/jsx/overrides.scm")),
        ("latex", "brackets.scm") => Some(include_str!("../queries/latex/brackets.scm")),
        ("latex", "folds.scm") => Some(include_str!("../queries/latex/folds.scm")),
        ("latex", "highlights.scm") => Some(include_str!("../queries/latex/highlights.scm")),
        ("latex", "indents.scm") => Some(include_str!("../queries/latex/indents.scm")),
        ("latex", "outline.scm") => Some(include_str!("../queries/latex/outline.scm")),
        ("lua", "brackets.scm") => Some(include_str!("../queries/lua/brackets.scm")),
        ("lua", "folds.scm") => Some(include_str!("../queries/lua/folds.scm")),
        ("lua", "highlights.scm") => Some(include_str!("../queries/lua/highlights.scm")),
        ("lua", "indents.scm") => Some(include_str!("../queries/lua/indents.scm")),
        ("lua", "injections.scm") => Some(include_str!("../queries/lua/injections.scm")),
        ("markdown", "brackets.scm") => Some(include_str!("../queries/markdown/brackets.scm")),
        ("markdown", "folds.scm") => Some(include_str!("../queries/markdown/folds.scm")),
        ("markdown", "highlights.scm") => Some(include_str!("../queries/markdown/highlights.scm")),
        ("markdown", "indents.scm") => Some(include_str!("../queries/markdown/indents.scm")),
        ("markdown", "injections.scm") => Some(include_str!("../queries/markdown/injections.scm")),
        ("markdown", "outline.scm") => Some(include_str!("../queries/markdown/outline.scm")),
        ("markdown_inline", "highlights.scm") => {
            Some(include_str!("../queries/markdown_inline/highlights.scm"))
        }
        ("markdown_inline", "injections.scm") => {
            Some(include_str!("../queries/markdown_inline/injections.scm"))
        }
        ("powershell", "brackets.scm") => Some(include_str!("../queries/powershell/brackets.scm")),
        ("powershell", "folds.scm") => Some(include_str!("../queries/powershell/folds.scm")),
        ("powershell", "highlights.scm") => {
            Some(include_str!("../queries/powershell/highlights.scm"))
        }
        ("powershell", "indents.scm") => Some(include_str!("../queries/powershell/indents.scm")),
        ("powershell", "overrides.scm") => {
            Some(include_str!("../queries/powershell/overrides.scm"))
        }
        ("python", "brackets.scm") => Some(include_str!("../queries/python/brackets.scm")),
        ("python", "folds.scm") => Some(include_str!("../queries/python/folds.scm")),
        ("python", "highlights.scm") => Some(include_str!("../queries/python/highlights.scm")),
        ("python", "indents.scm") => Some(include_str!("../queries/python/indents.scm")),
        ("python", "injections.scm") => Some(include_str!("../queries/python/injections.scm")),
        ("python", "outline.scm") => Some(include_str!("../queries/python/outline.scm")),
        ("python", "overrides.scm") => Some(include_str!("../queries/python/overrides.scm")),
        ("rust", "brackets.scm") => Some(include_str!("../queries/rust/brackets.scm")),
        ("rust", "folds.scm") => Some(include_str!("../queries/rust/folds.scm")),
        ("rust", "highlights.scm") => Some(include_str!("../queries/rust/highlights.scm")),
        ("rust", "indents.scm") => Some(include_str!("../queries/rust/indents.scm")),
        ("rust", "injections.scm") => Some(include_str!("../queries/rust/injections.scm")),
        ("rust", "outline.scm") => Some(include_str!("../queries/rust/outline.scm")),
        ("rust", "overrides.scm") => Some(include_str!("../queries/rust/overrides.scm")),
        ("sql", "brackets.scm") => Some(include_str!("../queries/sql/brackets.scm")),
        ("sql", "folds.scm") => Some(include_str!("../queries/sql/folds.scm")),
        ("sql", "highlights.scm") => Some(include_str!("../queries/sql/highlights.scm")),
        ("sql", "indents.scm") => Some(include_str!("../queries/sql/indents.scm")),
        ("toml", "brackets.scm") => Some(include_str!("../queries/toml/brackets.scm")),
        ("toml", "folds.scm") => Some(include_str!("../queries/toml/folds.scm")),
        ("toml", "highlights.scm") => Some(include_str!("../queries/toml/highlights.scm")),
        ("toml", "indents.scm") => Some(include_str!("../queries/toml/indents.scm")),
        ("tsx", "brackets.scm") => Some(include_str!("../queries/tsx/brackets.scm")),
        ("tsx", "folds.scm") => Some(include_str!("../queries/tsx/folds.scm")),
        ("tsx", "highlights.scm") => Some(include_str!("../queries/tsx/highlights.scm")),
        ("tsx", "indents.scm") => Some(include_str!("../queries/tsx/indents.scm")),
        ("tsx", "injections.scm") => Some(include_str!("../queries/tsx/injections.scm")),
        ("tsx", "outline.scm") => Some(include_str!("../queries/tsx/outline.scm")),
        ("tsx", "overrides.scm") => Some(include_str!("../queries/tsx/overrides.scm")),
        ("typescript", "brackets.scm") => Some(include_str!("../queries/typescript/brackets.scm")),
        ("typescript", "folds.scm") => Some(include_str!("../queries/typescript/folds.scm")),
        ("typescript", "highlights.scm") => {
            Some(include_str!("../queries/typescript/highlights.scm"))
        }
        ("typescript", "indents.scm") => Some(include_str!("../queries/typescript/indents.scm")),
        ("typescript", "injections.scm") => {
            Some(include_str!("../queries/typescript/injections.scm"))
        }
        ("typescript", "outline.scm") => Some(include_str!("../queries/typescript/outline.scm")),
        ("typescript", "overrides.scm") => {
            Some(include_str!("../queries/typescript/overrides.scm"))
        }
        ("yaml", "brackets.scm") => Some(include_str!("../queries/yaml/brackets.scm")),
        ("yaml", "folds.scm") => Some(include_str!("../queries/yaml/folds.scm")),
        ("yaml", "highlights.scm") => Some(include_str!("../queries/yaml/highlights.scm")),
        ("yaml", "indents.scm") => Some(include_str!("../queries/yaml/indents.scm")),
        ("yaml", "injections.scm") => Some(include_str!("../queries/yaml/injections.scm")),
        ("yaml", "overrides.scm") => Some(include_str!("../queries/yaml/overrides.scm")),
        ("jsx", "highlights.scm") => Some(include_str!("../queries/javascript/highlights.scm")),
        _ => None,
    }
}
