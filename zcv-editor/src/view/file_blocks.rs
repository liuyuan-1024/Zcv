use super::*;
use crate::file_blocks::{FileBlock, FileBlockId, FileBlockProperties};
use std::collections::HashMap;

impl Editor {
    pub(crate) fn set_file_blocks(
        &mut self,
        properties: Vec<FileBlockProperties>,
        cx: &mut Context<Self>,
    ) {
        self.advance_snapshots(cx);
        let previous = self
            .display_map
            .read(cx)
            .file_blocks()
            .iter()
            .map(|block| (block.properties.path.clone(), block.id))
            .collect::<HashMap<_, _>>();
        let blocks = properties
            .into_iter()
            .map(|properties| {
                let id = previous.get(&properties.path).copied().unwrap_or_else(|| {
                    let id = FileBlockId(self.next_file_block_id);
                    self.next_file_block_id += 1;
                    id
                });
                FileBlock { id, properties }
            })
            .collect::<Vec<_>>();
        self.display_map
            .update(cx, |map, cx| map.set_file_blocks(blocks.into(), cx));
        if self.active_file_block.is_some_and(|id| {
            !self
                .display_map
                .read(cx)
                .file_blocks()
                .iter()
                .any(|block| block.id == id)
        }) {
            self.active_file_block = None;
        }
        cx.notify();
    }

    pub fn active_file_block_path(&self, cx: &App) -> Option<PathBuf> {
        let id = self.active_file_block?;
        self.display_map
            .read(cx)
            .file_blocks()
            .iter()
            .find(|block| block.id == id)
            .map(|block| block.properties.path.clone())
    }

    pub fn navigate_to_file_block(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let id = self
            .display_map
            .read(cx)
            .file_blocks()
            .iter()
            .find(|block| block.properties.path == path)
            .map(|block| block.id);
        let Some(id) = id else {
            return false;
        };
        self.activate_file_block(id, cx);
        self.scroll_manager.request_file_block(id);
        true
    }

    pub(crate) fn activate_file_block(&mut self, id: FileBlockId, cx: &mut Context<Self>) {
        let Some(anchor) = self
            .display_map
            .read(cx)
            .file_blocks()
            .iter()
            .find(|block| block.id == id)
            .map(|block| block.properties.anchor)
        else {
            return;
        };
        self.end_selection();
        let snapshot = self.display_snapshot(cx);
        let offset = snapshot
            .buffer_snapshot()
            .anchor_offset(&anchor)
            .expect("文件块位置必须属于当前组合快照");
        self.selections = SelectionSet::caret(offset).anchored(snapshot.buffer_snapshot());
        self.active_file_block = Some(id);
        self.composition = None;
        self.selections_did_change(cx);
    }
}

#[cfg(test)]
#[path = "tests/file_blocks_tests.rs"]
mod tests;
