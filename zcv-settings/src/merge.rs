//! 用户设置的默认值合并与运行时表示。
//!
//! 默认层的唯一数据源是内置 `initial_user_settings.jsonc`。

use std::{collections::HashMap, sync::LazyLock};

use super::{
    INITIAL_USER_SETTINGS, LoggingSettingsContent,
    schema::{
        AutoIndentMode, AutosaveSetting, BuiltinSettingsContent, CursorShape, DiffViewStyle,
        IndentGuideSettings, LanguageOverride, LanguageOverrideContent, LocaleSetting,
        SoftWrapMode, TabConfig, TerminalCursorShape, ThemeSettings, UserSettingsContent,
        parse_builtin_settings,
    },
};

#[derive(Clone, Debug, PartialEq)]
pub struct UserSettings {
    pub logging: zcv_log::Policy,
    /// 界面语言设置（跟随系统或固定语言）。
    pub locale: LocaleSetting,
    /// 已验证的主题配置（外观模式与浅色/深色各自对应的内置主题）。
    pub theme: ThemeSettings,
    /// 文档内容字号（像素）。编辑器与预览共用。
    pub content_font_size: f32,
    /// UI 字号（像素）。
    pub ui_font_size: f32,
    /// 文档内容行高（相对字号的倍数）。
    pub content_line_height: f32,
    /// Tab 展示宽度与缩进输入策略。
    pub tab: TabConfig,
    /// 按语言覆盖的 Tab / 缩进策略；键为语言展示名。
    pub languages: HashMap<String, LanguageOverride>,
    pub indent_guides: IndentGuideSettings,
    pub soft_wrap: SoftWrapMode,
    /// 高亮背景上的文字最低 APCA 对比度；0 关闭修正。
    pub minimum_contrast_for_highlights: f32,
    /// 编辑器光标形状。
    pub cursor_shape: CursorShape,
    /// 聚焦时编辑器光标是否闪烁。
    pub cursor_blink: bool,
    /// 是否在光标移动时播放动画。
    pub cursor_animation_enabled: bool,
    /// 软换行的目标行宽（列数）；仅在 `soft_wrap = "bounded"` 时生效。
    pub preferred_line_length: usize,
    /// 差异视图默认布局模式（上下对照或左右对比）。
    pub diff_view_style: DiffViewStyle,
    /// 左右对比模式生效的最小编辑器列宽；低于该宽度时自动临时回退为上下对照。
    pub minimum_split_diff_width: usize,
    /// 项目树扫描时完全排除的 glob 名单。
    pub file_scan_exclusions: Vec<String>,
    /// 键入配对起始字符时是否自动补全闭合符。
    pub use_autoclose: bool,
    /// 选中文本时键入配对起始字符是否用该对包裹选区。
    pub use_auto_surround: bool,
    /// 自动缩进策略；语言的 `indents.scm` 在语法感知模式下生效。
    pub auto_indent: AutoIndentMode,
    pub autosave: AutosaveSetting,
    /// 换行时是否续写行注释与文档注释。
    pub extend_comment_on_newline: bool,
    /// 换行时是否续写 Markdown 列表。
    pub extend_list_on_newline: bool,
    /// 保存时是否删除各行末尾的空格和 Tab。
    pub remove_trailing_whitespace_on_save: bool,
    /// 保存时是否把非空文件末尾的 ASCII 空白收成一个换行。
    pub ensure_final_newline_on_save: bool,
    /// 终端字体大小（像素）。
    pub terminal_font_size: f32,
    /// 终端行高（相对字号的倍数）。
    pub terminal_line_height: f32,
    /// 终端滚动回看上限行数。
    pub terminal_max_scroll_history_lines: usize,
    /// 终端光标形状："block" | "underline" | "bar"。
    pub terminal_cursor_shape: TerminalCursorShape,
    /// 备用屏幕下滚轮是否转发为方向键。
    pub terminal_alternate_scroll: bool,
    /// Option 键是否作为 Meta 键使用。
    pub terminal_option_as_meta: bool,
    /// 终端 shell 程序；缺省时使用系统默认 shell。
    pub terminal_shell: Option<String>,
}

/// 内置配置缺项或非法时立即失败，用户配置只负责逐字段覆盖。
fn default_content() -> &'static BuiltinSettingsContent {
    static DEFAULTS: LazyLock<BuiltinSettingsContent> = LazyLock::new(|| {
        parse_builtin_settings(&INITIAL_USER_SETTINGS).expect("内置初始设置必须完整且合法")
    });
    &DEFAULTS
}

pub(crate) fn merge_logging(content: Option<&LoggingSettingsContent>) -> zcv_log::Policy {
    let defaults = &default_content().logging;
    content.map_or_else(|| defaults.clone(), |logging| logging.merge(defaults))
}

fn language_override(content: LanguageOverrideContent) -> LanguageOverride {
    LanguageOverride {
        tab_size: content.tab_size,
        insert_spaces: content.insert_spaces,
        indent_guides: content.indent_guides,
        remove_trailing_whitespace_on_save: content.remove_trailing_whitespace_on_save,
        ensure_final_newline_on_save: content.ensure_final_newline_on_save,
    }
}

impl Default for TabConfig {
    fn default() -> Self {
        let defaults = default_content();
        Self {
            tab_size: defaults.tab_size,
            insert_spaces: defaults.insert_spaces,
        }
    }
}

impl Default for IndentGuideSettings {
    fn default() -> Self {
        let defaults = default_content();
        Self {
            enabled: defaults.indent_guides.enabled,
            line_width: defaults.indent_guides.line_width.get(),
        }
    }
}

impl Default for UserSettings {
    fn default() -> Self {
        Self::merge(UserSettingsContent::default())
    }
}

impl UserSettings {
    /// 解析某语言的 Tab / 缩进策略：全局默认与语言内置默认都已在 `languages` 中合并，
    /// 这里按键取该语言的覆盖值逐字段替换全局值。
    pub fn tab_for_language(&self, language_name: Option<&str>) -> TabConfig {
        let mut tab = self.tab;
        if let Some(over) = language_name.and_then(|name| self.languages.get(name)) {
            if let Some(value) = over.tab_size {
                tab.tab_size = value;
            }
            if let Some(value) = over.insert_spaces {
                tab.insert_spaces = value;
            }
        }
        tab
    }

    /// 引导线设置按语言逐字段覆盖全局值。
    pub fn indent_guides_for_language(&self, language_name: Option<&str>) -> IndentGuideSettings {
        let mut settings = self.indent_guides;
        if let Some(overrides) = language_name.and_then(|name| self.languages.get(name))
            && let Some(content) = overrides.indent_guides
        {
            content.apply(&mut settings);
        }
        settings
    }

    pub fn remove_trailing_whitespace_on_save_for_language(
        &self,
        language_name: Option<&str>,
    ) -> bool {
        language_name
            .and_then(|name| self.languages.get(name))
            .and_then(|settings| settings.remove_trailing_whitespace_on_save)
            .unwrap_or(self.remove_trailing_whitespace_on_save)
    }

    pub fn ensure_final_newline_on_save_for_language(&self, language_name: Option<&str>) -> bool {
        language_name
            .and_then(|name| self.languages.get(name))
            .and_then(|settings| settings.ensure_final_newline_on_save)
            .unwrap_or(self.ensure_final_newline_on_save)
    }

    /// 将用户配置合并到内置默认层：用户显式配置的字段覆盖默认，未配置字段由内置初始设置补齐。
    pub(crate) fn merge(content: UserSettingsContent) -> Self {
        let defaults = default_content();
        Self {
            logging: merge_logging(content.logging.as_ref()),
            locale: content.locale.unwrap_or(defaults.locale),
            theme: content.theme.map_or_else(
                || defaults.theme.into_runtime(),
                |content| content.merge(defaults.theme),
            ),
            content_font_size: content
                .content_font_size
                .unwrap_or(defaults.content_font_size),
            ui_font_size: content.ui_font_size.unwrap_or(defaults.ui_font_size),
            content_line_height: content
                .content_line_height
                .unwrap_or(defaults.content_line_height),
            tab: TabConfig {
                tab_size: content.tab_size.unwrap_or(defaults.tab_size),
                insert_spaces: content.insert_spaces.unwrap_or(defaults.insert_spaces),
            },
            languages: {
                // 内置配置文件提供各语言的默认缩进；用户按语言配置逐字段覆盖。
                let mut languages: HashMap<String, LanguageOverride> = defaults
                    .languages
                    .iter()
                    .map(|(name, content)| (name.clone(), language_override(content.clone())))
                    .collect();
                for (name, content) in content.languages.unwrap_or_default() {
                    let entry = languages.entry(name).or_default();
                    if let Some(value) = content.tab_size {
                        entry.tab_size = Some(value);
                    }
                    if let Some(value) = content.insert_spaces {
                        entry.insert_spaces = Some(value);
                    }
                    if let Some(value) = content.indent_guides {
                        entry.indent_guides = Some(value);
                    }
                    if let Some(value) = content.remove_trailing_whitespace_on_save {
                        entry.remove_trailing_whitespace_on_save = Some(value);
                    }
                    if let Some(value) = content.ensure_final_newline_on_save {
                        entry.ensure_final_newline_on_save = Some(value);
                    }
                }
                languages
            },
            indent_guides: {
                let mut settings = IndentGuideSettings {
                    enabled: defaults.indent_guides.enabled,
                    line_width: defaults.indent_guides.line_width.get(),
                };
                if let Some(content) = content.indent_guides {
                    content.apply(&mut settings);
                }
                settings
            },
            soft_wrap: content.soft_wrap.unwrap_or(defaults.soft_wrap),
            minimum_contrast_for_highlights: content
                .minimum_contrast_for_highlights
                .unwrap_or(defaults.minimum_contrast_for_highlights),
            cursor_shape: content.cursor_shape.unwrap_or(defaults.cursor_shape),
            cursor_blink: content.cursor_blink.unwrap_or(defaults.cursor_blink),
            cursor_animation_enabled: content
                .cursor_animation
                .and_then(|animation| animation.enabled)
                .unwrap_or(defaults.cursor_animation.enabled),
            preferred_line_length: content
                .preferred_line_length
                .unwrap_or(defaults.preferred_line_length),
            diff_view_style: content.diff_view_style.unwrap_or(defaults.diff_view_style),
            minimum_split_diff_width: content
                .minimum_split_diff_width
                .unwrap_or(defaults.minimum_split_diff_width),
            file_scan_exclusions: content
                .file_scan_exclusions
                .unwrap_or_else(|| defaults.file_scan_exclusions.clone()),
            use_autoclose: content.use_autoclose.unwrap_or(defaults.use_autoclose),
            use_auto_surround: content
                .use_auto_surround
                .unwrap_or(defaults.use_auto_surround),
            auto_indent: content.auto_indent.unwrap_or(defaults.auto_indent),
            autosave: content.autosave.unwrap_or(defaults.autosave),
            extend_comment_on_newline: content
                .extend_comment_on_newline
                .unwrap_or(defaults.extend_comment_on_newline),
            extend_list_on_newline: content
                .extend_list_on_newline
                .unwrap_or(defaults.extend_list_on_newline),
            remove_trailing_whitespace_on_save: content
                .remove_trailing_whitespace_on_save
                .unwrap_or(defaults.remove_trailing_whitespace_on_save),
            ensure_final_newline_on_save: content
                .ensure_final_newline_on_save
                .unwrap_or(defaults.ensure_final_newline_on_save),
            terminal_font_size: content
                .terminal_font_size
                .unwrap_or(defaults.terminal_font_size),
            terminal_line_height: content
                .terminal_line_height
                .unwrap_or(defaults.terminal_line_height),
            terminal_max_scroll_history_lines: content
                .terminal_max_scroll_history_lines
                .unwrap_or(defaults.terminal_max_scroll_history_lines),
            terminal_cursor_shape: content
                .terminal_cursor_shape
                .unwrap_or(defaults.terminal_cursor_shape),
            terminal_alternate_scroll: content
                .terminal_alternate_scroll
                .unwrap_or(defaults.terminal_alternate_scroll),
            terminal_option_as_meta: content
                .terminal_option_as_meta
                .unwrap_or(defaults.terminal_option_as_meta),
            terminal_shell: content
                .terminal_shell
                .unwrap_or_else(|| defaults.terminal_shell.clone())
                .into_runtime(),
        }
    }
}
