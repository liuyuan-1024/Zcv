//! 单文件与多文件共享的文件显示契约，正文类型独立于文件集合的大小。

use std::path::PathBuf;
use zcv_workspace::DefaultPage;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileDisplayContent {
    /// 真实文本投影已安装到该 Editor 的 MultiBuffer。
    Text,
    DefaultPage(DefaultPage),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDisplayEntry {
    /// 文件身份使用 `zcv-path` 规范路径；文本条目的权威路径仍由源文档持有。
    pub path: PathBuf,
    /// 展示用路径，可以相对于工作树，不参与文件身份比较。
    pub display_path: PathBuf,
    pub content: FileDisplayContent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileDisplayLayout {
    Single,
    Multiple,
}

/// 只拥有当前显示输入；真实文本和 Git 状态继续由各自领域持有。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDisplay {
    pub(crate) layout: FileDisplayLayout,
    pub(crate) files: Vec<FileDisplayEntry>,
}

impl FileDisplay {
    pub fn single(file: FileDisplayEntry) -> Self {
        Self {
            layout: FileDisplayLayout::Single,
            files: vec![file],
        }
    }
    pub fn multiple(files: Vec<FileDisplayEntry>) -> Self {
        Self {
            layout: FileDisplayLayout::Multiple,
            files,
        }
    }
}
