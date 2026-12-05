//! 本地崩溃诊断：独立采集进程与 panic 应急记录由应用入口装配。
mod collector;
mod emergency;
mod platform;
mod report;
mod runtime;

pub use collector::run_collector_mode;
pub use emergency::prepare_emergency;
pub use runtime::Runtime;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const MODE: &str = "--zcv-crash-collector";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const SHUTDOWN_MESSAGE: u32 = 1;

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
