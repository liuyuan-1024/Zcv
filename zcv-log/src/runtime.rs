//! 同步文件输出的生命周期、过滤门面、事件合并和轮转。
use crate::{Policy, PreparedSession, SessionLease, create_file};
use anyhow::Result;
use chrono::Utc;
use log::{Level, LevelFilter, Log, Metadata, Record};
use std::{
    collections::VecDeque,
    fmt::{self, Write as _},
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

struct Writer {
    file: File,
    bytes: u64,
    index: u64,
    sequence: u64,
    total_bytes: u64,
    segments: VecDeque<(u64, u64)>,
    repeated: Option<RepeatedEvent>,
}
#[derive(PartialEq, Eq)]
struct Event {
    target: String,
    level: Level,
    thread: ThreadId,
    message: String,
}
struct RepeatedEvent {
    event: Event,
    started: Instant,
    count: u64,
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
        let skipped = writer.repeated.as_ref().map_or(0, |event| event.count);
        if skipped > 0 {
            writer.sequence += 1;
            let line = format!(
                "{} #{} INFO zcv_log event=重复合并 count={}\n",
                Utc::now().to_rfc3339(),
                writer.sequence,
                skipped
            );
            writer.append(&self.directory, &self.policy, &line)?;
            if let Some(event) = &mut writer.repeated {
                event.count = 0;
            }
        }
        writer.file.sync_data()?;
        Ok(())
    }
    fn write(&self, record: &Record<'_>) -> Result<()> {
        // Display 可以执行调用方代码甚至再次记录日志，不能在写入锁内格式化。
        let mut message = BoundedText::new(self.policy.event_bytes - 256);
        let _ = message.write_fmt(*record.args());
        let thread = thread::current();
        let event = Event {
            target: record.target().to_owned(),
            level: record.level(),
            thread: thread.id(),
            message: message.finish(),
        };
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("日志写入锁中毒"))?;
        if let Some(previous) = &mut writer.repeated
            && previous.event == event
            && previous.started.elapsed() < Duration::from_millis(self.policy.repeat_interval_ms)
        {
            previous.count += 1;
            return Ok(());
        }
        let skipped = writer.repeated.as_ref().map_or(0, |event| event.count);
        writer.sequence += 1;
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
        let _ = line.write_str(&event.message);
        let mut line = line.finish();
        line.push('\n');
        writer.append(&self.directory, &self.policy, &line)?;
        writer.repeated = Some(RepeatedEvent {
            event,
            started: Instant::now(),
            count: 0,
        });
        Ok(())
    }
}
impl Writer {
    fn append(&mut self, directory: &Path, policy: &Policy, line: &str) -> Result<()> {
        let rotated = self.bytes + line.len() as u64 > policy.file_bytes;
        if rotated {
            self.file.sync_data()?;
            let next_index = self.index + 1;
            let next_file = create_file(&directory.join(format!("app-{next_index:06}.log")))?;
            let segment = (self.index, self.bytes);
            self.segments.push_back(segment);
            self.index = next_index;
            self.file = next_file;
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
        if self.truncated {
            return Err(fmt::Error);
        }
        for ch in text.chars() {
            let ch = if ch.is_control() { ' ' } else { ch };
            if self.text.len() + ch.len_utf8() > self.limit {
                self.truncated = true;
                return Err(fmt::Error);
            }
            self.text.push(ch);
        }
        Ok(())
    }
}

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
#[path = "runtime/tests/runtime_tests.rs"]
mod tests;
