//! 终端进程能力的唯一入口；平台后端只拥有系统资源和查询缓存。
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as native;
#[cfg(windows)]
use windows as native;

pub(crate) use native::ProcessIdGetter;
pub(super) use native::{ProcessCwdReader, terminate_process_tree};
