use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub(super) fn config_dir() -> &'static Path {
    static CONFIG_DIR: OnceLock<PathBuf> = OnceLock::new();
    CONFIG_DIR
        .get_or_init(|| {
            // 配置目录是所有持久化数据的根；
            // 缺少主目录时必须在最早的使用点失败，不能把进程当前目录当作数据目录静默继续。
            home_dir()
                .expect("无法确定用户主目录：缺少 HOME/USERPROFILE 环境变量")
                .join(".zcv")
        })
        .as_path()
}

/// 解析当前平台的用户主目录（Windows 读取 `USERPROFILE`，其他平台读取 `HOME`）。
pub fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME");

    home.map(PathBuf::from)
}
