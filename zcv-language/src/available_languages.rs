//! 内置语言规格。
//!
//! 每门 Tree-sitter 语言在一个规格中声明识别规则、grammar、全部查询源和输入配置。
//! 可直接识别文件的语言必须提供高亮、括号、缩进和折叠查询；
//! 注入查询只在语言存在真实嵌套语义时提供。

use crate::{
    AutoClosePair, BlockCommentConfig, JsxTagAutoCloseConfig, LanguageInputConfig,
    OrderedListConfig, TaskListConfig,
    registry::{LanguageMatcher, LanguageSpec},
};

/// 首行识别模式。
///
/// 内置模式静态正确，编译失败直接终止初始化。
fn first_line(pattern: &'static str) -> Option<regex::Regex> {
    Some(regex::Regex::new(pattern).expect("内置首行模式应有效"))
}

const NOT_IN_STRING: &[&str] = &["string"];
const NOT_IN_STR_COMMENT: &[&str] = &["string", "comment"];
const NOT_IN_COMMENT_STR: &[&str] = &["comment", "string"];

const fn pair(
    start: &'static str,
    end: &'static str,
    close: bool,
    newline: bool,
    not_in: &'static [&'static str],
) -> AutoClosePair {
    AutoClosePair {
        start,
        end,
        close,
        surround: true,
        newline,
        not_in,
    }
}

const fn block_comment(
    start: &'static str,
    prefix: &'static str,
    end: &'static str,
    tab_size: usize,
) -> BlockCommentConfig {
    BlockCommentConfig {
        start,
        prefix,
        end,
        tab_size,
    }
}

const DEFAULT_INPUT_FOLLOWERS: &str = ";:.,=}])>";
const SHELL_INPUT_FOLLOWERS: &str = "}])";
const JSON_INPUT_FOLLOWERS: &str = ",]}";
const HTML_INPUT_FOLLOWERS: &str = ">})";

const RUST_LINE_COMMENTS: &[&str] = &["// ", "/// ", "//! "];
const SLASH_LINE_COMMENTS: &[&str] = &["// "];
const HASH_LINE_COMMENTS: &[&str] = &["# "];
const BATCH_LINE_COMMENTS: &[&str] = &["REM ", ":: "];

const STAR_BLOCK_COMMENT: BlockCommentConfig = block_comment("/*", "* ", "*/", 1);
const DOC_BLOCK_COMMENT: BlockCommentConfig = block_comment("/**", "* ", "*/", 1);
const PLAIN_C_BLOCK_COMMENT: BlockCommentConfig = block_comment("/*", "", "*/", 1);
const MARKDOWN_BLOCK_COMMENT: BlockCommentConfig = block_comment("<!--", "", "-->", 1);
const HTML_BLOCK_COMMENT: BlockCommentConfig = block_comment("<!--", "", "-->", 0);
const PYTHON_BLOCK_COMMENT: BlockCommentConfig = block_comment("\"\"\"", "", "\"\"\"", 1);

const MARKDOWN_UNORDERED_LISTS: &[&str] = &["- ", "* ", "+ "];
const MARKDOWN_ORDERED_LISTS: &[OrderedListConfig] = &[OrderedListConfig {
    pattern: r"(\d+)\. ",
    format: "{1}. ",
}];
const MARKDOWN_TASK_LIST: TaskListConfig = TaskListConfig {
    prefixes: &["- [ ] ", "- [x] ", "- [X] "],
    continuation: "- [ ] ",
};

const RUST_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: RUST_LINE_COMMENTS,
    block_comment: Some(STAR_BLOCK_COMMENT),
    documentation_comment: Some(STAR_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const SCRIPT_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: SLASH_LINE_COMMENTS,
    block_comment: Some(STAR_BLOCK_COMMENT),
    documentation_comment: Some(DOC_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const JSX_INPUT: LanguageInputConfig = LanguageInputConfig {
    element_block_comment: Some(block_comment("{/*", "", "*/}", 1)),
    ..SCRIPT_INPUT
};
const MARKDOWN_INPUT: LanguageInputConfig = LanguageInputConfig {
    block_comment: Some(MARKDOWN_BLOCK_COMMENT),
    unordered_list: MARKDOWN_UNORDERED_LISTS,
    ordered_list: MARKDOWN_ORDERED_LISTS,
    task_list: Some(MARKDOWN_TASK_LIST),
    ..LanguageInputConfig::empty()
};
const HASH_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: HASH_LINE_COMMENTS,
    ..LanguageInputConfig::empty()
};
const POWERSHELL_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: HASH_LINE_COMMENTS,
    block_comment: Some(block_comment("<#", "", "#>", 0)),
    ..LanguageInputConfig::empty()
};
const BATCH_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: BATCH_LINE_COMMENTS,
    ..LanguageInputConfig::empty()
};
const JSON_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: SLASH_LINE_COMMENTS,
    ..LanguageInputConfig::empty()
};
const PYTHON_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: HASH_LINE_COMMENTS,
    block_comment: Some(PYTHON_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const C_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: SLASH_LINE_COMMENTS,
    block_comment: Some(PLAIN_C_BLOCK_COMMENT),
    documentation_comment: Some(STAR_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const CPP_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: RUST_LINE_COMMENTS,
    block_comment: Some(PLAIN_C_BLOCK_COMMENT),
    documentation_comment: Some(STAR_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const CSS_INPUT: LanguageInputConfig = LanguageInputConfig {
    block_comment: Some(STAR_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const HTML_INPUT: LanguageInputConfig = LanguageInputConfig {
    block_comment: Some(HTML_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};

/// JavaScript 与 JSX 的标签自动闭合节点配置（对齐 `javascript/config.toml`）。
const JAVASCRIPT_JSX_TAG_AUTO_CLOSE: JsxTagAutoCloseConfig = JsxTagAutoCloseConfig {
    open_tag_node_name: "jsx_opening_element",
    close_tag_node_name: "jsx_closing_element",
    jsx_element_node_name: "jsx_element",
    tag_name_node_name: "identifier",
    tag_name_node_alternates: &[],
};

/// TSX 的标签自动闭合节点配置；成员表达式标签名需要额外种类（对齐 `tsx/config.toml`）。
const TSX_JSX_TAG_AUTO_CLOSE: JsxTagAutoCloseConfig = JsxTagAutoCloseConfig {
    tag_name_node_alternates: &["member_expression"],
    ..JAVASCRIPT_JSX_TAG_AUTO_CLOSE
};

const COMMON_PAIRS: &[AutoClosePair] = &[
    pair("(", ")", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("{", "}", true, true, &[]),
    pair("\"", "\"", true, false, &[]),
    pair("'", "'", true, false, &[]),
];

const BIBTEX_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("(", ")", true, true, NOT_IN_STRING),
    pair("\"", "\"", true, false, NOT_IN_STRING),
];

const RUST_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("r###\"", "\"###", true, true, NOT_IN_STR_COMMENT),
    pair("r##\"", "\"##", true, true, NOT_IN_STR_COMMENT),
    pair("r#\"", "\"#", true, true, NOT_IN_STR_COMMENT),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("<", ">", false, true, NOT_IN_STR_COMMENT),
    pair("\"", "\"", true, false, NOT_IN_STRING),
    pair("`", "`", false, false, NOT_IN_STRING),
    pair("/*", " */", true, false, NOT_IN_STR_COMMENT),
];

const SCRIPT_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("<", ">", false, true, NOT_IN_STR_COMMENT),
    pair("\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("`", "`", true, false, NOT_IN_STR_COMMENT),
    pair("/*", " */", true, false, NOT_IN_STR_COMMENT),
];

const TS_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("<", ">", false, true, NOT_IN_STR_COMMENT),
    pair("\"", "\"", true, false, NOT_IN_STRING),
    pair("'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("`", "`", true, false, NOT_IN_STRING),
    pair("/*", " */", true, false, NOT_IN_STR_COMMENT),
];

const C_LIKE_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_STRING),
    pair("`", "`", false, false, NOT_IN_STRING),
    pair("'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("/*", " */", true, false, NOT_IN_STR_COMMENT),
];

const GO_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_COMMENT_STR),
    pair("'", "'", true, false, NOT_IN_COMMENT_STR),
    pair("`", "`", true, false, NOT_IN_COMMENT_STR),
    pair("/*", " */", true, false, NOT_IN_COMMENT_STR),
];

const PYTHON_PAIRS: &[AutoClosePair] = &[
    pair("f\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("f'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("b\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("b'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("u\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("u'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("r\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("r'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("rb\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("rb'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("t\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("t'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("\"\"\"", "\"\"\"", true, false, NOT_IN_STRING),
    pair("'''", "'''", true, false, NOT_IN_STRING),
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_STRING),
    pair("'", "'", true, false, NOT_IN_STRING),
];

const SHELL_PAIRS: &[AutoClosePair] = &[
    pair("[", "]", true, false, &[]),
    pair("(", ")", true, true, &[]),
    pair("{", "}", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_COMMENT_STR),
    pair("'", "'", true, false, NOT_IN_STR_COMMENT),
    pair("do", "done", false, true, NOT_IN_COMMENT_STR),
    pair("then", "fi", false, true, NOT_IN_COMMENT_STR),
    pair("then", "else", false, true, NOT_IN_COMMENT_STR),
    pair("then", "elif", false, true, NOT_IN_COMMENT_STR),
    pair("in", "esac", false, true, NOT_IN_COMMENT_STR),
];

const POWERSHELL_PAIRS: &[AutoClosePair] = &[
    pair("(", ")", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("{", "}", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("'", "'", true, false, NOT_IN_STR_COMMENT),
];

const BATCH_PAIRS: &[AutoClosePair] = &[
    pair("(", ")", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_STR_COMMENT),
];

const JSON_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, false, &[]),
    pair("\"", "\"", true, false, NOT_IN_STRING),
];

const YAML_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_STRING),
    pair("'", "'", true, false, NOT_IN_STRING),
];

const CSS_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_STR_COMMENT),
    pair("'", "'", true, false, NOT_IN_STR_COMMENT),
];

const HTML_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("\"", "\"", true, false, NOT_IN_COMMENT_STR),
    pair("<", ">", false, true, NOT_IN_COMMENT_STR),
    pair("!--", " --", true, false, NOT_IN_COMMENT_STR),
];

const MARKDOWN_PAIRS: &[AutoClosePair] = &[
    pair("{", "}", true, true, &[]),
    pair("[", "]", true, true, &[]),
    pair("(", ")", true, true, &[]),
    pair("<", ">", true, true, &[]),
    pair("\"", "\"", false, false, &[]),
    pair("'", "'", false, false, &[]),
    pair("`", "`", false, false, &[]),
    pair("*", "*", false, false, &[]),
    pair("~", "~", false, false, &[]),
];

fn matcher(
    suffixes: &'static [&'static str],
    first_line_pattern: Option<&'static str>,
) -> LanguageMatcher {
    LanguageMatcher {
        suffixes,
        first_line_pattern: first_line_pattern.and_then(first_line),
    }
}

/// 所有内置语言规格。
///
/// 新增语言时在此登记一个完整规格；
/// 每门文件语言在 `queries/<language>/` 独立提供结构查询。
pub(crate) fn builtin_languages() -> Vec<LanguageSpec> {
    vec![
        LanguageSpec::tree_sitter(
            "Rust",
            matcher(&["rs", "rlib"], None),
            "rust",
            "rust",
            None,
            RUST_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(RUST_INPUT),
        LanguageSpec::tree_sitter(
            "C",
            matcher(&["c"], None),
            "c",
            "c",
            None,
            C_LIKE_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(C_INPUT),
        LanguageSpec::tree_sitter(
            "C++",
            matcher(
                &[
                    "cc", "ccm", "hh", "cpp", "cppm", "h", "hpp", "cxx", "cxxm", "hxx", "c++",
                    "c++m", "h++", "hip", "ipp", "inl", "ino", "ixx", "cu", "cuh",
                ],
                Some(r"^//.*-\*-\s*C\+\+\s*-\*-"),
            ),
            "cpp",
            "cpp",
            None,
            C_LIKE_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(CPP_INPUT),
        LanguageSpec::tree_sitter(
            "Go",
            matcher(&["go"], Some(r"^//.*\bgo run\b")),
            "go",
            "go",
            Some("golang"),
            GO_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(C_INPUT),
        LanguageSpec::tree_sitter(
            "Python",
            matcher(
                &["py", "pyw", "pyx"],
                Some(r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?python[\d.]*"),
            ),
            "python",
            "python",
            None,
            PYTHON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(PYTHON_INPUT),
        LanguageSpec::tree_sitter(
            "JavaScript",
            matcher(
                &["js", "mjs", "cjs"],
                Some(r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?(?:node|bun|deno)"),
            ),
            "tsx",
            "javascript",
            None,
            SCRIPT_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(SCRIPT_INPUT)
        .with_word_characters("$#")
        .with_word_character_overrides(&[("string", "."), ("comment", "-")])
        .with_jsx_tag_auto_close(JAVASCRIPT_JSX_TAG_AUTO_CLOSE),
        LanguageSpec::tree_sitter(
            "JSX",
            matcher(&["jsx"], None),
            "tsx",
            "jsx",
            None,
            SCRIPT_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(JSX_INPUT)
        .with_word_characters("$#")
        .with_word_character_overrides(&[("string", "."), ("comment", "-")])
        .with_jsx_tag_auto_close(JAVASCRIPT_JSX_TAG_AUTO_CLOSE),
        LanguageSpec::tree_sitter(
            "TypeScript",
            matcher(&["ts", "mts", "cts"], None),
            "typescript",
            "typescript",
            None,
            TS_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(SCRIPT_INPUT)
        .with_word_characters("$#"),
        LanguageSpec::tree_sitter(
            "TSX",
            matcher(&["tsx"], None),
            "tsx",
            "tsx",
            None,
            TS_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(JSX_INPUT)
        .with_word_characters("$#")
        .with_jsx_tag_auto_close(TSX_JSX_TAG_AUTO_CLOSE),
        LanguageSpec::tree_sitter(
            "Java",
            matcher(&["java"], None),
            "java",
            "java",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "Shell",
            matcher(
                &["sh", "bash", "zsh", "ksh"],
                Some(
                    r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?(?:bash|sh|zsh|ksh|dash)",
                ),
            ),
            "bash",
            "bash",
            None,
            SHELL_PAIRS,
            SHELL_INPUT_FOLLOWERS,
        )
        .with_input(HASH_INPUT),
        LanguageSpec::tree_sitter(
            "PowerShell",
            matcher(
                &["ps1", "psm1", "psd1"],
                Some(r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?pwsh(?:\s|$)"),
            ),
            "powershell",
            "powershell",
            Some("pwsh"),
            POWERSHELL_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(POWERSHELL_INPUT)
        .with_word_characters("$-"),
        LanguageSpec::tree_sitter(
            "Batch",
            matcher(&["bat", "cmd"], None),
            "batch",
            "batch",
            None,
            BATCH_PAIRS,
            SHELL_INPUT_FOLLOWERS,
        )
        .with_input(BATCH_INPUT)
        .with_word_characters("%!"),
        LanguageSpec::tree_sitter(
            "Lua",
            matcher(
                &["lua"],
                Some(r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?lua[\d.]*"),
            ),
            "lua",
            "lua",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "SQL",
            matcher(&["sql"], None),
            "sql",
            "sql",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "TOML",
            matcher(&["toml"], None),
            "toml",
            "toml",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(HASH_INPUT),
        LanguageSpec::tree_sitter(
            "JSON",
            matcher(&["json", "jsonc"], None),
            "json",
            "json",
            None,
            JSON_PAIRS,
            JSON_INPUT_FOLLOWERS,
        )
        .with_input(JSON_INPUT)
        .with_word_characters("#"),
        LanguageSpec::tree_sitter(
            "YAML",
            matcher(&["yaml", "yml"], None),
            "yaml",
            "yaml",
            None,
            YAML_PAIRS,
            JSON_INPUT_FOLLOWERS,
        )
        .with_input(HASH_INPUT),
        LanguageSpec::tree_sitter(
            "LaTeX",
            matcher(&["tex"], None),
            "latex",
            "latex",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(LanguageInputConfig {
            line_comments: &["% "],
            ..LanguageInputConfig::empty()
        }),
        LanguageSpec::tree_sitter(
            "BibTeX",
            matcher(&["bib"], None),
            "bibtex",
            "bibtex",
            None,
            BIBTEX_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "Markdown",
            matcher(&["md", "markdown"], None),
            "markdown",
            "markdown",
            None,
            MARKDOWN_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(MARKDOWN_INPUT),
        LanguageSpec::tree_sitter(
            "Markdown Inline",
            matcher(&[], None),
            "markdown_inline",
            "markdown_inline",
            Some("markdown_inline"),
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "HTML",
            matcher(&["html", "htm", "xhtml"], None),
            "html",
            "html",
            None,
            HTML_PAIRS,
            HTML_INPUT_FOLLOWERS,
        )
        .with_input(HTML_INPUT),
        LanguageSpec::tree_sitter(
            "CSS",
            matcher(&["css", "scss", "less", "sass"], None),
            "css",
            "css",
            None,
            CSS_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(CSS_INPUT)
        .with_word_characters("#"),
        LanguageSpec::plain_text("纯文本", matcher(&["txt", "text"], None)),
    ]
}
