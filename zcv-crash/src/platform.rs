//! 原生处理器的最小平台边界；不调用 UI、普通日志或序列化。
use std::sync::Arc;
#[cfg(not(target_os = "windows"))]
use std::sync::Weak;

use crash_handler::{CrashEvent, CrashHandler};

pub(super) fn attach_handler(
    event: Box<dyn CrashEvent>,
    watchdog: &Arc<DumpWatchdog>,
) -> Result<Arc<CrashHandler>, crash_handler::Error> {
    let handler = Arc::new(CrashHandler::attach(event)?);
    install_panic_capture(Arc::downgrade(&handler), Arc::downgrade(watchdog));
    Ok(handler)
}

#[cfg(target_os = "macos")]
mod macos;
pub(super) unsafe fn request_dump(
    client: &minidumper::Client,
    context: &crash_handler::CrashContext,
) -> bool {
    #[cfg(target_os = "macos")]
    let _threads = unsafe { macos::SuspendedThreads::new() };
    client.request_dump(context).is_ok()
}

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(super) use windows::{DumpWatchdog, install_panic_capture};

#[cfg(not(target_os = "windows"))]
fn install_panic_capture(_: Weak<CrashHandler>, _: Weak<DumpWatchdog>) {}

// macOS 的采集通知使用采集库自身的 2 秒发送与 5 秒确认期限。
#[cfg(not(target_os = "windows"))]
pub(super) struct DumpWatchdog;
#[cfg(not(target_os = "windows"))]
impl DumpWatchdog {
    pub(super) fn new(_: u32) -> anyhow::Result<Self> {
        Ok(Self)
    }
    pub(super) fn start(&self) {}
}
