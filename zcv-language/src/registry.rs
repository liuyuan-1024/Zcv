//! 语言注册与查询。

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, RwLock},
};

use tree_sitter::Query;
use zcv_text::{BufferVersion, WordBoundaryPolicy};

use crate::{
    AutoClosePair, BlockCommentConfig, JsxTagAutoCloseConfig, LanguageInputConfig,
    OrderedListMatch, TaskListConfig,
    available_languages::{
        LanguageQuerySources, LanguageSpec, LanguageSupport as LanguageSupportSpec,
        builtin_languages,
    },
    builtin_grammars::register_builtin_grammars,
};

/// 一门已加载语言。
#[derive(Debug)]
pub struct Language {
    name: &'static str,
    syntax: LanguageSyntax,
    auto_close_pairs: &'static [AutoClosePair],
    autoclose_before: &'static str,
    input: LanguageInputConfig,
    ordered_lists: Box<[CompiledOrderedList]>,
    word_characters: &'static str,
    word_character_overrides: &'static [(&'static str, &'static str)],
    jsx_tag_auto_close: Option<JsxTagAutoCloseConfig>,
}

#[derive(Debug)]
struct CompiledOrderedList {
    regex: regex::Regex,
    format: &'static str,
}

#[derive(Debug)]
enum LanguageSyntax {
    /// 纯文本或当前未加载 grammar 的语言：保留语言元信息与输入政策，不创建语法树。
    NoGrammar,
    TreeSitter {
        grammar: tree_sitter::Language,
        queries: CompiledLanguageQueries,
        capture_names: Arc<[Arc<str>]>,
    },
}

#[derive(Debug)]
struct CompiledLanguageQueries {
    highlights: Arc<Query>,
    injections: Option<Arc<Query>>,
    brackets: Option<Arc<Query>>,
    indents: Option<Arc<Query>>,
    folds: Option<Arc<Query>>,
    outline: Option<Arc<Query>>,
    overrides: Option<Arc<Query>>,
}

/// 切换注释命令在当前语言作用域下使用的注释策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentTogglePolicy {
    /// 行注释：`prefix` 为切换时插入的默认前缀（如 `"// "`、`"# "`）；
    /// `protected_prefixes` 为该语言定义的多余行注释前缀（如 Rust/C++ 的 `"/// "`、`"//! "`），
    /// 若其中某前缀扩展了默认标记（如 `"///"` 扩展 `"//"`），命中它的行视为内容而不拆掉文档注释。
    Line {
        prefix: &'static str,
        protected_prefixes: &'static [&'static str],
    },
    /// 无行注释配置时回退到块注释（如 HTML、CSS、Markdown、JSX/TSX 元素）。
    Block {
        start: &'static str,
        end: &'static str,
    },
}

/// 同一文本／语法快照在输入位置解析出的只读政策。
#[derive(Clone, Copy, Debug)]
pub struct InputScope<'a> {
    pub(crate) language: &'a Language,
    pub(crate) override_name: Option<&'a str>,
    pub(crate) version: BufferVersion,
    pub(crate) parsed_version: BufferVersion,
}

impl InputScope<'_> {
    pub fn language_name(&self) -> &'static str {
        self.language.name()
    }

    pub fn override_name(&self) -> Option<&str> {
        self.override_name
    }

    pub fn version(&self) -> BufferVersion {
        self.version
    }

    /// 插值树的节点类别仍可能属于更早的真正解析版本。
    pub fn parsed_version(&self) -> BufferVersion {
        self.parsed_version
    }

    pub fn pairs(&self) -> impl Iterator<Item = &'static AutoClosePair> {
        self.language.auto_close_pairs.iter().filter(|pair| {
            !self
                .override_name
                .is_some_and(|name| pair.not_in.contains(&name))
        })
    }

    pub fn should_autoclose_before(&self, next: char) -> bool {
        next.is_whitespace() || self.language.autoclose_before.contains(next)
    }

    pub fn is_word_character(&self, character: char) -> bool {
        self.word_boundary().is_identifier_continue(character)
    }

    /// 当前语言与 `overrides.scm` 捕获共同决定的词分类政策。
    pub fn word_boundary(&self) -> WordBoundaryPolicy {
        let word_characters = self
            .override_name
            .and_then(|name| {
                self.language
                    .word_character_overrides
                    .iter()
                    .find(|(scope, _)| *scope == name)
                    .map(|(_, characters)| *characters)
            })
            .unwrap_or(self.language.word_characters);
        WordBoundaryPolicy { word_characters }
    }

    /// 当前语言层的 JSX/TSX 标签自动闭合结构配置。
    pub fn jsx_tag_auto_close(&self) -> Option<JsxTagAutoCloseConfig> {
        self.language.jsx_tag_auto_close()
    }

    pub fn line_comment_prefixes(&self) -> &'static [&'static str] {
        if matches!(self.override_name, Some("string" | "element")) {
            &[]
        } else {
            self.language.input.line_comments
        }
    }

    pub fn block_comment(&self) -> Option<BlockCommentConfig> {
        match self.override_name {
            Some("string") => None,
            Some("element") => self.language.input.element_block_comment,
            _ => self.language.input.block_comment,
        }
    }

    pub fn documentation_comment(&self) -> Option<BlockCommentConfig> {
        match self.override_name {
            Some("string") | Some("element") => None,
            _ => self.language.input.documentation_comment,
        }
    }

    /// 切换注释命令（`Cmd+/`）使用的注释策略。
    ///
    /// 与回车续写不同，光标落在 `string` 内部时仍应允许按外层语言切换整行注释；
    /// 只有 `element`（JSX/TSX 标签内）需要切到元素专用块注释。
    pub fn comment_toggle_policy(&self) -> Option<CommentTogglePolicy> {
        if self.override_name == Some("element") {
            return self.language.input.element_block_comment.map(|block| {
                CommentTogglePolicy::Block {
                    start: block.start,
                    end: block.end,
                }
            });
        }
        if let Some((&prefix, protected_prefixes)) = self.language.input.line_comments.split_first()
        {
            return Some(CommentTogglePolicy::Line {
                prefix,
                protected_prefixes,
            });
        }
        self.language
            .input
            .block_comment
            .map(|block| CommentTogglePolicy::Block {
                start: block.start,
                end: block.end,
            })
    }

    pub fn unordered_list(&self) -> &'static [&'static str] {
        self.language.input.unordered_list
    }

    pub fn match_ordered_list(&self, body: &str) -> Option<OrderedListMatch> {
        for item in &self.language.ordered_lists {
            let Some(captures) = item.regex.captures(body) else {
                continue;
            };
            let Some(matched) = captures.get(0) else {
                continue;
            };
            if matched.start() != 0 {
                continue;
            }
            let number = captures.get(1)?.as_str().parse::<u64>().ok()?;
            let continuation = item
                .format
                .replace("{1}", &number.checked_add(1)?.to_string());
            let empty_continuation = item.format.replace("{1}", "1");
            return Some(OrderedListMatch {
                marker_len: matched.len(),
                continuation,
                empty_continuation,
            });
        }
        None
    }

    pub fn task_list(&self) -> Option<TaskListConfig> {
        self.language.input.task_list
    }
}

impl Language {
    pub fn name(&self) -> &'static str {
        self.name
    }

    pub(crate) fn grammar(&self) -> Option<&tree_sitter::Language> {
        match &self.syntax {
            LanguageSyntax::NoGrammar => None,
            LanguageSyntax::TreeSitter { grammar, .. } => Some(grammar),
        }
    }

    pub(crate) fn highlights(&self) -> Option<&Arc<Query>> {
        match &self.syntax {
            LanguageSyntax::NoGrammar => None,
            LanguageSyntax::TreeSitter { queries, .. } => Some(&queries.highlights),
        }
    }

    pub(crate) fn injections(&self) -> Option<&Arc<Query>> {
        match &self.syntax {
            LanguageSyntax::NoGrammar => None,
            LanguageSyntax::TreeSitter { queries, .. } => queries.injections.as_ref(),
        }
    }

    pub(crate) fn brackets(&self) -> Option<&Arc<Query>> {
        match &self.syntax {
            LanguageSyntax::NoGrammar => None,
            LanguageSyntax::TreeSitter { queries, .. } => queries.brackets.as_ref(),
        }
    }

    pub(crate) fn indents(&self) -> Option<&Arc<Query>> {
        match &self.syntax {
            LanguageSyntax::NoGrammar => None,
            LanguageSyntax::TreeSitter { queries, .. } => queries.indents.as_ref(),
        }
    }

    pub(crate) fn folds(&self) -> Option<&Arc<Query>> {
        match &self.syntax {
            LanguageSyntax::NoGrammar => None,
            LanguageSyntax::TreeSitter { queries, .. } => queries.folds.as_ref(),
        }
    }

    pub(crate) fn outline(&self) -> Option<&Arc<Query>> {
        match &self.syntax {
            LanguageSyntax::NoGrammar => None,
            LanguageSyntax::TreeSitter { queries, .. } => queries.outline.as_ref(),
        }
    }

    pub(crate) fn overrides(&self) -> Option<&Arc<Query>> {
        match &self.syntax {
            LanguageSyntax::NoGrammar => None,
            LanguageSyntax::TreeSitter { queries, .. } => queries.overrides.as_ref(),
        }
    }

    /// 本语言的词边界分类策略（对齐 `LanguageConfig::word_characters`）。
    pub fn word_boundary(&self) -> WordBoundaryPolicy {
        WordBoundaryPolicy {
            word_characters: self.word_characters,
        }
    }

    /// 本语言的 JSX/TSX 标签自动闭合结构配置；没有该语法结构时为 `None`。
    pub fn jsx_tag_auto_close(&self) -> Option<JsxTagAutoCloseConfig> {
        self.jsx_tag_auto_close
    }

    /// capture 名字表（capture index -> 名字），供跨语言全局表构建与渲染查表使用。
    pub(crate) fn capture_names(&self) -> &[Arc<str>] {
        match &self.syntax {
            LanguageSyntax::NoGrammar => &[],
            LanguageSyntax::TreeSitter { capture_names, .. } => capture_names,
        }
    }
}

impl LanguageSpec {
    fn load(&self, grammar: Option<tree_sitter::Language>) -> Language {
        let syntax = match (&self.support, grammar) {
            (LanguageSupportSpec::PlainText, _)
            | (LanguageSupportSpec::TreeSitter { .. }, None) => LanguageSyntax::NoGrammar,
            (LanguageSupportSpec::TreeSitter { queries, .. }, Some(grammar)) => {
                let queries = compile_queries(self.name, &grammar, *queries);
                for pair in self.auto_close_pairs {
                    for scope in pair.not_in {
                        let query = queries.overrides.as_ref().unwrap_or_else(|| {
                            panic!(
                                "{} 的输入配对引用了作用域 {scope}，但缺少覆盖查询",
                                self.name
                            )
                        });
                        assert!(
                            query
                                .capture_names()
                                .iter()
                                .any(|name| name.trim_end_matches(".inclusive") == *scope),
                            "{} 的输入配对引用了未知作用域 {scope}",
                            self.name
                        );
                    }
                }
                for (scope, _) in self.word_character_overrides {
                    let query = queries.overrides.as_ref().unwrap_or_else(|| {
                        panic!(
                            "{} 的词字符覆盖引用了作用域 {scope}，但缺少覆盖查询",
                            self.name
                        )
                    });
                    assert!(
                        query
                            .capture_names()
                            .iter()
                            .any(|name| name.trim_end_matches(".inclusive") == *scope),
                        "{} 的词字符覆盖引用了未知作用域 {scope}",
                        self.name
                    );
                }
                let capture_names = queries
                    .highlights
                    .capture_names()
                    .iter()
                    .map(|name| Arc::<str>::from(*name))
                    .collect();
                LanguageSyntax::TreeSitter {
                    grammar,
                    queries,
                    capture_names,
                }
            }
        };
        let ordered_lists = self
            .input
            .ordered_list
            .iter()
            .map(|config| CompiledOrderedList {
                regex: regex::Regex::new(config.pattern).expect("内置有序列表正则必须合法"),
                format: config.format,
            })
            .collect();
        Language {
            name: self.name,
            syntax,
            auto_close_pairs: self.auto_close_pairs,
            autoclose_before: self.autoclose_before,
            input: self.input,
            ordered_lists,
            word_characters: self.word_characters,
            word_character_overrides: self.word_character_overrides,
            jsx_tag_auto_close: self.jsx_tag_auto_close,
        }
    }
}

fn compile_queries(
    language_name: &str,
    grammar: &tree_sitter::Language,
    sources: LanguageQuerySources,
) -> CompiledLanguageQueries {
    CompiledLanguageQueries {
        highlights: compile_query(language_name, "高亮", grammar, sources.highlights),
        injections: compile_optional_query(language_name, "注入", grammar, sources.injections),
        brackets: compile_optional_query(language_name, "括号", grammar, sources.brackets),
        indents: compile_optional_query(language_name, "缩进", grammar, sources.indents),
        folds: compile_optional_query(language_name, "折叠", grammar, sources.folds),
        outline: compile_optional_query(language_name, "大纲", grammar, sources.outline),
        overrides: compile_optional_query(language_name, "覆盖作用域", grammar, sources.overrides),
    }
}

fn compile_optional_query(
    language_name: &str,
    query_name: &str,
    grammar: &tree_sitter::Language,
    source: Option<&str>,
) -> Option<Arc<Query>> {
    source.map(|source| compile_query(language_name, query_name, grammar, source))
}

fn compile_query(
    language_name: &str,
    query_name: &str,
    grammar: &tree_sitter::Language,
    source: &str,
) -> Arc<Query> {
    Arc::new(
        Query::new(grammar, source)
            .unwrap_or_else(|error| panic!("{language_name} {query_name}查询编译失败：{error}")),
    )
}

/// 静态编译期 grammar 构造器。
pub(crate) type StaticGrammarLoader = fn() -> tree_sitter::Language;

/// 注册表中单个 grammar 的惰性状态。
enum AvailableGrammar {
    /// 编译期静态绑定的 grammar，尚未实例化。
    Static(StaticGrammarLoader),
    /// 已实例化并可复用的 grammar。
    Loaded(tree_sitter::Language),
}

/// 语言注册表：持有语言元信息规格、grammar 注册表与已装配语言缓存。
///
/// 由应用装配层创建一次并以 `Arc` 显式注入 `LanguageBuffer`/`SyntaxMap`，不提供全局单例。
pub struct LanguageRegistry {
    languages: Vec<LanguageSpec>,
    grammars: RwLock<HashMap<Arc<str>, AvailableGrammar>>,
    loaded_languages: Mutex<HashMap<&'static str, Arc<Language>>>,
}

impl LanguageRegistry {
    /// 创建包含内置语言元信息与当前构建已启用 grammar 的注册表。
    pub fn new() -> Self {
        let this = Self::empty();
        register_builtin_grammars(&this);
        this
    }

    /// 创建仅包含语言元信息与 `.scm` 查询源、尚未注册任何 grammar 的注册表。
    pub(crate) fn empty() -> Self {
        Self {
            languages: builtin_languages(),
            grammars: RwLock::new(HashMap::new()),
            loaded_languages: Mutex::new(HashMap::new()),
        }
    }

    /// 注册一个静态 grammar 构造器，并失效依赖该 grammar 的已缓存语言。
    pub(crate) fn register_static_grammar(
        &self,
        name: impl Into<Arc<str>>,
        loader: StaticGrammarLoader,
    ) {
        let name = name.into();
        self.grammars
            .write()
            .expect("grammar 注册表写锁不应中毒")
            .insert(Arc::clone(&name), AvailableGrammar::Static(loader));
        let mut loaded = self.loaded_languages.lock().expect("语言缓存锁不应中毒");
        for spec in &self.languages {
            if matches!(
                spec.support,
                LanguageSupportSpec::TreeSitter { grammar_name, .. } if grammar_name == name.as_ref()
            ) {
                loaded.remove(spec.name);
            }
        }
    }

    fn get_or_load_grammar(&self, name: &str) -> Option<tree_sitter::Language> {
        {
            let grammars = self.grammars.read().expect("grammar 注册表读锁不应中毒");
            match grammars.get(name)? {
                AvailableGrammar::Loaded(grammar) => return Some(grammar.clone()),
                AvailableGrammar::Static(_) => {}
            }
        }
        let mut grammars = self.grammars.write().expect("grammar 注册表写锁不应中毒");
        let entry = grammars.get_mut(name)?;
        match *entry {
            AvailableGrammar::Loaded(ref grammar) => Some(grammar.clone()),
            AvailableGrammar::Static(loader) => {
                let grammar = loader();
                *entry = AvailableGrammar::Loaded(grammar.clone());
                Some(grammar)
            }
        }
    }

    fn load(&self, entry: &LanguageSpec) -> Arc<Language> {
        {
            let loaded = self.loaded_languages.lock().expect("语言缓存锁不应中毒");
            if let Some(language) = loaded.get(entry.name) {
                return Arc::clone(language);
            }
        }
        let grammar = match entry.support {
            LanguageSupportSpec::PlainText => None,
            LanguageSupportSpec::TreeSitter { grammar_name, .. } => {
                self.get_or_load_grammar(grammar_name)
            }
        };
        let compiled = Arc::new(entry.load(grammar));
        let mut loaded = self.loaded_languages.lock().expect("语言缓存锁不应中毒");
        Arc::clone(loaded.entry(entry.name).or_insert(compiled))
    }

    /// 按文件名和首行内容读取语言词边界策略，不触发 grammar 加载或查询编译。
    pub fn word_boundary_for_file(
        &self,
        path: &Path,
        first_line: Option<&str>,
    ) -> WordBoundaryPolicy {
        self.matched_language(path, first_line)
            .map_or_else(WordBoundaryPolicy::default, LanguageSpec::word_boundary)
    }

    /// 按注入名查语言（语法树注入层使用）。
    pub(crate) fn language_for_injection(&self, name: &str) -> Option<Arc<Language>> {
        self.languages
            .iter()
            .find(|entry| entry.matches_injection_name(name))
            .map(|entry| self.load(entry))
    }

    /// 按文件名和首行内容选择语言规格。
    pub fn language_for_file(
        &self,
        path: &Path,
        first_line: Option<&str>,
    ) -> Option<Arc<Language>> {
        self.matched_language(path, first_line)
            .map(|entry| self.load(entry))
    }

    /// 按语言展示名、文件扩展名或注入别名选择语言。
    ///
    /// 围栏代码块使用语言名而非文件路径；
    /// 该入口让预览、文档等消费者与文件识别共享同一份语言注册表，而不是各自维护别名映射。
    pub(crate) fn language_for_name_or_extension(&self, name: &str) -> Option<Arc<Language>> {
        let name = name.trim().trim_start_matches('.');
        if name.is_empty() {
            return None;
        }
        self.languages
            .iter()
            .find(|entry| {
                entry.name.eq_ignore_ascii_case(name)
                    || entry
                        .matcher
                        .suffixes
                        .iter()
                        .any(|suffix| suffix.eq_ignore_ascii_case(name))
                    || entry
                        .injection_alias
                        .is_some_and(|alias| alias.eq_ignore_ascii_case(name))
            })
            .map(|entry| self.load(entry))
    }

    fn matched_language(&self, path: &Path, first_line: Option<&str>) -> Option<&LanguageSpec> {
        let filename = path.file_name()?.to_str()?;
        let mut matched = self
            .languages
            .iter()
            .flat_map(|entry| {
                entry
                    .matcher
                    .suffixes
                    .iter()
                    .filter(move |suffix| ends_with_dot_suffix(filename, suffix))
                    .map(move |_| entry)
            })
            .max_by_key(|entry| entry.matcher.suffixes.iter().map(|s| s.len()).max());

        if matched.is_none()
            && let Some(first_line) = first_line
        {
            matched = self.languages.iter().find_map(|entry| {
                entry
                    .matcher
                    .first_line_pattern
                    .as_ref()?
                    .is_match(first_line)
                    .then_some(entry)
            });
        }

        // 兜底：任何未识别文件都以纯文本打开，编辑器始终有语言名可显示。
        matched.or_else(|| {
            self.languages
                .iter()
                .find(|entry| matches!(&entry.support, LanguageSupportSpec::PlainText))
        })
    }
}

/// 文件名以 `.suffix` 结尾（零分配判断，避免 `format!` 拼接临时字符串）。
fn ends_with_dot_suffix(filename: &str, suffix: &str) -> bool {
    filename
        .strip_suffix(suffix)
        .is_some_and(|stem| stem.ends_with('.'))
}

impl Default for LanguageRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "tests/registry_tests.rs"]
mod tests;
