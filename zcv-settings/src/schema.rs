//! 设置文件的内容 schema 与值校验。
//!
//! 只描述 JSON 层可表达的内容与解析规则；默认值合并与运行时表示由 `merge` 层负责。

use std::{
    collections::HashMap,
    fmt,
    marker::PhantomData,
    num::{NonZeroU32, NonZeroU64, NonZeroUsize},
};

use anyhow::{Context as _, Result, ensure};
use globset::Glob;
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error as _, Visitor},
};

use super::{LoggingSettingsContent, merge::merge_logging};

/// 界面语言设置：跟随系统，或固定使用简体中文 / 英文。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocaleSetting {
    #[serde(rename = "system")]
    System,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en-US")]
    EnUs,
}

/// 差异视图默认布局模式：上下对照（unified）或左右对比（split）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffViewStyle {
    Unified,
    Split,
}

/// 主题外观模式：跟随系统外观，或固定使用浅色/深色外观。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

macro_rules! define_theme_id {
    ($(#[$meta:meta])* $name:ident, $appearance:expr, $err_prefix:literal) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct $name(&'static str);

        impl $name {
            pub fn available() -> impl Iterator<Item = Self> {
                zcv_assets::builtin_themes()
                    .iter()
                    .filter(|theme| theme.appearance == $appearance)
                    .map(|theme| Self(theme.id))
            }

            pub fn id(self) -> &'static str {
                self.0
            }

            /// 主题文件自描述的展示名（单一数据源来自对应 TOML 文件的 `name` 字段）。
            pub fn label(self) -> &'static str {
                zcv_assets::builtin_themes()
                    .iter()
                    .find(|theme| theme.id == self.0)
                    .map(|theme| theme.name.as_str())
                    .expect("已校验的主题 id 必须存在于内置主题元数据中")
            }

            pub fn from_config(s: &str) -> Result<Self, String> {
                Self::available()
                    .find(|theme| theme.0 == s)
                    .ok_or_else(|| format!("{}{s}", $err_prefix))
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let name = String::deserialize(deserializer)?;
                Self::from_config(&name).map_err(D::Error::custom)
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_str(self.0)
            }
        }
    };
}

define_theme_id!(
    /// 已校验的浅色内置主题 id（来自 `zcv_assets::builtin_themes` 中 `ThemeAppearance::Light` 项）。
    LightThemeId,
    zcv_assets::ThemeAppearance::Light,
    "未知浅色主题："
);

define_theme_id!(
    /// 已校验的深色内置主题 id（来自 `zcv_assets::builtin_themes` 中 `ThemeAppearance::Dark` 项）。
    DarkThemeId,
    zcv_assets::ThemeAppearance::Dark,
    "未知深色主题："
);

/// 合并后的运行时主题配置：外观模式 + 浅色/深色各自对应的内置主题。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeSettings {
    pub mode: ThemeMode,
    pub light: LightThemeId,
    pub dark: DarkThemeId,
}

impl ThemeSettings {
    /// 根据当前外观模式与系统是否为深色外观，解析应激活的内置主题 id。
    pub fn resolve(self, system_is_dark: bool) -> &'static str {
        match self.mode {
            ThemeMode::System if system_is_dark => self.dark.id(),
            ThemeMode::System => self.light.id(),
            ThemeMode::Light => self.light.id(),
            ThemeMode::Dark => self.dark.id(),
        }
    }
}

/// 用户配置中的主题覆写对象：可只覆写 `mode`、`light`、`dark` 中任意子字段。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSettingsContent {
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub mode: Option<ThemeMode>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub light: Option<LightThemeId>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub dark: Option<DarkThemeId>,
}

impl ThemeSettingsContent {
    pub(crate) fn merge(self, defaults: BuiltinThemeSettings) -> ThemeSettings {
        ThemeSettings {
            mode: self.mode.unwrap_or(defaults.mode),
            light: self.light.unwrap_or(defaults.light),
            dark: self.dark.unwrap_or(defaults.dark),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct BuiltinThemeSettings {
    pub mode: ThemeMode,
    pub light: LightThemeId,
    pub dark: DarkThemeId,
}

impl BuiltinThemeSettings {
    pub(crate) fn into_runtime(self) -> ThemeSettings {
        ThemeSettings {
            mode: self.mode,
            light: self.light,
            dark: self.dark,
        }
    }
}

/// 软换行模式的设置值。
///
/// - `none`：不换行，超长行靠水平滚动查看；
/// - `editor-width`：行宽超过编辑器文本区宽度时换行，窗口 resize 实时重排；
/// - `bounded`：在 `preferred_line_length`（列数 × em 宽）与编辑器宽度（取小者）处换行。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SoftWrapMode {
    None,
    EditorWidth,
    Bounded,
}

/// 自动保存触发方式。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AutosaveSetting {
    Off,
    AfterDelay { milliseconds: NonZeroU64 },
    OnFocusChange,
    OnWindowChange,
}

/// 自动缩进策略。
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AutoIndentMode {
    None,
    PreserveIndent,
    #[default]
    SyntaxAware,
}

/// 编辑器光标形状。
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CursorShape {
    #[default]
    Bar,
    Block,
    Underline,
    Hollow,
}

/// 终端光标形状由设置解析层确定，消费方不再处理未知字符串。
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalCursorShape {
    Block,
    Underline,
    Bar,
    Hollow,
}

macro_rules! optional_settings_content {
    (
        $(#[$struct_meta:meta])*
        $name:ident {
            $($fields:tt)*
        }
    ) => {
        optional_settings_content!(@fields
            [$(#[$struct_meta])*]
            [$name]
            []
            $($fields)*
        );
    };
    (@fields
        [$(#[$struct_meta:meta])*]
        [$name:ident]
        [$($emitted:tt)*]
        $(#[$field_meta:meta])*
        $field:ident: $ty:ty => $deserialize_with:literal,
        $($rest:tt)*
    ) => {
        optional_settings_content!(@fields
            [$(#[$struct_meta])*]
            [$name]
            [
                $($emitted)*
                $(#[$field_meta])*
                #[serde(
                    default,
                    deserialize_with = $deserialize_with,
                    skip_serializing_if = "Option::is_none"
                )]
                pub $field: Option<$ty>,
            ]
            $($rest)*
        );
    };
    (@fields
        [$(#[$struct_meta:meta])*]
        [$name:ident]
        [$($emitted:tt)*]
        $(#[$field_meta:meta])*
        $field:ident: $ty:ty,
        $($rest:tt)*
    ) => {
        optional_settings_content!(@fields
            [$(#[$struct_meta])*]
            [$name]
            [
                $($emitted)*
                $(#[$field_meta])*
                #[serde(
                    default,
                    deserialize_with = "deserialize_non_null_option",
                    skip_serializing_if = "Option::is_none"
                )]
                pub $field: Option<$ty>,
            ]
            $($rest)*
        );
    };
    (@fields
        [$(#[$struct_meta:meta])*]
        [$name:ident]
        [$($emitted:tt)*]
    ) => {
        $(#[$struct_meta])*
        #[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
        #[serde(default, deny_unknown_fields)]
        pub struct $name {
            $($emitted)*
        }
    };
}

pub(crate) use optional_settings_content;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct CursorAnimationSettingsContent {
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub enabled: Option<bool>,
}

/// 内置默认层由项目维护，缺少任一配置项都属于开发错误。
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct BuiltinSettingsContent {
    pub(crate) logging: zcv_log::Policy,
    pub locale: LocaleSetting,
    pub theme: BuiltinThemeSettings,
    pub content_font_size: f32,
    pub ui_font_size: f32,
    pub content_line_height: f32,
    pub tab_size: NonZeroUsize,
    pub insert_spaces: bool,
    /// 按语言的内置默认缩进策略；键为语言展示名，字段缺省沿用全局值。
    pub languages: HashMap<String, LanguageOverrideContent>,
    pub indent_guides: BuiltinIndentGuideSettings,
    pub soft_wrap: SoftWrapMode,
    pub minimum_contrast_for_highlights: f32,
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub cursor_animation: BuiltinCursorAnimationSettings,
    pub preferred_line_length: usize,
    pub diff_view_style: DiffViewStyle,
    pub minimum_split_diff_width: usize,
    pub file_scan_exclusions: Vec<String>,
    pub use_autoclose: bool,
    pub use_auto_surround: bool,
    pub auto_indent: AutoIndentMode,
    pub autosave: AutosaveSetting,
    pub extend_comment_on_newline: bool,
    pub extend_list_on_newline: bool,
    pub remove_trailing_whitespace_on_save: bool,
    pub ensure_final_newline_on_save: bool,
    pub terminal_font_size: f32,
    pub terminal_line_height: f32,
    pub terminal_max_scroll_history_lines: usize,
    pub terminal_cursor_shape: TerminalCursorShape,
    pub terminal_alternate_scroll: bool,
    pub terminal_option_as_meta: bool,
    pub terminal_shell: TerminalShellSetting,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct BuiltinIndentGuideSettings {
    pub enabled: bool,
    pub line_width: NonZeroU32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct BuiltinCursorAnimationSettings {
    pub enabled: bool,
}

/// `null` 明确表示使用系统默认 shell；缺少用户配置键则表示不覆盖内置值。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum TerminalShellSetting {
    System,
    Program(String),
}

impl TerminalShellSetting {
    pub(crate) fn into_runtime(self) -> Option<String> {
        match self {
            Self::System => None,
            Self::Program(shell) => Some(shell),
        }
    }
}

/// Tab 展示宽度与缩进输入策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabConfig {
    /// 制表符的视觉列宽与一级缩进宽度，必须大于 0。
    pub tab_size: NonZeroUsize,
    /// 缩进时是否使用空格替代真实的 '\t'。
    pub insert_spaces: bool,
}

impl TabConfig {
    pub fn tab_size(self) -> usize {
        self.tab_size.get()
    }
}

optional_settings_content!(
    /// 按语言覆盖的 Tab / 缩进策略；字段为 `None` 时沿用全局默认。
    LanguageOverrideContent {
        tab_size: NonZeroUsize,
        insert_spaces: bool,
        indent_guides: IndentGuideSettingsContent,
        remove_trailing_whitespace_on_save: bool,
        ensure_final_newline_on_save: bool,
    }
);

/// 一门语言的 Tab / 缩进覆盖值。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LanguageOverride {
    pub tab_size: Option<NonZeroUsize>,
    pub insert_spaces: Option<bool>,
    pub indent_guides: Option<IndentGuideSettingsContent>,
    pub remove_trailing_whitespace_on_save: Option<bool>,
    pub ensure_final_newline_on_save: Option<bool>,
}

/// 按语言解析后的引导线策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndentGuideSettings {
    pub enabled: bool,
    pub line_width: u32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct IndentGuideSettingsContent {
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub enabled: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub line_width: Option<NonZeroU32>,
}

impl IndentGuideSettingsContent {
    pub(crate) fn apply(self, settings: &mut IndentGuideSettings) {
        if let Some(value) = self.enabled {
            settings.enabled = value;
        }
        if let Some(value) = self.line_width {
            settings.line_width = value.get();
        }
    }
}

optional_settings_content!(
    /// 可编辑的类型化覆盖值。原文与未通过校验的字段由设置文档持有。
    UserSettingsContent {
        logging: LoggingSettingsContent,
        locale: LocaleSetting,
        theme: ThemeSettingsContent,
        content_font_size: f32,
        ui_font_size: f32,
        content_line_height: f32,
        tab_size: NonZeroUsize,
        insert_spaces: bool,
        indent_guides: IndentGuideSettingsContent,
        soft_wrap: SoftWrapMode,
        minimum_contrast_for_highlights: f32,
        cursor_shape: CursorShape,
        cursor_blink: bool,
        cursor_animation: CursorAnimationSettingsContent,
        preferred_line_length: usize,
        diff_view_style: DiffViewStyle,
        minimum_split_diff_width: usize,
        file_scan_exclusions: Vec<String>,
        use_autoclose: bool,
        use_auto_surround: bool,
        auto_indent: AutoIndentMode,
        autosave: AutosaveSetting,
        extend_comment_on_newline: bool,
        extend_list_on_newline: bool,
        remove_trailing_whitespace_on_save: bool,
        ensure_final_newline_on_save: bool,
        terminal_font_size: f32,
        terminal_line_height: f32,
        terminal_max_scroll_history_lines: usize,
        terminal_cursor_shape: TerminalCursorShape,
        terminal_alternate_scroll: bool,
        terminal_option_as_meta: bool,
        /// 缺失与显式 null 分别表示“不覆盖内置值”和“使用系统 shell”。
        terminal_shell: TerminalShellSetting => "deserialize_terminal_shell",
        /// 按语言覆盖的 Tab / 缩进策略；键为语言展示名。
        languages: HashMap<String, LanguageOverrideContent>,
    }
);

/// 缺失字段由 `#[serde(default)]` 处理；字段一旦出现，显式 null 必须报错而不是被当作未填写。
pub(crate) fn deserialize_non_null_option<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct NonNullOption<T>(PhantomData<T>);

    impl<'de, T> Visitor<'de> for NonNullOption<T>
    where
        T: Deserialize<'de>,
    {
        type Value = Option<T>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("非 null 的配置值")
        }

        fn visit_none<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Err(E::custom("配置项不能为 null；删除该字段表示使用内置默认值"))
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Err(E::custom("配置项不能为 null；删除该字段表示使用内置默认值"))
        }

        fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
        where
            D: Deserializer<'de>,
        {
            T::deserialize(deserializer).map(Some)
        }
    }

    deserializer.deserialize_option(NonNullOption(PhantomData))
}

/// 缺失与显式 null 分别表示“不覆盖内置值”和“使用系统 shell”。
fn deserialize_terminal_shell<'de, D>(
    deserializer: D,
) -> Result<Option<TerminalShellSetting>, D::Error>
where
    D: Deserializer<'de>,
{
    struct TerminalShellVisitor;

    impl<'de> Visitor<'de> for TerminalShellVisitor {
        type Value = Option<TerminalShellSetting>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("null 或 shell 程序字符串")
        }

        fn visit_none<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(Some(TerminalShellSetting::System))
        }

        fn visit_unit<E>(self) -> Result<Self::Value, E>
        where
            E: serde::de::Error,
        {
            Ok(Some(TerminalShellSetting::System))
        }

        fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
        where
            D: Deserializer<'de>,
        {
            String::deserialize(deserializer)
                .map(|shell| Some(TerminalShellSetting::Program(shell)))
        }
    }

    deserializer.deserialize_option(TerminalShellVisitor)
}

/// 将原始值解析成可合并的覆盖。未知主题等资源引用错误保留领域诊断。
pub(crate) fn decode(value: &serde_json::Value) -> Result<UserSettingsContent> {
    let content = UserSettingsContent::deserialize(value).context("设置内容无效")?;
    validate_user_settings(&content).context("设置值无效")?;
    Ok(content)
}

pub(crate) fn validate_user_settings(settings: &UserSettingsContent) -> Result<()> {
    if settings.logging.is_some() {
        merge_logging(settings.logging.as_ref()).validate()?;
    }
    validate_positive_numbers(&[
        ("content_font_size", settings.content_font_size),
        ("ui_font_size", settings.ui_font_size),
        ("content_line_height", settings.content_line_height),
        ("terminal_font_size", settings.terminal_font_size),
        ("terminal_line_height", settings.terminal_line_height),
    ])?;
    if let Some(length) = settings.preferred_line_length {
        ensure!(length > 0, "preferred_line_length 必须大于 0");
    }
    if let Some(width) = settings.minimum_split_diff_width {
        ensure!(width > 0, "minimum_split_diff_width 必须大于 0");
    }
    if let Some(guides) = &settings.indent_guides {
        validate_indent_guide_width(guides.line_width, "indent_guides")?;
    }
    if let Some(languages) = &settings.languages {
        for (name, overrides) in languages {
            if let Some(guides) = overrides.indent_guides {
                validate_indent_guide_width(guides.line_width, name)?;
            }
        }
    }
    if let Some(TerminalShellSetting::Program(shell)) = &settings.terminal_shell {
        ensure!(!shell.is_empty(), "terminal_shell 不能是空字符串");
    }
    if let Some(exclusions) = &settings.file_scan_exclusions {
        validate_exclusions(exclusions)?;
    }
    if let Some(value) = settings.minimum_contrast_for_highlights {
        ensure!(
            valid_minimum_contrast(value),
            "高亮文字最低对比度必须在 0 到 106 之间"
        );
    }
    Ok(())
}

pub(crate) fn parse_builtin_settings(content: &str) -> Result<BuiltinSettingsContent> {
    let settings: BuiltinSettingsContent =
        serde_json_lenient::from_str(content).context("内置初始设置不是合法的 settings JSONC")?;
    settings.logging.validate()?;
    validate_positive_numbers(&[
        ("content_font_size", Some(settings.content_font_size)),
        ("ui_font_size", Some(settings.ui_font_size)),
        ("content_line_height", Some(settings.content_line_height)),
        ("terminal_font_size", Some(settings.terminal_font_size)),
        ("terminal_line_height", Some(settings.terminal_line_height)),
    ])?;
    ensure!(
        settings.preferred_line_length > 0,
        "preferred_line_length 必须大于 0"
    );
    ensure!(
        settings.minimum_split_diff_width > 0,
        "minimum_split_diff_width 必须大于 0"
    );
    if let TerminalShellSetting::Program(shell) = &settings.terminal_shell {
        ensure!(!shell.is_empty(), "terminal_shell 不能是空字符串");
    }
    ensure!(
        settings.indent_guides.line_width.get() <= 10,
        "内置引导线宽度必须在 1 到 10 之间"
    );
    for (language, overrides) in &settings.languages {
        if let Some(guides) = overrides.indent_guides {
            validate_indent_guide_width(guides.line_width, language)?;
        }
    }
    ensure!(
        valid_minimum_contrast(settings.minimum_contrast_for_highlights),
        "内置高亮文字最低对比度必须在 0 到 106 之间"
    );
    validate_exclusions(&settings.file_scan_exclusions)?;
    Ok(settings)
}

fn validate_positive_numbers(values: &[(&str, Option<f32>)]) -> Result<()> {
    for (name, value) in values {
        if let Some(value) = value {
            ensure!(value.is_finite() && *value > 0.0, "{name} 必须大于 0");
        }
    }
    Ok(())
}

fn validate_indent_guide_width(value: Option<NonZeroU32>, name: &str) -> Result<()> {
    if let Some(value) = value {
        ensure!(value.get() <= 10, "{name} 的引导线宽度必须在 1 到 10 之间");
    }
    Ok(())
}

fn validate_exclusions(exclusions: &[String]) -> Result<()> {
    for exclusion in exclusions {
        Glob::new(exclusion).with_context(|| format!("无效的文件扫描排除规则：{exclusion}"))?;
    }
    Ok(())
}

pub(crate) fn valid_minimum_contrast(value: f32) -> bool {
    value.is_finite() && (0.0..=106.0).contains(&value)
}
