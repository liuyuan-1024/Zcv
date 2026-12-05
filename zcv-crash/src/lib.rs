//! 由入口装配的本地崩溃采集；辅助进程不初始化 GUI 或业务模块。
mod platform;
mod report;
use anyhow::{Context as _, Result, bail};
use crash_handler::{CrashEventResult, CrashHandler};
use minidumper::{Client, LoopAction, MinidumpBinary, Server, SocketName};
use std::{
    fmt::{self, Write as _},
    fs::{self, File},
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use zcv_log::{Session, SessionLease, create_file};

const MODE: &str = "--zcv-crash-collector";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// 在初始化完整日志后端之前调用一次，结果独立于运行日志与原生采集。
pub fn prepare_emergency(directory: &Path) -> Result<()> {
    let incident = directory.join("incident");
    fs::create_dir(&incident)
        .with_context(|| format!("创建事故材料目录失败：{}", incident.display()))?;
    let panic_file = create_file(&incident.join("panic.txt"))?;
    let mut instructions = create_file(&incident.join("分享说明.txt"))?;
    instructions.write_all("材料仅保存在本机，不自动上传。\n摘要与运行日志也请先检查再分享。\npanic.txt 包含线程、源码位置与堆栈；动态 panic 消息不保存，避免泄露文档与凭据。\n原生转储 dump.dmp 可能包含文档、密钥和其他内存数据，不宜直接公开到 GitHub。请检查后通过合适的私密渠道提供。\n".as_bytes())?;
    install_panic_hook(panic_file);
    Ok(())
}

pub struct Runtime {
    handler: Option<Arc<CrashHandler>>,
    client: Arc<Client>,
    child: Child,
    healthy: bool,
}
impl Runtime {
    pub fn start(directory: &Path) -> Result<Self> {
        fs::create_dir_all(directory.join("incident"))
            .with_context(|| format!("准备原生事故目录失败：{}", directory.display()))?;
        let socket = socket_path(directory);
        let mut diagnostics = create_file(&directory.join("collector.log"))?;
        writeln!(
            diagnostics,
            "角色=崩溃采集器 会话={}",
            directory
                .file_name()
                .expect("会话应有名称")
                .to_string_lossy()
        )?;
        let mut child = Command::new(std::env::current_exe()?)
            .arg(MODE)
            .arg(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(diagnostics))
            .spawn()
            .context("启动崩溃采集进程失败")?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let connector = thread::spawn({
            let cancelled = cancelled.clone();
            move || {
                while !cancelled.load(Ordering::Acquire) {
                    if let Ok(client) = Client::with_name(SocketName::Path(&socket)) {
                        let result = client.ping().map(|()| client);
                        if sender.send(result).is_err() {
                            return;
                        }
                        return;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            }
        });
        let start = Instant::now();
        let connected = loop {
            match receiver.recv_timeout(Duration::from_millis(25)) {
                Ok(result) => break result.context("崩溃采集器就绪确认失败"),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    break Err(anyhow::anyhow!("崩溃采集器连接任务提前结束"));
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    break Err(anyhow::anyhow!(
                        "崩溃采集器提前退出：{status}；详情见 {}",
                        directory.join("collector.log").display()
                    ));
                }
                Ok(None) => {}
                Err(error) => break Err(error).context("检查崩溃采集器状态失败"),
            }
            if start.elapsed() >= CONNECT_TIMEOUT {
                break Err(anyhow::anyhow!("崩溃采集进程握手超时"));
            }
        };
        cancelled.store(true, Ordering::Release);
        let client = match connected {
            Ok(client) => Arc::new(client),
            Err(error) => {
                terminate(&mut child);
                // 关闭子进程会断开尚未完成的 IPC；连接任务不拥有业务状态。
                drop(connector);
                return Err(error);
            }
        };
        connector
            .join()
            .map_err(|_| anyhow::anyhow!("崩溃采集器连接任务 panic"))?;
        let handler = unsafe {
            let client = client.clone();
            let requested = AtomicBool::new(false);
            platform::attach_handler(crash_handler::make_crash_event(
                move |context: &crash_handler::CrashContext| {
                    if requested.swap(true, Ordering::AcqRel) {
                        return CrashEventResult::Handled(false);
                    }
                    CrashEventResult::Handled(platform::request_dump(&client, context))
                },
            ))
        };
        let handler = match handler {
            Ok(handler) => handler,
            Err(error) => {
                terminate(&mut child);
                return Err(error).context("安装原生崩溃处理器失败");
            }
        };
        Ok(Self {
            handler: Some(handler),
            client,
            child,
            healthy: true,
        })
    }
    pub fn check_health(&mut self) -> Result<()> {
        if self.healthy
            && let Some(status) = self.child.try_wait()?
        {
            self.healthy = false;
            bail!("崩溃采集进程提前退出：{status}");
        }
        Ok(())
    }
    pub fn shutdown(mut self) -> Result<()> {
        self.handler.take();
        let send = self.client.send_message(1, Vec::new());
        let start = Instant::now();
        while self.child.try_wait()?.is_none() {
            if start.elapsed() >= SHUTDOWN_TIMEOUT {
                terminate(&mut self.child);
                bail!("崩溃采集进程关闭超时，已终止");
            }
            thread::sleep(Duration::from_millis(20));
        }
        send.context("发送采集器关闭消息失败")?;
        Ok(())
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            terminate(&mut self.child);
        }
    }
}
fn terminate(child: &mut Child) {
    if let Err(error) = child.kill() {
        eprintln!("终止崩溃采集进程失败：{error}");
    }
    if let Err(error) = child.wait() {
        eprintln!("等待崩溃采集进程失败：{error}");
    }
}

/// 仅在进程入口调用；返回 Some 表示本进程是采集器。
pub fn run_collector_mode(args: &[std::ffi::OsString]) -> Option<Result<()>> {
    if args.get(1).is_none_or(|arg| arg != MODE) {
        return None;
    }
    Some(match args.get(2) {
        Some(directory) if args.len() == 3 => collect(Path::new(directory)),
        _ => Err(anyhow::anyhow!("崩溃采集器参数无效")),
    })
}
fn socket_path(directory: &Path) -> PathBuf {
    // 名称仅用于本地 IPC；不受用户配置目录长度影响。
    std::env::temp_dir().join(format!(
        "zcv-{}.sock",
        directory
            .file_name()
            .expect("会话目录应有名称")
            .to_string_lossy()
    ))
}
struct Collector {
    directory: PathBuf,
    shutdown: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    _lease: SessionLease,
    watchdog: platform::DumpWatchdog,
}
impl minidumper::ServerHandler for Collector {
    fn create_minidump_file(&self) -> io::Result<(File, PathBuf)> {
        self.watchdog.start();
        let path = self.directory.join("incident/dump.dmp.partial");
        match create_file(&path) {
            Ok(file) => Ok((file, path)),
            Err(error) => {
                if let Err(report_error) =
                    publish_report(&self.directory, Err(format!("创建转储失败：{error}")))
                {
                    eprintln!("保存转储失败摘要失败：{report_error:#}");
                }
                Err(error)
            }
        }
    }
    fn on_minidump_created(&self, result: Result<MinidumpBinary, minidumper::Error>) -> LoopAction {
        let result = match result {
            Ok(dump) => dump
                .file
                .sync_all()
                .and_then(|()| {
                    drop(dump.file);
                    fs::rename(dump.path, self.directory.join("incident/dump.dmp"))
                })
                .map_err(|error| error.to_string()),
            Err(error) => Err(format!("{error}")),
        };
        if let Err(error) = publish_report(&self.directory, result)
            && let Err(write_error) = fs::write(
                self.directory.join("collector-error.txt"),
                format!("发布崩溃摘要失败：{error:#}"),
            )
        {
            eprintln!("保存采集器错误失败：{write_error}");
        }
        LoopAction::Exit
    }
    fn on_message(&self, kind: u32, _: Vec<u8>) {
        if kind == 1 {
            self.shutdown.store(true, Ordering::Release);
        }
    }
    fn on_client_connected(&self, _: usize) -> LoopAction {
        self.connected.store(true, Ordering::Release);
        LoopAction::Continue
    }
    fn on_client_disconnected(&self, _: usize) -> LoopAction {
        LoopAction::Exit
    }
}
fn collect(directory: &Path) -> Result<()> {
    let lease = SessionLease::protect(directory)?;
    let session: Session = serde_json::from_slice(&fs::read(directory.join("session.json"))?)?;
    let watchdog = platform::DumpWatchdog::new(session.process_id)?;
    let mut server = Server::with_name(SocketName::Path(&socket_path(directory)))
        .context("创建崩溃采集本地 IPC 失败")?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let connected = Arc::new(AtomicBool::new(false));
    thread::spawn({
        let shutdown = shutdown.clone();
        let connected = connected.clone();
        move || {
            thread::sleep(CONNECT_TIMEOUT);
            if !connected.load(Ordering::Acquire) {
                shutdown.store(true, Ordering::Release);
            }
        }
    });
    server.run(
        Box::new(Collector {
            directory: directory.into(),
            shutdown: shutdown.clone(),
            connected,
            _lease: lease,
            watchdog,
        }),
        &shutdown,
        None,
    )?;
    Ok(())
}
fn publish_report(directory: &Path, dump: std::result::Result<(), String>) -> Result<()> {
    let session: Session = serde_json::from_slice(&fs::read(directory.join("session.json"))?)?;
    let (panic, panic_note) = match fs::read(directory.join("incident/panic.txt")) {
        Ok(bytes) => (
            String::from_utf8(bytes).unwrap_or_else(|error| {
                format!(
                    "panic 记录部分 UTF-8 不完整：\n{}",
                    String::from_utf8_lossy(error.as_bytes())
                )
            }),
            String::new(),
        ),
        Err(error) => (
            String::new(),
            format!("panic 元数据缺失，无法核对是否发生过 Rust panic：{error}"),
        ),
    };
    let dump_bytes =
        fs::metadata(directory.join("incident/dump.dmp")).map_or(0, |metadata| metadata.len());
    let budget_note = match fs::read(directory.join("logging-policy.json"))
        .context("读取会话日志策略失败")
        .and_then(|bytes| {
            serde_json::from_slice::<zcv_log::Policy>(&bytes).context("解析会话日志策略失败")
        }) {
        Ok(policy) if dump_bytes > policy.crash_budget_bytes => {
            "本事故超出崩溃预算，保留最近事故；活跃采集与最近事故可能暂时超额。".to_owned()
        }
        Ok(_) => "崩溃材料采用独立保留预算。".to_owned(),
        Err(error) => format!("会话日志策略不可用，无法核对事故预算：{error:#}"),
    };
    let exception = report::exception_summary(&directory.join("incident/dump.dmp"))
        .unwrap_or_else(|error| format!("原生异常详情缺失：{error:#}"));
    let mut file = create_file(&directory.join("incident/摘要.txt.partial"))?;
    writeln!(
        file,
        "事故：{}-incident\n会话：{}\n版本：{}\n提交：{}\n构建：{}\n系统：{} / {}\n时间（Unix 秒）：{}\n类型：{}\n{exception}\n转储：{}\n日志：会话目录下 app-*.log\n{budget_note}\n\n{}",
        session.id,
        session.id,
        session.version,
        session.commit,
        session.build,
        session.os,
        session.arch,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs(),
        if panic.is_empty() {
            "原生致命异常"
        } else {
            "Rust panic（与原生终止为同一事故）"
        },
        match dump {
            Ok(()) => "dump.dmp（原始内存材料，尚未符号化）".into(),
            Err(error) => format!("采集失败，保留部分材料：{error}"),
        },
        format_args!("{panic_note}\n{panic}")
    )?;
    file.sync_all().context("同步事故摘要失败")?;
    drop(file);
    fs::rename(
        directory.join("incident/摘要.txt.partial"),
        directory.join("incident/摘要.txt"),
    )
    .with_context(|| format!("原子发布事故摘要失败：{}", directory.display()))?;
    Ok(())
}

// 固定容量应急格式化与预开的独立文件，不获取普通日志锁。
struct EmergencyText {
    bytes: [u8; 65536],
    len: usize,
}
impl fmt::Write for EmergencyText {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut end = text.len().min(self.bytes.len() - self.len);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.bytes[self.len..self.len + end].copy_from_slice(&text.as_bytes()[..end]);
        self.len += end;
        Ok(())
    }
}
fn install_panic_hook(file: File) {
    let entered = AtomicBool::new(false);
    std::panic::set_hook(Box::new(move |info| {
        if entered.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut text = EmergencyText {
            bytes: [0; 65536],
            len: 0,
        };
        let thread = thread::current();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str));
        let kind = match message {
            Some(message) if message.starts_with("called `Result::unwrap()") => {
                "Result::unwrap 失败（错误值已省略）"
            }
            Some(message) if message.starts_with("called `Option::unwrap()") => {
                "Option::unwrap 失败"
            }
            Some(message) if message.starts_with("assertion") => "断言失败（动态内容已省略）",
            Some(message) if message.starts_with("index out of bounds") => "索引越界",
            _ => "panic（动态消息已省略，可能包含文档或凭据）",
        };
        let _ = writeln!(
            text,
            "Rust panic\n线程：{:?} / {}\n位置：{:?}\n消息分类：{kind}",
            thread.id(),
            thread.name().unwrap_or("未命名"),
            info.location()
        );
        let mut output = &file;
        if let Err(error) = output.write_all(&text.bytes[..text.len]) {
            eprintln!("应急 panic 元数据写入失败：{error}");
        }
        text.len = 0;
        let _ = writeln!(
            text,
            "{}\n[堆栈最多 64 KiB，尚未核对发布符号]",
            std::backtrace::Backtrace::force_capture()
        );
        if let Err(error) = output
            .write_all(&text.bytes[..text.len])
            .and_then(|()| file.sync_data())
        {
            eprintln!("应急 panic 堆栈写入失败：{error}");
        }
    }));
}

#[cfg(test)]
#[path = "tests/runtime_tests.rs"]
mod tests;
