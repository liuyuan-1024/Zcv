//! 未支持的更新平台明确拒绝操作。

use std::path::Path;

use anyhow::{Result, bail};
use semver::Version;

pub(crate) const APP_DIRECTORY_NAME: &str = "Zcv";
pub(crate) const APP_EXECUTABLE_RELATIVE_PATH: &str = "Zcv";
pub(crate) const HELPER_RELATIVE_PATH: &str = "zcv-update-helper";

pub(super) fn from_process_path(_: &Path) -> Result<super::UpdateInstallation> {
    bail!("当前平台尚不支持应用自动更新")
}

pub(crate) fn archive_entry_is_allowed(_: &str) -> bool {
    false
}

pub(crate) fn validate_extracted_app(_: &Path) -> Result<()> {
    bail!("当前平台尚不支持应用自动更新")
}

pub fn prepare_helper(_: &Path) -> Result<()> {
    bail!("当前平台尚不支持应用自动更新")
}

pub(crate) fn replace_file(temporary: &Path, destination: &Path) -> Result<()> {
    std::fs::rename(temporary, destination)?;
    Ok(())
}

pub fn verify_app(_: &Path, _: &Version) -> Result<()> {
    bail!("当前平台尚不支持应用自动更新")
}

pub(crate) async fn extract_archive(_: &Path, _: &Path, _: Vec<u8>) -> Result<()> {
    bail!("当前平台尚不支持应用自动更新")
}
