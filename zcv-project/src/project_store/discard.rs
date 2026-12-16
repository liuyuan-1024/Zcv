//! 文件级放弃：GitStore 串行写盘，Project 同步权威文档并保护在途新编辑。
use super::Project;
use crate::text_file::decode_to_text;
use anyhow::Context as _;
use gpui::{Context, Task};
use std::fs::File;
use zcv_path::AbsolutePathBuf;
use zcv_text::{ByteOffset, LineEnding, TextRange, normalize_to_lf};

impl Project {
    pub fn discard_unstaged_files(
        &mut self,
        paths: Vec<AbsolutePathBuf>,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<()>> {
        let sources = self
            .buffer_store
            .opened_file_buffers()
            .into_iter()
            .filter(|(_, path)| paths.iter().any(|target| target.as_path() == path))
            .map(|(buffer, path)| {
                let snapshot = buffer.read(cx).text_snapshot();
                (buffer, path, snapshot)
            })
            .collect::<Vec<_>>();
        let operation = self
            .git_store
            .update(cx, |store, cx| store.discard_paths(paths.clone(), cx));
        cx.spawn(async move |this, cx| {
            operation.await?;
            let read_paths = sources
                .iter()
                .map(|(_, path, _)| path.clone())
                .collect::<Vec<_>>();
            let texts = cx
                .background_executor()
                .spawn(async move {
                    read_paths
                        .into_iter()
                        .map(|path| {
                            let file = File::open(&path).with_context(|| {
                                format!("还原后无法读取文件：{}", path.display())
                            })?;
                            decode_to_text(file)
                                .with_context(|| format!("还原后无法解码文件：{}", path.display()))
                        })
                        .collect::<anyhow::Result<Vec<_>>>()
                })
                .await?;
            this.update(cx, |project, cx| {
                // 先核对全部源文档，再进行替换，避免新输入被较早的确认覆盖。
                for ((buffer, path, baseline), (text, encoding)) in sources.iter().zip(&texts) {
                    let document = buffer.read(cx);
                    let snapshot = document.text_snapshot();
                    let range = TextRange::new(ByteOffset::ZERO, snapshot.len_bytes())
                        .expect("全文范围应有效");
                    let unchanged = (document.version() == baseline.version()
                        && document.line_ending() == baseline.line_ending()
                        && document.encoding() == baseline.encoding())
                        || (snapshot.slice_text(range)?.as_str() == normalize_to_lf(text.clone())
                            && document.line_ending() == LineEnding::detect(text)
                            && document.encoding() == *encoding);
                    anyhow::ensure!(
                        unchanged
                            && project
                                .buffer_store
                                .path_for_buffer(buffer)
                                .as_ref()
                                .is_some_and(|indexed| indexed.as_path() == path),
                        "磁盘已还原，但文档在操作期间发生变化，新编辑已保留：{}",
                        path.display()
                    );
                }
                for ((buffer, _, _), (text, encoding)) in sources.into_iter().zip(texts) {
                    buffer.update(cx, |buffer, cx| {
                        buffer.replace_decoded_text(text, encoding, cx)
                    })?;
                    project
                        .remember_disk_text(buffer.entity_id(), &buffer.read(cx).text_snapshot());
                }
                let invalidated: Vec<_> =
                    paths.iter().map(|path| (path.as_path(), false)).collect();
                project.invalidate_worktree_paths(&invalidated, cx);
                Ok(())
            })?
        })
    }
}
