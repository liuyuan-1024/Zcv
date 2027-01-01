//! 设置系统：用户设置文件的解析、合并与变更监听。
//! 此文件是 `zcv-settings` crate 的公共入口。
//!
//! 用户设置 JSON 经 fs watcher 监听，变更防抖重载后写入 SettingsStore global；
//! 独立设置窗口经 `update_user_settings` 写入同一文件，并复用同一解析、校验与生效入口。
//! 默认值与各领域设置由本模块统一提供；具体的运行时类型转换由消费方完成。

use std::{borrow::Cow, path::Path, sync::LazyLock};

mod document;
mod file;
mod logging;
pub use logging::{LoggingSettingsContent, startup_logging_policy};
mod jsonc;
mod merge;
mod migrate;
mod paths;
mod reload;
mod schema;
mod store;

pub use file::ensure_user_settings_file;
pub use merge::UserSettings;
pub use paths::home_dir;
pub use reload::init;
pub use schema::{
    AutoIndentMode, AutosaveSetting, CursorAnimationSettingsContent, CursorShape, DarkThemeId,
    DiffViewStyle, IndentGuideSettings, IndentGuideSettingsContent, LanguageOverrideContent,
    LightThemeId, LocaleSetting, SoftWrapMode, TabConfig, TerminalCursorShape,
    TerminalShellSetting, ThemeMode, ThemeSettings, ThemeSettingsContent, UserSettingsContent,
};
pub use store::{
    GlobalSettingsErrorReporter, SettingsChange, SettingsError, SettingsErrorReporter,
    SettingsStore, update_user_settings,
};

/// 配置目录（用户主目录下的 `.zcv`）解析入口。
pub fn config_dir() -> &'static Path {
    paths::config_dir()
}

pub(crate) static INITIAL_USER_SETTINGS: LazyLock<Cow<'static, str>> = LazyLock::new(|| {
    zcv_assets::text("settings/initial_user_settings.jsonc").expect("内置初始设置应存在")
});

#[cfg(test)]
#[path = "tests/settings_tests.rs"]
mod tests;
