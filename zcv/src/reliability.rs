//! 应用入口持有日志与采集器，窗口关闭不结束诊断运行时。
mod platform;
use anyhow::{Context as _, Result};
use gpui::App;
use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};
use zcv_actions::OpenLogsDirectory;
use zcv_log::{PreparedSession, Runtime as LogRuntime, Session};

use crate::settings_window::report_open_error;

#[derive(Clone)]
pub(crate) struct Reliability {
    log: Arc<LogRuntime>,
    crash: Rc<RefCell<Option<zcv_crash::Runtime>>>,
}
impl Reliability {
    pub(crate) fn start() -> Result<Self> {
        let session = Session::new(
            env!("CARGO_PKG_VERSION"),
            env!("ZCV_COMMIT"),
            env!("ZCV_BUILD_ID"),
        );
        let prepared = PreparedSession::new(&zcv_settings::config_dir().join("logs"), &session)?;
        zcv_crash::prepare_emergency(prepared.directory())?;
        let policy = zcv_settings::startup_logging_policy().context("解析日志启动配置失败")?;
        let log = Arc::new(LogRuntime::start(prepared, policy)?);
        log.install()?;
        log::info!(target: "zcv::lifecycle", "启动会话={} 版本={} 提交={} 构建={} 系统={} 架构={} 角色=主进程", session.id, session.version, session.commit, session.build, session.os, session.arch);
        let crash = zcv_crash::Runtime::start(log.directory()).context("初始化本地崩溃采集失败")?;
        Ok(Self {
            log,
            crash: Rc::new(RefCell::new(Some(crash))),
        })
    }
    pub(crate) fn install(&self, cx: &mut App) {
        let root = self.log.root().to_path_buf();
        cx.on_action(move |_: &OpenLogsDirectory, cx| {
            match std::fs::create_dir_all(&root).context("创建实际日志目录失败") {
                Ok(()) => cx.open_with_system(&root),
                Err(error) => report_open_error(format!("打开日志文件夹失败：{error:#}"), cx),
            }
        });
        let log = self.log.clone();
        let crash = self.crash.clone();
        cx.spawn(async move |cx| {
            let mut reported_log_failure = false;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let crash_failure = crash
                    .borrow_mut()
                    .as_mut()
                    .and_then(|crash| crash.check_health().err());
                let log_failure = if !reported_log_failure {
                    log.failure()
                } else {
                    None
                };
                if log_failure.is_some() {
                    reported_log_failure = true;
                }
                if crash_failure.is_some() || log_failure.is_some() {
                    cx.update(|cx| {
                        if let Some(error) = crash_failure {
                            report_open_error(format!("崩溃采集不可用：{error:#}"), cx);
                        }
                        if let Some(error) = log_failure {
                            report_open_error(error, cx);
                        }
                    });
                }
            }
        })
        .detach();
    }
    pub(crate) fn shutdown(self) -> Result<()> {
        log::info!(target: "zcv::lifecycle", "应用正常退出");
        let result = self
            .crash
            .borrow_mut()
            .take()
            .map(|crash| crash.shutdown())
            .transpose();
        self.log.flush()?;
        result?;
        Ok(())
    }
}
pub(crate) fn startup_error(message: &str) {
    platform::show_error(message);
}
