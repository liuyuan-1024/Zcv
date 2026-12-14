//! 日志策略属于启动配置；修改后在下次运行生效。
use anyhow::{Context as _, Result};
use log::LevelFilter;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zcv_log::Policy;

use super::{
    merge::UserSettings, migrate::load_user_settings_text, schema::deserialize_non_null_option,
};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LoggingSettingsContent {
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub repeat_interval_ms: Option<u64>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub level: Option<LevelFilter>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub modules: Option<BTreeMap<String, LevelFilter>>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub file_bytes: Option<u64>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub event_bytes: Option<usize>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub log_budget_bytes: Option<u64>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub log_days: Option<u32>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub crash_budget_bytes: Option<u64>,
    #[serde(
        default,
        deserialize_with = "deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub crash_days: Option<u32>,
}
impl LoggingSettingsContent {
    pub(crate) fn merge(&self, defaults: &Policy) -> Policy {
        Policy {
            repeat_interval_ms: self
                .repeat_interval_ms
                .unwrap_or(defaults.repeat_interval_ms),
            level: self.level.unwrap_or(defaults.level),
            modules: self
                .modules
                .clone()
                .unwrap_or_else(|| defaults.modules.clone()),
            file_bytes: self.file_bytes.unwrap_or(defaults.file_bytes),
            event_bytes: self.event_bytes.unwrap_or(defaults.event_bytes),
            log_budget_bytes: self.log_budget_bytes.unwrap_or(defaults.log_budget_bytes),
            log_days: self.log_days.unwrap_or(defaults.log_days),
            crash_budget_bytes: self
                .crash_budget_bytes
                .unwrap_or(defaults.crash_budget_bytes),
            crash_days: self.crash_days.unwrap_or(defaults.crash_days),
        }
    }
}
/// 启动期仅提取 `logging` 子树，避免非日志设置的旧键或非法值阻断应用启动。
#[derive(Default, Deserialize)]
#[serde(default)]
struct StartupLoggingEnvelope {
    #[serde(default, deserialize_with = "deserialize_non_null_option")]
    logging: Option<LoggingSettingsContent>,
}

/// 在图形平台创建前先执行配置迁移，并仅解析与校验 `logging` 启动策略。
/// 非日志设置的问题留给应用初始化后的 `SettingsErrorReporter` 上报，不阻断启动。
pub fn startup_logging_policy() -> Result<Policy> {
    let content = load_user_settings_text()?;
    parse_startup_logging_policy(&content)
}

pub(crate) fn parse_startup_logging_policy(content: &str) -> Result<Policy> {
    let defaults = UserSettings::default().logging;
    if content.trim().is_empty() {
        return Ok(defaults);
    }
    let envelope: StartupLoggingEnvelope =
        serde_json_lenient::from_str(content).context("不是合法的 settings JSONC")?;
    let policy = match envelope.logging {
        Some(logging) => logging.merge(&defaults),
        None => defaults,
    };
    policy.validate()?;
    Ok(policy)
}
