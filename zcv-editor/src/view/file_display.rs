use super::*;
use crate::{
    FileDisplay, FileDisplayContent,
    file_blocks::{BlockContent, FileBlockProperties},
    file_display::FileDisplayLayout,
};
use std::collections::HashMap;

pub(super) const DEFAULT_PAGE_BODY_ROWS: usize = 5;

impl Editor {
    pub fn set_file_display(&mut self, display: FileDisplay, cx: &mut Context<Self>) {
        self.advance_snapshots(cx);
        let snapshot = self.display_snapshot(cx);
        let text = snapshot.buffer_snapshot();
        let previous_blocks = self.display_map.read(cx).file_blocks().clone();
        let active_block_path = self.active_file_block_path(cx);
        let selection_path = text
            .source_path_for_anchor(&self.cursor_anchor())
            .map(Path::to_path_buf);
        let active_path = active_block_path.as_ref().or(selection_path.as_ref());
        let starts = text.excerpts().fold(HashMap::new(), |mut starts, excerpt| {
            starts
                .entry(excerpt.path().to_path_buf())
                .or_insert(excerpt.output_range().start());
            starts
        });
        let single = display.layout == FileDisplayLayout::Single;
        let mut next = if starts.is_empty() {
            MultiBufferAnchor::Min
        } else {
            MultiBufferAnchor::Max
        };
        let mut blocks = Vec::new();
        for file in display.files.iter().rev() {
            match &file.content {
                FileDisplayContent::Text => {
                    let start = starts
                        .get(&file.path)
                        .expect("文本显示单元必须已安装真实文本投影");
                    next = text.anchor_at(*start, Affinity::Before);
                }
                FileDisplayContent::DefaultPage(page) => blocks.push(FileBlockProperties {
                    path: file.path.clone(),
                    display_path: file.display_path.clone(),
                    anchor: next,
                    body_rows: DEFAULT_PAGE_BODY_ROWS,
                    header: !single,
                    content: BlockContent::Page(page.clone()),
                }),
            }
        }
        blocks.reverse();
        self.file_display_layout = display.layout;
        self.set_file_blocks(blocks, cx);
        let current_blocks = self.display_map.read(cx).file_blocks().clone();
        let snapshot = self.display_snapshot(cx);
        self.scroll_manager
            .reconcile_file_display(&previous_blocks, &current_blocks, &snapshot);
        if let Some(path) = active_path {
            if let Some(block) = current_blocks
                .iter()
                .find(|block| &block.properties.path == path)
            {
                if self.active_file_block != Some(block.id) {
                    // 源选择仍归原文档；默认页面只接管当前交互目标。
                    self.end_selection();
                    self.active_file_block = Some(block.id);
                    self.composition = None;
                    self.selections_did_change(cx);
                }
            } else if active_block_path.is_some()
                && let Some(start) = starts.get(path)
            {
                self.composition = None;
                if selection_path.as_ref() != Some(path) {
                    // 直接打开非文本页面时还没有该源的选择，出现文本后在新源起点建立选择。
                    self.set_selections(SelectionSet::caret(*start), cx);
                } else {
                    self.selections_did_change(cx);
                }
            }
        }
        if starts.is_empty() && !current_blocks.is_empty() && self.active_file_block.is_none() {
            let id = current_blocks[0].id;
            self.activate_file_block(id, cx);
        }
        self.advance_snapshots(cx);
    }

    pub(crate) fn resize_single_default_page(
        &mut self,
        height: Pixels,
        line_height: Pixels,
        cx: &mut Context<Self>,
    ) {
        if !self.is_single_default_page(cx) {
            return;
        }
        let body_rows = (height / line_height).floor().max(1.) as usize;
        let current = self.display_map.read(cx).file_blocks().clone();
        if current[0].properties.body_rows == body_rows {
            return;
        }
        let mut blocks = current.to_vec();
        blocks[0].properties.body_rows = body_rows;
        self.display_map
            .update(cx, |map, cx| map.set_file_blocks(blocks.into(), cx));
    }

    /// 当前视图是否完全由文件块承载（底层 MultiBuffer 无真实文本 excerpt）。
    /// 单文件默认页面与全非文本多文件视图共享同一无文本语义。
    pub(crate) fn has_only_file_blocks(&self, cx: &App) -> bool {
        !self.display_map.read(cx).file_blocks().is_empty()
            && self
                .display_snapshot(cx)
                .buffer_snapshot()
                .excerpts()
                .next()
                .is_none()
    }

    /// 当前交互目标是否落在真实文本上（既未停在文件块上，也不是全非文本视图）。
    pub(crate) fn has_active_text_target(&self, cx: &App) -> bool {
        self.active_file_block.is_none() && !self.has_only_file_blocks(cx)
    }

    pub(crate) fn is_single_default_page(&self, cx: &App) -> bool {
        self.file_display_layout == FileDisplayLayout::Single
            && self
                .display_map
                .read(cx)
                .file_blocks()
                .first()
                .is_some_and(|file| !file.properties.header)
    }
}
