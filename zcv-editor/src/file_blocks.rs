//! 宿主文件块的显示输入；正文仍只来自 MultiBuffer 中的真实文本。

use std::path::PathBuf;
use zcv_multi_buffer::MultiBufferAnchor;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FileBlockId(pub(crate) u64);

/// 文件块挂在真实文本的边界锚点上；同一边界的块遵循宿主给出的顺序。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileBlockProperties {
    pub path: PathBuf,
    pub display_path: PathBuf,
    pub anchor: MultiBufferAnchor,
    pub body_rows: usize,
    pub header: bool,
    pub content: BlockContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileBlock {
    pub(crate) id: FileBlockId,
    pub(crate) properties: FileBlockProperties,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BlockContent {
    Page(zcv_workspace::DefaultPage),
    Annotation { id: Option<String> },
}
