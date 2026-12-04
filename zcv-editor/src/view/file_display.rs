use super::*;
use crate::{
    FileDisplay, FileDisplayContent, file_blocks::FileBlockProperties,
    file_display::FileDisplayLayout,
};
use std::collections::HashMap;

pub(super) const DEFAULT_PAGE_BODY_ROWS: usize = 5;

impl Editor {
    pub fn set_file_display(&mut self, display: FileDisplay, cx: &mut Context<Self>) {
        self.advance_snapshots(cx);
        let snapshot = self.display_snapshot(cx);
        let text = snapshot.buffer_snapshot();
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
                    page: page.clone(),
                }),
            }
        }
        blocks.reverse();
        let single_default = single && !blocks.is_empty();
        self.file_display_layout = display.layout;
        let single_path = display.files.first().map(|file| file.path.clone());
        self.set_file_blocks(blocks, cx);
        if single_default {
            let path = single_path.expect("单文件默认页面必须有文件身份");
            self.navigate_to_file_block(&path, cx);
        }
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
