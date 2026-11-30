//! Unix PTY 进程组与工作目录查询；终端会话状态由 PtyProcessInfo 持有。
use anyhow::{Context as _, Result};
use gpui::BackgroundExecutor;
use std::path::PathBuf;

#[derive(Clone, Copy)]
pub(crate) struct ProcessIdGetter {
    handle: i32,
    fallback_pid: u32,
}
impl ProcessIdGetter {
    pub(crate) fn new(handle: i32, fallback_pid: u32) -> Self {
        Self {
            handle,
            fallback_pid,
        }
    }
    pub(in crate::pty_info) fn fallback_pid(&self) -> u32 {
        self.fallback_pid
    }
    pub(in crate::pty_info) fn foreground_pid(&self) -> Option<u32> {
        let pid = unsafe { libc::tcgetpgrp(self.handle) };
        if pid > 0 {
            Some(pid as u32)
        } else {
            (self.fallback_pid > 0).then_some(self.fallback_pid)
        }
    }
}

pub(in crate::pty_info) struct ProcessCwdReader;
impl ProcessCwdReader {
    pub(in crate::pty_info) fn new() -> Self {
        Self
    }
    #[cfg(target_os = "macos")]
    pub(in crate::pty_info) fn read_cwd(&mut self, pid: u32) -> Option<PathBuf> {
        use std::{
            ffi::{OsStr, c_void},
            mem::{MaybeUninit, size_of, size_of_val},
            os::unix::ffi::OsStrExt as _,
        };

        let mut info = MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
        let buffer_size = size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        let written = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                info.as_mut_ptr().cast::<c_void>(),
                buffer_size,
            )
        };
        if written != buffer_size {
            return None;
        }
        let info = unsafe { info.assume_init() };
        let raw_bytes = unsafe {
            std::slice::from_raw_parts(
                info.pvi_cdir.vip_path.as_ptr().cast::<u8>(),
                size_of_val(&info.pvi_cdir.vip_path),
            )
        };
        let end = raw_bytes
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(raw_bytes.len());
        if end == 0 {
            return None;
        }
        Some(PathBuf::from(OsStr::from_bytes(&raw_bytes[..end])))
    }
    #[cfg(not(target_os = "macos"))]
    pub(in crate::pty_info) fn read_cwd(&mut self, pid: u32) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
}

pub(in crate::pty_info) fn terminate_process_tree(
    pid: u32,
    executor: &BackgroundExecutor,
) -> Result<()> {
    use std::{io, time::Duration};

    const PROCESS_KILL_GRACE_PERIOD: Duration = Duration::from_millis(100);
    let pid = pid as i32;
    // 先终止进程组，宽限期后再强制终止。
    let result = unsafe { libc::killpg(pid, libc::SIGTERM) };
    if result != 0 {
        let error = io::Error::last_os_error();
        // 进程在请求关闭前自然退出时，目标已经达到。
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error).context("发送终端进程组终止信号失败");
        }
    }
    let timer = executor.clone();
    executor
        .spawn(async move {
            timer.timer(PROCESS_KILL_GRACE_PERIOD).await;
            let result = unsafe { libc::killpg(pid, libc::SIGKILL) };
            if result != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    log::warn!("终端进程组强制终止失败；错误类别={:?}", error.kind());
                }
            }
        })
        .detach();
    Ok(())
}
