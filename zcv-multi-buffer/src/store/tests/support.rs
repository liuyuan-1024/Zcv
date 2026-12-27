use std::{iter, ops::Range, path::PathBuf, sync::Arc};

use gpui::{AppContext as _, Context, Entity, TestAppContext};

use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffOperations};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Line, TextSummary};

use super::super::*;
use crate::{DiffFile, DisplayHunk};

/// 测试用：走生产渲染路径（快照 `resolved_diff_hunks`）解析 diff 视图。
pub(super) fn resolved_hunks(
    buffer: &mut MultiBuffer,
    cx: &mut Context<MultiBuffer>,
) -> Vec<(usize, ResolvedDiffHunk)> {
    buffer.snapshot(cx).resolved_diff_hunks()
}

pub(super) fn diff_hunks(
    buffer: &mut MultiBuffer,
    cx: &mut Context<MultiBuffer>,
) -> Vec<DisplayHunk> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.hunk)
        .collect()
}

pub(super) fn diff_hunk_expanded(
    buffer: &mut MultiBuffer,
    cx: &mut Context<MultiBuffer>,
) -> Vec<bool> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.expanded)
        .collect()
}

pub(super) fn diff_hunk_old_ranges(
    buffer: &mut MultiBuffer,
    cx: &mut Context<MultiBuffer>,
) -> Vec<Option<Range<usize>>> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.old_range)
        .collect()
}

/// 测试辅助：按路径分组写入，替代已删除的整篇 set_excerpts 入口。
pub(super) trait SetExcerptsByPath {
    fn set_excerpts(&mut self, excerpts: Vec<ExcerptRange>, cx: &mut Context<Self>)
    where
        Self: Sized;
}

impl SetExcerptsByPath for MultiBuffer {
    fn set_excerpts(&mut self, excerpts: Vec<ExcerptRange>, cx: &mut Context<Self>) {
        for group in group_excerpts_by_path(excerpts, cx) {
            self.set_excerpts_for_path(group, cx);
        }
    }
}

/// 按源文件路径分组；同一路径的片段保持调用方顺序。
pub(super) fn group_excerpts_by_path(
    excerpts: Vec<ExcerptRange>,
    cx: &App,
) -> Vec<Vec<ExcerptRange>> {
    let mut groups: Vec<(PathBuf, Vec<ExcerptRange>)> = Vec::new();
    for excerpt in excerpts {
        let path = excerpt.source.read(cx).file_path().unwrap_or_default();
        match groups.iter_mut().find(|(candidate, _)| *candidate == path) {
            Some((_, group)) => group.push(excerpt),
            None => groups.push((path, vec![excerpt])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// 测试辅助：按可选 base/index 文本建立独立 diff 实体（供直接读取快照的测试使用）。
pub(super) fn test_diff_entity(
    working: Entity<LanguageBuffer>,
    path: &str,
    base: Option<&str>,
    index: Option<&str>,
    cx: &mut impl gpui::AppContext,
) -> Entity<BufferDiff> {
    let native_path = PathBuf::from(path);
    cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                language_registry: working.read(cx).language_registry(),
                working,
                path: native_path,
                base_text: base.map(Arc::from),
                index_text: index.map(Arc::from),
                key: 0,
                operations: None,
            },
            cx,
        )
    })
}

/// 测试用的 diff 注入描述；由 `inject_diffs` 转成预创建的 `DiffFile`。
pub(super) struct TestDiff {
    pub(super) working: Entity<LanguageBuffer>,
    pub(super) path: PathBuf,
    pub(super) base_text: Option<Arc<str>>,
    pub(super) index_text: Option<Arc<str>>,
    pub(super) operations: Option<Arc<dyn DiffOperations>>,
    pub(super) display_path: PathBuf,
}

impl MultiBuffer {
    /// 测试辅助：按描述预创建 `BufferDiff`，再以 `DiffFile` 注入。
    pub(super) fn inject_diffs(
        &mut self,
        files: Option<Vec<TestDiff>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(files) = files else {
            return false;
        };
        let files = files
            .into_iter()
            .map(|file| DiffFile {
                diff: cx.new(|cx| {
                    BufferDiff::new(
                        BufferDiffInput {
                            language_registry: file.working.read(cx).language_registry(),
                            working: file.working,
                            path: file.path,
                            base_text: file.base_text,
                            index_text: file.index_text,
                            key: 0,
                            operations: file.operations,
                        },
                        cx,
                    )
                }),
                display_path: file.display_path,
                excerpt_ranges: DiffExcerptRanges::FullFile,
            })
            .collect();
        self.set_diff_files(files, cx)
    }
}

/// 测试辅助：构造一个注入用 diff 描述。
pub(super) fn test_diff(working: Entity<LanguageBuffer>, path: &str, base: &str) -> TestDiff {
    TestDiff {
        working,
        path: PathBuf::from(path),
        base_text: Some(Arc::from(base)),
        index_text: None,
        operations: None,
        display_path: PathBuf::from(path),
    }
}

/// 测试辅助：构造一个可直接 add_diff 的 DiffFile。
pub(super) fn test_diff_file(
    working: Entity<LanguageBuffer>,
    path: &str,
    base: &str,
    cx: &mut Context<MultiBuffer>,
) -> DiffFile {
    let native_path = PathBuf::from(path);
    DiffFile {
        diff: cx.new(|cx| {
            BufferDiff::new(
                BufferDiffInput {
                    language_registry: working.read(cx).language_registry(),
                    working,
                    path: native_path,
                    base_text: Some(Arc::from(base)),
                    index_text: None,
                    key: 0,
                    operations: None,
                },
                cx,
            )
        }),
        display_path: PathBuf::from(path),
        excerpt_ranges: DiffExcerptRanges::FullFile,
    }
}

pub(super) fn singleton(path: &str, text: &str, cx: &mut TestAppContext) -> Entity<LanguageBuffer> {
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建测试 Buffer");
    cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from(path),
                FileDiskState::Historic,
            )),
            Arc::new(LanguageRegistry::with_grammars(
                zcv_grammars::builtin_grammars(),
                zcv_grammars::query,
            )),
            cx,
        )
    })
}

impl MultiBufferSnapshot {
    pub(super) fn check_diff_transform_invariants(&self) {
        assert_eq!(
            self.diff_transforms.summary().input,
            self.excerpts.summary().text
        );
        let mut input = 0;
        let mut previous_hunks = None;
        for transform in self.diff_transforms.iter() {
            match transform {
                DiffTransform::BufferContent { summary, hunks } => {
                    assert!(previous_hunks != Some(hunks), "相邻同构内容节点必须合并");
                    assert_eq!(summary.input, summary.output);
                    let end = input + summary.input.len;
                    assert_eq!(
                        summary.input,
                        input_range_summary(
                            &self.excerpts,
                            &self.excerpt_sources,
                            ExcerptOffset::new(input),
                            ExcerptOffset::new(end),
                        ),
                    );
                    input = end;
                    previous_hunks = Some(hunks);
                }
                DiffTransform::DeletedHunk { summary, .. } => {
                    assert_eq!(summary.input, TextSummary::default());
                    previous_hunks = None;
                }
            }
        }
    }
}

pub(super) fn assert_projection_patch_replays_snapshot(
    before: &MultiBufferSnapshot,
    after: &MultiBufferSnapshot,
    changes: &TextChangeBatch,
) {
    before.check_diff_transform_invariants();
    after.check_diff_transform_invariants();
    let mut replayed = before.text_bytes();
    let updated = after.text_bytes();
    let edits = changes.patch().edits();
    for pair in edits.windows(2) {
        assert!(pair[0].old_range().end() <= pair[1].old_range().start());
        assert!(pair[0].new_range().end() <= pair[1].new_range().start());
    }
    for edit in edits.iter().rev() {
        let old = edit.old_range();
        let new = edit.new_range();
        replayed.splice(
            old.start().get()..old.end().get(),
            updated[new.start().get()..new.end().get()].iter().copied(),
        );
    }
    assert_eq!(replayed, updated, "组合增量必须能够把旧输出推进到新输出");
}

/// 用单 Buffer 的文本坐标作为独立参照，同时验证渲染使用的前向行游标。
pub(super) fn assert_output_coordinates(snapshot: &MultiBufferSnapshot) {
    let text = String::from_utf8(snapshot.text_bytes()).unwrap();
    let reference = Buffer::from_text(text.clone(), BufferConfig::default())
        .unwrap()
        .snapshot();
    assert_eq!(snapshot.line_count(), reference.line_count());
    let mut window_end = MultiBufferOffset::ZERO;
    for excerpt in snapshot.excerpts() {
        assert_eq!(excerpt.output_range().start(), window_end);
        window_end = excerpt.output_range().end();
    }
    assert_eq!(window_end, snapshot.len_bytes(), "逻辑窗口必须覆盖完整输出");
    let mut positions = MultiBufferCoordinateCursor::new(snapshot);
    for byte in text
        .char_indices()
        .map(|(byte, _)| byte)
        .chain(iter::once(text.len()))
    {
        let source_byte = ByteOffset::new(byte);
        let output_byte = MultiBufferOffset::new(byte);
        let expected = reference.byte_to_position(source_byte).ok();
        assert_eq!(
            snapshot.byte_to_position(output_byte).ok(),
            expected,
            "字节 {byte} 的行列"
        );
        assert_eq!(
            positions.byte_to_position(output_byte).ok(),
            expected,
            "字节 {byte} 的连续坐标游标"
        );
        assert_eq!(
            snapshot.byte_to_point(output_byte).ok(),
            reference.byte_to_point(source_byte).ok(),
            "字节 {byte} 的字节列"
        );
        assert_eq!(
            snapshot.byte_to_char(output_byte).ok(),
            reference.byte_to_char(source_byte).ok()
        );
        assert_eq!(
            snapshot.byte_to_utf16_cu(output_byte).ok(),
            reference.byte_to_utf16_cu(source_byte).ok()
        );
        if let Some(position) = expected {
            assert_eq!(
                snapshot.position_to_byte(position).unwrap(),
                output_byte,
                "位置 {position:?} 的反向转换"
            );
        }
        if let Ok(character) = reference.byte_to_char(source_byte) {
            assert_eq!(snapshot.char_to_byte(character).unwrap(), output_byte);
        }
        if let Ok(units) = reference.byte_to_utf16_cu(source_byte) {
            assert_eq!(snapshot.utf16_cu_to_byte(units).unwrap(), output_byte);
        }
    }
    let end = snapshot.len_bytes();
    for offset in [end, MultiBufferOffset::ZERO, end] {
        assert_eq!(
            positions.byte_to_position(offset),
            snapshot.byte_to_position(offset),
            "重复定位、回退及再次前进必须与随机定位一致"
        );
    }
    let mut lines = snapshot.line_cursor(Line::ZERO).unwrap();
    for row in 0..reference.line_count() {
        let line = Line::new(row);
        assert!(lines.seek(line));
        let content = reference.line_content(line, None).unwrap().text_range();
        assert_eq!(
            lines.line_content_range(),
            Some((content.start().get(), content.len())),
            "第 {row} 行的渲染读取范围"
        );
        assert_eq!(
            snapshot.line_content_byte_range(line),
            Some(content.start().into()..content.end().into())
        );
    }
    let last_line = Line::new(reference.line_count() - 1);
    for line in [last_line, Line::ZERO, last_line] {
        assert!(lines.seek(line));
        let content = reference.line_content(line, None).unwrap().text_range();
        assert_eq!(
            lines.line_content_range(),
            Some((content.start().get(), content.len())),
            "行游标重复定位、回退及再次前进必须与随机定位一致"
        );
    }
}
