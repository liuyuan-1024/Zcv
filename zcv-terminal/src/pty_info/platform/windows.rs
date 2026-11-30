//! Windows 进程查询缓存与进程树终止。
use anyhow::{Context as _, Result};
use gpui::BackgroundExecutor;
use gpui_util::new_std_command;
use std::path::PathBuf;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Clone, Copy)]
pub(crate) struct ProcessIdGetter {
    fallback_pid: u32,
}
impl ProcessIdGetter {
    pub(crate) fn new(fallback_pid: u32) -> Self {
        Self { fallback_pid }
    }
    pub(in crate::pty_info) fn fallback_pid(&self) -> u32 {
        self.fallback_pid
    }
    pub(in crate::pty_info) fn foreground_pid(&self) -> Option<u32> {
        (self.fallback_pid > 0).then_some(self.fallback_pid)
    }
}

pub(in crate::pty_info) struct ProcessCwdReader {
    system: System,
    refresh_kind: ProcessRefreshKind,
    last_pid: Option<Pid>,
}
impl ProcessCwdReader {
    pub(in crate::pty_info) fn new() -> Self {
        Self {
            system: System::new(),
            refresh_kind: ProcessRefreshKind::nothing()
                .with_cwd(UpdateKind::Always)
                .without_tasks(),
            last_pid: None,
        }
    }
    pub(in crate::pty_info) fn read_cwd(&mut self, pid: u32) -> Option<PathBuf> {
        let pid = Pid::from_u32(pid);
        if self.last_pid.replace(pid) != Some(pid) {
            self.system = System::new();
        }
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            self.refresh_kind,
        );
        self.system.process(pid)?.cwd().map(PathBuf::from)
    }
}

pub(in crate::pty_info) fn terminate_process_tree(pid: u32, _: &BackgroundExecutor) -> Result<()> {
    // ConPTY 不会因关闭事件循环而可靠终止 shell 的子进程树。
    let status = new_std_command("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .status()
        .context("执行 taskkill 终止终端进程树失败")?;
    if !status.success() {
        anyhow::bail!("taskkill 终止终端进程树返回状态 {status}");
    }
    Ok(())
}
