#[cfg(unix)]
use std::fs::Permissions;
#[cfg(windows)]
use std::fs::{File, OpenOptions};
use std::{
    fs,
    path::{Path, PathBuf},
};

use super::atomic_write;

pub(crate) struct WriteBlocker {
    #[cfg(unix)]
    directory: PathBuf,
    #[cfg(unix)]
    permissions: Permissions,
    #[cfg(windows)]
    _file: File,
}

#[cfg(unix)]
impl Drop for WriteBlocker {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.directory, self.permissions.clone());
    }
}

pub(crate) fn block_file_write(path: &Path) -> WriteBlocker {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = path.parent().expect("目标文件应有父目录").to_path_buf();
        let permissions = fs::metadata(&directory).unwrap().permissions();
        let mut readonly = permissions.clone();
        readonly.set_mode(0o555);
        fs::set_permissions(&directory, readonly).unwrap();
        WriteBlocker {
            directory,
            permissions,
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // FILE_SHARE_READ = 1：允许读取，阻止覆盖或删除。
        let _file = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(path)
            .unwrap();
        WriteBlocker { _file }
    }
}

#[test]
fn atomic_write_creates_and_replaces_file() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nested/state.json");
    atomic_write(&path, b"old").unwrap();
    atomic_write(&path, b"new").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn failed_file_commit_preserves_existing_destination() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.json");
    fs::create_dir(&path).unwrap();
    let sentinel = path.join("keep");
    fs::write(&sentinel, "旧状态").unwrap();
    assert!(atomic_write(&path, b"new").is_err());
    assert!(sentinel.is_file());
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
}
