//! 宿主文件块的显示输入；正文仍只来自 MultiBuffer 中的真实文本。

use std::path::PathBuf;
use zcv_multi_buffer::MultiBufferAnchor;
use zcv_workspace::DefaultPage;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FileBlockId(pub(crate) u64);

/// 文件块挂在真实文本的边界锚点上；同一边界的块遵循宿主给出的顺序。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileBlockProperties {
    pub(crate) path: PathBuf,
    pub display_path: PathBuf,
    pub(crate) anchor: MultiBufferAnchor,
    pub(crate) body_rows: usize,
    pub header: bool,
    pub page: DefaultPage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileBlock {
    pub id: FileBlockId,
    pub(crate) properties: FileBlockProperties,
}
