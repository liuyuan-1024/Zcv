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

const COMMON_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &[],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &[],
    },
];

const DEFAULT_INPUT_FOLLOWERS: &str = ";:.,=}])>";
const BIBTEX_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
];
const SHELL_INPUT_FOLLOWERS: &str = "}])";
const JSON_INPUT_FOLLOWERS: &str = ",]}";
const HTML_INPUT_FOLLOWERS: &str = ">})";

const RUST_LINE_COMMENTS: &[&str] = &["// ", "/// ", "//! "];
const SCRIPT_LINE_COMMENTS: &[&str] = &["// "];
const HASH_LINE_COMMENTS: &[&str] = &["# "];
const BATCH_LINE_COMMENTS: &[&str] = &["REM ", ":: "];
const C_LINE_COMMENTS: &[&str] = &["// "];
const CPP_LINE_COMMENTS: &[&str] = &["// ", "/// ", "//! "];
const JSON_LINE_COMMENTS: &[&str] = &["// "];

const RUST_BLOCK_COMMENT: BlockCommentConfig = BlockCommentConfig {
    start: "/*",
    prefix: "* ",
    end: "*/",
    tab_size: 1,
};
const SCRIPT_BLOCK_COMMENT: BlockCommentConfig = BlockCommentConfig {
    start: "/*",
    prefix: "* ",
    end: "*/",
    tab_size: 1,
};
const SCRIPT_DOC_COMMENT: BlockCommentConfig = BlockCommentConfig {
    start: "/**",
    prefix: "* ",
    end: "*/",
    tab_size: 1,
};
const MARKDOWN_BLOCK_COMMENT: BlockCommentConfig = BlockCommentConfig {
    start: "<!--",
    prefix: "",
    end: "-->",
    tab_size: 1,
};
const PYTHON_BLOCK_COMMENT: BlockCommentConfig = BlockCommentConfig {
    start: "\"\"\"",
    prefix: "",
    end: "\"\"\"",
    tab_size: 1,
};
const C_BLOCK_COMMENT: BlockCommentConfig = BlockCommentConfig {
    start: "/*",
    prefix: "",
    end: "*/",
    tab_size: 1,
};
const C_DOC_COMMENT: BlockCommentConfig = BlockCommentConfig {
    start: "/*",
    prefix: "* ",
    end: "*/",
    tab_size: 1,
};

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
    block_comment: Some(RUST_BLOCK_COMMENT),
    documentation_comment: Some(RUST_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const SCRIPT_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: SCRIPT_LINE_COMMENTS,
    block_comment: Some(SCRIPT_BLOCK_COMMENT),
    documentation_comment: Some(SCRIPT_DOC_COMMENT),
    ..LanguageInputConfig::empty()
};
const JSX_INPUT: LanguageInputConfig = LanguageInputConfig {
    element_block_comment: Some(BlockCommentConfig {
        start: "{/*",
        prefix: "",
        end: "*/}",
        tab_size: 1,
    }),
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
    block_comment: Some(BlockCommentConfig {
        start: "<#",
        prefix: "",
        end: "#>",
        tab_size: 0,
    }),
    ..LanguageInputConfig::empty()
};
const BATCH_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: BATCH_LINE_COMMENTS,
    ..LanguageInputConfig::empty()
};
const JSON_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: JSON_LINE_COMMENTS,
    ..LanguageInputConfig::empty()
};
const PYTHON_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: HASH_LINE_COMMENTS,
    block_comment: Some(PYTHON_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const C_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: C_LINE_COMMENTS,
    block_comment: Some(C_BLOCK_COMMENT),
    documentation_comment: Some(C_DOC_COMMENT),
    ..LanguageInputConfig::empty()
};
const CPP_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: CPP_LINE_COMMENTS,
    block_comment: Some(C_BLOCK_COMMENT),
    documentation_comment: Some(C_DOC_COMMENT),
    ..LanguageInputConfig::empty()
};
const GO_INPUT: LanguageInputConfig = LanguageInputConfig {
    line_comments: SCRIPT_LINE_COMMENTS,
    block_comment: Some(C_BLOCK_COMMENT),
    documentation_comment: Some(C_DOC_COMMENT),
    ..LanguageInputConfig::empty()
};
const CSS_INPUT: LanguageInputConfig = LanguageInputConfig {
    block_comment: Some(SCRIPT_BLOCK_COMMENT),
    ..LanguageInputConfig::empty()
};
const HTML_BLOCK_COMMENT: BlockCommentConfig = BlockCommentConfig {
    start: "<!--",
    prefix: "",
    end: "-->",
    tab_size: 0,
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
    open_tag_node_name: "jsx_opening_element",
    close_tag_node_name: "jsx_closing_element",
    jsx_element_node_name: "jsx_element",
    tag_name_node_name: "identifier",
    tag_name_node_alternates: &["member_expression"],
};

const RUST_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "r###\"",
        end: "\"###",
        close: true,
        surround: true,
        newline: true,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "r##\"",
        end: "\"##",
        close: true,
        surround: true,
        newline: true,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "r#\"",
        end: "\"#",
        close: true,
        surround: true,
        newline: true,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "<",
        end: ">",
        close: false,
        surround: true,
        newline: true,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "`",
        end: "`",
        close: false,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "/*",
        end: " */",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
];

const SCRIPT_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "<",
        end: ">",
        close: false,
        surround: true,
        newline: true,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "`",
        end: "`",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "/*",
        end: " */",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
];

const TS_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "<",
        end: ">",
        close: false,
        surround: true,
        newline: true,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "`",
        end: "`",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "/*",
        end: " */",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
];

const C_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "`",
        end: "`",
        close: false,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "/*",
        end: " */",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
];

const CPP_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "`",
        end: "`",
        close: false,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "/*",
        end: " */",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
];

const GO_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "`",
        end: "`",
        close: true,
        surround: true,
        newline: false,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "/*",
        end: " */",
        close: true,
        surround: true,
        newline: false,
        not_in: &["comment", "string"],
    },
];

const PYTHON_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "f\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "f'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "b\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "b'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "u\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "u'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "r\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "r'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "rb\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "rb'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "t\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "t'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "\"\"\"",
        end: "\"\"\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "'''",
        end: "'''",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
];

const SHELL_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: false,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "do",
        end: "done",
        close: false,
        surround: true,
        newline: true,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "then",
        end: "fi",
        close: false,
        surround: true,
        newline: true,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "then",
        end: "else",
        close: false,
        surround: true,
        newline: true,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "then",
        end: "elif",
        close: false,
        surround: true,
        newline: true,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "in",
        end: "esac",
        close: false,
        surround: true,
        newline: true,
        not_in: &["comment", "string"],
    },
];

const POWERSHELL_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
];

const BATCH_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
];

const JSON_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: false,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
];

const YAML_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string"],
    },
];

const CSS_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: true,
        surround: true,
        newline: false,
        not_in: &["string", "comment"],
    },
];

const HTML_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: true,
        surround: true,
        newline: false,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "<",
        end: ">",
        close: false,
        surround: true,
        newline: true,
        not_in: &["comment", "string"],
    },
    AutoClosePair {
        start: "!--",
        end: " --",
        close: true,
        surround: true,
        newline: false,
        not_in: &["comment", "string"],
    },
];

const MARKDOWN_PAIRS: &[AutoClosePair] = &[
    AutoClosePair {
        start: "{",
        end: "}",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "[",
        end: "]",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "(",
        end: ")",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "<",
        end: ">",
        close: true,
        surround: true,
        newline: true,
        not_in: &[],
    },
    AutoClosePair {
        start: "\"",
        end: "\"",
        close: false,
        surround: true,
        newline: false,
        not_in: &[],
    },
    AutoClosePair {
        start: "'",
        end: "'",
        close: false,
        surround: true,
        newline: false,
        not_in: &[],
    },
    AutoClosePair {
        start: "`",
        end: "`",
        close: false,
        surround: true,
        newline: false,
        not_in: &[],
    },
    AutoClosePair {
        start: "*",
        end: "*",
        close: false,
        surround: true,
        newline: false,
        not_in: &[],
    },
    AutoClosePair {
        start: "~",
        end: "~",
        close: false,
        surround: true,
        newline: false,
        not_in: &[],
    },
];

/// 所有内置语言规格。
///
/// 新增语言时在此登记一个完整规格；
/// 每门文件语言在 `queries/<language>/` 独立提供结构查询。
pub(crate) fn builtin_languages() -> Vec<LanguageSpec> {
    vec![
        LanguageSpec::tree_sitter(
            "Rust",
            LanguageMatcher {
                suffixes: &["rs", "rlib"],
                first_line_pattern: None,
            },
            "rust",
            "rust",
            None,
            RUST_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(RUST_INPUT),
        LanguageSpec::tree_sitter(
            "C",
            LanguageMatcher {
                suffixes: &["c"],
                first_line_pattern: None,
            },
            "c",
            "c",
            None,
            C_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(C_INPUT),
        LanguageSpec::tree_sitter(
            "C++",
            LanguageMatcher {
                suffixes: &[
                    "cc", "ccm", "hh", "cpp", "cppm", "h", "hpp", "cxx", "cxxm", "hxx", "c++",
                    "c++m", "h++", "hip", "ipp", "inl", "ino", "ixx", "cu", "cuh",
                ],
                first_line_pattern: first_line(r"^//.*-\*-\s*C\+\+\s*-\*-"),
            },
            "cpp",
            "cpp",
            None,
            CPP_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(CPP_INPUT),
        LanguageSpec::tree_sitter(
            "Go",
            LanguageMatcher {
                suffixes: &["go"],
                first_line_pattern: first_line(r"^//.*\bgo run\b"),
            },
            "go",
            "go",
            Some("golang"),
            GO_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(GO_INPUT),
        LanguageSpec::tree_sitter(
            "Python",
            LanguageMatcher {
                suffixes: &["py", "pyw", "pyx"],
                first_line_pattern: first_line(
                    r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?python[\d.]*",
                ),
            },
            "python",
            "python",
            None,
            PYTHON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(PYTHON_INPUT),
        LanguageSpec::tree_sitter(
            "JavaScript",
            LanguageMatcher {
                suffixes: &["js", "mjs", "cjs"],
                first_line_pattern: first_line(
                    r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?(?:node|bun|deno)",
                ),
            },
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
            LanguageMatcher {
                suffixes: &["jsx"],
                first_line_pattern: None,
            },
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
            LanguageMatcher {
                suffixes: &["ts", "mts", "cts"],
                first_line_pattern: None,
            },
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
            LanguageMatcher {
                suffixes: &["tsx"],
                first_line_pattern: None,
            },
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
            LanguageMatcher {
                suffixes: &["java"],
                first_line_pattern: None,
            },
            "java",
            "java",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "Shell",
            LanguageMatcher {
                suffixes: &["sh", "bash", "zsh", "ksh"],
                first_line_pattern: first_line(
                    r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?(?:bash|sh|zsh|ksh|dash)",
                ),
            },
            "bash",
            "bash",
            None,
            SHELL_PAIRS,
            SHELL_INPUT_FOLLOWERS,
        )
        .with_input(HASH_INPUT),
        LanguageSpec::tree_sitter(
            "PowerShell",
            LanguageMatcher {
                suffixes: &["ps1", "psm1", "psd1"],
                first_line_pattern: first_line(r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?pwsh(?:\s|$)"),
            },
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
            LanguageMatcher {
                suffixes: &["bat", "cmd"],
                first_line_pattern: None,
            },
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
            LanguageMatcher {
                suffixes: &["lua"],
                first_line_pattern: first_line(
                    r"^#!\s*(?:/usr/bin/|/bin/|/usr/local/bin/)?(?:env\s+)?lua[\d.]*",
                ),
            },
            "lua",
            "lua",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "SQL",
            LanguageMatcher {
                suffixes: &["sql"],
                first_line_pattern: None,
            },
            "sql",
            "sql",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "TOML",
            LanguageMatcher {
                suffixes: &["toml"],
                first_line_pattern: None,
            },
            "toml",
            "toml",
            None,
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(HASH_INPUT),
        LanguageSpec::tree_sitter(
            "JSON",
            LanguageMatcher {
                suffixes: &["json", "jsonc"],
                first_line_pattern: None,
            },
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
            LanguageMatcher {
                suffixes: &["yaml", "yml"],
                first_line_pattern: None,
            },
            "yaml",
            "yaml",
            None,
            YAML_PAIRS,
            JSON_INPUT_FOLLOWERS,
        )
        .with_input(HASH_INPUT),
        LanguageSpec::tree_sitter(
            "LaTeX",
            LanguageMatcher {
                suffixes: &["tex"],
                first_line_pattern: None,
            },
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
            LanguageMatcher {
                suffixes: &["bib"],
                first_line_pattern: None,
            },
            "bibtex",
            "bibtex",
            None,
            BIBTEX_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "Markdown",
            LanguageMatcher {
                suffixes: &["md", "markdown"],
                first_line_pattern: None,
            },
            "markdown",
            "markdown",
            None,
            MARKDOWN_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(MARKDOWN_INPUT),
        LanguageSpec::tree_sitter(
            "Markdown Inline",
            LanguageMatcher {
                suffixes: &[],
                first_line_pattern: None,
            },
            "markdown_inline",
            "markdown_inline",
            Some("markdown_inline"),
            COMMON_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        ),
        LanguageSpec::tree_sitter(
            "HTML",
            LanguageMatcher {
                suffixes: &["html", "htm", "xhtml"],
                first_line_pattern: None,
            },
            "html",
            "html",
            None,
            HTML_PAIRS,
            HTML_INPUT_FOLLOWERS,
        )
        .with_input(HTML_INPUT),
        LanguageSpec::tree_sitter(
            "CSS",
            LanguageMatcher {
                suffixes: &["css", "scss", "less", "sass"],
                first_line_pattern: None,
            },
            "css",
            "css",
            None,
            CSS_PAIRS,
            DEFAULT_INPUT_FOLLOWERS,
        )
        .with_input(CSS_INPUT)
        .with_word_characters("#"),
        LanguageSpec::plain_text(
            "纯文本",
            LanguageMatcher {
                suffixes: &["txt", "text"],
                first_line_pattern: None,
            },
        ),
    ]
}
