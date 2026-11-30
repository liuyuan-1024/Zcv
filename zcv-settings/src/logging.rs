//! 日志策略属于启动配置；修改后在下次运行生效。
use anyhow::Result;
use log::LevelFilter;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zcv_log::Policy;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LoggingSettingsContent {
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub repeat_interval_ms: Option<u64>,
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub level: Option<LevelFilter>,
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub modules: Option<BTreeMap<String, LevelFilter>>,
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub file_bytes: Option<u64>,
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub event_bytes: Option<usize>,
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub log_budget_bytes: Option<u64>,
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub log_days: Option<u32>,
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub crash_budget_bytes: Option<u64>,
    #[serde(
        default,
        deserialize_with = "super::schema::deserialize_non_null_option",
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
/// 在图形平台创建前严格解析完整设置，不用默认值掩盖用户文件损坏。
pub fn startup_logging_policy() -> Result<Policy> {
    let content = super::file::read_user_settings_file_at(super::file::settings_file())?;
    let user = super::schema::parse_user_settings(&content)?;
    let settings = super::merge::UserSettings::merge(user);
    Ok(settings.logging)
}
