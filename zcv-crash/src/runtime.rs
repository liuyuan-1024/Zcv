//! 主进程拥有处理器与采集子进程；所有启动失败路径由进程守卫回收。
use anyhow::{Context as _, Result, bail};
use crash_handler::{CrashEventResult, CrashHandler};
use minidumper::{Client, SocketName};
use std::{
    io::Write as _,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use zcv_log::create_file;

use crate::{CONNECT_TIMEOUT, MODE, SHUTDOWN_MESSAGE, SHUTDOWN_TIMEOUT, platform, socket_path};

pub struct Runtime {
    handler: Arc<CrashHandler>,
    collector: ConnectedCollector,
    healthy: bool,
}

impl Runtime {
    pub fn start(directory: &Path) -> Result<Self> {
        std::fs::create_dir_all(directory.join("incident"))
            .with_context(|| format!("准备原生事故目录失败：{}", directory.display()))?;
        let mut process = CollectorProcess::spawn(directory)?;
        let socket = socket_path(directory);
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        let client = process
            .exchange(deadline, ExitExpectation::Running, move || {
                loop {
                    if let Ok(client) = Client::with_name(SocketName::Path(&socket)) {
                        client.ping().context("崩溃采集器就绪确认失败")?;
                        return Ok(Arc::new(client));
                    }
                    if Instant::now() >= deadline {
                        bail!("连接崩溃采集器超时");
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            })
            .context("崩溃采集器握手失败")?;
        let collector = ConnectedCollector { process, client };
        let watchdog = Arc::new(platform::DumpWatchdog::new(collector.process.child.id())?);
        let requested = AtomicBool::new(false);
        let handler = unsafe {
            let client = collector.client.clone();
            let request_watchdog = watchdog.clone();
            platform::attach_handler(
                crash_handler::make_crash_event(move |context: &crash_handler::CrashContext| {
                    if requested.swap(true, Ordering::AcqRel) {
                        return CrashEventResult::Handled(false);
                    }
                    // 保护从请求发出前开始，不依赖采集器是否已收到通知。
                    request_watchdog.start();
                    CrashEventResult::Handled(platform::request_dump(&client, context))
                }),
                &watchdog,
            )
        }
        .context("安装原生崩溃处理器失败")?;
        Ok(Self {
            handler,
            collector,
            healthy: true,
        })
    }

    pub fn check_health(&mut self) -> Result<()> {
        if !self.healthy {
            return Ok(());
        }
        let status = self
            .collector
            .process
            .child
            .try_wait()
            .inspect_err(|_| self.healthy = false)
            .context("检查崩溃采集器状态失败")?;
        if let Some(status) = status {
            self.healthy = false;
            bail!("崩溃采集进程提前退出：{status}");
        }
        Ok(())
    }

    pub fn shutdown(self) -> Result<()> {
        let Self {
            handler,
            collector:
                ConnectedCollector {
                    mut process,
                    client,
                },
            ..
        } = self;
        drop(handler);
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        process.exchange(deadline, ExitExpectation::Exiting, move || {
            let result = client
                .send_message(SHUTDOWN_MESSAGE, [])
                .context("发送采集器关闭消息失败");
            // Windows socket 析构会等待对端，连接关闭也必须计入通信期限。
            drop(client);
            result
        })?;
        loop {
            if let Some(status) = process.child.try_wait().context("等待采集器关闭失败")? {
                if !status.success() {
                    bail!("崩溃采集器关闭失败：{status}");
                }
                return Ok(());
            }
            if Instant::now() >= deadline {
                bail!("崩溃采集进程关闭超时，终止采集器");
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

// 先回收子进程再释放连接，避免 Windows socket 析构等待仍存活的对端。
struct ConnectedCollector {
    process: CollectorProcess,
    client: Arc<Client>,
}

struct CollectorProcess {
    child: Child,
}

#[derive(Clone, Copy)]
enum ExitExpectation {
    Running,
    Exiting,
}

impl CollectorProcess {
    fn spawn(directory: &Path) -> Result<Self> {
        let mut diagnostics = create_file(&directory.join("collector.log"))?;
        writeln!(
            diagnostics,
            "角色=崩溃采集器 会话={}",
            directory
                .file_name()
                .expect("会话应有名称")
                .to_string_lossy()
        )?;
        let child = Command::new(std::env::current_exe()?)
            .arg(MODE)
            .arg(directory)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(diagnostics))
            .spawn()
            .context("启动崩溃采集进程失败")?;
        Ok(Self { child })
    }

    /// IPC 可能阻塞，等待者在截止时间或采集器退出时返回，由进程守卫断开对端。
    fn exchange<T: Send + 'static>(
        &mut self,
        deadline: Instant,
        exit: ExitExpectation,
        operation: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("崩溃采集通信".into())
            .spawn(move || {
                // 接收者超时后已终止对端，结果不再有消费方。
                let _ = sender.send(operation());
            })
            .context("启动崩溃采集通信任务失败")?;
        let result = self.wait_for(&receiver, deadline, exit);
        if let Err(error) = &result
            && let Err(cleanup) = self.terminate()
        {
            bail!("{error:#}；回收崩溃采集器失败：{cleanup:#}");
        }
        result
    }

    fn wait_for<T>(
        &mut self,
        receiver: &mpsc::Receiver<Result<T>>,
        deadline: Instant,
        exit: ExitExpectation,
    ) -> Result<T> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match receiver.recv_timeout(remaining.min(Duration::from_millis(25))) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("崩溃采集通信任务提前结束"),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if matches!(exit, ExitExpectation::Running)
                && let Some(status) = self.child.try_wait().context("检查崩溃采集器状态失败")?
            {
                bail!("崩溃采集器提前退出：{status}");
            }
            if Instant::now() >= deadline {
                bail!("崩溃采集通信超时");
            }
        }
    }
    fn terminate(&mut self) -> Result<()> {
        if self
            .child
            .try_wait()
            .context("检查采集器退出状态失败")?
            .is_none()
        {
            self.child.kill().context("终止崩溃采集进程失败")?;
            self.child.wait().context("等待崩溃采集进程失败")?;
        }
        Ok(())
    }
}

impl Drop for CollectorProcess {
    fn drop(&mut self) {
        if let Err(error) = self.terminate() {
            eprintln!("回收崩溃采集进程失败：{error:#}");
        }
    }
}

#[cfg(test)]
#[path = "tests/runtime_tests.rs"]
mod tests;
