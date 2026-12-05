//! 预览引用的本地图片文档与重载订阅管理。
//!
//! 远程/data 图片直接交给 GPUI 加载；
//! 本地图片一律经 `Project::open_image` 复用项目持有的图片文档，不在预览内缓存文件字节。

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use gpui::{Context, Entity, EntityId, Subscription};
use zcv_project::{ImageDocument, ImageDocumentEvent, Project};

use crate::document::{Block, BlockKind};

use super::MarkdownPreviewView;

#[derive(Default)]
pub(super) struct PreviewImageStore {
    /// 预览引用的图片文档，按 Markdown 图片源字符串索引；渲染只消费文档句柄。
    pub(super) documents: HashMap<String, Entity<ImageDocument>>,
    /// 图片文档重载订阅；随引用集合变化差量维护，避免重复订阅或泄漏。
    subscriptions: HashMap<EntityId, Subscription>,
}

impl PreviewImageStore {
    pub(super) fn sync(
        &mut self,
        blocks: &[Block],
        source_directory: Option<&Path>,
        project: &Entity<Project>,
        cx: &mut Context<MarkdownPreviewView>,
    ) {
        let mut sources = Vec::new();
        collect_image_sources(blocks, &mut sources);

        let mut documents = HashMap::new();
        for source in sources {
            if source.starts_with("http://")
                || source.starts_with("https://")
                || source.starts_with("data:")
            {
                continue;
            }
            let path = Path::new(&source);
            let path = if path.is_absolute() {
                Some(path.to_path_buf())
            } else {
                source_directory.map(|directory| directory.join(path))
            };
            let Some(path) = path else {
                continue;
            };
            if let Ok(document) = project.update(cx, |project, cx| project.open_image(&path, cx)) {
                documents.insert(source, document);
            }
        }

        let active: HashSet<EntityId> = documents
            .values()
            .map(|document| document.entity_id())
            .collect();
        self.subscriptions
            .retain(|id, _subscription| active.contains(id));
        for document in documents.values() {
            let id = document.entity_id();
            if self.subscriptions.contains_key(&id) {
                continue;
            }
            let subscription = cx.subscribe(document, |_, _, event: &ImageDocumentEvent, cx| {
                if matches!(event, ImageDocumentEvent::Reloaded) {
                    cx.notify();
                }
            });
            self.subscriptions.insert(id, subscription);
        }
        self.documents = documents;
    }
}

/// 收集预览中所有图片的源字符串（去重）。
fn collect_image_sources(blocks: &[Block], sources: &mut Vec<String>) {
    fn visit(blocks: &[Block], sources: &mut Vec<String>) {
        for block in blocks {
            match &block.kind {
                BlockKind::Image { source, .. } => {
                    if !sources.iter().any(|existing| existing == source) {
                        sources.push(source.clone());
                    }
                }
                BlockKind::Quote(children) => visit(children, sources),
                BlockKind::List { items, .. } => {
                    for item in items {
                        visit(item, sources);
                    }
                }
                _ => {}
            }
        }
    }
    visit(blocks, sources);
}
