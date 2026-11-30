use anyhow::Context as _;
use anyhow::Result;
use std::path::Path;

pub(super) fn path_case_sensitive(path: &Path) -> Result<bool> {
    use std::{
        ffi::OsString,
        os::unix::{
            ffi::{OsStrExt as _, OsStringExt as _},
            fs::MetadataExt as _,
        },
        path::PathBuf,
    };

    let existing_path = std::fs::canonicalize(path)
        .with_context(|| format!("无法规范化文件系统路径：{}", path.display()))?;
    let mut current = existing_path.clone();

    for component in existing_path.components().rev() {
        let Some(alternate_name) = alternate_case(component.as_os_str()) else {
            let Some(parent) = current.parent() else {
                break;
            };
            current = parent.to_path_buf();
            continue;
        };
        let parent = current.parent().context("无法确定文件系统路径的父目录")?;
        let alternate_path = parent.join(alternate_name);
        let current_metadata = std::fs::symlink_metadata(&current)
            .with_context(|| format!("无法读取路径元数据：{}", current.display()))?;

        match std::fs::symlink_metadata(&alternate_path) {
            Ok(alternate_metadata) => {
                return Ok(current_metadata.dev() != alternate_metadata.dev()
                    || current_metadata.ino() != alternate_metadata.ino());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("无法读取大小写探测路径：{}", alternate_path.display())
                });
            }
        }
    }

    anyhow::bail!(
        "无法探测路径大小写语义：{}（路径没有可用于无副作用探测的字母组件）",
        path.display()
    );

    fn alternate_case(component: &std::ffi::OsStr) -> Option<OsString> {
        let mut bytes = component.as_bytes().to_vec();
        for byte in &mut bytes {
            if byte.is_ascii_lowercase() {
                *byte = byte.to_ascii_uppercase();
                return Some(OsString::from_vec(bytes));
            }
            if byte.is_ascii_uppercase() {
                *byte = byte.to_ascii_lowercase();
                return Some(OsString::from_vec(bytes));
            }
        }
        None
    }
}

#[cfg(target_os = "linux")]
pub(super) fn requires_poll_watcher(path: &Path) -> bool {
    use std::{ffi::CString, os::unix::ffi::OsStrExt as _};

    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } != 0 {
        return false;
    }

    const V9FS_MAGIC: u64 = 0x0102_1997;
    const NFS_SUPER_MAGIC: u64 = 0x0000_6969;
    const CIFS_MAGIC: u64 = 0xFF53_4D42;
    const SMB_SUPER_MAGIC: u64 = 0x0000_517B;
    const SMB2_MAGIC: u64 = 0xFE53_4D42;
    const FUSE_SUPER_MAGIC: u64 = 0x6573_5546;

    matches!(
        stat.f_type as u64,
        V9FS_MAGIC | NFS_SUPER_MAGIC | CIFS_MAGIC | SMB_SUPER_MAGIC | SMB2_MAGIC | FUSE_SUPER_MAGIC
    )
}
