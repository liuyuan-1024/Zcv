//! 编辑器的通用自定义行内块协议，与具体业务（如行内标注）解耦。

use std::{fmt, path::PathBuf, sync::Arc};

use gpui::{AnyElement, App, Entity, Window};
use zcv_multi_buffer::MultiBufferAnchor;

use crate::view::Editor;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct CustomBlockId(pub(crate) u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockPlacement {
    #[cfg(test)]
    Above,
    Below,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockStyle {
    /// 与正文区域左对齐。
    AlignedToText,
}

pub(crate) struct BlockContext<'a> {
    pub(crate) block_id: CustomBlockId,
    pub(crate) editor: &'a Entity<Editor>,
}

pub(crate) type RenderBlock =
    Arc<dyn Fn(&BlockContext<'_>, &mut Window, &mut App) -> AnyElement + Send + Sync>;

#[derive(Clone)]
pub(crate) struct CustomBlockProperties {
    pub(crate) anchor: MultiBufferAnchor,
    pub(crate) placement: BlockPlacement,
    /// 同一锚点与方位下按升序排列。
    pub(crate) priority: usize,
    /// `Some(rows)` 为固定行数；`None` 表示由渲染层通过 GPUI 实测高度后自动收敛。
    pub(crate) height: Option<usize>,
    pub(crate) style: BlockStyle,
    /// 若关联某个文件路径，该文件被折叠时此块一并隐藏。
    pub(crate) file_path: Option<PathBuf>,
    pub(crate) render: RenderBlock,
}

#[derive(Clone)]
pub(crate) struct CustomBlock {
    pub(crate) id: CustomBlockId,
    pub(crate) anchor: MultiBufferAnchor,
    pub(crate) placement: BlockPlacement,
    pub(crate) priority: usize,
    pub(crate) height: usize,
    pub(crate) auto_height: bool,
    pub(crate) measured: bool,
    pub(crate) style: BlockStyle,
    pub(crate) file_path: Option<PathBuf>,
    pub(crate) render: RenderBlock,
}

impl CustomBlock {
    pub(crate) fn new(id: CustomBlockId, properties: CustomBlockProperties) -> Self {
        let (height, auto_height, measured) = match properties.height {
            Some(rows) => (rows.max(1), false, true),
            None => (1, true, false),
        };
        Self {
            id,
            anchor: properties.anchor,
            placement: properties.placement,
            priority: properties.priority,
            height,
            auto_height,
            measured,
            style: properties.style,
            file_path: properties.file_path,
            render: properties.render,
        }
    }

    pub(crate) fn geometry_eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.anchor == other.anchor
            && self.placement == other.placement
            && self.priority == other.priority
            && self.height == other.height
            && self.style == other.style
            && self.file_path == other.file_path
    }
}

impl fmt::Debug for CustomBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomBlock")
            .field("id", &self.id)
            .field("anchor", &self.anchor)
            .field("placement", &self.placement)
            .field("priority", &self.priority)
            .field("height", &self.height)
            .field("auto_height", &self.auto_height)
            .field("measured", &self.measured)
            .field("style", &self.style)
            .field("file_path", &self.file_path)
            .finish()
    }
}

impl PartialEq for CustomBlock {
    fn eq(&self, other: &Self) -> bool {
        self.geometry_eq(other)
            && self.auto_height == other.auto_height
            && self.measured == other.measured
            && Arc::ptr_eq(&self.render, &other.render)
    }
}

impl Eq for CustomBlock {}
