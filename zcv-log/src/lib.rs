//! 同步日志后端。入口持有运行时；业务只使用 `log` 门面。
mod platform;
use anyhow::{Context as _, Result, ensure};
use chrono::Utc;
use log::{LevelFilter, Log, Metadata, Record};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fmt::{self, Write as _},
    fs::{self, File, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    io::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Session {
    pub process_id: u32,
    pub id: String,
    pub version: String,
    pub commit: String,
    pub build: String,
    pub os: String,
    pub arch: String,
}
impl Session {
    pub fn new(version: &str, commit: &str, build: &str) -> Self {
        let now = Utc::now();
        let process_id = std::process::id();
        Self {
            process_id,
            id: format!(
                "{}-{process_id}-{}",
                now.format("%Y%m%dT%H%M%S"),
                now.timestamp_subsec_nanos()
            ),
            version: version.into(),
            commit: commit.into(),
            build: build.into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
        }
    }
}

/// 文件锁随句柄释放；清理者不依赖 PID 猜测会话是否活跃。
pub struct SessionLease(File);
impl SessionLease {
    pub fn protect(directory: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("active.lock"))?;
        file.lock_shared()?;
        Ok(Self(file))
    }
    fn acquire(directory: &Path) -> Result<Option<Self>> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(directory.join("active.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error).context("取得会话清理锁失败"),
        }
    }
}
impl Drop for SessionLease {
    fn drop(&mut self) {
        // 关闭句柄同样释放锁；显式解锁用于尽早结束保护。
        if let Err(error) = self.0.unlock() {
            eprintln!("释放日志会话保护失败：{error}");
        }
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
            .map(|(_, _, count)| std::mem::take(count))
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
        if rotated {
            cleanup(directory.parent().expect("日志会话应有根目录"), policy)?;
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

/// 在读取配置前准备身份、目录与保护，供最早应急记录使用。
pub struct PreparedSession {
    root: PathBuf,
    directory: PathBuf,
    lease: SessionLease,
}
impl PreparedSession {
    pub fn new(root: &Path, session: &Session) -> Result<Self> {
        fs::create_dir_all(root)?;
        let _maintenance = maintenance_lock(root)?;
        let directory = root.join(&session.id);
        platform::create_directory(&directory).context("创建独立日志会话失败")?;
        let lease = SessionLease::protect(&directory)?;
        let mut manifest = create_file(&directory.join("session.json"))?;
        serde_json::to_writer_pretty(&mut manifest, session)?;
        manifest.sync_all()?;
        Ok(Self {
            root: root.into(),
            directory,
            lease,
        })
    }
    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

pub struct Runtime {
    backend: Arc<Backend>,
    _lease: SessionLease,
    root: PathBuf,
}
impl Runtime {
    pub fn start(prepared: PreparedSession, policy: Policy) -> Result<Self> {
        policy.validate()?;
        let PreparedSession {
            root,
            directory,
            lease,
        } = prepared;
        cleanup(&root, &policy)?;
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
            root,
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
    pub fn root(&self) -> &Path {
        &self.root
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

fn maintenance_lock(root: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("maintenance.lock"))?;
    file.lock()?;
    Ok(file)
}

/// 清理非活跃会话；日志与事故预算分开，最近事故始终保留。
pub fn cleanup(root: &Path, policy: &Policy) -> Result<()> {
    let _maintenance = maintenance_lock(root)?;
    let mut sessions = Vec::new();
    let mut active_logs = 0u64;
    let mut active_crashes = 0u64;
    let mut latest_active_incident = None;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let directory = entry.path();
        let Some(lease) = SessionLease::acquire(&directory)? else {
            for entry in fs::read_dir(&directory)? {
                let entry = entry?;
                if entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "log")
                {
                    active_logs += entry.metadata()?.len();
                } else if entry.file_name() == "incident" && has_incident(&entry.path())? {
                    active_crashes += tree_size(&entry.path())?;
                    let time = entry.metadata()?.modified()?;
                    latest_active_incident = Some(
                        latest_active_incident
                            .map_or(time, |previous: SystemTime| previous.max(time)),
                    );
                }
            }
            continue;
        };
        sessions.push((directory, lease));
    }
    let mut logs = Vec::new();
    let mut crashes = Vec::new();
    for (directory, _) in &sessions {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if entry.file_name() == "incident" && meta.is_dir() && has_incident(&entry.path())? {
                crashes.push((entry.path(), tree_size(&entry.path())?, meta.modified()?));
            } else if entry.path().extension().is_some_and(|ext| ext == "log") {
                logs.push((entry.path(), meta.len(), meta.modified()?));
            }
        }
    }
    let keep_latest = latest_active_incident
        .is_none_or(|active| crashes.iter().any(|(_, _, time)| *time > active));
    prune_materials(
        logs,
        policy.log_budget_bytes.saturating_sub(active_logs),
        policy.log_days,
        false,
    )?;
    prune_materials(
        crashes,
        policy.crash_budget_bytes.saturating_sub(active_crashes),
        policy.crash_days,
        keep_latest,
    )?;
    for (directory, _) in &sessions {
        let has_logs = fs::read_dir(directory)?
            .collect::<std::io::Result<Vec<_>>>()?
            .iter()
            .any(|entry| entry.path().extension().is_some_and(|ext| ext == "log"));
        if !has_logs && !has_incident(&directory.join("incident"))? {
            fs::remove_dir_all(directory)?;
        }
    }
    Ok(())
}
fn has_incident(directory: &Path) -> Result<bool> {
    for name in [
        "panic.txt",
        "dump.dmp",
        "dump.dmp.partial",
        "摘要.txt",
        "摘要.txt.partial",
    ] {
        match fs::metadata(directory.join(name)) {
            Ok(metadata) if metadata.len() > 0 => return Ok(true),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("检查事故材料失败"),
        }
    }
    Ok(false)
}
fn tree_size(path: &Path) -> Result<u64> {
    let mut size = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        size += if meta.is_dir() {
            tree_size(&entry.path())?
        } else {
            meta.len()
        };
    }
    Ok(size)
}
fn prune_materials(
    mut entries: Vec<(PathBuf, u64, SystemTime)>,
    budget: u64,
    days: u32,
    keep_latest: bool,
) -> Result<()> {
    entries.sort_by_key(|(_, _, time)| *time);
    let last = entries.last().map(|(path, _, _)| path.clone());
    let mut total: u64 = entries.iter().map(|(_, size, _)| size).sum();
    for (path, size, time) in entries {
        if keep_latest && Some(&path) == last.as_ref() {
            continue;
        }
        if total > budget
            || time.elapsed().unwrap_or(Duration::ZERO)
                > Duration::from_secs(u64::from(days) * 86400)
        {
            if path.is_dir() {
                fs::remove_dir_all(path)?;
            } else {
                fs::remove_file(path)?;
            }
            total -= size;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "test/log_tests.rs"]
mod tests;
