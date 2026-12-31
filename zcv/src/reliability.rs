//! 应用入口拥有诊断会话，各项能力独立启动、报告故障和结束。
mod platform;
use anyhow::{Context as _, Result};
use gpui::App;
use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};
use zcv_actions::OpenLogsDirectory;
use zcv_crash::Runtime as CrashRuntime;
use zcv_log::{Policy, PreparedSession, Runtime as LogRuntime, Session};

use crate::feedback::report_error;

#[derive(Clone)]
pub(crate) struct Reliability(Rc<Capabilities>);
struct Capabilities {
    root: PathBuf,
    policy: Policy,
    // 日志后端不可用时，仍保护应急记录和独立采集器使用的会话。
    session: Option<PreparedSession>,
    log: Result<LogRuntime, String>,
    emergency: Result<(), String>,
    crash: RefCell<Result<Option<CrashRuntime>, String>>,
}
impl Reliability {
    pub(crate) fn start() -> Result<Self> {
        // 配置错误与环境能力故障分开；不以默认策略掩盖非法配置。
        let policy = zcv_settings::startup_logging_policy().context("解析日志启动配置失败")?;
        policy.validate()?;
        let session = Session::new(
            env!("CARGO_PKG_VERSION"),
            env!("ZCV_COMMIT"),
            env!("ZCV_BUILD_ID"),
        );
        Self::prepare(zcv_settings::config_dir().join("logs"), policy, session)
    }
    fn prepare(root: PathBuf, policy: Policy, session: Session) -> Result<Self> {
        let prepared = match PreparedSession::new(&root, &session) {
            Ok(prepared) => prepared,
            Err(error) => {
                let reason = format!("准备诊断会话失败：{error:#}");
                return Ok(Self(Rc::new(Capabilities {
                    root,
                    policy,
                    session: None,
                    log: Err(reason.clone()),
                    emergency: Err(reason.clone()),
                    crash: RefCell::new(Err(reason)),
                })));
            }
        };
        let emergency = zcv_crash::prepare_emergency(prepared.directory())
            .map_err(|error| format!("准备 panic 应急记录失败：{error:#}"));
        let log = match LogRuntime::start(prepared.clone(), policy.clone()) {
            Ok(log) => {
                // 重复安装属于进程装配错误，不是可降级的文件系统故障。
                log.install().context("安装日志门面失败")?;
                log::info!(target: "zcv::lifecycle", "启动会话={} 版本={} 提交={} 构建={} 系统={} 架构={} 角色=主进程", session.id, session.version, session.commit, session.build, session.os, session.arch);
                Ok(log)
            }
            Err(error) => Err(format!("启动运行日志失败：{error:#}")),
        };
        let crash = CrashRuntime::start(prepared.directory())
            .map(Some)
            .map_err(|error| format!("启动原生崩溃采集失败：{error:#}"));
        Ok(Self(Rc::new(Capabilities {
            root,
            policy,
            session: Some(prepared),
            log,
            emergency,
            crash: RefCell::new(crash),
        })))
    }
    /// 窗口创建后安装反馈入口，保证故障由可见窗口承载。
    pub(crate) fn install(&self, cx: &mut App) {
        let root = self.0.root.clone();
        cx.on_action(move |_: &OpenLogsDirectory, cx| {
            match std::fs::create_dir_all(&root)
                .with_context(|| format!("创建实际日志目录失败：{}", root.display()))
            {
                Ok(()) => cx.open_with_system(&root),
                Err(error) => report_error(
                    zcv_i18n::fmt::workspace::open_logs_directory_failed(cx, format!("{error:#}")),
                    cx,
                ),
            }
        });
        if self.0.session.is_none() {
            if let Err(error) = &self.0.log {
                report_error(
                    format!(
                        "诊断会话不可用：{error}；运行日志、panic 记录和原生崩溃采集均不可用。"
                    ),
                    cx,
                );
            }
        } else {
            let mut failures = Vec::new();
            if let Err(error) = &self.0.log {
                failures.push(format!("运行日志不可用：{error}"));
            }
            if let Err(error) = &self.0.emergency {
                failures.push(format!("panic 记录不可用：{error}"));
            }
            if let Err(error) = &*self.0.crash.borrow() {
                failures.push(format!("原生崩溃采集不可用：{error}"));
            }
            if !failures.is_empty() {
                report_error(format!("诊断能力受限：\n{}", failures.join("\n")), cx);
            }
        }
        if self.0.session.is_some() {
            let root = self.0.root.clone();
            let policy = self.0.policy.clone();
            // 历史维护不持有日志写入锁，也不参与当前会话启动结果。
            cx.spawn(async move |cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        zcv_log::cleanup(&root, &policy)
                            .with_context(|| format!("清理历史诊断材料失败：{}", root.display()))
                    })
                    .await;
                if let Err(error) = result {
                    log::error!(target: "zcv::diagnostics", "历史诊断材料维护失败：{error:#}");
                    cx.update(|cx| {
                        report_error(
                            format!("历史诊断材料清理未完成，保留预算未能落实：{error:#}"),
                            cx,
                        )
                    });
                }
            })
            .detach();
        }
        let capabilities = self.0.clone();
        cx.spawn(async move |cx| {
            let mut reported_log_failure = false;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let crash_failure = capabilities
                    .crash
                    .borrow_mut()
                    .as_mut()
                    .ok()
                    .and_then(Option::as_mut)
                    .and_then(|crash| crash.check_health().err());
                let log_failure = if !reported_log_failure {
                    capabilities.log.as_ref().ok().and_then(|log| log.failure())
                } else {
                    None
                };
                if log_failure.is_some() {
                    reported_log_failure = true;
                }
                if crash_failure.is_some() || log_failure.is_some() {
                    cx.update(|cx| {
                        if let Some(error) = crash_failure {
                            report_error(format!("崩溃采集不可用：{error:#}"), cx);
                        }
                        if let Some(error) = log_failure {
                            report_error(error, cx);
                        }
                    });
                }
            }
        })
        .detach();
    }
    pub(crate) fn shutdown(self) -> Result<()> {
        log::info!(target: "zcv::lifecycle", "应用正常退出");
        let crash_result = match &mut *self.0.crash.borrow_mut() {
            Ok(crash) => crash.take().map(|crash| crash.shutdown()).transpose(),
            Err(_) => Ok(None),
        };
        let log_result = match &self.0.log {
            Ok(log) => log.flush(),
            Err(_) => Ok(()),
        };
        // 两项关闭都执行，不让其中一个错误短路另一项。
        match (crash_result, log_result) {
            (Err(crash), Err(log)) => {
                anyhow::bail!("关闭崩溃采集失败：{crash:#}；刷新日志失败：{log:#}")
            }
            (Err(error), _) | (_, Err(error)) => Err(error),
            _ => Ok(()),
        }
    }
}
pub(crate) fn startup_error(message: &str) {
    platform::show_error(message);
}

#[cfg(test)]
#[path = "reliability/tests/reliability_tests.rs"]
mod tests;
