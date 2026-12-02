//! 文件创建权限属于日志持久化后端。
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};
pub fn create_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("创建诊断文件失败：{}：{error}", path.display()),
        )
    })
}
pub(super) fn create_directory(path: &Path) -> io::Result<()> {
    fs::create_dir(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
