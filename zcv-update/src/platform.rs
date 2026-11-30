//! 自动更新的应用布局与系统边界。
//!
//! 更新事务和清单流程只依赖这里提供的语义；
//! 平台模块负责当前进程定位、应用布局、产物解压和应用校验等系统差异，并实现 helper 在应用退出后所需的 `ApplyBackend` 原语。

#[cfg(any(target_os = "macos", target_os = "windows"))]
use crate::helper::backend::ApplyBackend;
use anyhow::Result;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInstallation {
    app_path: PathBuf,
    platform_key: &'static str,
}

impl UpdateInstallation {
    pub fn from_process_path(process_path: &Path) -> Result<Self> {
        native::from_process_path(process_path)
    }

    pub fn app_path(&self) -> &Path {
        &self.app_path
    }

    pub fn helper_path(&self) -> PathBuf {
        update_helper_path(&self.app_path)
    }

    pub fn platform_key(&self) -> &'static str {
        self.platform_key
    }
}

pub(crate) fn application_executable_path(app: &Path) -> PathBuf {
    app.join(native::APP_EXECUTABLE_RELATIVE_PATH)
}

fn update_helper_path(app: &Path) -> PathBuf {
    app.join(native::HELPER_RELATIVE_PATH)
}

pub(crate) fn is_application_directory(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some(native::APP_DIRECTORY_NAME)
}

#[cfg(target_os = "macos")]
pub(crate) fn backend() -> impl ApplyBackend {
    macos::MacosBackend
}

#[cfg(target_os = "windows")]
pub(crate) fn backend() -> impl ApplyBackend {
    windows::WindowsBackend
}

pub(crate) use native::{
    APP_DIRECTORY_NAME, archive_entry_is_allowed, extract_archive, replace_file,
    validate_extracted_app,
};
pub use native::{prepare_helper, verify_app};

#[cfg(target_os = "macos")]
use macos as native;
#[cfg(target_os = "windows")]
use windows as native;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod unsupported;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
use unsupported as native;
