//! Windows 的转储确认没有库级超时；采集器预开目标句柄并独立限制等待。
use anyhow::{Context as _, Result};
use crash_handler::{CrashHandler, ExceptionCode};
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess},
};

pub(super) fn install_panic_capture(handler: Weak<CrashHandler>) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        // Rust 的快速失败终止会绕过异常处理器，须在应急记录完成后主动请求转储。
        // 弱引用不延长原生处理器生命周期；运行时关闭后不再发起采集。
        if let Some(handler) = handler.upgrade() {
            handler.simulate_exception(Some(ExceptionCode::Abort as i32));
        }
    }));
}

struct Target(HANDLE);
// 进程句柄由 watchdog 线程独占，关闭前不交给其他线程。
unsafe impl Send for Target {}
impl Drop for Target {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
pub(crate) struct DumpWatchdog {
    started: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl DumpWatchdog {
    pub(crate) fn new(pid: u32) -> Result<Self> {
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if handle.is_null() {
            return Err(std::io::Error::last_os_error()).context("准备目标进程超时保护失败");
        }
        let target = Target(handle);
        let started = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let worker = thread::spawn({
            let started = started.clone();
            let stopped = stopped.clone();
            move || {
                let mut deadline = None;
                while !stopped.load(Ordering::Acquire) {
                    if started.load(Ordering::Acquire) && deadline.is_none() {
                        deadline = Some(Instant::now());
                    }
                    if deadline.is_some_and(|time| time.elapsed() >= Duration::from_secs(15)) {
                        // 使用预开的进程句柄，避免 PID 重用后终止其他进程。
                        unsafe {
                            TerminateProcess(target.0, 0xc0000005);
                        }
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                drop(target);
            }
        });
        Ok(Self {
            started,
            stopped,
            worker: Some(worker),
        })
    }
    pub(crate) fn start(&self) {
        self.started.store(true, Ordering::Release);
    }
}
impl Drop for DumpWatchdog {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            eprintln!("崩溃采集超时保护线程异常退出");
        }
    }
}
