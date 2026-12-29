use std::{iter, ops::Range, path::PathBuf, sync::Arc};

use gpui::{AppContext as _, Context, Entity, TestAppContext};

use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffOperations};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{
    Buffer, BufferConfig, ByteOffset, Edit, Line, TextRange, TextSummary, TransactionMetadata,
};

use super::super::*;
use crate::{DiffFile, DisplayHunk};

pub(super) fn init_settings(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
}

pub(super) fn byte_range(start: usize, end: usize) -> TextRange {
    TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap()
}

pub(super) fn byte_excerpt(source: Entity<LanguageBuffer>, range: Range<usize>) -> ExcerptRange {
    ExcerptRange::new(source, byte_range(range.start, range.end), Vec::new())
}

pub(super) fn matched_excerpt(
    source: Entity<LanguageBuffer>,
    range: Range<usize>,
    matched: Range<usize>,
) -> ExcerptRange {
    ExcerptRange::new(
        source,
        byte_range(range.start, range.end),
        vec![byte_range(matched.start, matched.end)],
    )
}

pub(super) fn composite_lines(
    items: &[(Entity<LanguageBuffer>, Range<usize>)],
    cx: &mut TestAppContext,
) -> Entity<MultiBuffer> {
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let excerpts = items
            .iter()
            .map(|(source, lines)| ExcerptRange::line_range(source.clone(), lines.clone(), cx))
            .collect();
        buffer.set_excerpts(excerpts, cx);
    });
    combined
}

pub(super) fn edit_source(
    source: &Entity<LanguageBuffer>,
    edits: impl IntoIterator<Item = Edit>,
    cx: &mut TestAppContext,
) {
    source.update(cx, |source, cx| {
        source
            .edit(edits, TransactionMetadata::default(), cx)
            .unwrap();
    });
}

pub(super) fn insert_source(
    source: &Entity<LanguageBuffer>,
    at: usize,
    text: &str,
    cx: &mut TestAppContext,
) {
    edit_source(
        source,
        [Edit::insert(ByteOffset::new(at), text).unwrap()],
        cx,
    );
}

pub(super) fn replace_source(
    source: &Entity<LanguageBuffer>,
    range: Range<usize>,
    text: &str,
    cx: &mut TestAppContext,
) {
    edit_source(
        source,
        [Edit::replace(byte_range(range.start, range.end), text)],
        cx,
    );
}

pub(super) fn read_source(source: &Entity<LanguageBuffer>, cx: &TestAppContext) -> String {
    source.read_with(cx, |source, _| {
        let snapshot = source.text_snapshot();
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str()
            .to_owned()
    })
}

pub(super) fn snapshot_of(
    buffer: &Entity<MultiBuffer>,
    cx: &mut TestAppContext,
) -> MultiBufferSnapshot {
    buffer.update(cx, |buffer, cx| buffer.snapshot(cx))
}

pub(super) fn snapshot_text(buffer: &Entity<MultiBuffer>, cx: &mut TestAppContext) -> String {
    String::from_utf8(snapshot_of(buffer, cx).text_bytes()).expect("组合文本必须是 UTF-8")
}

pub(super) fn excerpt_paths(snapshot: &MultiBufferSnapshot) -> Vec<PathBuf> {
    snapshot
        .excerpts()
        .map(|excerpt| excerpt.path().to_path_buf())
        .collect()
}

pub(super) fn singleton_with_diff(
    path: &str,
    working: &str,
    base: &str,
    expanded: bool,
    cx: &mut TestAppContext,
) -> (Entity<LanguageBuffer>, Entity<MultiBuffer>) {
    let source = singleton(path, working, cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    combined.update(cx, |buffer, cx| {
        if expanded {
            buffer.set_diff_hunks_expanded_by_default(true, cx);
        }
        buffer.inject_diffs(Some(vec![test_diff(source.clone(), path, base)]), cx);
    });
    cx.run_until_parked();
    (source, combined)
}

/// 走生产渲染路径（快照 `resolved_diff_hunks`）解析 diff 视图。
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

/// 按路径分组写入，替代已删除的整篇 set_excerpts 入口。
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

fn new_diff_entity(
    working: Entity<LanguageBuffer>,
    path: PathBuf,
    base_text: Option<Arc<str>>,
    index_text: Option<Arc<str>>,
    operations: Option<Arc<dyn DiffOperations>>,
    cx: &mut impl gpui::AppContext,
) -> Entity<BufferDiff> {
    cx.new(|cx| {
        BufferDiff::new(
            BufferDiffInput {
                language_registry: working.read(cx).language_registry(),
                working,
                path,
                base_text,
                index_text,
                key: 0,
                operations,
            },
            cx,
        )
    })
}

/// 按可选 base/index 文本建立独立 diff 实体（供直接读取快照的测试使用）。
pub(super) fn test_diff_entity(
    working: Entity<LanguageBuffer>,
    path: &str,
    base: Option<&str>,
    index: Option<&str>,
    cx: &mut impl gpui::AppContext,
) -> Entity<BufferDiff> {
    new_diff_entity(
        working,
        PathBuf::from(path),
        base.map(Arc::from),
        index.map(Arc::from),
        None,
        cx,
    )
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
    /// 按描述预创建 `BufferDiff`，再以 `DiffFile` 注入。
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
                diff: new_diff_entity(
                    file.working,
                    file.path,
                    file.base_text,
                    file.index_text,
                    file.operations,
                    cx,
                ),
                display_path: file.display_path,
                excerpt_ranges: DiffExcerptRanges::FullFile,
            })
            .collect();
        self.set_diff_files(files, cx)
    }
}

pub(super) fn test_diff_with(
    working: Entity<LanguageBuffer>,
    path: &str,
    base: Option<&str>,
    index: Option<&str>,
) -> TestDiff {
    TestDiff {
        working,
        path: PathBuf::from(path),
        base_text: base.map(Arc::from),
        index_text: index.map(Arc::from),
        operations: None,
        display_path: PathBuf::from(path),
    }
}

pub(super) fn test_diff(working: Entity<LanguageBuffer>, path: &str, base: &str) -> TestDiff {
    test_diff_with(working, path, Some(base), None)
}

pub(super) fn test_diff_file(
    working: Entity<LanguageBuffer>,
    path: &str,
    base: &str,
    cx: &mut Context<MultiBuffer>,
) -> DiffFile {
    DiffFile {
        diff: test_diff_entity(working, path, Some(base), None, cx),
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
