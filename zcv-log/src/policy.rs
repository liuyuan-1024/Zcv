//! 启动时校验并冻结的日志策略，所有输出共享同一过滤规则。
use anyhow::{Result, ensure};
use log::{LevelFilter, Metadata};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub level: LevelFilter,
    pub modules: BTreeMap<String, LevelFilter>,
    pub file_bytes: u64,
    pub event_bytes: usize,
    pub log_budget_bytes: u64,
    pub log_days: u32,
    pub crash_budget_bytes: u64,
    pub crash_days: u32,
    pub repeat_interval_ms: u64,
}
impl Policy {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.repeat_interval_ms > 0, "重复事件合并间隔必须大于零");
        ensure!(self.event_bytes >= 512, "单事件容量不能小于 512 字节");
        ensure!(
            self.file_bytes >= self.event_bytes as u64,
            "单文件容量不能小于单事件容量"
        );
        ensure!(
            self.log_budget_bytes >= self.file_bytes,
            "日志预算不能小于单文件容量"
        );
        ensure!(
            self.log_days > 0 && self.crash_days > 0 && self.crash_budget_bytes > 0,
            "保留期限与崩溃预算必须大于零"
        );
        Ok(())
    }
    pub(super) fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let level = self
            .modules
            .iter()
            .filter(|(module, _)| {
                metadata.target() == module.as_str()
                    || metadata
                        .target()
                        .strip_prefix(module.as_str())
                        .is_some_and(|suffix| suffix.starts_with("::"))
            })
            .max_by_key(|(module, _)| module.len())
            .map_or(self.level, |(_, level)| *level);
        metadata.level() <= level
    }
}
