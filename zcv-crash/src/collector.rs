//! 辅助进程独占转储写入与摘要发布，持有会话保护直到采集结束。
use crate::{CONNECT_TIMEOUT, MODE, SHUTDOWN_MESSAGE, report::publish_report, socket_path};
use anyhow::{Context as _, Result};
use minidumper::{LoopAction, MinidumpBinary, Server, SocketName};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use zcv_log::{SessionLease, create_file};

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
struct Collector {
    directory: PathBuf,
    shutdown: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    _lease: SessionLease,
}
impl minidumper::ServerHandler for Collector {
    fn create_minidump_file(&self) -> io::Result<(File, PathBuf)> {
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
        if kind == SHUTDOWN_MESSAGE {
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
        }),
        &shutdown,
        None,
    )?;
    Ok(())
}
