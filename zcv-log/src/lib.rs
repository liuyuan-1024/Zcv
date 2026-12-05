//! 同步日志后端。入口持有运行时；业务只使用 `log` 门面。
mod maintenance;
mod platform;
mod session;
use anyhow::{Result, ensure};
use chrono::Utc;
use log::{LevelFilter, Log, Metadata, Record};
pub use maintenance::cleanup;
use serde::{Deserialize, Serialize};
pub use session::{PreparedSession, Session, SessionLease};
use std::{
    collections::{BTreeMap, VecDeque},
    fmt::{self, Write as _},
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::Write as _,
    mem,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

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
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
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

struct Writer {
    file: File,
    bytes: u64,
    index: u64,
    sequence: u64,
    total_bytes: u64,
    segments: VecDeque<(u64, u64)>,
    repeated: Option<(u64, Instant, u64)>,
}
struct Backend {
    policy: Policy,
    directory: PathBuf,
    writer: Mutex<Writer>,
    failure: Mutex<Option<String>>,
}
struct Facade(Arc<Backend>);
impl Log for Facade {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.0.policy.enabled(metadata)
    }
    fn log(&self, record: &Record<'_>) {
        if self.enabled(record.metadata())
            && let Err(error) = self.0.write(record)
        {
            self.0.fail(error);
        }
    }
    fn flush(&self) {
        if let Err(error) = self.0.flush() {
            self.0.fail(error);
        }
    }
}
impl Backend {
    fn fail(&self, error: anyhow::Error) {
        let mut failure = self.failure.lock().expect("日志健康状态锁中毒");
        if failure.is_none() {
            *failure = Some(format!("日志写入失败：{error:#}"));
        }
    }
    fn flush(&self) -> Result<()> {
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("日志写入锁中毒"))?;
        let skipped = writer
            .repeated
            .as_mut()
            .map(|(_, _, count)| mem::take(count))
            .unwrap_or(0);
        if skipped > 0 {
            writer.sequence += 1;
            let line = format!(
                "{} #{} INFO zcv_log event=重复合并 count={}\n",
                Utc::now().to_rfc3339(),
                writer.sequence,
                skipped
            );
            writer.append(&self.directory, &self.policy, &line)?;
        }
        writer.file.sync_data()?;
        Ok(())
    }
    fn write(&self, record: &Record<'_>) -> Result<()> {
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("日志写入锁中毒"))?;
        let mut message = BoundedText::new(self.policy.event_bytes - 256);
        let _ = message.write_fmt(*record.args());
        let message = message.finish();
        let mut hash = DefaultHasher::new();
        record.target().hash(&mut hash);
        record.level().hash(&mut hash);
        message.hash(&mut hash);
        let key = hash.finish();
        if let Some((previous, time, count)) = &mut writer.repeated
            && *previous == key
            && time.elapsed() < Duration::from_millis(self.policy.repeat_interval_ms)
        {
            *count += 1;
            return Ok(());
        }
        let skipped = writer
            .repeated
            .replace((key, Instant::now(), 0))
            .map_or(0, |(_, _, count)| count);
        writer.sequence += 1;
        let thread = std::thread::current();
        let mut line = BoundedText::new(self.policy.event_bytes - 32);
        let _ = write!(
            line,
            "{} #{} {} {} {:?} {} ",
            Utc::now().to_rfc3339(),
            writer.sequence,
            record.level(),
            record.target(),
            thread.id(),
            thread.name().unwrap_or("未命名")
        );
        if skipped > 0 {
            let _ = write!(line, "[前一事件重复合并={skipped}] ");
        }
        let _ = line.write_str(&message);
        let mut line = line.finish();
        line.push('\n');
        writer.append(&self.directory, &self.policy, &line)
    }
}
impl Writer {
    fn append(&mut self, directory: &Path, policy: &Policy, line: &str) -> Result<()> {
        let rotated = self.bytes + line.len() as u64 > policy.file_bytes;
        if rotated {
            self.file.sync_data()?;
            let segment = (self.index, self.bytes);
            self.segments.push_back(segment);
            self.index += 1;
            self.file = create_file(&directory.join(format!("app-{:06}.log", self.index)))?;
            self.bytes = 0;
        }
        self.file.write_all(line.as_bytes())?;
        self.bytes += line.len() as u64;
        self.total_bytes += line.len() as u64;
        // 活跃会话只删除已关闭的日志段，不在每条事件上遍历目录。
        while self.total_bytes > policy.log_budget_bytes {
            let Some((index, size)) = self.segments.front().copied() else {
                break;
            };
            fs::remove_file(directory.join(format!("app-{index:06}.log")))?;
            self.segments.pop_front();
            self.total_bytes -= size;
        }
        Ok(())
    }
}

struct BoundedText {
    text: String,
    limit: usize,
    truncated: bool,
}
impl BoundedText {
    fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
            truncated: false,
        }
    }
    fn finish(mut self) -> String {
        if self.truncated {
            self.text.push_str(" [已截断]");
        }
        self.text
    }
}
impl fmt::Write for BoundedText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for ch in text.chars() {
            let ch = if ch.is_control() { ' ' } else { ch };
            if self.text.len() + ch.len_utf8() > self.limit {
                self.truncated = true;
                return Ok(());
            }
            self.text.push(ch);
        }
        Ok(())
    }
}

pub use platform::create_file;

pub struct Runtime {
    backend: Arc<Backend>,
    _lease: Arc<SessionLease>,
}
impl Runtime {
    pub fn start(prepared: PreparedSession, policy: Policy) -> Result<Self> {
        policy.validate()?;
        let PreparedSession { directory, lease } = prepared;
        let mut policy_file = create_file(&directory.join("logging-policy.json"))?;
        serde_json::to_writer_pretty(&mut policy_file, &policy)?;
        policy_file.sync_all()?;
        let file = create_file(&directory.join("app-000000.log"))?;
        Ok(Self {
            backend: Arc::new(Backend {
                policy,
                directory,
                writer: Mutex::new(Writer {
                    file,
                    bytes: 0,
                    index: 0,
                    sequence: 0,
                    total_bytes: 0,
                    segments: VecDeque::new(),
                    repeated: None,
                }),
                failure: Mutex::new(None),
            }),
            _lease: lease,
        })
    }
    pub fn install(&self) -> Result<()> {
        log::set_boxed_logger(Box::new(Facade(self.backend.clone())))?;
        log::set_max_level(LevelFilter::Trace);
        Ok(())
    }
    pub fn directory(&self) -> &Path {
        &self.backend.directory
    }
    /// 读取健康状态，不清除故障，应用层负责合并提示。
    pub fn failure(&self) -> Option<String> {
        self.backend
            .failure
            .lock()
            .expect("日志健康状态锁中毒")
            .clone()
    }
    pub fn flush(&self) -> Result<()> {
        self.backend.flush()
    }
}

#[cfg(test)]
#[path = "tests/log_tests.rs"]
mod tests;
