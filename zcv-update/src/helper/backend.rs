//! helper 拥有的更新事务协议与共同进程启动流程。
use crate::UpdateTransaction;
use anyhow::{Context as _, Result};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

/// 一次事务中平台后端暂存的新版本与旧版本备份。
pub(crate) struct StagedUpdate {
    /// 切换前的新版本候选目录。
    pub(crate) candidate_path: PathBuf,
    /// 切换后旧版本所在路径；用于清理或回滚。
    pub(crate) previous_path: PathBuf,
}

/// helper 启动新版本后持有的进程句柄。
pub(crate) trait StartedProcess {
    /// 进程已退出时返回退出状态描述；仍在运行时返回 `None`。
    fn exit_status(&mut self) -> Result<Option<String>>;
    fn kill(&mut self);
    fn wait(&mut self);
}

impl StartedProcess for Child {
    fn exit_status(&mut self) -> Result<Option<String>> {
        Ok(self
            .try_wait()
            .context("无法查询新版本进程状态")?
            .map(|status| status.to_string()))
    }

    fn kill(&mut self) {
        let _ = Child::kill(self);
    }

    fn wait(&mut self) {
        let _ = Child::wait(self);
    }
}

/// 平台后端为更新事务提供的原语。
///
/// 共同流程（暂存校验→原子切换→启动→启动确认→清理或回滚）由
/// `crate::helper::run_apply` 拥有；后端只承载系统调用、路径布局与进程退出等待。
pub(crate) trait ApplyBackend {
    fn wait_for_process_exit(&self, pid: u32) -> Result<()>;

    /// 复制并校验新版本到候选目录，返回切换所需的路径布局。
    fn stage(&self, transaction: &UpdateTransaction) -> Result<StagedUpdate>;

    /// 用候选目录替换安装目录；失败时旧版本必须仍在安装目录。
    fn switch(&self, transaction: &UpdateTransaction, staged: &StagedUpdate) -> Result<()>;

    /// 切换到新版本后失败时，把旧版本恢复到安装目录。
    fn rollback(&self, transaction: &UpdateTransaction, staged: &StagedUpdate) -> Result<()>;

    /// 清理候选与备份残留；失败只影响残留文件，不影响事务结果。
    fn cleanup(&self, transaction: &UpdateTransaction, staged: &StagedUpdate);

    fn launch(&self, app: &Path, update: Option<(&str, &Path)>) -> Result<Box<dyn StartedProcess>> {
        launch_application(app, update)
    }

    fn startup_timeout(&self) -> Duration {
        Duration::from_secs(30)
    }

    fn poll_interval(&self) -> Duration {
        Duration::from_millis(100)
    }
}

/// 启动指定应用目录；可选注入启动确认所需的进程环境变量。
fn launch_application(
    app: &Path,
    update: Option<(&str, &Path)>,
) -> Result<Box<dyn StartedProcess>> {
    let executable = crate::platform::application_executable_path(app);
    let mut command = Command::new(&executable);
    command
        .current_dir(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some((transaction_id, ack_path)) = update {
        command.env("ZCV_UPDATE_TRANSACTION_ID", transaction_id);
        command.env("ZCV_UPDATE_ACK_PATH", ack_path);
    }
    let child = command
        .spawn()
        .with_context(|| format!("无法启动 {}", executable.display()))?;
    Ok(Box::new(child))
}
