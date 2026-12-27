#[cfg(unix)]
use std::{
    fs::{self, Permissions},
    path::PathBuf,
};
#[cfg(windows)]
use std::fs::{File, OpenOptions};
use std::path::Path;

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
