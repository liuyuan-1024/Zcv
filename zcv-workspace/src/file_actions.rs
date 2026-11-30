//! 工作区各文件视图共用的系统文件操作，不拥有菜单或选择状态。
use anyhow::{Context as _, Result};
use gpui::App;
use std::path::Path;

/// 目录直接打开，文件定位并选中；具体系统调用交给 GPUI。
/// GPUI 不返回系统打开结果，此结果只覆盖目标检查与请求提交前的失败。
pub fn open_in_file_manager(path: &Path, cx: &App) -> Result<()> {
    let metadata = path
        .metadata()
        .with_context(|| format!("无法访问文件管理器目标：{}", path.display()))?;
    if metadata.is_dir() {
        cx.open_with_system(path);
    } else {
        cx.reveal_path(path);
    }
    Ok(())
}
