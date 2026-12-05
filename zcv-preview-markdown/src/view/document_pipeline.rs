//! Markdown 文档防抖重解析与标题锚点索引。
//!
//! 拥有当前解析后的块树、标题 slug 到源码锚点的映射，以及防抖刷新任务。

use std::{collections::HashMap, sync::Arc, time::Duration};

use gpui::{Context, Task};
use zcv_multi_buffer::{MultiBufferAnchor, MultiBufferSnapshot};
use zcv_text::Affinity;

use crate::document::{Block, BlockKind, parse};

use super::MarkdownPreviewView;

pub(super) const MARKDOWN_REPARSE_DEBOUNCE: Duration = Duration::from_millis(200);

pub(super) struct DocumentPipeline {
    pub(super) blocks: Arc<Vec<Block>>,
    /// 根块的 slug 到源码锚点映射；内部 `#slug` 锚点据此定位。
    pub(super) heading_anchors: HashMap<String, MultiBufferAnchor>,
    refresh_generation: u64,
    refresh_task: Option<Task<()>>,
}

impl DocumentPipeline {
    pub(super) fn new() -> Self {
        Self {
            blocks: Arc::new(Vec::new()),
            heading_anchors: HashMap::new(),
            refresh_generation: 0,
            refresh_task: None,
        }
    }

    pub(super) fn schedule_refresh(&mut self, cx: &mut Context<MarkdownPreviewView>) {
        // 连续输入时仅保留最新一次更新，避免每个按键都重建整个预览。
        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        let generation = self.refresh_generation;
        let timer = cx.background_executor().timer(MARKDOWN_REPARSE_DEBOUNCE);
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |view, cx| {
                if view.document.refresh_generation != generation {
                    return;
                }
                view.document.refresh_task = None;
                view.refresh(cx);
            });
        }));
    }

    /// 按当前文档快照同步解析块树与标题锚点。
    pub(super) fn parse_snapshot(&mut self, snapshot: &MultiBufferSnapshot) {
        // 预览渲染需要整份文档文本；这是只读边界，不进入编辑/显示热路径。
        let text = String::from_utf8(snapshot.text_bytes()).expect("编辑器文档应为 UTF-8");
        self.blocks = Arc::new(parse(&text));
        self.heading_anchors = collect_heading_anchors(&self.blocks, snapshot);
    }

    pub(super) fn install_highlighted_blocks(&mut self, blocks: Vec<Block>) {
        self.blocks = Arc::new(blocks);
    }
}

/// 收集标题 slug 到源码锚点的映射，供预览内部 `#slug` 锚点定位。
///
/// 锚点在解析时按当前快照生成，源码随后变化时由快照重新解析，不保存裸偏移。
fn collect_heading_anchors(
    blocks: &[Block],
    snapshot: &MultiBufferSnapshot,
) -> HashMap<String, MultiBufferAnchor> {
    fn visit(
        blocks: &[Block],
        snapshot: &MultiBufferSnapshot,
        anchors: &mut HashMap<String, MultiBufferAnchor>,
    ) {
        for block in blocks {
            match &block.kind {
                BlockKind::Heading { slug, .. } if !slug.is_empty() => {
                    anchors.insert(
                        slug.clone(),
                        snapshot.anchor_at(block.source.start, Affinity::Before),
                    );
                }
                BlockKind::Quote(children) => visit(children, snapshot, anchors),
                BlockKind::List { items, .. } => {
                    for item in items {
                        visit(item, snapshot, anchors);
                    }
                }
                _ => {}
            }
        }
    }
    let mut anchors = HashMap::new();
    visit(blocks, snapshot, &mut anchors);
    anchors
}
