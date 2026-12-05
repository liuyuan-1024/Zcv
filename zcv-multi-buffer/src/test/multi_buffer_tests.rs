use std::{
    iter,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};
use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};

use gpui::{AppContext as _, Context, Entity, TestAppContext};

use crate::{DiffFile, DisplayHunk};
use zcv_buffer_diff::{BufferDiff, BufferDiffInput, DiffHunkKind, DiffHunkStaging, DiffOperations};
use zcv_path::{ProjectPath, ProjectRootId, RelativePathBuf};
use zcv_text::{
    Buffer, BufferConfig, ByteOffset, CharOffset, Edit, LargeFilePolicy, Line, StorageError,
    TextError, TextRange, TransactionMetadata, Utf16Offset,
};

use super::*;
use zcv_settings::{SettingsStore, UserSettings};

/// 测试用：走生产渲染路径（快照 `resolved_diff_hunks`）解析 diff 视图。
fn resolved_hunks(
    buffer: &mut MultiBuffer,
    cx: &mut Context<MultiBuffer>,
) -> Vec<(usize, ResolvedDiffHunk)> {
    buffer.snapshot(cx).resolved_diff_hunks()
}

fn diff_hunks(buffer: &mut MultiBuffer, cx: &mut Context<MultiBuffer>) -> Vec<DisplayHunk> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.hunk)
        .collect()
}

fn diff_hunk_expanded(buffer: &mut MultiBuffer, cx: &mut Context<MultiBuffer>) -> Vec<bool> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.expanded)
        .collect()
}

fn diff_hunk_old_ranges(
    buffer: &mut MultiBuffer,
    cx: &mut Context<MultiBuffer>,
) -> Vec<Option<Range<usize>>> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.old_range)
        .collect()
}

fn diff_hunk_word_diffs(buffer: &mut MultiBuffer, cx: &mut Context<MultiBuffer>) -> Vec<WordDiffs> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.word_diffs)
        .collect()
}

/// 测试辅助：按路径分组写入，替代已删除的整篇 set_excerpts 入口。
trait SetExcerptsByPath {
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
fn group_excerpts_by_path(excerpts: Vec<ExcerptRange>, cx: &App) -> Vec<Vec<ExcerptRange>> {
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
fn test_diff_entity(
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
                working,
                path: native_path,
                base_text: base.map(Arc::from),
                index_text: index.map(Arc::from),
                language_registry: Arc::new(LanguageRegistry::new()),
                key: 0,
                operations: None,
            },
            cx,
        )
    })
}

/// 测试用的 diff 注入描述；由 `inject_diffs` 转成预创建的 `DiffFile`。
struct TestDiff {
    working: Entity<LanguageBuffer>,
    path: PathBuf,
    base_text: Option<Arc<str>>,
    index_text: Option<Arc<str>>,
    operations: Option<Arc<dyn DiffOperations>>,
    display_path: PathBuf,
}

impl MultiBuffer {
    /// 测试辅助：按描述预创建 `BufferDiff`，再以 `DiffFile` 注入。
    fn inject_diffs(&mut self, files: Option<Vec<TestDiff>>, cx: &mut Context<Self>) -> bool {
        let Some(files) = files else {
            return false;
        };
        let files = files
            .into_iter()
            .map(|file| DiffFile {
                diff: cx.new(|cx| {
                    BufferDiff::new(
                        BufferDiffInput {
                            working: file.working,
                            path: file.path,
                            base_text: file.base_text,
                            index_text: file.index_text,
                            language_registry: Arc::new(LanguageRegistry::new()),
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
fn test_diff(working: Entity<LanguageBuffer>, path: &str, base: &str) -> TestDiff {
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
fn test_diff_file(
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
                    working,
                    path: native_path,
                    base_text: Some(Arc::from(base)),
                    index_text: None,
                    language_registry: Arc::new(LanguageRegistry::new()),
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

/// 文件插入顺序与后台结果就绪顺序独立；就绪文件不能被重复计作新增映射。
#[gpui::test]
fn diff_materialization_handles_insertion_before_a_pending_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);
    let d = singleton("src/d.rs", "d1\nd2\n", cx);
    let ready_a = test_diff_entity(a, "src/a.rs", Some("a1\naX\n"), None, cx);
    let ready_d = test_diff_entity(d, "src/d.rs", Some("d1\ndX\n"), None, cx);
    cx.run_until_parked();

    let pending_c = test_diff_entity(c, "src/c.rs", Some("c1\ncX\n"), None, cx);
    let combined = cx.new(MultiBuffer::empty);
    let (subscription, before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    combined.update(cx, |buffer, cx| {
        for (diff, path) in [
            (pending_c, "src/c.rs"),
            (ready_a, "src/a.rs"),
            (ready_d, "src/d.rs"),
        ] {
            buffer.add_diff(
                DiffFile {
                    diff,
                    display_path: PathBuf::from(path),
                    excerpt_ranges: DiffExcerptRanges::FullFile,
                },
                cx,
            );
        }
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "a1\na2\n\nd1\nd2\n",
            "后面的就绪文件不应等待前面的后台计算"
        );
    });
    cx.run_until_parked();

    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "a1\na2\n\nc1\nc2\n\nd1\nd2\n",
            "插入和异步物化应各保留一份文件映射"
        );
        assert_eq!(snapshot.excerpts().count(), 3);
        assert_eq!(snapshot.resolved_diff_hunks().len(), 3);
        assert_output_coordinates(&snapshot);
        assert_projection_patch_replays_snapshot(&before, &snapshot, &subscription.consume());
    });
}

#[gpui::test]
fn tree_ordered_diff_keeps_directory_first_order_during_out_of_order_arrival(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let sources = [
        singleton("a.rs", "a\n", cx),
        singleton("src/file10.rs", "ten\n", cx),
        singleton("src/File2.rs", "two\n", cx),
        singleton("src/sub/child.rs", "child\n", cx),
    ];
    let combined = cx.new(MultiBuffer::empty_tree_ordered);
    let files = combined.update(cx, |buffer, cx| {
        let files = sources
            .into_iter()
            .zip(["a.rs", "src/file10.rs", "src/File2.rs", "src/sub/child.rs"])
            .map(|(source, path)| test_diff_file(source, path, "old\n", cx))
            .collect::<Vec<_>>();
        for file in &files {
            buffer.add_diff(file.clone(), cx);
        }
        files
    });
    cx.run_until_parked();
    let paths = combined.update(cx, |buffer, cx| {
        buffer
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.path().to_path_buf())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        paths,
        [
            PathBuf::from("src/sub/child.rs"),
            PathBuf::from("src/File2.rs"),
            PathBuf::from("src/file10.rs"),
            PathBuf::from("a.rs"),
        ]
    );

    let rebuilt = cx.new(MultiBuffer::empty_tree_ordered);
    rebuilt.update(cx, |buffer, cx| {
        buffer.set_diff_files(files, cx);
    });
    cx.run_until_parked();
    let rebuilt_paths = rebuilt.update(cx, |buffer, cx| {
        buffer
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.path().to_path_buf())
            .collect::<Vec<_>>()
    });
    assert_eq!(rebuilt_paths, paths);
}

#[gpui::test]
fn ordinary_multi_buffer_uses_natural_path_order_without_directory_grouping(
    cx: &mut TestAppContext,
) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let sources = [
        singleton("src/sub/b.rs", "sub\n", cx),
        singleton("src/file10.rs", "ten\n", cx),
        singleton("a.rs", "a\n", cx),
        singleton("src/file2.rs", "two\n", cx),
    ];
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        for source in sources {
            buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
        }
    });
    let paths = combined.update(cx, |buffer, cx| {
        buffer
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.path().to_path_buf())
            .collect::<Vec<_>>()
    });
    assert_eq!(
        paths,
        [
            PathBuf::from("a.rs"),
            PathBuf::from("src/file2.rs"),
            PathBuf::from("src/file10.rs"),
            PathBuf::from("src/sub/b.rs"),
        ]
    );
}

/// 整体替换时保留仍有效的就绪映射；移除尚未就绪的文件后，其结果不能重新进入投影。
#[gpui::test]
fn diff_materialization_tracks_pending_replacement_and_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for remove_pending in [false, true] {
        let a = singleton("src/a.rs", "a1\na2\n", cx);
        let b = singleton("src/b.rs", "b1\nb2\n", cx);
        let c = singleton("src/c.rs", "c1\nc2\n", cx);
        let d = singleton("src/d.rs", "d1\nd2\n", cx);
        let ready = [
            (a, "src/a.rs", "a1\naX\n"),
            (b, "src/b.rs", "b1\nbX\n"),
            (d, "src/d.rs", "d1\ndX\n"),
        ]
        .map(|(source, path, base)| DiffFile {
            diff: test_diff_entity(source, path, Some(base), None, cx),
            display_path: PathBuf::from(path),
            excerpt_ranges: DiffExcerptRanges::FullFile,
        });
        cx.run_until_parked();
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |buffer, cx| {
            assert!(buffer.set_diff_files(vec![ready[0].clone(), ready[1].clone()], cx));
        });
        let (subscription, before) =
            combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
        let anchor = before.anchor_at(ByteOffset::new(1), Affinity::Before);
        let pending_c = DiffFile {
            diff: test_diff_entity(c, "src/c.rs", Some("c1\ncX\n"), None, cx),
            display_path: PathBuf::from("src/c.rs"),
            excerpt_ranges: DiffExcerptRanges::FullFile,
        };
        let immediate = combined.update(cx, |buffer, cx| {
            assert!(!buffer.set_diff_files(vec![ready[0].clone(), pending_c], cx));
            assert_eq!(buffer.snapshot(cx).text_bytes(), b"a1\na2\n");
            if remove_pending {
                assert!(buffer.remove_diff(Path::new("src/c.rs"), cx));
                assert!(buffer.add_diff(ready[2].clone(), cx));
            }
            buffer.snapshot(cx)
        });
        assert_projection_patch_replays_snapshot(&before, &immediate, &subscription.consume());
        cx.run_until_parked();
        let after = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(
            after.text_bytes(),
            if remove_pending {
                b"a1\na2\n\nd1\nd2\n"
            } else {
                b"a1\na2\n\nc1\nc2\n"
            }
        );
        assert_eq!(after.excerpts().count(), 2);
        assert_eq!(after.resolved_diff_hunks().len(), 2);
        assert_eq!(
            after.anchor_offset(&anchor).unwrap(),
            MultiBufferOffset::new(1)
        );
        assert_projection_patch_replays_snapshot(&immediate, &after, &subscription.consume());
        assert_output_coordinates(&after);
    }
}

/// 移除中间文件后的投影必须与"从一开始就没有该文件"完全一致（含增量下标顺延）。
/// 中段插入文件后的投影必须与"一开始就包含该文件"完全一致（含增量下标顺延）。
#[gpui::test]
fn inserting_middle_diff_file_matches_fresh_three_file_build(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let b = singleton("src/b.rs", "b1\nb2\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);

    let incremental = cx.new(MultiBuffer::empty);
    incremental.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    incremental.update(cx, |buffer, cx| {
        buffer.add_diff(test_diff_file(b.clone(), "src/b.rs", "b1\nbX\n", cx), cx);
    });
    cx.run_until_parked();

    let fresh = cx.new(MultiBuffer::empty);
    fresh.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(b.clone(), "src/b.rs", "b1\nbX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&incremental, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let incremental_state = cx.update_entity(&incremental, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    let fresh_state = cx.update_entity(&fresh, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    assert_eq!(incremental_state, fresh_state);

    let before_toggle = incremental.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    incremental.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(1, cx));
    fresh.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(1, cx));
    let incremental_text = incremental.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    let fresh_text = fresh.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    assert_ne!(incremental_text, before_toggle, "应确实切换中段变更块");
    assert_eq!(
        incremental_text, fresh_text,
        "中段插入后序号 1 必须指向同一变更块"
    );
}

#[gpui::test]
fn removing_middle_diff_file_matches_fresh_two_file_build(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let b = singleton("src/b.rs", "b1\nb2\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);

    let three = cx.new(MultiBuffer::empty);
    three.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(b.clone(), "src/b.rs", "b1\nbX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    let two = cx.new(MultiBuffer::empty);
    two.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    let removed = three.update(cx, |buffer, cx| {
        buffer.remove_diff(Path::new("src/b.rs"), cx)
    });
    assert!(removed);

    let incremental = cx.update_entity(&three, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    let fresh = cx.update_entity(&two, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    assert_eq!(incremental, fresh);

    let before_toggle = three.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    three.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(1, cx));
    two.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(1, cx));
    let incremental_text = three.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    let fresh_text = two.update(cx, |buffer, cx| buffer.snapshot(cx).text_bytes());
    assert_ne!(incremental_text, before_toggle, "应确实切换剩余变更块");
    assert_eq!(
        incremental_text, fresh_text,
        "移除中段后序号 1 必须指向同一变更块"
    );
}

/// 移除路径顺序末尾的文件后，前一个文件不再需要分隔合成换行，投影必须与全新单文件构建一致。
#[gpui::test]
fn removing_last_diff_file_matches_fresh_single_file_build(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2", cx);
    let c = singleton("src/c.rs", "c1\nc2", cx);

    let two = cx.new(MultiBuffer::empty);
    two.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    let one = cx.new(MultiBuffer::empty);
    one.update(cx, |buffer, cx| {
        buffer.inject_diffs(Some(vec![test_diff(a.clone(), "src/a.rs", "a1\naX\n")]), cx);
    });
    cx.run_until_parked();

    let removed = two.update(cx, |buffer, cx| {
        buffer.remove_diff(Path::new("src/c.rs"), cx)
    });
    assert!(removed);
    cx.run_until_parked();

    let incremental = cx.update_entity(&two, |buffer, cx| {
        String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("投影应为 UTF-8")
    });
    let fresh = cx.update_entity(&one, |buffer, cx| {
        String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("投影应为 UTF-8")
    });
    assert_eq!(incremental, fresh);
}

/// 单个文件的 diff 版本变化必须只原地重物化该路径，其余文件与全新构建一致。
#[gpui::test]
fn single_file_version_change_matches_fresh_three_file_build(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a1\na2\n", cx);
    let b = singleton("src/b.rs", "b1\nb2\nb3\n", cx);
    let c = singleton("src/c.rs", "c1\nc2\n", cx);

    let incremental = cx.new(MultiBuffer::empty);
    incremental.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(b.clone(), "src/b.rs", "b1\nb2\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    // 编辑 b 的 working 文本，只触发 b 的 diff 版本变化（既有 Added hunk 变为 Modified + Added）；
    // 保存使 b 不再是 dirty 源，diff 结果回合时投影必须跟随新快照重物化。
    cx.update_entity(&b, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(3), ByteOffset::new(5)).unwrap(),
                    "bX",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        source.did_save(source.version(), cx);
    });
    cx.run_until_parked();

    cx.update_entity(&incremental, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let fresh = cx.new(MultiBuffer::empty);
    fresh.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(a.clone(), "src/a.rs", "a1\naX\n"),
                test_diff(b.clone(), "src/b.rs", "b1\nb2\n"),
                test_diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&incremental, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();
    cx.update_entity(&incremental, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let incremental_state = cx.update_entity(&incremental, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    let fresh_state = cx.update_entity(&fresh, |buffer, cx| {
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            diff_hunks(buffer, cx),
        )
    });
    assert_eq!(incremental_state, fresh_state);
}

/// DiffView 形态：源路径为绝对路径、显示路径为相对路径。
/// 显示标签不承担身份；中间插入、源路径移除和显示元数据必须保持一致。
#[gpui::test]
fn relative_display_paths_stay_consistent_across_middle_edit(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("/repo/src/a.rs", "a1\na2\n", cx);
    let b = singleton("/repo/src/b.rs", "b1\nb2\n", cx);
    let c = singleton("/repo/src/c.rs", "c1\nc2\n", cx);
    let diff = |working, display: &str, base: &str| TestDiff {
        working,
        path: PathBuf::from(format!("/repo/{display}")),
        base_text: Some(Arc::from(base)),
        index_text: None,
        operations: None,
        display_path: PathBuf::from(display),
    };

    let three = cx.new(MultiBuffer::empty);
    three.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                diff(a.clone(), "src/a.rs", "a1\naX\n"),
                diff(b.clone(), "src/b.rs", "b1\nbX\n"),
                diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    let expected = read_diff_state(&three, cx);

    // 相对显示标签不能移除源；显式源路径移除不能误伤相邻文件。
    three.update(cx, |buffer, cx| {
        assert!(!buffer.remove_diff(Path::new("src/b.rs"), cx));
        assert!(buffer.remove_diff(Path::new("/repo/src/b.rs"), cx));
    });
    cx.run_until_parked();
    let two = cx.new(MultiBuffer::empty);
    two.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                diff(a.clone(), "src/a.rs", "a1\naX\n"),
                diff(c.clone(), "src/c.rs", "c1\ncX\n"),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(read_diff_state(&three, cx), read_diff_state(&two, cx));

    // 使用同一源身份和相对显示标签插回中间，投影必须与初始三文件一致。
    let b_diff = DiffFile {
        diff: test_diff_entity(b.clone(), "/repo/src/b.rs", Some("b1\nbX\n"), None, cx),
        display_path: PathBuf::from("src/b.rs"),
        excerpt_ranges: DiffExcerptRanges::Windows(iter::once(0..2).collect()),
    };
    three.update(cx, |buffer, cx| {
        assert!(buffer.add_diff(b_diff, cx));
    });
    cx.run_until_parked();
    assert_eq!(read_diff_state(&three, cx), expected);
}

/// 读取投影的可观察状态（源路径、显示标签顺序与显示 hunk）。
fn read_diff_state(
    buffer: &Entity<MultiBuffer>,
    cx: &mut TestAppContext,
) -> (Vec<String>, Vec<PathBuf>, Vec<DisplayHunk>) {
    cx.update_entity(buffer, |buffer, cx| {
        let mut labels = buffer
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.display_path().to_path_buf())
            .collect::<Vec<_>>();
        labels.dedup();
        (
            buffer
                .diff_paths(cx)
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            labels,
            diff_hunks(buffer, cx),
        )
    })
}

#[gpui::test]
fn clearing_buffer_diffs_removes_previous_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source,
                path: PathBuf::from("src/a.rs"),
                base_text: Some(Arc::from("one\nhead\nthree\n")),
                index_text: None,
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1
    );

    cx.update_entity(&combined, |buffer, cx| {
        buffer.clear_diffs(cx);
    });
    assert!(cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).is_empty()));
}

/// 未提交 diff 以 HEAD 为 base、工作区为 working，由 index → working 参照逐 hunk 标注暂存语义。
#[gpui::test]
fn unified_diff_marks_staged_and_unstaged_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let diff = test_diff_entity(
        source.clone(),
        "src/a.rs",
        Some("one\nhead\nthree\n"),
        Some("one\nindex\nthree\n"),
        cx,
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&diff, |diff, _| {
            diff.snapshot()
                .hunks()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::Unstaged]
    );

    let staged_source = singleton("src/staged.rs", "one\nstaged\nthree\n", cx);
    let staged_diff = test_diff_entity(
        staged_source,
        "src/staged.rs",
        Some("one\nhead\nthree\n"),
        Some("one\nstaged\nthree\n"),
        cx,
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&staged_diff, |diff, _| {
            diff.snapshot()
                .hunks()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::Staged]
    );
}

/// 同一文件同时存在已暂存与未暂存 hunk 时逐 hunk 判定，而不是整文件一刀切。
#[gpui::test]
fn unified_diff_marks_mixed_staged_and_unstaged_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nB\nc\nd\nE\n", cx);
    let diff = test_diff_entity(
        source.clone(),
        "src/a.rs",
        Some("a\nb\nc\nd\ne\n"),
        Some("a\nB\nc\nd\ne\n"),
        cx,
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&diff, |diff, _| {
            diff.snapshot()
                .hunks()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::Staged, DiffHunkStaging::Unstaged],
        "b→B 在 index 中已是该内容（已暂存），e→E 仅在 worktree（未暂存）"
    );
}

/// 已暂存视图：working 本身就是 index，分类自然得到全部 Staged。
#[gpui::test]
fn standalone_staged_view_classifies_all_hunks_as_staged(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let index_source = singleton("src/a.rs", "one\nstaged\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(index_source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: index_source.clone(),
                base_text: Some(Arc::from("one\nhead\nthree\n")),
                index_text: Some(Arc::from("one\nstaged\nthree\n")),
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            diff_hunks(buffer, cx)
                .iter()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::Staged],
        "已暂存视图的 hunk 应带 Staged 语义（空心）"
    );
}

/// 已暂存 hunk 又被部分编辑（同段内追加未暂存内容）时，HEAD→工作区主 hunk 与
/// index→工作区 hunk 部分重叠，应标记为 PartiallyStaged（实心渲染）。
#[gpui::test]
fn staged_hunk_with_partial_unstaged_edit_is_partially_staged(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "line1\nSTAGED\nNEW\nline3\n", cx);
    let diff = test_diff_entity(
        source.clone(),
        "src/a.rs",
        Some("line1\nline2\nline3\n"),
        Some("line1\nSTAGED\nline3\n"),
        cx,
    );
    cx.run_until_parked();
    let stagings = cx.read_entity(&diff, |diff, _| {
        diff.snapshot()
            .hunks()
            .map(|hunk| hunk.staging)
            .collect::<Vec<_>>()
    });
    assert_eq!(stagings, vec![DiffHunkStaging::PartiallyStaged]);
}

/// 主 hunk 与未暂存 hunk 仅部分重叠时标记为部分暂存。
#[gpui::test]
fn unified_diff_marks_partially_staged_hunk(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nX\nY\nthree\n", cx);
    let diff = test_diff_entity(
        source.clone(),
        "src/a.rs",
        Some("one\nhead\nthree\n"),
        Some("one\nX\nthree\n"),
        cx,
    );
    cx.run_until_parked();
    assert_eq!(
        cx.read_entity(&diff, |diff, _| {
            diff.snapshot()
                .hunks()
                .map(|hunk| hunk.staging)
                .collect::<Vec<_>>()
        }),
        vec![DiffHunkStaging::PartiallyStaged]
    );
}

/// 回归：不改变 diff 几何的刷新既不推进语言元数据，也不创建新的显示输入。
#[gpui::test]
fn unchanged_diff_display_does_not_advance_metadata_or_display_version(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source,
                base_text: Some(Arc::from("one\nhead\nthree\n")),
                index_text: Some(Arc::from("one\nindex\nthree\n")),
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();

    let before = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.metadata_version(),
            snapshot
                .diff_display()
                .expect("已注入 diff 必须携带显示输入")
                .version(),
        )
    });
    cx.update_entity(&combined, |buffer, cx| buffer.refresh_diff_display(cx));
    let after = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.metadata_version(),
            snapshot
                .diff_display()
                .expect("已注入 diff 必须携带显示输入")
                .version(),
        )
    });
    assert_eq!(
        after, before,
        "几何不变的 diff 刷新不能推进元数据或显示版本（before={before:?}, after={after:?}）"
    );
}

/// 即使差异更新没有改变组合文本，消费者也必须收到差异状态事件。
#[gpui::test]
fn diff_state_change_notifies_snapshot_consumers(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    struct EventProbe {
        _subscription: gpui::Subscription,
    }

    let source = singleton("src/a.rs", "a\nc\n", cx);
    let diff = test_diff_entity(
        source,
        "src/a.rs",
        Some("a\nold\nc\n"),
        Some("a\nold\nc\n"),
        cx,
    );
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_diff_files(
            vec![DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from("src/a.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let _probe = cx.new(|cx| {
        let received = Arc::clone(&events);
        let subscription = cx.subscribe(&combined, move |_, _, event: &MultiBufferEvent, _| {
            received.lock().unwrap().push(*event);
        });
        EventProbe {
            _subscription: subscription,
        }
    });
    let before_version = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx).version());

    cx.update_entity(&diff, |diff, cx| {
        diff.set_revisions(
            Some(Arc::from("a\nold\nc\n")),
            Some(Arc::from("a\nc\n")),
            cx,
        )
    });
    cx.run_until_parked();
    let after_version = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx).version());
    assert_eq!(
        after_version, before_version,
        "仅暂存状态变化不得伪造组合文本编辑"
    );
    assert!(
        events
            .lock()
            .unwrap()
            .contains(&MultiBufferEvent::DiffChanged),
        "差异状态变化必须明确通知显示快照消费者"
    );
}

/// 回归：展开状态改变只推进 diff 显示版本，不能污染语法／设置元数据版本。
#[gpui::test]
fn diff_display_change_uses_its_own_version(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\nworking\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(source, "src/a.rs", "one\nhead\nthree\n")]),
            cx,
        );
    });
    cx.run_until_parked();

    let before = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.metadata_version(),
            snapshot
                .diff_display()
                .expect("已注入 diff 必须携带显示输入")
                .version(),
        )
    });
    cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
    let after = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.metadata_version(),
            snapshot
                .diff_display()
                .expect("已注入 diff 必须携带显示输入")
                .version(),
        )
    });

    assert_eq!(after.0, before.0, "diff 显示变化不能推进语言元数据版本");
    assert!(after.1 > before.1, "展开状态变化必须推进 diff 显示版本");
}

/// 前向行游标必须与无状态的逐行查询给出完全相同的行内容范围。
///
/// 显示层逐行读取组合行内容时依赖它，任何片段的截断/合成换行都必须保持一致。
#[gpui::test]
fn line_cursor_reads_empty_composite_row(cx: &mut TestAppContext) {
    let buffer = cx.new(MultiBuffer::empty);
    let snapshot = cx.update_entity(&buffer, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(snapshot.line_count(), 1);
    assert_eq!(
        snapshot.line_content_byte_range(Line::ZERO),
        Some(MultiBufferOffset::ZERO..MultiBufferOffset::ZERO)
    );
    let mut cursor = snapshot
        .line_cursor(Line::ZERO)
        .expect("空组合文档仍有第 0 行");
    assert_eq!(cursor.line_content_range(), Some((0, 0)));
    assert!(cursor.seek(Line::ZERO));
    assert!(!cursor.seek(Line::new(1)));
    assert!(cursor.source().is_none());
    assert!(cursor.excerpt_snapshot().is_none());
}

#[gpui::test]
fn line_cursor_matches_stateless_line_queries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "甲乙\nsecond\r\n\r\nthird", cx);
    let second = singleton("src/b.rs", "无尾换行中文", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..4, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });
    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let mut cursor = snapshot
        .line_cursor(Line::ZERO)
        .expect("行游标应能从文首建立");
    for index in 0..snapshot.line_count() {
        let line = Line::new(index);
        assert!(cursor.seek(line), "行游标必须能推进到第 {index} 行");
        let expected = snapshot.line_content_byte_range(line);
        let actual = cursor.line_content_range();
        match expected {
            Some(range) => {
                let (start, len) = actual.unwrap_or_else(|| panic!("第 {index} 行应有内容范围"));
                assert_eq!(start, range.start.get(), "第 {index} 行内容起点");
                assert_eq!(start + len, range.end.get(), "第 {index} 行内容终点");
            }
            None => assert!(actual.is_none(), "第 {index} 行无内容范围时游标也应为空"),
        }
    }

    // 前向跳跃（跳过中间行）与逐行推进必须一致。
    let mut jumped = snapshot.line_cursor(Line::ZERO).expect("行游标应能建立");
    assert!(jumped.seek(Line::new(snapshot.line_count() - 1)));
    assert_eq!(
        jumped.line_content_range(),
        snapshot
            .line_content_byte_range(Line::new(snapshot.line_count() - 1))
            .map(|range| (range.start.get(), range.end.get() - range.start.get())),
    );
}

/// 片段从行中间截断时，行游标必须按片段源范围裁剪内容。
#[gpui::test]
fn line_cursor_clips_to_excerpt_source_range(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/a.rs",
        "前缀中文内容尾
下一行",
        cx,
    );
    let start = ByteOffset::new("前缀".len());
    let end = ByteOffset::new("前缀中文内容".len());
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(start, end).expect("片段范围必须正序"),
                Vec::new(),
            )],
            cx,
        );
    });
    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let mut cursor = snapshot.line_cursor(Line::ZERO).expect("行游标应能建立");
    for index in 0..snapshot.line_count() {
        let line = Line::new(index);
        assert!(cursor.seek(line));
        assert_eq!(
            cursor.line_content_range(),
            snapshot
                .line_content_byte_range(line)
                .map(|range| (range.start.get(), range.end.get() - range.start.get())),
            "第 {index} 行必须与无状态查询一致",
        );
    }
}

fn singleton(path: &str, text: &str, cx: &mut TestAppContext) -> Entity<LanguageBuffer> {
    let buffer =
        Buffer::from_text(text.to_owned(), BufferConfig::default()).expect("应创建测试 Buffer");
    cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from(path),
                FileDiskState::Historic,
            )),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    })
}

#[gpui::test]
fn input_scope_maps_each_excerpt_and_rejects_read_only_region(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let rust = singleton("a.rs", "let a = 1;\n", cx);
    let script = singleton("b.js", "const b = 2;\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(rust.clone(), 0..1, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(script.clone(), 0..1, cx)], cx);
    });
    cx.run_until_parked();
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    let output = String::from_utf8(snapshot.text_bytes()).unwrap();
    let first = snapshot
        .input_scope_at(MultiBufferOffset::new(output.find("let").unwrap()))
        .unwrap();
    let second = snapshot
        .input_scope_at(MultiBufferOffset::new(output.find("const").unwrap()))
        .unwrap();
    assert_eq!(first.language_name(), "Rust");
    assert_eq!(second.language_name(), "JavaScript");
    let first_start = MultiBufferOffset::new(output.find("let").unwrap());
    let second_start = MultiBufferOffset::new(output.find("const").unwrap());
    assert_eq!(
        snapshot
            .input_scope_at_range_start(
                MultiBufferRange::new(first_start, first_start + 3).unwrap()
            )
            .unwrap()
            .language_name(),
        "Rust"
    );
    assert!(
        snapshot
            .input_scope_at_range_start(MultiBufferRange::new(first_start, second_start).unwrap())
            .is_none()
    );

    combined.update(cx, |buffer, cx| {
        let mut excerpt = ExcerptRange::line_range(script, 0..1, cx);
        excerpt.editable = false;
        buffer.set_excerpts_for_path(vec![excerpt], cx);
    });
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert!(
        snapshot
            .input_scope_at(MultiBufferOffset::new(output.find("let").unwrap()))
            .is_some()
    );
    assert!(
        snapshot
            .input_scope_at(MultiBufferOffset::new(output.find("const").unwrap()))
            .is_none()
    );
    assert!(
        snapshot
            .input_scope_at_range_start(
                MultiBufferRange::new(second_start, second_start + 5).unwrap()
            )
            .is_none()
    );
}

#[gpui::test]
fn indent_guides_follow_nested_indentation_and_blank_lines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/indent.rs",
        "root\n    outer\n\n        inner\n    outer\nend",
        cx,
    );
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let mut guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(6), false);
    guides.sort_by_key(|guide| (guide.depth, guide.start_row));
    assert_eq!(
        guides
            .iter()
            .map(|guide| (guide.start_row.get(), guide.end_row.get(), guide.depth))
            .collect::<Vec<_>>(),
        vec![(1, 4, 0), (2, 3, 1)]
    );
    assert!(guides.iter().all(|guide| guide.tab_size == 4));
}

#[gpui::test]
fn indent_guides_use_the_language_default_tab_size(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // JavaScript 语言规格默认 tab_size = 2；用 2 空格缩进应产生逐级参考线。
    let source = singleton(
        "src/a.js",
        "function f() {
  if (x) {
    return;
  }
}
",
        cx,
    );
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));

    assert_eq!(
        snapshot.language_settings().tab.tab_size(),
        2,
        "未识别用户覆盖时应使用语言规格默认缩进宽度"
    );

    let mut guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(5), false);
    guides.sort_by_key(|guide| (guide.depth, guide.start_row));
    assert!(guides.iter().all(|guide| guide.tab_size == 2));
    assert_eq!(
        guides.iter().map(|guide| guide.depth).collect::<Vec<_>>(),
        vec![0, 1],
        "2 空格缩进的每级都必须成为一级参考线"
    );
}

#[gpui::test]
fn enclosing_indent_selects_the_opening_and_blank_line_block(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/indent.rs",
        "root\n    outer\n\n        inner\n    tail\nend",
        cx,
    );
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(6), false);

    let active_depths = |cursor_row: usize| {
        let (range, indent) = snapshot
            .enclosing_indent(Line::new(cursor_row))
            .expect("缩进块应有外层边界");
        guides
            .iter()
            .filter(|guide| {
                guide.indent_level() == indent.len(guide.tab_size)
                    && range.start <= guide.end_row
                    && guide.start_row <= range.end
            })
            .map(|guide| guide.depth)
            .collect::<Vec<_>>()
    };
    assert_eq!(active_depths(0), vec![0]);
    assert_eq!(active_depths(1), vec![0]);
    assert_eq!(active_depths(2), vec![1]);
    assert_eq!(active_depths(3), vec![1]);
    assert_eq!(active_depths(4), vec![0]);
    assert!(snapshot.enclosing_indent(Line::new(5)).is_none());
}

#[gpui::test]
fn indent_guides_treat_a_tab_as_one_tab_size_of_spaces(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/tabs.rs", "root\n\twith_tab\n    with_spaces\nend", cx);
    let buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let guides = snapshot.indent_guides_in_range(Line::ZERO..Line::new(4), false);
    assert_eq!(guides.len(), 1);
    assert_eq!(guides[0].tab_size, 4);
    assert_eq!(guides[0].depth, 0);
    assert_eq!(
        (guides[0].start_row, guides[0].end_row),
        (Line::new(1), Line::new(2))
    );
}

#[gpui::test]
fn indent_guides_end_when_the_next_excerpt_dedents(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "root\n    a\n", cx);
    let second = singleton("src/b.rs", "root\n    b\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..2, cx),
                ExcerptRange::line_range(second.clone(), 0..2, cx),
            ],
            cx,
        );
    });
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let guides =
        snapshot.indent_guides_in_range(Line::ZERO..Line::new(snapshot.line_count()), false);
    assert_eq!(guides.len(), 2);
    assert_ne!(guides[0].buffer_id, guides[1].buffer_id);
    assert!(guides[0].end_row < guides[1].start_row);
}

/// 范围查询返回当前快照的组合坐标；行游标与按字节查询共享源映射语义。
#[gpui::test]
fn source_range_projection_follows_the_queried_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/fragmented.rs", "a\nb\nc\nd\n", cx);
    let prefix = singleton("src/first.rs", "prefix\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(prefix, 0..1, cx)], cx);
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(source.clone(), 0..2, cx),
                ExcerptRange::line_range(source, 2..4, cx),
            ],
            cx,
        );
    });
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let source = snapshot.source_at(ByteOffset::new(13)).unwrap();
    let range = source
        .project_range(ByteOffset::new(4)..ByteOffset::new(8))
        .unwrap();
    assert_eq!(
        range,
        MultiBufferOffset::new(13)..MultiBufferOffset::new(17)
    );
    let cursor = snapshot.line_cursor(Line::new(5)).unwrap();
    let at_line = cursor.source().unwrap();
    assert_eq!(at_line.source_offset(), source.source_offset());
    assert_eq!(
        at_line.project_range(ByteOffset::new(4)..ByteOffset::new(8)),
        Some(range)
    );
}

/// 连续片段可以跨越删除投影；未展示的源文本不能被折叠范围跨过。
#[gpui::test]
fn source_range_projection_requires_contiguous_content(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working = singleton("src/fragmented.rs", "a\nb\nc\nd\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        let mut file = test_diff_file(working, "src/fragmented.rs", "a\nold\nb\nc\nd\n", cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(vec![0..2, 3..4]);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let source = snapshot.source_at(ByteOffset::new(6)).unwrap();
    let range = source
        .project_range(ByteOffset::new(0)..ByteOffset::new(4))
        .unwrap();
    assert_eq!(range, MultiBufferOffset::new(0)..MultiBufferOffset::new(8));
    let first = snapshot.source_at(ByteOffset::ZERO).unwrap();
    assert_eq!(
        first.project_range(ByteOffset::new(0)..ByteOffset::new(4)),
        Some(range)
    );
    assert!(
        source
            .project_range(ByteOffset::new(0)..ByteOffset::new(8))
            .is_none()
    );
    assert!(
        source
            .project_range(ByteOffset::new(2)..ByteOffset::new(2))
            .is_none()
    );
}

#[gpui::test]
fn source_range_projection_keeps_logical_identity_across_diff_windows(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working = singleton("src/windows.rs", "a\ngap1\ngap2\np\nnew\nq\n", cx);
    let buffer = cx.new(MultiBuffer::empty);
    buffer.update(cx, |buffer, cx| {
        let mut file = test_diff_file(working, "src/windows.rs", "A\ngap1\ngap2\np\nold\nq\n", cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(vec![0..1, 3..6]);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let snapshot = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(snapshot.text_bytes(), b"A\na\n\np\nold\nnew\nq\n");
    let source = snapshot.source_at(ByteOffset::new(11)).unwrap();
    assert_eq!(
        source.project_range(ByteOffset::new(12)..ByteOffset::new(20)),
        Some(MultiBufferOffset::new(5)..MultiBufferOffset::new(17))
    );
    assert_output_coordinates(&snapshot);
}

/// 源坐标和组合坐标只属于各自快照；后续编辑不能改变已持有快照的投影结果。
#[gpui::test]
fn source_range_projection_uses_its_snapshot_after_source_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/edited.rs", "a\nb\nc\n", cx);
    let buffer = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let before = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    source.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "前\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let after = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        before
            .source_at(ByteOffset::new(2))
            .unwrap()
            .project_range(ByteOffset::new(2)..ByteOffset::new(4)),
        Some(MultiBufferOffset::new(2)..MultiBufferOffset::new(4)),
    );
    let cursor = after.line_cursor(Line::new(2)).unwrap();
    let source = cursor.source().unwrap();
    assert_eq!(source.source_offset(), ByteOffset::new(6));
    assert_eq!(
        source.project_range(ByteOffset::new(6)..ByteOffset::new(8)),
        Some(MultiBufferOffset::new(6)..MultiBufferOffset::new(8)),
    );
}

/// 测试辅助：在小阈值大文件策略下构造自动只读的源，用于多源编辑预检。
fn read_only_singleton(path: &str, text: &str, cx: &mut TestAppContext) -> Entity<LanguageBuffer> {
    let config = BufferConfig {
        large_file: LargeFilePolicy {
            large_file_threshold_bytes: 1,
            auto_read_only_on_large_file: true,
            ..LargeFilePolicy::default()
        },
    };
    let buffer = Buffer::from_text(text.to_owned(), config).expect("应创建测试 Buffer");
    assert!(buffer.is_read_only(), "超过 1 字节的文本必须自动切只读");
    cx.new(|cx| {
        LanguageBuffer::new(
            buffer,
            Some(FileHandle::new(
                PathBuf::from(path),
                FileDiskState::Historic,
            )),
            Arc::new(LanguageRegistry::new()),
            cx,
        )
    })
}

#[gpui::test]
fn title_uses_path_then_content_then_default(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 有文件路径的单例：标题取文件名。
    let source = singleton("src/main.rs", "fn main() {}\n", cx);
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    cx.update_entity(&multi_buffer, |buffer, cx| {
        assert_eq!(buffer.title(cx), "main.rs");
    });

    // 无文件路径的单例：标题取内容首行（折叠连续空白、去尾部空白）。
    let buffer = Buffer::from_text(
        "   hello   world\nsecond".to_owned(),
        BufferConfig::default(),
    )
    .expect("应创建测试 Buffer");
    let source =
        cx.new(|cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    cx.update_entity(&multi_buffer, |buffer, cx| {
        assert_eq!(buffer.title(cx), "hello world");
    });

    // 无路径且内容为空：回落到 DEFAULT_TITLE。
    let buffer =
        Buffer::from_text(String::new(), BufferConfig::default()).expect("应创建测试 Buffer");
    let source =
        cx.new(|cx| LanguageBuffer::new(buffer, None, Arc::new(LanguageRegistry::new()), cx));
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source, cx));
    cx.update_entity(&multi_buffer, |buffer, cx| {
        assert_eq!(buffer.title(cx), MultiBuffer::DEFAULT_TITLE);
    });
}

#[gpui::test]
fn anchor_resolves_to_neighbor_path_after_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "a\n", cx);
    let second = singleton("src/b.rs", "b\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(second.clone(), 0..1, cx),
            ],
            cx,
        );
    });

    // b.rs 的组合起点是 2（a "a\n" 占 2 字节）。
    let anchor = cx.read_entity(&combined, |buffer, _| {
        buffer.anchor_at(ByteOffset::new(2), Affinity::After)
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/b.rs"), cx)
    });

    let resolved = cx.read_entity(&combined, |buffer, _| {
        buffer
            .anchor_offset(&anchor)
            .expect("移除路径后的组合 Anchor 必须能定位到结构边界")
    });
    assert_eq!(
        resolved,
        Into::into(ByteOffset::new(2)),
        "b.rs 消失后应回退到前驱 a.rs 的末尾"
    );
}

/// 结构性投影可以变为空；位置状态仍必须有确定的组合坐标。
#[gpui::test]
fn anchor_resolves_to_document_start_when_projection_becomes_empty(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "甲乙\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
    });
    let anchor = cx.read_entity(&combined, |buffer, _| {
        buffer.anchor_at(ByteOffset::new("甲".len()), Affinity::After)
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/a.rs"), cx);
        assert_eq!(
            buffer
                .anchor_offset(&anchor)
                .expect("空投影仍必须有文首结构边界"),
            MultiBufferOffset::ZERO
        );
        assert_eq!(
            buffer
                .projected_anchor_offset(&anchor)
                .expect("退出投影不是 Anchor 版本错误"),
            None,
            "附属状态不能迁移到空投影的文首"
        );
    });
}

#[gpui::test]
fn set_excerpts_for_path_replaces_only_that_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "a\nb\n", cx);
    let second = singleton("src/b.rs", "c\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(second.clone(), 0..1, cx),
            ],
            cx,
        );
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(first.clone(), 1..2, cx),
            ],
            cx,
        )
    });

    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(snapshot.excerpts().count(), 3);
    assert_eq!(
        snapshot
            .excerpts()
            .filter(|excerpt| excerpt.path() == Path::new("src/a.rs"))
            .count(),
        2
    );
    assert_eq!(
        snapshot
            .excerpts()
            .filter(|excerpt| excerpt.path() == Path::new("src/b.rs"))
            .count(),
        1
    );
    assert_eq!(
        snapshot.excerpts().next().unwrap().path(),
        Path::new("src/a.rs")
    );
    assert_eq!(
        snapshot.excerpts().nth(1).unwrap().path(),
        Path::new("src/a.rs")
    );
    assert_eq!(
        snapshot.excerpts().nth(2).unwrap().path(),
        Path::new("src/b.rs")
    );
}

#[gpui::test]
fn appended_excerpt_matches_use_final_projected_order(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let existing = singleton("src/file1.rs", "needle\n", cx);
    let first = singleton("src/file2.rs", "needle\n", cx);
    let second = singleton("src/file10.rs", "needle\n", cx);
    let source_range = TextRange::new(ByteOffset::ZERO, ByteOffset::new(7)).unwrap();
    let matched = TextRange::new(ByteOffset::ZERO, ByteOffset::new(6)).unwrap();
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(existing, source_range, vec![matched])],
            cx,
        );
    });

    let appended = cx.update_entity(&combined, |buffer, cx| {
        buffer.append_excerpts_for_paths(
            vec![
                vec![ExcerptRange::new(first, source_range, vec![matched])],
                vec![ExcerptRange::new(second, source_range, vec![matched])],
            ],
            cx,
        )
    });

    assert_eq!(
        appended
            .match_ranges
            .iter()
            .map(|range| (range.start().get(), range.end().get()))
            .collect::<Vec<_>>(),
        vec![(8, 14), (16, 22)],
        "追加的命中必须使用最终组合坐标，且不重复返回原有命中"
    );
    assert_ne!(appended.base_version, appended.version);
    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        snapshot
            .excerpts()
            .map(|excerpt| excerpt.path().to_path_buf())
            .collect::<Vec<_>>(),
        vec![
            PathBuf::from("src/file1.rs"),
            PathBuf::from("src/file2.rs"),
            PathBuf::from("src/file10.rs")
        ]
    );
}

/// excerpt 增删等结构变更必须在文本事务之外，否则组合事务身份与坐标基准会错配。
#[gpui::test]
#[should_panic(expected = "set_excerpts_for_path 必须在文本事务之外")]
fn structural_change_inside_a_transaction_fails(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "a\nb\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(first.clone(), 0..1, cx)], cx);
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer
            .start_transaction(cx)
            .expect("空组合文档应能开始事务");
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first.clone(), 0..1, cx)], cx);
    });
}

#[gpui::test]
fn excerpt_iteration_preserves_mapping_order(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "a\nb\n", cx);
    let second = singleton("src/b.rs", "c\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(second.clone(), 0..1, cx),
            ],
            cx,
        );
    });

    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let paths = snapshot
        .excerpts()
        .map(|excerpt| excerpt.path().to_path_buf())
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")]
    );
}

#[gpui::test]
fn remove_excerpts_for_path_drops_only_that_path(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "a", cx);
    let second = singleton("src/b.rs", "b", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });

    let before = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx).len_bytes());
    assert_eq!(before, MultiBufferOffset::new(3), "a + 合成换行 + b");

    let removed = cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/a.rs"), cx)
    });
    assert!(removed);

    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(snapshot.excerpts().count(), 1);
    assert_eq!(
        snapshot.excerpts().next().unwrap().path(),
        Path::new("src/b.rs")
    );
    assert_eq!(
        snapshot.len_bytes(),
        MultiBufferOffset::new(1),
        "b 成为末尾片段后不再补合成换行"
    );

    let again = cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/a.rs"), cx)
    });
    assert!(!again);
}

#[gpui::test]
fn excerpts_by_path_uses_the_path_cursor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "a\n", cx);
    let second = singleton("src/b.rs", "b\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });

    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let paths = snapshot
        .excerpts()
        .filter(|excerpt| excerpt.path() == Path::new("src/a.rs"))
        .map(|excerpt| excerpt.path().to_path_buf())
        .collect::<Vec<_>>();
    assert_eq!(paths, vec![PathBuf::from("src/a.rs")]);
    assert_eq!(
        snapshot
            .excerpts()
            .filter(|excerpt| excerpt.path() == Path::new("src/c.rs"))
            .count(),
        0
    );
}

#[gpui::test]
fn text_chunks_stream_excerpt_sources_and_inserted_boundary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "first", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });

    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let chunks = snapshot
        .bytes_in_range(ByteOffset::ZERO.into()..snapshot.len_bytes())
        .collect::<Vec<_>>();

    assert_eq!(
        chunks.iter().map(|chunk| chunk.text).collect::<String>(),
        "first\nsecond\n"
    );
    assert_eq!(
        chunks[0].output_range,
        MultiBufferOffset::new(0)..MultiBufferOffset::new(5)
    );
    assert_eq!(chunks[1].text, "\n");
    assert_eq!(
        chunks[1].output_range,
        MultiBufferOffset::new(5)..MultiBufferOffset::new(6)
    );
    assert_eq!(
        chunks
            .last()
            .expect("第二个 excerpt 必须有文本")
            .output_range
            .end,
        snapshot.len_bytes()
    );
    assert_eq!(snapshot.text_bytes(), b"first\nsecond\n");
    assert_eq!(snapshot.line_count(), 3);
    assert_eq!(
        snapshot.byte_to_line(ByteOffset::new(6).into()).unwrap(),
        Line::new(1)
    );
    assert_eq!(
        snapshot.line_start_byte(Line::new(1)).unwrap(),
        MultiBufferOffset::new(6)
    );
    assert_eq!(
        snapshot
            .byte_to_position(ByteOffset::new(9).into())
            .unwrap(),
        zcv_text::Position::new(Line::new(1), zcv_text::LogicalColumn::new(3))
    );
    assert_eq!(
        snapshot.line_start_byte(Line::new(2)).unwrap(),
        snapshot.len_bytes()
    );
    assert_eq!(
        snapshot.byte_to_line(snapshot.len_bytes()).unwrap(),
        Line::new(2)
    );
    assert!(snapshot.line_start_byte(Line::new(3)).is_err());
}

#[test]
fn plain_snapshot_streams_its_source_without_materializing() {
    let buffer = Buffer::from_text("alpha\nbeta".to_string(), BufferConfig::default())
        .expect("测试文本必须能创建");
    let snapshot = MultiBufferSnapshot::from(buffer.snapshot());

    let chunks = snapshot
        .bytes_in_range(MultiBufferOffset::new(2)..MultiBufferOffset::new(8))
        .map(|chunk| chunk.text)
        .collect::<String>();
    assert_eq!(chunks, "pha\nbe");
    assert_eq!(
        snapshot.chunk_at_byte(ByteOffset::new(6).into()).unwrap().0,
        "alpha\nbeta"
    );
}

#[gpui::test]
fn composite_snapshot_remains_immutable_until_a_new_frame_is_read(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "one\ntwo\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let before = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "zero\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    let after = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_ne!(before.version(), after.version());
    assert_eq!(before.text_bytes(), b"one\ntwo\n");
    assert_eq!(after.text_bytes(), b"zero\none\ntwo\n");
    assert_eq!(before.line_count(), 3);
    assert_eq!(after.line_count(), 4);
}

#[gpui::test]
fn singleton_source_updates_the_display_stream_incrementally(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "fn main() {}\n", cx);
    let multi_buffer = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&multi_buffer, |buffer, cx| {
        assert_eq!(buffer.file_path(cx), Some(PathBuf::from("src/main.rs")));
        assert!(buffer.singleton_source().is_some(), "应为整文件单 excerpt");
    });
    let subscription = cx.update_entity(&multi_buffer, |buffer, cx| {
        buffer.subscribe_and_snapshot(cx).0
    });
    let source_subscription = cx.read_entity(&source, |source, _| source.subscribe());

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(3), "async ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("测试编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&multi_buffer, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let source_changes = source_subscription.consume();
    let projection_changes = subscription.consume();
    assert_eq!(
        projection_changes.transaction_id(),
        source_changes.transaction_id(),
        "组合投影必须保留源事务身份"
    );
    assert_eq!(
        projection_changes.patch(),
        source_changes.patch(),
        "单文件投影必须直接转发源批次的编辑范围"
    );

    let updated = cx.update_entity(&multi_buffer, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        String::from_utf8(updated.text_bytes()).expect("编辑器快照必须是 UTF-8"),
        "fn async main() {}\n"
    );
    assert!(
        updated.metadata_version() > 0,
        "源编辑后的组合快照必须携带新的源元数据版本"
    );

    cx.update_entity(&multi_buffer, |buffer, cx| {
        buffer.undo(cx).expect("单文件源撤销应成功");
    });
    assert_eq!(
        cx.update_entity(&multi_buffer, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("编辑器快照必须是 UTF-8")
        }),
        "fn main() {}\n"
    );
    let _ = subscription.consume();
}

#[gpui::test]
fn source_edit_updates_only_its_composite_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    cx.update_entity(&second, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(0), "changed ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let changes = subscription.consume();
    assert!(!changes.patch().is_empty(), "源编辑必须发布组合输出编辑");
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8")
        }),
        "first\n\nchanged second\n"
    );
}
#[gpui::test]
fn multiple_source_edits_before_a_read_compose_into_one_incremental_batch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(second.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    // 一次读取前两个源各编辑一次：组合层必须组合为一段连续增量，而不是整体重载。
    cx.update_entity(&first, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "a ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.update_entity(&second, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "b ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let changes = subscription.consume();
    assert_eq!(changes.patch().edits().len(), 2);
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8")
        }),
        "a first\n\nb second\n"
    );
}

#[gpui::test]
fn source_edit_outside_excerpts_publishes_an_empty_incremental_batch(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/partial.rs", "shown\nhidden\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(source.clone(), 0..1, cx)], cx);
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    // 编辑第二行：不在任何 excerpt 内，组合输出几何不变，仍必须发布空批次。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(12), "more ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let changes = subscription.consume();
    assert!(
        changes.patch().edits().is_empty(),
        "未展示区域的源编辑不产生输出编辑"
    );
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8")
        }),
        "shown\n"
    );
}

#[gpui::test]
fn one_source_edit_updates_all_visible_excerpts_incrementally(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/repeated.rs", "line\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::ZERO, "changed ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let changes = subscription.consume();
    assert_eq!(changes.patch().edits().len(), 2);
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| {
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8")
        }),
        "changed line\n\nchanged line\n"
    );
}

impl MultiBufferSnapshot {
    fn check_diff_transform_invariants(&self) {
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
                    assert_eq!(summary.input, MBTextSummary::default());
                    previous_hunks = None;
                }
            }
        }
    }
}

fn assert_projection_patch_replays_snapshot(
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
fn assert_output_coordinates(snapshot: &MultiBufferSnapshot) {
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

#[gpui::test]
fn output_coordinates_follow_content_across_logical_excerpts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "前缀甲🙂尾\n跳过\n乙e\u{301}z\r\n最后", cx);
    let empty = singleton("src/b.rs", "", cx);
    let tail = singleton("src/c.rs", "尾🙂\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first.clone(),
                    TextRange::new(
                        ByteOffset::new("前缀".len()),
                        ByteOffset::new("前缀甲🙂".len()),
                    )
                    .unwrap(),
                    Vec::new(),
                ),
                ExcerptRange::line_range(first, 2..4, cx),
                ExcerptRange::line_range(empty, 0..1, cx),
                ExcerptRange::line_range(tail, 0..2, cx),
            ],
            cx,
        );
    });
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        snapshot.text_bytes(),
        "甲🙂\n乙e\u{301}z\n最后\n\n尾🙂\n".as_bytes()
    );
    assert_eq!(snapshot.excerpts().count(), 4);
    assert_output_coordinates(&snapshot);
}

#[gpui::test]
fn diff_incremental_edits_keep_output_coordinates_and_patch_replay(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "甲🙂\nworking\r\n尾", cx);
    let tail = singleton("src/b.rs", "下一文件🙂", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        let first = test_diff_file(source.clone(), "src/a.rs", "甲🙂\nold\r\n尾", cx);
        let second = test_diff_file(tail, "src/b.rs", "下一文件🙂", cx);
        buffer.set_diff_files(vec![first, second], cx);
    });
    cx.run_until_parked();
    let (subscription, mut before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let frozen = before.clone();
    let frozen_text = before.text_bytes();
    let mut seed = 0x3bc8_4291u64;
    let replacements = ["界", "🙂", "x", "", "\n", "e\u{301}", "\r\n", "\t"];
    for step in 0..160 {
        let source_text = source.read_with(cx, |source, _| {
            source
                .text_snapshot()
                .slice_to_string(
                    TextRange::new(ByteOffset::ZERO, source.text_snapshot().len_bytes()).unwrap(),
                )
                .unwrap()
        });
        let boundaries = source_text
            .char_indices()
            .map(|(byte, _)| byte)
            .chain(iter::once(source_text.len()))
            .collect::<Vec<_>>();
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let start = seed as usize % boundaries.len();
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let end = (start + (seed as usize % 4)).min(boundaries.len() - 1);
        let replacement = replacements[(seed >> 32) as usize % replacements.len()];
        source.update(cx, |source, cx| {
            source
                .edit(
                    [Edit::replace(
                        TextRange::new(
                            ByteOffset::new(boundaries[start]),
                            ByteOffset::new(boundaries[end]),
                        )
                        .unwrap(),
                        replacement,
                    )],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap()
        });
        let immediate = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_projection_patch_replays_snapshot(&before, &immediate, &subscription.consume());
        assert_output_coordinates(&immediate);
        cx.run_until_parked();
        let calculated = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_projection_patch_replays_snapshot(&immediate, &calculated, &subscription.consume());
        assert_output_coordinates(&calculated);
        before = calculated;
        if step % 19 == 0 {
            for redo in [false, true] {
                source.update(cx, |source, cx| {
                    if redo {
                        source.redo(cx).unwrap()
                    } else {
                        source.undo(cx).unwrap()
                    }
                });
                cx.run_until_parked();
                let after = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
                assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
                assert_output_coordinates(&after);
                before = after;
            }
        }
        if step % 13 == 0 {
            let after = combined.update(cx, |buffer, cx| {
                buffer.set_diff_hunks_expanded_by_default(step % 26 == 0, cx);
                buffer.snapshot(cx)
            });
            assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
            assert_output_coordinates(&after);
            before = after;
        }
        assert_eq!(before.excerpts().count(), 2);
        assert_eq!(frozen.text_bytes(), frozen_text, "旧快照必须保持不可变");
    }
}

#[gpui::test]
fn diff_incremental_multi_window_edits_preserve_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = "src/a.rs";
    let working = singleton(path, "前\nnew\nkeep\nhidden\n保持\nnext\n尾", cx);
    let tail = singleton("src/b.rs", "", cx);
    let combined = cx.new(MultiBuffer::empty);
    let diff = test_diff_entity(
        working.clone(),
        path,
        Some("前\nold\nkeep\nhidden\n保持\ndeleted\nnext\n尾"),
        None,
        cx,
    );
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.add_diff(
            DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from(path),
                excerpt_ranges: DiffExcerptRanges::Windows(vec![0..3, 4..7]),
            },
            cx,
        );
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(tail, 0..1, cx)], cx);
    });

    let (subscription, mut before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let mut seed = 0x4ec2_914bu64;
    let mut random = |limit: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as usize % limit
    };
    for step in 0..100 {
        working.update(cx, |source, cx| {
            let text = source.text_snapshot();
            let text = text
                .slice_byte_range(ByteOffset::ZERO, text.len_bytes())
                .unwrap();
            let boundaries = text
                .as_str()
                .char_indices()
                .map(|(byte, _)| ByteOffset::new(byte))
                .chain(iter::once(ByteOffset::new(text.as_str().len())))
                .collect::<Vec<_>>();
            let edits = if boundaries.len() >= 4 {
                let mid = boundaries.len() / 2;
                let first_start = random(mid - 1);
                let first_end = first_start + 1 + random(mid - first_start - 1);
                let second_start = mid + random(boundaries.len() - mid);
                let second_end = second_start + random(boundaries.len() - second_start);
                vec![
                    Edit::replace(
                        TextRange::new(boundaries[first_start], boundaries[first_end]).unwrap(),
                        ["", "界", "左\n"][random(3)],
                    ),
                    Edit::replace(
                        TextRange::new(boundaries[second_start], boundaries[second_end]).unwrap(),
                        ["x", "🙂", "\n右"][random(3)],
                    ),
                ]
            } else {
                vec![Edit::insert(ByteOffset::ZERO, "前\n中\n尾").unwrap()]
            };
            source
                .edit(edits, TransactionMetadata::default(), cx)
                .unwrap();
        });

        let immediate = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_projection_patch_replays_snapshot(&before, &immediate, &subscription.consume());
        assert_output_coordinates(&immediate);
        if step % 9 == 0 {
            diff.update(cx, |diff, cx| {
                let base = [
                    "前\nOLD\nkeep\nhidden\n保持\nnext\n尾",
                    "前\nold\nhidden\ndeleted\n尾",
                ][random(2)];
                diff.set_revisions(Some(Arc::from(base)), None, cx);
            });
        }
        cx.run_until_parked();
        let refreshed = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        assert_projection_patch_replays_snapshot(&immediate, &refreshed, &subscription.consume());
        assert_output_coordinates(&refreshed);
        before = refreshed;
    }
}

#[gpui::test]
fn excerpt_matches_use_updated_output_coordinates_after_path_insertion(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "甲", cx);
    let second = singleton("src/b.rs", "🙂乙", cx);
    let combined = cx.new(MultiBuffer::empty);
    let (subscription, before) = combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
        buffer.subscribe_and_snapshot(cx)
    });
    let (matches, after) = combined.update(cx, |buffer, cx| {
        let matches = buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(
                second,
                TextRange::new(ByteOffset::ZERO, ByteOffset::new(7)).unwrap(),
                vec![TextRange::new(ByteOffset::new(4), ByteOffset::new(7)).unwrap()],
            )],
            cx,
        );
        (matches, buffer.snapshot(cx))
    });
    assert_eq!(
        matches,
        vec![TextRange::new(ByteOffset::new(8), ByteOffset::new(11)).unwrap()]
    );
    assert_eq!(after.text_bytes(), "甲\n🙂乙".as_bytes());
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    assert_output_coordinates(&after);
}

/// 源末尾换行与合成分隔换行共用组合增量协议，普通编辑与历史回放都必须覆盖完整输出。
#[gpui::test]
fn source_edits_project_excerpt_separator_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let cases = [
        ("甲\n", vec![(3..4, "")], "甲"),
        ("甲", vec![(3..3, "\n")], "甲\n"),
        ("甲\n", vec![(0..4, "")], ""),
        ("", vec![(0..0, "甲\n")], "甲\n"),
        ("甲\n乙\n", vec![(0..3, "丙丁"), (7..8, "")], "丙丁\n乙"),
        ("甲", vec![(0..3, "乙")], "乙"),
    ];
    for (original, edits, expected) in cases {
        let source = singleton("src/first.rs", original, cx);
        let tail = singleton("src/tail.rs", "尾", cx);
        let combined = cx.new(MultiBuffer::empty);
        cx.update_entity(&combined, |buffer, cx| {
            buffer.set_excerpts(
                vec![
                    ExcerptRange::new(
                        source.clone(),
                        TextRange::new(ByteOffset::ZERO, ByteOffset::new(original.len())).unwrap(),
                        Vec::new(),
                    ),
                    ExcerptRange::line_range(tail, 0..1, cx),
                ],
                cx,
            );
        });
        let (subscription, before) =
            cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
        cx.update_entity(&source, |source, cx| {
            source
                .edit(
                    edits.into_iter().map(|(range, replacement)| {
                        Edit::replace(
                            TextRange::new(
                                ByteOffset::new(range.start),
                                ByteOffset::new(range.end),
                            )
                            .unwrap(),
                            replacement,
                        )
                    }),
                    TransactionMetadata::default(),
                    cx,
                )
                .expect("源编辑应成功");
        });
        cx.run_until_parked();
        let after = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
        let separator = "\n";
        assert_eq!(
            after.text_bytes(),
            format!("{expected}{separator}尾").as_bytes()
        );
        assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());

        cx.update_entity(&source, |source, cx| source.undo(cx).expect("源撤销应成功"));
        cx.run_until_parked();
        let undone = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(undone.text_bytes(), before.text_bytes());
        assert_projection_patch_replays_snapshot(&after, &undone, &subscription.consume());

        cx.update_entity(&source, |source, cx| source.redo(cx).expect("源重做应成功"));
        cx.run_until_parked();
        let redone = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
        assert_eq!(redone.text_bytes(), after.text_bytes());
        assert_projection_patch_replays_snapshot(&undone, &redone, &subscription.consume());
    }
}

#[gpui::test]
fn source_edits_project_separators_for_all_visible_excerpts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/first.rs", "甲\n乙\n丙\n", cx);
    let tail = singleton("src/tail.rs", "尾", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source.clone(), 2..3, cx),
                ExcerptRange::line_range(tail, 0..1, cx),
            ],
            cx,
        );
    });
    let (subscription, before) =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [
                    Edit::delete(TextRange::new(ByteOffset::new(3), ByteOffset::new(4)).unwrap()),
                    Edit::delete(TextRange::new(ByteOffset::new(11), ByteOffset::new(12)).unwrap()),
                ],
                TransactionMetadata::default(),
                cx,
            )
            .expect("跨片段源编辑应成功");
    });
    cx.run_until_parked();
    let after = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(after.text_bytes(), "甲\n丙\n尾".as_bytes());
    let changes = subscription.consume();
    assert_eq!(
        changes.patch().edits().len(),
        2,
        "不可合并未展示的中间源区间"
    );
    assert_projection_patch_replays_snapshot(&before, &after, &changes);
}

#[gpui::test]
fn source_edits_keep_document_tail_free_of_synthetic_newlines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/tail.rs", "甲\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let (subscription, before) =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::delete(
                    TextRange::new(ByteOffset::new(3), ByteOffset::new(4)).unwrap(),
                )],
                TransactionMetadata::default(),
                cx,
            )
            .expect("文末源编辑应成功");
    });
    cx.run_until_parked();
    let after = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(after.text_bytes(), "甲".as_bytes());
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());

    cx.update_entity(&source, |source, cx| source.undo(cx).expect("源撤销应成功"));
    cx.run_until_parked();
    let undone = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(undone.text_bytes(), before.text_bytes());
    assert_projection_patch_replays_snapshot(&after, &undone, &subscription.consume());
}

#[gpui::test]
fn excerpt_topology_changes_publish_output_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "first\n", cx);
    let second = singleton("src/second.rs", "second\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(first.clone(), 0..1, cx)], cx);
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(second, 0..1, cx)], cx);
    });

    let changes = subscription.consume();
    assert_eq!(changes.patch().edits().len(), 1);
    assert_eq!(
        changes.patch().edits()[0].old_range(),
        TextRange::new(ByteOffset::new(6), ByteOffset::new(6)).unwrap()
    );
    assert_eq!(
        changes.patch().edits()[0].new_range(),
        TextRange::new(ByteOffset::new(6), ByteOffset::new(14)).unwrap()
    );
}

#[gpui::test]
fn dropping_a_middle_excerpt_publishes_a_single_output_edit(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "a\n", cx);
    let second = singleton("src/second.rs", "b\n", cx);
    let third = singleton("src/third.rs", "c\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
                ExcerptRange::line_range(third.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/second.rs"), cx);
    });

    // 组合拓扑变化必须沿增量 output edit 发布；范围由前后 excerpt 游标推导，不物化组合文本。
    let changes = subscription.consume();
    assert_eq!(changes.patch().edits().len(), 1);
    assert_eq!(
        changes.patch().edits()[0].old_range(),
        TextRange::new(ByteOffset::new(3), ByteOffset::new(6)).unwrap()
    );
    assert_eq!(
        changes.patch().edits()[0].new_range(),
        TextRange::new(ByteOffset::new(3), ByteOffset::new(3)).unwrap()
    );
}

#[gpui::test]
fn removing_excerpt_preserves_deleted_hunk_at_next_excerpt_start(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for remaining in ["remaining\n", ""] {
        let first = singleton("src/a.rs", "first", cx);
        let working = singleton("src/b.rs", remaining, cx);
        let diff = test_diff_entity(
            working,
            "src/b.rs",
            Some(&format!("deleted\n{remaining}")),
            None,
            cx,
        );
        cx.run_until_parked();
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(true, cx);
            buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
            buffer.add_diff(
                DiffFile {
                    diff,
                    display_path: PathBuf::from("src/b.rs"),
                    excerpt_ranges: DiffExcerptRanges::FullFile,
                },
                cx,
            );
        });
        let (subscription, before) =
            combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
        assert_eq!(
            before.text_bytes(),
            format!("first\ndeleted\n{remaining}").as_bytes()
        );

        let after = combined.update(cx, |buffer, cx| {
            assert!(buffer.remove_excerpts_for_path(Path::new("src/a.rs"), cx));
            buffer.snapshot(cx)
        });
        assert_eq!(
            after.text_bytes(),
            format!("deleted\n{remaining}").as_bytes()
        );
        assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    }
}

#[gpui::test]
fn diff_hunk_at_shared_source_boundary_belongs_to_following_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = "src/a.rs";
    let working = singleton(path, "keep\nlater\n", cx);
    let diff = test_diff_entity(working, path, Some("keep\ndeleted\nlater\n"), None, cx);
    cx.run_until_parked();
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.add_diff(
            DiffFile {
                diff,
                display_path: PathBuf::from(path),
                excerpt_ranges: DiffExcerptRanges::Windows(vec![0..1, 1..2]),
            },
            cx,
        );
    });
    let (subscription, before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    assert_eq!(before.excerpts().count(), 2);
    assert_eq!(before.text_bytes(), b"keep\n\ndeleted\nlater\n");

    let after = combined.update(cx, |buffer, cx| {
        buffer.toggle_diff_hunk_at(0, cx);
        buffer.snapshot(cx)
    });
    assert_eq!(after.text_bytes(), b"keep\n\nlater\n");
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    let expanded = combined.update(cx, |buffer, cx| {
        buffer.toggle_diff_hunk_at(0, cx);
        buffer.snapshot(cx)
    });
    assert_eq!(expanded.text_bytes(), before.text_bytes());
    assert_projection_patch_replays_snapshot(&after, &expanded, &subscription.consume());
}

#[gpui::test]
fn composite_char_and_utf16_coordinates_count_synthetic_newlines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "αβ", cx);
    let second = singleton("src/second.rs", "γ\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });

    // 组合文本为「αβ\nγ\n」：excerpt 间的合成换行同时计入 char 与 UTF-16 坐标。
    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(snapshot.len_bytes(), MultiBufferOffset::new(8));
    for (byte, character) in [(0, 0), (4, 2), (5, 3), (8, 5)] {
        assert_eq!(
            snapshot.byte_to_char(ByteOffset::new(byte).into()).unwrap(),
            CharOffset::new(character)
        );
        assert_eq!(
            snapshot.char_to_byte(CharOffset::new(character)).unwrap(),
            MultiBufferOffset::new(byte)
        );
    }
    for (byte, units) in [(0, 0), (4, 2), (5, 3), (8, 5)] {
        assert_eq!(
            snapshot
                .byte_to_utf16_cu(ByteOffset::new(byte).into())
                .unwrap(),
            Utf16Offset::new(units)
        );
        assert_eq!(
            snapshot.utf16_cu_to_byte(Utf16Offset::new(units)).unwrap(),
            MultiBufferOffset::new(byte)
        );
    }
}

#[gpui::test]
fn source_excerpts_and_display_transforms_use_separate_coordinate_trees(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/diff.rs", "a\nnew\nz", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(source.clone(), "src/diff.rs", "a\nold\nz", cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(snapshot.excerpts().count(), 1);
        assert_eq!(snapshot.excerpts().next().unwrap().source_range().len(), 7);
        assert_eq!(snapshot.text_bytes(), b"a\nold\nnew\nz");
        assert!(
            snapshot
                .regions_for_path(Path::new("src/diff.rs"))
                .any(|region| region.diff_kind() == Some(ExcerptDiffKind::Deleted))
        );
        buffer.toggle_diff_hunk_at(0, cx);
        let collapsed = buffer.snapshot(cx);
        assert_eq!(collapsed.excerpts().count(), 1);
        assert_eq!(collapsed.text_bytes(), b"a\nnew\nz");
        assert_eq!(
            snapshot.text_bytes(),
            b"a\nold\nnew\nz",
            "展开前的快照必须保持不可变"
        );
    });
}

#[gpui::test]
fn singleton_role_does_not_depend_on_current_excerpt_shape(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "first\nsecond\n", cx);
    let working = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&working, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source.clone(), 1..2, cx),
            ],
            cx,
        );
    });
    cx.read_entity(&working, |buffer, _| {
        assert_eq!(buffer.singleton_source(), Some(source.clone()));
    });

    let composite = cx.new(MultiBuffer::empty);
    cx.update_entity(&composite, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(ByteOffset::ZERO, ByteOffset::new(13)).unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });
    cx.read_entity(&composite, |buffer, _| {
        assert!(
            buffer.singleton_source().is_none(),
            "完整文件单 excerpt 也不能把组合文档误判为普通文档"
        );
    });
}

#[gpui::test]
fn outline_projects_source_ranges_into_an_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "// 前置\nfn 数据() {}\n// 后置\n", cx);
    cx.run_until_parked();
    let (function_range, source_name_start) = cx.read_entity(&source, |source, _| {
        let snapshot = source.snapshot();
        let item = snapshot
            .syntax
            .outline(
                0..snapshot.text.len_bytes().get(),
                &snapshot.text,
                &snapshot.highlight_cache,
            )
            .into_iter()
            .find(|item| item.name == "数据")
            .expect("Rust 函数应出现在源大纲中");
        (
            item.range.start.offset().get()..item.range.end.offset().get(),
            item.name_range.start.offset().get(),
        )
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(
                    ByteOffset::new(function_range.start),
                    ByteOffset::new(function_range.end),
                )
                .unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let function = snapshot
            .outline_entries()
            .into_iter()
            .map(|entry| entry.item)
            .find(|item| item.name == "数据")
            .expect("excerpt 内函数应保留在组合大纲中");
        assert_eq!(
            snapshot.anchor_offset(&function.range.start).unwrap().get(),
            0
        );
        assert_eq!(
            snapshot
                .anchor_offset(&function.name_range.start)
                .unwrap()
                .get(),
            source_name_start - function_range.start
        );
    });
}

#[gpui::test]
fn outline_entries_carry_display_paths_for_multiple_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton(
        "src/a.rs",
        "fn 甲() {}
",
        cx,
    );
    let second = singleton(
        "src/b.rs",
        "fn 乙() {}
",
        cx,
    );
    cx.run_until_parked();
    let first_len = cx.read_entity(&first, |source, _| source.text_snapshot().len_bytes());
    let second_len = cx.read_entity(&second, |source, _| source.text_snapshot().len_bytes());
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first,
                    TextRange::new(ByteOffset::ZERO, first_len).expect("整文件范围必须有效"),
                    Vec::new(),
                ),
                ExcerptRange::new(
                    second,
                    TextRange::new(ByteOffset::ZERO, second_len).expect("整文件范围必须有效"),
                    Vec::new(),
                ),
            ],
            cx,
        );
    });

    let entries = cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx).outline_entries()
    });
    let mut paths: Vec<String> = entries
        .iter()
        .map(|entry| entry.display_path.display().to_string())
        .collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths, vec!["src/a.rs", "src/b.rs"]);
    let path_of = |name: &str| {
        entries
            .iter()
            .find(|entry| entry.item.name == name)
            .map(|entry| entry.display_path.display().to_string())
    };
    assert_eq!(path_of("甲").as_deref(), Some("src/a.rs"));
    assert_eq!(path_of("乙").as_deref(), Some("src/b.rs"));
}

#[gpui::test]
fn syntax_nodes_project_source_ranges_into_an_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "// 前置\nfn 数据() {}\n// 后置\n", cx);
    cx.run_until_parked();
    let source_name_start = "// 前置\nfn ".len();
    let function_range = cx.read_entity(&source, |source, _| {
        let snapshot = source.snapshot();
        snapshot
            .syntax
            .node_ancestors(source_name_start..source_name_start, &snapshot.text)
            .into_iter()
            .find(|node| node.kind == "function_item")
            .expect("Rust 函数应出现在语法祖先链")
            .range
    });
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(
                    ByteOffset::new(function_range.start),
                    ByteOffset::new(function_range.end),
                )
                .unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });

    // 生产结构化选择路径：组合坐标中的选区扩展必须穿过 excerpt 映射命中 source 语法节点，再映射回组合范围。
    let name_start = source_name_start - function_range.start;
    let identifier = cx
        .update_entity(&combined, |buffer, cx| {
            buffer
                .snapshot(cx)
                .expand_selection_range(name_start..name_start)
        })
        .expect("excerpt 内函数名应保留在组合语法节点中");
    assert_eq!(identifier, name_start..name_start + "数据".len());
}

#[gpui::test]
fn excerpts_preserve_order_and_map_output_to_source(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let second = singleton("src/b.rs", "alpha\nbeta\n", cx);
    let combined = cx.new(MultiBuffer::empty);

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first,
                    TextRange::new(ByteOffset::new(5), ByteOffset::new(9)).unwrap(),
                    vec![TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap()],
                ),
                ExcerptRange::new(
                    second,
                    TextRange::new(ByteOffset::new(6), ByteOffset::new(11)).unwrap(),
                    vec![TextRange::new(ByteOffset::new(6), ByteOffset::new(10)).unwrap()],
                ),
            ],
            cx,
        );
    });

    let (text, excerpts, first_location, second_location, match_ranges) =
        cx.update_entity(&combined, |buffer, cx| {
            let snapshot = buffer.snapshot(cx);
            assert_output_coordinates(&snapshot);
            let text = String::from_utf8(snapshot.text_bytes()).unwrap();
            let first_offset = ByteOffset::new(text.find("one").unwrap());
            let second_offset = ByteOffset::new(text.find("beta").unwrap());
            (
                text,
                snapshot.excerpts().collect::<Vec<_>>(),
                buffer
                    .location_for_range(
                        TextRange::new(first_offset, ByteOffset::new(first_offset.get() + 3))
                            .unwrap()
                            .into(),
                    )
                    .unwrap(),
                buffer
                    .location_for_range(
                        MultiBufferRange::new(second_offset, second_offset).unwrap(),
                    )
                    .unwrap(),
                buffer.match_ranges().to_vec(),
            )
        });

    assert_eq!(text, "one\n\nbeta\n");
    assert_eq!(excerpts.len(), 2);
    assert_eq!(excerpts[0].display_path(), Path::new("src/a.rs"));
    assert_eq!(excerpts[1].display_path(), Path::new("src/b.rs"));
    assert_eq!(excerpts[0].source_start_line(), 2);
    assert_eq!(excerpts[1].source_start_line(), 2);
    assert_eq!(excerpts[0].output_start_line(), 0);
    assert_eq!(excerpts[1].output_start_line(), 2);
    assert_eq!(
        excerpts[1].output_range().start(),
        MultiBufferOffset::new(5)
    );
    assert_eq!(first_location.path, PathBuf::from("src/a.rs"));
    assert_eq!(
        first_location.source_range,
        TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap()
    );
    assert_eq!(second_location.path, PathBuf::from("src/b.rs"));
    assert_eq!(second_location.source_range.start(), ByteOffset::new(6));
    assert_eq!(match_ranges.len(), 2);
    assert_eq!(match_ranges[0].start().get(), text.find("one").unwrap());
    assert_eq!(match_ranges[1].start().get(), text.find("beta").unwrap());
}

#[gpui::test]
fn per_path_excerpts_keep_path_order_regardless_of_insertion_order(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    // 这两个路径的字节序与 PathKey 组件序相反：git ls-files 先给 zcv-workspace，
    // 但 PathKey 序要求 zcv 在前。按字节序插入，验证组合文档仍按 PathKey 排序。
    let first = singleton("zcv/src/workspace.rs", "zero\none\n", cx);
    let second = singleton("zcv-workspace/src/workspace_state.rs", "alpha\nbeta\n", cx);
    let combined = cx.new(MultiBuffer::empty);

    cx.update_entity(&combined, |buffer, cx| {
        // 先插入 PathKey 较大的 zcv-workspace，再插入 zcv：路径序由 MultiBuffer 维护，不由调用方顺序决定。
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(
                second,
                TextRange::new(ByteOffset::new(6), ByteOffset::new(10)).unwrap(),
                vec![TextRange::new(ByteOffset::new(6), ByteOffset::new(10)).unwrap()],
            )],
            cx,
        );
        buffer.set_excerpts_for_path(
            vec![ExcerptRange::new(
                first,
                TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap(),
                vec![TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap()],
            )],
            cx,
        );
    });

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "one\nbeta"
        );
        assert_eq!(snapshot.excerpts().count(), 2);
        assert_eq!(
            snapshot.excerpts().next().unwrap().path(),
            Path::new("zcv/src/workspace.rs")
        );
        assert_eq!(
            snapshot.excerpts().nth(1).unwrap().path(),
            Path::new("zcv-workspace/src/workspace_state.rs")
        );
    });
}
#[gpui::test]
fn composite_anchor_resolves_in_the_same_file_after_excerpt_refresh(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "zero\none\ntwo\nthree\nfour\n", cx);
    let second = singleton("src/b.rs", "alpha\nbeta\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..2, cx),
                ExcerptRange::line_range(first.clone(), 3..5, cx),
                ExcerptRange::line_range(second, 0..2, cx),
            ],
            cx,
        );
    });
    let anchor = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let excerpt = &snapshot.excerpts().nth(1).unwrap();
        buffer.anchor_at(
            ByteOffset::new(excerpt.output_range().start().get() + 2),
            Affinity::After,
        )
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(first, 0..2, cx)], cx);
        let offset = buffer
            .anchor_offset(&anchor)
            .expect("同一文件仍有 excerpt 时应解析到最近位置");
        let snapshot = buffer.snapshot(cx);
        let excerpt = snapshot.excerpts().next().unwrap();
        assert_eq!(
            offset.get(),
            excerpt.output_range().start().get() + excerpt.source_range().len()
        );
    });
}

#[gpui::test]
fn source_anchor_at_excerpt_boundary_resolves_to_following_excerpt(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\ntwo\nthree\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source, 1..3, cx),
            ],
            cx,
        );
        let snapshot = buffer.snapshot(cx);
        let boundary = snapshot.excerpts().nth(1).unwrap().output_range().start();
        let anchor = buffer.anchor_at(boundary, Affinity::After);
        assert_eq!(
            buffer.anchor_offset(&anchor).expect("共享源边界必须能解析"),
            boundary,
            "共享源边界必须归属后续 excerpt"
        );
    });
}

#[gpui::test]
fn composite_anchor_falls_forward_when_its_file_leaves_the_diff(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let third = singleton("src/c.rs", "three\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
                ExcerptRange::line_range(third.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let anchor = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let excerpt = &snapshot.excerpts().next().unwrap();
        buffer.anchor_at(excerpt.output_range().start(), Affinity::After)
    });

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(third, 0..1, cx)], cx);
        let offset = buffer
            .anchor_offset(&anchor)
            .expect("原文件消失后应解析到仍存在的后继文件");
        assert_eq!(
            offset,
            buffer
                .snapshot(cx)
                .excerpts()
                .next()
                .unwrap()
                .output_range()
                .start()
        );
    });
}

/// 源锚点版本晚于目标快照时，禁止落到邻近文件/坐标。
#[gpui::test]
fn invalid_source_anchor_does_not_fall_forward_to_another_file(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });
    let valid = cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let excerpt = snapshot.excerpts().next().unwrap();
        buffer.anchor_at(excerpt.output_range().start(), Affinity::After)
    });
    let invalid = match valid {
        MultiBufferAnchor::Excerpt(anchor) => MultiBufferAnchor::Excerpt(ExcerptAnchor {
            path: anchor.path,
            source_id: anchor.source_id,
            text_anchor: Anchor::new(BufferVersion::new(u64::MAX), anchor.text_anchor.offset())
                .with_affinity(anchor.text_anchor.affinity()),
            ..anchor
        }),
        other => other,
    };

    cx.read_entity(&combined, |buffer, _| {
        assert!(buffer.anchor_offset(&valid).is_ok());
        assert!(
            buffer.anchor_offset(&invalid).is_err(),
            "版本失效的源锚点不得落到邻近文件/坐标"
        );
    });
}
/// 外部文本更新与普通编辑共用版本化坐标链，已有锚点自动跟随差异编辑。
#[gpui::test]
fn external_text_update_keeps_existing_anchor_mapped(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "alpha\ncharlie\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let anchor = cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
        // \"charlie\" 行首（源 offset 6）。
        buffer.anchor_at(ByteOffset::new(6), Affinity::After)
    });

    // 外部文本更新：在 \"alpha\" 后插入一整行 \"bravo\"。
    cx.update_entity(&source, |source, cx| {
        source
            .replace_text("alpha\nbravo\ncharlie\n".to_owned(), cx)
            .expect("外部 reload 应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            snapshot.anchor_offset(&anchor).expect("锚点应随源编辑推进"),
            MultiBufferOffset::new(12),
            "锚点应随插入行下移"
        );
    });
}

#[gpui::test]
fn empty_files_keep_distinct_composite_lines_and_locations(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("deleted/a.rs", "", cx);
    let second = singleton("deleted/b.rs", "", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        // 尾换行不变式：非末尾空片段补一个换行占边界行，末尾片段保留原样（文档自身的末尾空行仍为其保留组合行）。
        assert_eq!(String::from_utf8(snapshot.text_bytes()).unwrap(), "\n");
        assert_eq!(snapshot.excerpts().next().unwrap().output_start_line(), 0);
        assert_eq!(snapshot.excerpts().nth(1).unwrap().output_start_line(), 1);
        assert_eq!(
            buffer
                .location_for_range(
                    MultiBufferRange::new(ByteOffset::new(1), ByteOffset::new(1)).unwrap(),
                )
                .unwrap()
                .path,
            PathBuf::from("deleted/b.rs")
        );
    });
}

#[gpui::test]
fn bounded_logical_boundaries_include_empty_file_at_document_end(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "", cx);
    let middle = singleton("src/b.rs", "one\ntwo\nthree\n", cx);
    let last = singleton("src/c.rs", "", cx);
    let last_id = cx.read_entity(&last, |buffer, _| buffer.buffer_id());
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(middle.clone(), 0..1, cx),
                ExcerptRange::line_range(middle, 2..3, cx),
                ExcerptRange::line_range(last, 0..1, cx),
            ],
            cx,
        );
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            snapshot
                .excerpt_boundaries_in_range(MultiBufferOffset::ZERO..=snapshot.len_bytes())
                .count(),
            4
        );
        let at_start: Vec<_> = snapshot
            .excerpt_boundaries_in_range(MultiBufferOffset::ZERO..=MultiBufferOffset::ZERO)
            .collect();
        assert_eq!(at_start.len(), 1);
        assert_eq!(at_start[0].next().path(), Path::new("src/a.rs"));
        let at_end: Vec<_> = snapshot
            .excerpt_boundaries_in_range(snapshot.len_bytes()..=snapshot.len_bytes())
            .collect();
        assert_eq!(at_end.len(), 1);
        assert_eq!(at_end[0].next().path(), Path::new("src/c.rs"));
        assert_eq!(at_end[0].previous().unwrap().path(), Path::new("src/b.rs"));
        assert_eq!(
            snapshot
                .logical_excerpt_at_output_offset(snapshot.len_bytes())
                .unwrap()
                .path(),
            Path::new("src/c.rs")
        );
        let range = snapshot.buffer_range(last_id).unwrap();
        assert_eq!(range.start(), snapshot.len_bytes());
        assert_eq!(range.end(), snapshot.len_bytes());
    });
}

#[gpui::test]
fn anchor_from_empty_source_follows_the_end_after_window_refresh(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "", cx);
    let combined = cx.new(MultiBuffer::empty);
    let anchor = combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source.clone(), 0..1, cx)], cx);
        buffer
            .snapshot(cx)
            .anchor_at(MultiBufferOffset::ZERO, Affinity::After)
    });
    source.update(cx, |source, cx| {
        source.replace_text("one\ntwo\nthree\n".into(), cx).unwrap()
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source, 2..4, cx),
            ],
            cx,
        );
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            snapshot.anchor_offset(&anchor).unwrap(),
            snapshot.len_bytes()
        );
        assert_eq!(
            snapshot.projected_anchor_offset(&anchor).unwrap(),
            Some(snapshot.len_bytes())
        );
    });
}

#[gpui::test]
fn terminal_source_anchors_follow_prefix_and_suffix_after_window_refresh(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "one\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    let (start, end) = combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(source.clone(), 0..3, cx)], cx);
        let snapshot = buffer.snapshot(cx);
        (
            snapshot.anchor_at(MultiBufferOffset::ZERO, Affinity::Before),
            snapshot.anchor_at(snapshot.len_bytes(), Affinity::After),
        )
    });
    source.update(cx, |source, cx| {
        let snapshot = source.text_snapshot();
        source
            .edit(
                [
                    Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap(),
                    Edit::insert(snapshot.len_bytes(), "suffix\n").unwrap(),
                ],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source, 3..5, cx),
            ],
            cx,
        );
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            snapshot.anchor_offset(&start).unwrap(),
            MultiBufferOffset::ZERO
        );
        assert_eq!(
            snapshot.projected_anchor_offset(&start).unwrap(),
            Some(MultiBufferOffset::ZERO)
        );
        assert_eq!(snapshot.anchor_offset(&end).unwrap(), snapshot.len_bytes());
        assert_eq!(
            snapshot.projected_anchor_offset(&end).unwrap(),
            Some(snapshot.len_bytes())
        );
    });
}

#[gpui::test]
fn source_reparse_does_not_reload_composite_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/main.rs", "fn main() {\n    println!(\"ok\");\n}\n", cx);
    let source_len = cx.read_entity(&source, |source, _| source.text_snapshot().len_bytes());
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |combined, cx| {
        combined.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(ByteOffset::ZERO, source_len).unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });
    let before = cx.update_entity(&combined, |combined, cx| combined.snapshot(cx).version());

    cx.run_until_parked();

    let after = cx.update_entity(&combined, |combined, cx| combined.snapshot(cx).version());
    assert_eq!(after, before, "语法解析完成不应重载组合投影文本");
}

/// 不变量：组合编辑后 excerpt 源坐标只映射一次。
/// 组合编辑在 `MultiBuffer::edit` 内同步映射并重建订阅，`source_changed` 的消费为空，两条路径不会重复映射——这是 hunk 文本跟踪区间更新机制的前提。
#[gpui::test]
fn composite_edit_maps_excerpt_source_ranges_exactly_once(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source,
                TextRange::new(ByteOffset::new(5), ByteOffset::new(9)).unwrap(),
                Vec::new(),
            )],
            cx,
        );
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(1)).unwrap(),
                    "OO",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    // 同步路径（edit 内手动映射）后的结果。
    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            snapshot.excerpts().next().unwrap().source_range(),
            TextRange::new(ByteOffset::new(5), ByteOffset::new(10)).unwrap()
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let excerpt = &snapshot.excerpts().next().unwrap();
        // 只映射一次：源 'o'（5..6）替换为 "OO" → 源范围 5..10；二次映射会变成 5..11。
        assert_eq!(
            excerpt.source_range(),
            TextRange::new(ByteOffset::new(5), ByteOffset::new(10)).unwrap(),
            "组合编辑后 excerpt 源坐标应只映射一次"
        );
    });
}

/// 外部源编辑后，显示 hunk 必须从当前 base/working 快照重算，而不是平移旧 Git hunk。
#[gpui::test]
fn diff_hunks_follow_external_source_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\none\ntwo\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("zero\nold\ntwo\nthree\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
    assert!(
        cx.update_entity(&combined, |buffer, cx| {
            diff_hunk_expanded(buffer, cx)
                .iter()
                .all(|&expanded| expanded)
        }),
        "展开后应记录展开状态"
    );

    // 编辑工作区源：文件头部插入一行（行号整体 +1），显示坐标应随编辑推进。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::insert(ByteOffset::new(0), "pre\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();
    let hunks_after_edit = cx.update_entity(&combined, diff_hunks);
    assert_eq!(
        hunks_after_edit.len(),
        2,
        "新增的文件头与原有修改都必须反映在当前快照"
    );
    assert_eq!(hunks_after_edit[0].kind, DiffHunkKind::Added);
    assert_eq!(hunks_after_edit[1].kind, DiffHunkKind::Modified);
    assert!(
        !hunks_after_edit[0].range.is_empty(),
        "映射后的 hunk 必须仍可显示"
    );

    // 重新注入：hunk 新侧坐标移到行 2（文件内容已变），展开状态按文本跟踪区间迁移到新 hunk。
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("pre\nzero\nold\ntwo\nthree\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let (hunks, expanded) = cx.update_entity(&combined, |buffer, cx| {
        (diff_hunks(buffer, cx), diff_hunk_expanded(buffer, cx))
    });
    assert_eq!(hunks.len(), 1, "重新注入后应显示新坐标 hunk");
    // 新 hunk 采用默认折叠状态，并由新 Git 快照提供坐标。
    assert_eq!(hunks[0].kind, DiffHunkKind::Modified);
    assert!(
        expanded.iter().all(|&expanded| expanded),
        "同一 Git hunk 刷新后应保留用户显式展开状态"
    );
}

#[gpui::test]
fn diff_expansion_survives_hunk_kind_changes(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for expanded_by_default in [false, true] {
        let source = singleton("src/a.rs", "a\nb\nc", cx);
        let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
        cx.update_entity(&combined, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(expanded_by_default, cx);
            buffer.inject_diffs(
                Some(vec![test_diff(
                    source.clone(),
                    "src/a.rs",
                    "a\nold1\nold2\nb\nc",
                )]),
                cx,
            );
        });
        cx.run_until_parked();
        cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
        let expanded = !expanded_by_default;

        for (edit, kind, working_text) in [
            (
                Edit::insert(ByteOffset::new(2), "edited\n").unwrap(),
                DiffHunkKind::Modified,
                "a\nedited\nb\nc",
            ),
            (
                Edit::insert(ByteOffset::new(2), "more\n").unwrap(),
                DiffHunkKind::Modified,
                "a\nmore\nedited\nb\nc",
            ),
            (
                Edit::delete(TextRange::new(ByteOffset::new(2), ByteOffset::new(14)).unwrap()),
                DiffHunkKind::Deleted,
                "a\nb\nc",
            ),
        ] {
            source.update(cx, |source, cx| {
                source
                    .edit([edit], TransactionMetadata::default(), cx)
                    .unwrap();
            });
            cx.run_until_parked();
            cx.update_entity(&combined, |buffer, cx| {
                let snapshot = buffer.snapshot(cx);
                assert_eq!(diff_hunks(buffer, cx).len(), 1);
                assert_eq!(diff_hunks(buffer, cx)[0].kind, kind);
                assert_eq!(
                    diff_hunk_expanded(buffer, cx),
                    vec![expanded],
                    "区块类型或起点文本变化后应保留用户选择的展开状态"
                );
                let expected_text = if expanded {
                    working_text.replacen("a\n", "a\nold1\nold2\n", 1)
                } else {
                    working_text.to_owned()
                };
                assert_eq!(
                    String::from_utf8(snapshot.text_bytes()).unwrap(),
                    expected_text
                );
            });
        }
    }
}

/// 同一起点的差异区块在刷新、合并后保留显式展开状态。
#[gpui::test]
fn diff_expansion_survives_hunk_refresh_and_merge(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("tracked.txt", "line0\n改过\nline2\nline3\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let base_text: Arc<str> = Arc::from("line0\nline1\nline2\nline3\n");

    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(base_text.clone()),
                index_text: None,
                path: PathBuf::from("tracked.txt"),
                display_path: PathBuf::from("tracked.txt"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(13), "改过2\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    // 模拟 GitStore 刷新期间的加载态，再注入合并后的新结果。
    cx.update_entity(&combined, |buffer, cx| {
        assert!(!buffer.inject_diffs(None, cx));
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(base_text),
                index_text: None,
                path: PathBuf::from("tracked.txt"),
                display_path: PathBuf::from("tracked.txt"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let (hunks, expanded) = cx.update_entity(&combined, |buffer, cx| {
        (diff_hunks(buffer, cx), diff_hunk_expanded(buffer, cx))
    });
    assert_eq!(hunks.len(), 1, "刷新后相邻改动应合并为一个 hunk");
    assert_eq!(hunks[0].old_range, 1..2, "合并后的 hunk 旧侧应为实际替换行");
    assert!(
        expanded.iter().all(|&expanded| expanded),
        "Git 刷新的同一 hunk 应保留用户显式展开状态"
    );
}

/// 回归：working 版本推进、旧 DiffState 尚未重算时重新注入等价 hunk，展开状态必须保留。
///
/// 旧实现按 working Anchor 的版本与偏移比较 hunk 身份，旧 diff 锚点停留在编辑前版本时
/// 迁移会丢失显式展开。身份改为在当前工作区快照上重新解析后，同一 hunk 不因版本推进而失效。
#[gpui::test]
fn diff_expansion_survives_working_version_advance_with_stale_old_diff(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\nworking\ntwo\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "zero\nbase\ntwo\n",
            )]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
    assert!(
        cx.update_entity(&combined, |buffer, cx| {
            diff_hunk_expanded(buffer, cx)
                .iter()
                .all(|&expanded| expanded)
        }),
        "展开后应记录展开状态"
    );

    // 编辑工作区源后立即重新注入，不等待旧 DiffState 重算：
    // 旧 diff 的 hunk Anchor 仍停留在编辑前版本，新 diff 已从推进后的 working 计算。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::insert(ByteOffset::ZERO, "pre\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(
                source.clone(),
                "src/a.rs",
                "pre\nzero\nbase\ntwo\n",
            )]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    cx.run_until_parked();

    let (hunks, expanded) = cx.update_entity(&combined, |buffer, cx| {
        (diff_hunks(buffer, cx), diff_hunk_expanded(buffer, cx))
    });
    assert_eq!(hunks.len(), 1, "重新注入后应显示推进坐标后的等价 hunk");
    assert!(
        expanded.iter().all(|&expanded| expanded),
        "working 版本推进但 hunk 等价时必须保留显式展开状态"
    );
}

#[gpui::test]
fn undo_keeps_rust_highlighting_in_diff_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/window_controls.rs",
        "fn main() { let value = 1; }\n",
        cx,
    );
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("fn main() { let value = 0; }\n")),
                index_text: None,
                path: PathBuf::from("src/window_controls.rs"),
                display_path: PathBuf::from("src/window_controls.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.start_transaction(cx).expect("应开始 hunk 编辑事务");
        buffer
            .edit(
                vec![Edit::insert(ByteOffset::new(3), "async ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("hunk 编辑应成功");
        buffer.end_transaction(cx);
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer.undo(cx).expect("撤销应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert!(
            !snapshot
                .highlights(0..snapshot.len_bytes().get())
                .is_empty(),
            "撤销后 Git hunk 投影仍应保留 Rust 高亮"
        );
    });
}

#[gpui::test]
fn save_after_diff_hunk_edit_keeps_rust_highlighting(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton(
        "src/window_controls.rs",
        "fn main() { let value = 1; }\n",
        cx,
    );
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("fn main() { let value = 0; }\n")),
                index_text: None,
                path: PathBuf::from("src/window_controls.rs"),
                display_path: PathBuf::from("src/window_controls.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer
            .edit(
                vec![Edit::insert(ByteOffset::new(3), "async ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("hunk 编辑应成功");
    });
    cx.update_entity(&source, |source, cx| {
        source.did_save(source.version(), cx);
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert!(
            !snapshot
                .highlights(0..snapshot.len_bytes().get())
                .is_empty()
        );
    });
}

/// 回归：前一个整文件投影以换行结尾时，其末尾空逻辑行不会物化为组合文档行；
/// 后续文件的 hunk 坐标必须来自实际 excerpt 映射，不能按源行数累计后发生偏移。
#[gpui::test]
fn diff_hunk_coordinates_follow_materialized_excerpts_across_files(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let created = singleton("created.txt", "created\n", cx);
    let modified = singleton("modified.txt", "before\nnew\nafter\n", cx);
    let combined = cx.new(MultiBuffer::empty);

    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.inject_diffs(
            Some(vec![
                TestDiff {
                    operations: None,
                    working: created,
                    base_text: None,
                    index_text: None,
                    path: PathBuf::from("created.txt"),
                    display_path: PathBuf::from("created.txt"),
                },
                TestDiff {
                    operations: None,
                    working: modified,
                    base_text: Some(Arc::from("before\nold\nafter\n")),
                    index_text: None,
                    path: PathBuf::from("modified.txt"),
                    display_path: PathBuf::from("modified.txt"),
                },
            ]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).expect("投影应为 UTF-8"),
            "created\n\nbefore\nold\nnew\nafter\n"
        );
        assert_eq!(
            diff_hunk_old_ranges(buffer, cx),
            &[None, Some(3..4)],
            "旧侧范围应落在实际物化的 old 行"
        );
        assert_eq!(
            diff_hunks(buffer, cx),
            &[
                DisplayHunk {
                    range: 0..1,
                    old_range: 0..0,
                    kind: DiffHunkKind::Added,
                    staging: DiffHunkStaging::NoStaging,
                },
                DisplayHunk {
                    range: 4..5,
                    old_range: 1..2,
                    kind: DiffHunkKind::Modified,
                    staging: DiffHunkStaging::NoStaging,
                },
            ],
            "新侧范围应落在实际物化的 new 行，不能受前一文件末尾空逻辑行影响"
        );
        assert_eq!(
            diff_hunk_expanded(buffer, cx),
            &[true, true],
            "展开状态必须与物化后的显示 hunk 同序，不能遗漏整文件新增块"
        );
        assert_eq!(
            snapshot.diff_hunks_in_lines(0..1).len(),
            1,
            "实际新增行必须能查询到 hunk"
        );
        assert!(
            snapshot.diff_hunks_in_lines(1..2).is_empty(),
            "文件之间的结构分隔空行不属于前一个文件的 hunk"
        );
        assert_eq!(
            snapshot.diff_hunks_in_lines(3..4)[0].1.hunk.kind,
            DiffHunkKind::Modified,
            "展开的旧侧行仍应找到所属修改 hunk"
        );
        assert!(
            snapshot.resolved_diff_hunks()[0].1.source.range.is_none(),
            "整文件新增块不应伪造源 hunk"
        );
        assert!(
            snapshot.resolved_diff_hunks()[1].1.source.range.is_some(),
            "修改 hunk 应有可重解析的源范围"
        );
    });
}

#[gpui::test]
fn new_file_diff_excludes_the_empty_editor_row_after_terminal_newline(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("new.txt", "first\nsecond\n", cx);
    let diff = test_diff_entity(source, "new.txt", None, None, cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_files(
            vec![DiffFile {
                diff,
                display_path: PathBuf::from("new.txt"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();

    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(snapshot.line_count(), 3);
        assert_eq!(diff_hunks(buffer, cx)[0].range, 0..2);
        assert_eq!(snapshot.diff_hunks_in_lines(1..2).len(), 1);
        assert!(snapshot.diff_hunks_in_lines(2..3).is_empty());
    });
}

#[gpui::test]
fn visible_diff_hunks_stop_at_their_materialized_file_boundary(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let created = singleton("created.txt", "a\nb\nc\n", cx);
    let unchanged = singleton("unchanged.txt", "tail\n", cx);
    let created_diff = test_diff_entity(created, "created.txt", None, None, cx);
    let unchanged_diff = test_diff_entity(unchanged, "unchanged.txt", Some("tail\n"), None, cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_files(
            vec![
                DiffFile {
                    diff: created_diff,
                    display_path: PathBuf::from("created.txt"),
                    excerpt_ranges: DiffExcerptRanges::Windows(vec![0..1, 2..3]),
                },
                DiffFile {
                    diff: unchanged_diff,
                    display_path: PathBuf::from("unchanged.txt"),
                    excerpt_ranges: DiffExcerptRanges::FullFile,
                },
            ],
            cx,
        );
    });
    cx.run_until_parked();

    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "a\n\nc\n\ntail\n"
        );
        assert_eq!(diff_hunks(buffer, cx)[0].range, 0..3);
        assert_eq!(snapshot.diff_hunks_in_lines(2..3).len(), 1);
        assert!(snapshot.diff_hunks_in_lines(4..5).is_empty());
    });
}

#[gpui::test]
fn visible_diff_hunks_keep_full_source_range_when_projection_moves(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "heading\nbefore\nnew\nafter\nlast\n", cx);
    let working = "before\nnew one\nnew two\nnew three\nafter\n";
    let second = singleton("src/b.rs", working, cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                test_diff(first, "src/a.rs", "heading\nbefore\nold\nafter\nlast\n"),
                test_diff(
                    second.clone(),
                    "src/b.rs",
                    "before\nold one\nold two\nold three\nafter\n",
                ),
            ]),
            cx,
        );
    });
    cx.run_until_parked();
    let before = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let hunks = before.resolved_diff_hunks();
    let displayed = &hunks[1].1.hunk;
    let visible = before.diff_hunks_in_lines(displayed.range.start + 1..displayed.range.start + 2);
    assert_eq!(visible.len(), 1);
    let source = visible[0].1.source.clone();
    assert_eq!(
        source.buffer_id,
        cx.read_entity(&second, |buffer, _| buffer.buffer_id())
    );
    let range = source.range.as_ref().expect("修改块必须提供源范围");
    let text = cx.read_entity(&second, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        range.start.resolve_in(&text).unwrap().get(),
        "before\n".len()
    );
    assert_eq!(
        range.end.resolve_in(&text).unwrap().get(),
        working.len() - "after\n".len()
    );

    let after = cx.update_entity(&combined, |buffer, cx| {
        buffer.remove_diff(Path::new("src/a.rs"), cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.snapshot(cx)
    });
    let current = after.resolved_diff_hunks();
    assert_eq!(current[0].0, 0, "前一文件移除后显示序号必须改变");
    assert_ne!(current[0].1.hunk.range, displayed.range);
    assert_eq!(
        current[0].1.source, source,
        "展开旧侧与路径移除不能改变操作来源"
    );
    assert_eq!(
        before.resolved_diff_hunks()[1].1.source,
        source,
        "旧快照的操作来源必须保持不可变"
    );

    cx.update_entity(&second, |buffer, cx| {
        buffer
            .edit(
                [Edit::insert(ByteOffset::ZERO, "prefix\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let current_text = cx.read_entity(&second, |buffer, _| buffer.text_snapshot());
    assert_eq!(
        range.start.resolve_in(&current_text).unwrap().get(),
        "prefix\nbefore\n".len()
    );
    assert_eq!(
        range.end.resolve_in(&current_text).unwrap().get(),
        "prefix\n".len() + working.len() - "after\n".len()
    );
}

/// base 版本变化时，新的文本对重新定义 hunk 身份；旧 base 的展开状态不得迁移。
#[gpui::test]
fn diff_expansion_survives_base_change_when_working_text_is_unchanged(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\none\ntwo\nthree\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("zero\nold\ntwo\nthree\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
        buffer.toggle_diff_hunk_at(0, cx);
    });
    // base 完全变化（模拟提交后新 HEAD）：旧侧文本改变后，当前文本对派生出另一个 hunk。
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("zero\none\nold\nthree\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    assert!(
        cx.update_entity(&combined, |buffer, cx| {
            diff_hunk_expanded(buffer, cx)
                .iter()
                .all(|&expanded| !expanded)
        }),
        "base 变化后的新 hunk 不得继承旧 base 的展开状态"
    );
}

#[gpui::test]
fn base_text_change_with_same_hunk_geometry_updates_materialized_old_side(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nnew\nz\n", cx);
    let diff = test_diff_entity(source.clone(), "src/a.rs", Some("a\nold\nz\n"), None, cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source, cx));
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(
            vec![DiffFile {
                diff: diff.clone(),
                display_path: PathBuf::from("src/a.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let (subscription, before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    assert_eq!(before.text_bytes(), b"a\nold\nnew\nz\n");

    diff.update(cx, |diff, cx| {
        diff.set_revisions(Some(Arc::from("a\nOLD\nz\n")), None, cx)
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let text = String::from_utf8(snapshot.text_bytes()).unwrap();
        assert!(text.contains("OLD"), "旧侧内容必须跟随新基线：{text:?}");
        assert!(!text.contains("old"));
        assert_eq!(snapshot.resolved_diff_hunks().len(), 1);
        assert_projection_patch_replays_snapshot(&before, &snapshot, &subscription.consume());
    });
    assert_eq!(
        before.text_bytes(),
        b"a\nold\nnew\nz\n",
        "旧快照应保留旧基线"
    );
}

/// 回归：外部整体替换后，显示 hunk 必须从新工作区快照重算，旧 Git 操作 hunk 不得复用。
#[gpui::test]
fn external_full_replacement_invalidates_stale_diff_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "first\nchanged\nthird\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("first\noriginal\nthird\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });

    cx.update_entity(&source, |source, cx| {
        source
            .replace_text("replacement\n".to_owned(), cx)
            .expect("外部整体替换应成功");
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        assert_eq!(
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("投影应为 UTF-8"),
            "replacement\n"
        );
        assert_eq!(diff_hunks(buffer, cx).len(), 1, "新快照应生成新的显示 hunk");
        assert!(
            buffer.snapshot(cx).resolved_diff_hunks()[0]
                .1
                .source
                .range
                .is_some(),
            "新显示 hunk 必须暴露当前工作区锚点范围"
        );
    });
}

#[gpui::test]
fn created_and_pure_deleted_hunks_keep_distinct_source_targets(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    for (expanded, append) in [(false, false), (false, true), (true, false), (true, true)] {
        let created = singleton("src/created.rs", "created\n", cx);
        let deleted = singleton("src/deleted.rs", "", cx);
        let created_diff = test_diff_entity(created.clone(), "src/created.rs", None, None, cx);
        let deleted_diff = test_diff_entity(
            deleted.clone(),
            "src/deleted.rs",
            Some("removed\n"),
            None,
            cx,
        );
        let files = vec![
            DiffFile {
                diff: created_diff,
                display_path: PathBuf::from("src/created.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            },
            DiffFile {
                diff: deleted_diff,
                display_path: PathBuf::from("src/deleted.rs"),
                excerpt_ranges: DiffExcerptRanges::FullFile,
            },
        ];
        let combined = cx.new(MultiBuffer::empty);
        combined.update(cx, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(expanded, cx);
            buffer.set_diff_files(
                if append {
                    vec![files[0].clone()]
                } else {
                    files.clone()
                },
                cx,
            );
        });
        cx.run_until_parked();
        if append {
            combined.update(cx, |buffer, cx| buffer.add_diff(files[1].clone(), cx));
        }
        let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
        let hunks = snapshot.resolved_diff_hunks();
        assert_eq!(
            hunks.len(),
            2,
            "展开={expanded}，追加={append}，显示索引={:?}",
            snapshot.diff_display(),
        );
        assert_eq!(
            hunks[0].1.source.buffer_id,
            created.read_with(cx, |source, _| source.buffer_id())
        );
        assert!(hunks[0].1.source.range.is_none());
        assert_eq!(
            hunks[1].1.source.buffer_id,
            deleted.read_with(cx, |source, _| source.buffer_id())
        );
        let range = hunks[1].1.source.range.as_ref().unwrap();
        let working = deleted.read_with(cx, |source, _| source.text_snapshot());
        assert_eq!(range.start.resolve_in(&working).unwrap(), ByteOffset::ZERO);
        assert_eq!(range.end.resolve_in(&working).unwrap(), ByteOffset::ZERO);
        assert_output_coordinates(&snapshot);
    }
}

#[gpui::test]
fn expanded_deleted_hunk_boundary_keeps_selection_in_working_text(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(source, "src/a.rs", "a\nold1\nold2\nb\nc", cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(snapshot.text_bytes(), b"a\nold1\nold2\nb\nc");
        let deleted = snapshot.anchor_at(MultiBufferOffset::new(2), Affinity::After);
        let start = snapshot.anchor_at(MultiBufferOffset::new(12), Affinity::Before);
        let end = snapshot.anchor_at(MultiBufferOffset::new(13), Affinity::After);
        assert_eq!(
            snapshot.anchor_offset(&deleted).unwrap(),
            MultiBufferOffset::new(2)
        );
        assert_eq!(
            snapshot.anchor_offset(&start).unwrap(),
            MultiBufferOffset::new(12)
        );
        assert_eq!(
            snapshot.anchor_offset(&end).unwrap(),
            MultiBufferOffset::new(13)
        );
    });
}

#[gpui::test]
fn expanded_deleted_output_keeps_the_working_source_end_editable(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/gone.rs", "", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(source.clone(), "src/gone.rs", "已删除🙂", cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    let (subscription, before) =
        combined.update(cx, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    assert_eq!(before.text_bytes(), "已删除🙂\n".as_bytes());
    assert_output_coordinates(&before);
    combined.update(cx, |buffer, cx| {
        assert_eq!(
            buffer.file_buffers(cx).len(),
            1,
            "可保存源来自逻辑窗口，与旧侧是否可见无关"
        );
        buffer
            .edit(
                vec![Edit::insert(before.len_bytes().into(), "新内容").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        assert!(buffer.is_dirty(cx));
    });
    let after = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_projection_patch_replays_snapshot(&before, &after, &subscription.consume());
    assert_output_coordinates(&after);
    assert_eq!(
        source.read_with(cx, |source, _| source.text_snapshot().len_bytes().get()),
        "新内容".len()
    );
}

#[gpui::test]
fn diff_expansion_is_discarded_when_a_hunk_disappears(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/lifecycle.rs", "a\nnew\nz", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(source.clone(), "src/lifecycle.rs", "a\nold\nz", cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| buffer.toggle_diff_hunk_at(0, cx));
    for replacement in ["old", "next"] {
        source.update(cx, |source, cx| {
            source
                .edit(
                    [Edit::replace(
                        TextRange::new(ByteOffset::new(2), ByteOffset::new(5)).unwrap(),
                        replacement,
                    )],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap()
        });
        cx.run_until_parked();
        combined.update(cx, |buffer, cx| {
            let snapshot = buffer.snapshot(cx);
            assert_output_coordinates(&snapshot);
            assert_eq!(
                diff_hunk_expanded(buffer, cx),
                if replacement == "old" {
                    Vec::new()
                } else {
                    vec![false]
                },
                "已消失 hunk 的展开状态不能被相同位置的新 hunk 继承"
            );
        });
    }
}

/// 回归：工作区整份被删除且没有内容节点时，纯删除 hunk 仍必须挂到输出变换树并可见。
#[gpui::test]
fn fully_deleted_file_keeps_boundary_hunk(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/gone.rs", "", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(source.clone(), "src/gone.rs", "removed\n")]),
            cx,
        );
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        assert_eq!(
            diff_hunks(buffer, cx).len(),
            1,
            "整份删除必须保留一个显示 hunk"
        );
        assert_eq!(diff_hunks(buffer, cx)[0].kind, DiffHunkKind::Deleted);
        assert_eq!(diff_hunks(buffer, cx)[0].range, 0..0);
        assert!(
            diff_hunk_old_ranges(buffer, cx)[0].is_none(),
            "整文件模式折叠态不物化旧侧"
        );
        assert!(
            buffer.snapshot(cx).resolved_diff_hunks()[0]
                .1
                .source
                .range
                .is_some(),
            "纯删除 hunk 必须能定位到源"
        );
    });
}

/// 组合文档只消费差异结果；未保存源文本也能直接消除已不存在的 hunk。
#[gpui::test]
fn projection_consumes_source_diff_changes_without_save_or_reinjection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
                base_text: Some(Arc::from("a\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1,
        "初始应有一个新增 hunk"
    );

    // 直接编辑 working buffer；差异实体自行推进，组合文档只消费结果。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(4)).unwrap(),
                    "",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        assert!(source.read(cx).is_dirty());
        assert!(
            diff_hunks(buffer, cx).is_empty(),
            "源文本已无差异时，不应等待保存或再次注入"
        );
        assert_eq!(
            String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap(),
            "a\n"
        );
    });
}

/// 完整文件 excerpt 由文档构造方拥有，最后一个 hunk 消失不能移除文件内容。
#[gpui::test]
fn full_file_excerpt_survives_removing_the_last_diff_hunk(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
                base_text: Some(Arc::from("a\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    let initial_excerpt_count = cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx).excerpts().count()
    });
    assert!(initial_excerpt_count > 0, "初始 hunk 应生成 excerpt");

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(4)).unwrap(),
                    "",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert!(
            source.read(cx).is_dirty(),
            "未保存状态由 working source 提供"
        );
        assert_eq!(
            snapshot.excerpts().count(),
            initial_excerpt_count,
            "hunk 为空不能移除完整文件 excerpt"
        );
        assert!(
            snapshot
                .excerpts()
                .all(|excerpt| excerpt.path() == Path::new("src/a.rs"))
        );
        assert_eq!(String::from_utf8(snapshot.text_bytes()).unwrap(), "a\n");
    });
}

/// 回归：编辑内容但 hunk 几何不变时，diff 高亮不能因显示坐标门控而整体消失。
#[gpui::test]
fn diff_hunks_survive_geometry_preserving_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
                base_text: Some(Arc::from("a\nB\nc\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1
    );

    // 同一行内改内容：行数和 hunk 几何不变，新的 Anchor 身份仍须驱动变换同步。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                    "z",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1,
        "hunk 几何不变的编辑后 diff 高亮必须保留"
    );
    assert_eq!(
        cx.update_entity(&combined, diff_hunk_expanded),
        vec![false],
        "展开状态同样受该门控影响，必须保持可用"
    );
}

#[gpui::test]
fn diff_projection_materializes_only_caller_supplied_excerpt_ranges(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = "src/context.rs";
    let working_text = (0..40)
        .map(|line| {
            if line == 20 {
                "working row 20".to_owned()
            } else {
                format!("row {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let base_text = (0..40)
        .map(|line| {
            if line == 20 {
                "base row 20".to_owned()
            } else {
                format!("row {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let source = singleton(path, &working_text, cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        let mut file = test_diff_file(source, path, &base_text, cx);
        file.excerpt_ranges = DiffExcerptRanges::Windows(iter::once(19..22).collect());
        buffer.add_diff(file, cx);
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let text =
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8");
        assert_eq!(text, "row 19\nworking row 20\nrow 21\n");
        assert_eq!(buffer.snapshot(cx).excerpts().count(), 1);
    });
}

/// 源编辑先发布精确文本增量；后续 diff 结果若只更新 hunk 锚点，不能再次重建 excerpt 拓扑。
#[gpui::test]
fn diff_metadata_refresh_does_not_republish_unchanged_excerpt_topology(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "before\nleft\nafter\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        let diff = test_diff(source.clone(), "src/a.rs", "before\nbase\nafter\n");
        buffer.inject_diffs(Some(vec![diff]), cx);
    });
    cx.run_until_parked();
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();

    let before = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let initial_version = before.version();
    let initial_topology = before.topology_version();

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new("before\nle".len()), "prefix").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let after_text_edit = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(after_text_edit.version(), initial_version.next().unwrap());
    assert_eq!(after_text_edit.topology_version(), initial_topology);

    cx.run_until_parked();
    let after_diff_refresh = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    assert_eq!(
        after_diff_refresh.version(),
        after_text_edit.version(),
        "hunk 锚点刷新不能再次发布全文结构编辑"
    );
    assert_eq!(
        after_diff_refresh.topology_version(),
        after_text_edit.topology_version(),
        "hunk 可见 excerpt 拓扑未变时应保留原拓扑代际"
    );
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1,
        "元数据刷新仍应保留最新 diff hunk"
    );
}

#[gpui::test]
fn new_diff_hunk_does_not_expand_projection_edit_to_unchanged_later_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let path = "src/a.rs";
    let base = concat!(
        "first header\nbase one\nfirst tail\n",
        "padding one\npadding two\npadding three\npadding four\n",
        "second header\nbase two\nsecond tail\n"
    );
    let working_text = concat!(
        "first header\nworking one\nfirst tail\n",
        "padding one\npadding two\npadding three\npadding four\n",
        "second header\nworking two\nsecond tail\n"
    );
    let source = singleton(path, working_text, cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        let diff = test_diff(source.clone(), path, base);
        buffer.inject_diffs(Some(vec![diff]), cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();

    let (subscription, before) =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx));
    let before_text = String::from_utf8(before.text_bytes()).expect("组合文本必须是 UTF-8");
    let second_header = before_text
        .find("second header")
        .expect("第二个 diff hunk 应当可见");
    let insert_at = working_text
        .find("padding three\n")
        .map(|offset| offset + "padding three\n".len())
        .expect("工作区应包含两个 hunk 间的未修改行");

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(insert_at), "inserted hunk\n").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("在未修改行中新增差异应能提交");
    });
    cx.run_until_parked();
    let refreshed = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let refreshed_text = String::from_utf8(refreshed.text_bytes()).expect("组合文本必须是 UTF-8");
    let new_second_header = refreshed_text
        .find("second header")
        .expect("后续 diff hunk 应保留");

    let event = subscription.consume();
    let patch = event.patch();
    assert_eq!(patch.edits().len(), 1, "局部新增 hunk 应发布一个局部编辑");
    assert!(
        patch.edits()[0].old_range().end() < ByteOffset::new(second_header),
        "旧坐标中的局部编辑不能越过后续 hunk: {:?} >= {}",
        patch.edits()[0].old_range(),
        second_header
    );
    assert!(
        patch.edits()[0].new_range().end() < ByteOffset::new(new_second_header),
        "新增 hunk 不应令后续稳定区域重新换行: {:?} >= {}",
        patch.edits()[0].new_range(),
        new_second_header
    );
}

/// 回归：某个文件尚未算完时，不能清空其他文件已经就绪的 diff 高亮。
#[gpui::test]
fn pending_new_file_does_not_hide_ready_diff_hunks(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source_a = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source_a.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source_a.clone(),
                base_text: Some(Arc::from("a\nB\nc\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1
    );

    // 加入第二个文件；不 park，使它的 diff 仍在计算中（add_diff 因而提前返回）。
    let source_c = singleton("src/c.rs", "x\ny\nz\n", cx);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![
                TestDiff {
                    working: source_a.clone(),
                    base_text: Some(Arc::from("a\nB\nc\n")),
                    index_text: None,
                    path: PathBuf::from("src/a.rs"),
                    operations: None,
                    display_path: PathBuf::from("src/a.rs"),
                },
                TestDiff {
                    working: source_c.clone(),
                    base_text: Some(Arc::from("x\nY\nz\n")),
                    index_text: None,
                    path: PathBuf::from("src/c.rs"),
                    operations: None,
                    display_path: PathBuf::from("src/c.rs"),
                },
            ]),
            cx,
        );
    });
    assert!(
        !cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).is_empty()),
        "新文件未就绪不能清空已有文件的 diff 高亮"
    );
}

/// 回归：初始后台结果对应旧版本被拒后，diff 必须补算到当前版本，不能永久停在未计算状态。
#[gpui::test]
fn diff_recovers_when_initial_result_is_stale(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let diff = test_diff_entity(source.clone(), "src/a.rs", Some("a\nB\nc\n"), None, cx);
    // 不 park，立即编辑源：初始后台结果会对应旧版本并被版本门控拒绝。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                    "z",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    assert!(
        cx.update_entity(&diff, |diff, cx| diff.is_current_version_calculated(cx)),
        "过期结果被拒后必须补算到当前版本"
    );
}

/// 回归：连续多次编辑后，diff 高亮仍必须可用（不依赖异步 DiffChanged 恰好重建）。
#[gpui::test]
fn diff_hunks_survive_rapid_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
                base_text: Some(Arc::from("a\nB\nc\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    // 快速连续编辑同一行（每次都改变 working 版本，但 hunk 几何不变）。
    for i in 0..6u8 {
        let replacement = char::from(b'a' + i).to_string();
        cx.update_entity(&source, |source, cx| {
            source
                .edit(
                    vec![Edit::replace(
                        TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                        replacement.clone(),
                    )],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap();
        });
    }
    cx.run_until_parked();
    assert!(
        !cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).is_empty()),
        "连续编辑后 diff 高亮不能消失"
    );
}

/// 回归（M-D）：diff 同步帧内到达的等长源替换必须发布精确输出增量，
/// 不能因为前后投影摘要相同而退化为空范围。
#[gpui::test]
fn diff_sync_frame_publishes_equal_length_source_replacement(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                working: source.clone(),
                base_text: Some(Arc::from("a\nB\nc\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                operations: None,
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    let subscription =
        cx.update_entity(&combined, |buffer, cx| buffer.subscribe_and_snapshot(cx).0);

    // 第一次编辑触发后台 diff 计算并立即发布；消费掉，使第二次编辑落在同步帧内。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                    "x",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.update_entity(&combined, |buffer, cx| {
        buffer.snapshot(cx);
    });
    let first = subscription.consume();
    assert_eq!(
        first.patch().edits().len(),
        1,
        "帧外源编辑必须立即发布精确输出编辑"
    );

    // 第二次等长替换：在途 diff 结果先落地，帧内同步该编辑。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::replace(
                    TextRange::new(ByteOffset::new(2), ByteOffset::new(3)).unwrap(),
                    "y",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    let second = subscription.consume();
    assert_eq!(
        second.patch().edits().len(),
        1,
        "diff 同步帧必须发布精确的等长源替换增量，而不是空范围"
    );
    let edit = &second.patch().edits()[0];
    assert_eq!(edit.old_range().len(), 1, "等长替换的旧输出范围长度为 1");
    assert_eq!(edit.new_range().len(), 1, "等长替换的新输出范围长度为 1");
}

/// 新增块没有旧侧内容，不参与展开/折叠：整行背景只由展开策略默认值决定。
/// 普通文档默认折叠（只保留 gutter 竖条），差异审阅视图默认展开展示背景色。
#[gpui::test]
fn added_hunk_background_follows_view_expansion_policy(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a\nb\nc\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                // base 缺少 b：派生一个纯新增 hunk。
                base_text: Some(Arc::from("a\nc\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.update_entity(&combined, |buffer, cx| diff_hunks(buffer, cx).len()),
        1
    );
    // 普通文档默认折叠：不整行着色。
    assert_eq!(cx.update_entity(&combined, diff_hunk_expanded), vec![false]);
    // 差异审阅视图默认展开：显示整行背景。
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx)
    });
    assert_eq!(cx.update_entity(&combined, diff_hunk_expanded), vec![true]);
}

/// 展开的修改块词级范围必须落在组合文档坐标：旧侧指针指向 base 文本，新侧指针指向 working 文本。
#[gpui::test]
fn expanded_modified_hunk_exposes_word_diffs_in_composite_coordinates(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "let x = 2;\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![TestDiff {
                operations: None,
                working: source.clone(),
                base_text: Some(Arc::from("let x = 1;\n")),
                index_text: None,
                path: PathBuf::from("src/a.rs"),
                display_path: PathBuf::from("src/a.rs"),
            }]),
            cx,
        );
        buffer.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();

    let (text, word_diffs) = cx.update_entity(&combined, |buffer, cx| {
        let text =
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8");
        (text, diff_hunk_word_diffs(buffer, cx))
    });
    assert_eq!(word_diffs.len(), 1, "应有一个显示 hunk");
    let diffs = &word_diffs[0];
    assert_eq!(diffs.len(), 2, "修改块应同时给出旧侧与新侧词级范围");
    assert_eq!(diffs[0].0, DiffHunkKind::Deleted);
    assert_eq!(
        &text[diffs[0].1.clone()],
        "1",
        "旧侧词级范围应指向 base 中的变化词"
    );
    assert_eq!(diffs[1].0, DiffHunkKind::Added);
    assert_eq!(
        &text[diffs[1].1.clone()],
        "2",
        "新侧词级范围应指向 working 中的变化词"
    );
}

#[gpui::test]
fn word_diffs_track_the_working_source_before_the_diff_recompute(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "let x = 2;\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    cx.update_entity(&combined, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(source.clone(), "src/a.rs", "let x = 1;\n")]),
            cx,
        );
        buffer.set_diff_hunks_expanded_by_default(true, cx);
    });
    cx.run_until_parked();

    // 在词级范围之前插入文本：hunk 定位与几何不变，但 working 偏移整体右移。
    // 后台 diff 尚未重算时，词级 Anchor 已落后于当前源快照。
    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::insert(MultiBufferOffset::new(0).into(), "AB").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });

    let (text, word_diffs) = cx.update_entity(&combined, |buffer, cx| {
        let text =
            String::from_utf8(buffer.snapshot(cx).text_bytes()).expect("组合文本必须是 UTF-8");
        (text, diff_hunk_word_diffs(buffer, cx))
    });
    let added = word_diffs
        .iter()
        .flatten()
        .find(|(kind, _)| *kind == DiffHunkKind::Added)
        .expect("应有新增词级范围");
    assert_eq!(
        &text[added.1.clone()],
        "2",
        "词级范围必须按当前 working 快照解析，不能停留在创建偏移"
    );
}

/// 逐行视口只返回相交的词级范围；展开状态和源版本推进不改变筛选语义。
#[gpui::test]
fn visible_word_diffs_match_the_current_full_projection(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let base = (0..8)
        .map(|line| format!("let item_{line} = 100 + 300;\n"))
        .collect::<String>();
    let working = base.replace("100", "101").replace("300", "301");
    let source = singleton("src/words.rs", &working, cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.inject_diffs(
            Some(vec![test_diff(source.clone(), "src/words.rs", &base)]),
            cx,
        );
    });
    cx.run_until_parked();

    for expanded in [false, true] {
        combined.update(cx, |buffer, cx| {
            buffer.set_diff_hunks_expanded_by_default(expanded, cx)
        });
        for edited in [false, true] {
            if edited {
                source.update(cx, |source, cx| {
                    source
                        .edit(
                            [Edit::insert(ByteOffset::ZERO, "前 ").unwrap()],
                            TransactionMetadata::default(),
                            cx,
                        )
                        .unwrap();
                });
            }
            let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
            let full = snapshot.resolved_diff_hunks();
            assert_eq!(full.len(), 1);
            assert_eq!(full[0].1.word_diffs.len(), 16 * (1 + usize::from(expanded)));
            for line in 0..snapshot.line_count() {
                let start = snapshot.line_start_byte(Line::new(line)).unwrap().get();
                let end = if line + 1 < snapshot.line_count() {
                    snapshot.line_start_byte(Line::new(line + 1)).unwrap().get()
                } else {
                    snapshot.len_bytes().get()
                };
                let expected = full[0]
                    .1
                    .word_diffs
                    .iter()
                    .filter(|(_, range)| range.start < end && start < range.end)
                    .cloned()
                    .collect::<Vec<_>>();
                let visible = snapshot.diff_hunks_in_lines(line..line + 1);
                let actual = visible
                    .iter()
                    .flat_map(|(_, hunk)| hunk.word_diffs.clone())
                    .collect::<Vec<_>>();
                assert_eq!(
                    actual, expected,
                    "展开={expanded}，源编辑={edited}，视口行={line}"
                );
                for (_, hunk) in visible {
                    assert_eq!(hunk.source, full[0].1.source);
                }
            }
        }
    }

    // 删除一个旧词级范围后，尚未重算的锚点会退化为空；它不能进入可见高亮。
    let first_word = 2 * "前 ".len() + "let item_0 = ".len();
    source.update(cx, |source, cx| {
        source
            .edit(
                [Edit::replace(
                    TextRange::new(ByteOffset::new(first_word), ByteOffset::new(first_word + 3))
                        .unwrap(),
                    "",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    let full = snapshot.resolved_diff_hunks();
    assert_eq!(full[0].1.word_diffs.len(), 31);
    let first_line = full[0].1.hunk.range.start;
    let visible = snapshot.diff_hunks_in_lines(first_line..first_line + 1);
    let words = &visible[0].1.word_diffs;
    assert_eq!(words.len(), 1);
    assert_eq!(words[0].0, DiffHunkKind::Added);
    assert_eq!(&snapshot.text_bytes()[words[0].1.clone()], b"301");
}

#[gpui::test]
fn composite_edits_are_applied_to_the_underlying_buffer(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source.clone(),
                TextRange::new(ByteOffset::new(5), ByteOffset::new(9)).unwrap(),
                Vec::new(),
            )],
            cx,
        );
        buffer.start_transaction(cx).unwrap();
        buffer
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(3)).unwrap(),
                    "ONE",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        assert!(buffer.end_transaction(cx).is_some());
    });

    let source_contents = cx.read_entity(&source, |source, _| {
        let snapshot = source.text_snapshot();
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str()
            .to_owned()
    });
    assert_eq!(source_contents, "zero\nONE\ntwo\n");
    let projection = cx.update_entity(&combined, |buffer, cx| {
        String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap()
    });
    assert_eq!(projection, "ONE\n");
    cx.update_entity(&combined, |buffer, cx| {
        let files = buffer.file_buffers(cx);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1, PathBuf::from("src/a.rs"));
        assert!(
            buffer.is_dirty(cx),
            "源 Buffer 变脏时组合文档也必须是 dirty"
        );
    });
}

#[gpui::test]
fn composite_file_buffers_are_deduplicated_across_excerpts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    source.clone(),
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(5)).unwrap(),
                    Vec::new(),
                ),
                ExcerptRange::new(
                    source,
                    TextRange::new(ByteOffset::new(5), ByteOffset::new(9)).unwrap(),
                    Vec::new(),
                ),
            ],
            cx,
        );
    });

    cx.update_entity(&combined, |buffer, cx| {
        assert_eq!(buffer.file_buffers(cx).len(), 1);
    });
}

#[gpui::test]
fn composite_tracks_edits_made_through_another_editor(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![ExcerptRange::new(
                source.clone(),
                TextRange::new(ByteOffset::new(5), ByteOffset::new(9)).unwrap(),
                Vec::new(),
            )],
            cx,
        )
    });

    cx.update_entity(&source, |source, cx| {
        source
            .edit(
                [Edit::replace(
                    TextRange::new(ByteOffset::new(5), ByteOffset::new(8)).unwrap(),
                    "ONE",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();

    let projection = cx.update_entity(&combined, |buffer, cx| {
        String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap()
    });
    assert_eq!(projection, "ONE\n");
}

#[gpui::test]
fn composite_splits_cross_excerpt_edits_across_source_buffers(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first.clone(),
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(4)).unwrap(),
                    Vec::new(),
                ),
                ExcerptRange::new(
                    second.clone(),
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(4)).unwrap(),
                    Vec::new(),
                ),
            ],
            cx,
        );
        buffer.start_transaction(cx).unwrap();
        buffer
            .edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(1), ByteOffset::new(7)).unwrap(),
                    "X",
                )],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        assert!(buffer.end_transaction(cx).is_some());
    });

    let read = |buffer: &Entity<LanguageBuffer>, cx: &TestAppContext| {
        cx.read_entity(buffer, |buffer, _| {
            let snapshot = buffer.text_snapshot();
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .unwrap()
                .as_str()
                .to_owned()
        })
    };
    assert_eq!(read(&first, cx), "oX");
    assert_eq!(read(&second, cx), "o\n");
}

/// 回归：多源编辑中任一源在映射建立后推进版本时，整体失败且不得部分提交其它源。
///
/// 映射的源范围只在建立映射的那份源快照上有效；提交前必须一次性校验全部源。
#[gpui::test]
fn multi_source_edit_does_not_partially_commit_when_a_source_advanced(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first.clone(),
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(4)).unwrap(),
                    Vec::new(),
                ),
                ExcerptRange::new(
                    second.clone(),
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(4)).unwrap(),
                    Vec::new(),
                ),
            ],
            cx,
        );
    });

    // 第二源在映射建立后推进版本，旧范围对新文本不再有效。
    cx.update_entity(&second, |second, cx| {
        second.replace_text(String::new(), cx).expect("清空第二源");
    });

    let error = cx
        .update_entity(&combined, |buffer, cx| {
            buffer.edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(1), ByteOffset::new(6)).unwrap(),
                    "X",
                )],
                TransactionMetadata::default(),
                cx,
            )
        })
        .expect_err("第二源版本已推进时多源编辑必须整体失败");
    assert!(
        matches!(error, TextError::Transaction(_)),
        "失败必须是版本不匹配，而不是第一源提交后第二源越界：{error:?}"
    );

    let read = |buffer: &Entity<LanguageBuffer>, cx: &TestAppContext| {
        cx.read_entity(buffer, |buffer, _| {
            let snapshot = buffer.text_snapshot();
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .unwrap()
                .as_str()
                .to_owned()
        })
    };
    assert_eq!(
        read(&first, cx),
        "one\n",
        "预检失败不得让第一源留下部分提交文本"
    );
    assert_eq!(read(&second, cx), "");
}

/// 回归：多源编辑中任一源只读时，整体失败且不得部分提交其它源。
///
/// 只读拒绝与版本失配一样必须在任何源提交前一次性判定。
#[gpui::test]
fn multi_source_edit_does_not_partially_commit_when_a_source_is_read_only(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "one\n", cx);
    let second = read_only_singleton("src/b.rs", "two\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::new(
                    first.clone(),
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(4)).unwrap(),
                    Vec::new(),
                ),
                ExcerptRange::new(
                    second.clone(),
                    TextRange::new(ByteOffset::ZERO, ByteOffset::new(4)).unwrap(),
                    Vec::new(),
                ),
            ],
            cx,
        );
    });

    let error = cx
        .update_entity(&combined, |buffer, cx| {
            buffer.edit(
                vec![Edit::replace(
                    TextRange::new(ByteOffset::new(1), ByteOffset::new(6)).unwrap(),
                    "X",
                )],
                TransactionMetadata::default(),
                cx,
            )
        })
        .expect_err("存在只读源时多源编辑必须整体失败");
    assert!(
        matches!(error, TextError::Storage(StorageError::ReadOnly)),
        "失败必须是只读拒绝，而不是第一源提交后第二源才失败：{error:?}"
    );

    let read = |buffer: &Entity<LanguageBuffer>, cx: &TestAppContext| {
        cx.read_entity(buffer, |buffer, _| {
            let snapshot = buffer.text_snapshot();
            snapshot
                .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
                .unwrap()
                .as_str()
                .to_owned()
        })
    };
    assert_eq!(
        read(&first, cx),
        "one\n",
        "只读预检失败不得让第一源留下部分提交文本"
    );
}

#[gpui::test]
fn read_only_composite_rejects_edits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("index.txt", "index 内容\n", cx);
    let combined = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
        assert!(buffer.is_read_only());
        let error = buffer
            .edit(
                vec![Edit::insert(ByteOffset::ZERO, "不能写入").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect_err("只读组合文档必须拒绝编辑");
        assert_eq!(error, TextError::Storage(StorageError::ReadOnly));
    });
}

#[gpui::test]
fn materialized_diff_old_side_is_selectable_but_only_new_side_is_editable(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let current = singleton("src/a.rs", "上下文\n新内容\n之后\n", cx);
    let current_buffer = current.clone();
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(current, "src/a.rs", "上下文\n旧内容\n之后\n", cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();

    cx.update_entity(&combined, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(
            String::from_utf8(snapshot.text_bytes()).unwrap(),
            "上下文\n旧内容\n新内容\n之后\n"
        );
        assert_eq!(snapshot.excerpts().count(), 1);
        assert_eq!(
            snapshot
                .excerpt_boundaries_in_range(MultiBufferOffset::ZERO..=snapshot.len_bytes())
                .count(),
            1,
            "同一 diff hunk 的物理片段只能形成一个逻辑 excerpt"
        );
        assert_eq!(
            snapshot
                .regions_for_path(Path::new("src/a.rs"))
                .find(|region| region.diff_kind() == Some(ExcerptDiffKind::Deleted))
                .unwrap()
                .source_line_for_output_line(1),
            None
        );
        assert_eq!(buffer.file_buffers(cx).len(), 1, "旧修订来源不能参与保存");

        let old_offset = "上下文\n".len() + 1;
        let old_anchor = buffer.anchor_at(ByteOffset::new(old_offset), Affinity::After);
        assert_eq!(
            buffer
                .anchor_offset(&old_anchor)
                .expect("旧侧锚点应能在当前投影中解析"),
            Into::into(ByteOffset::new(old_offset))
        );
    });

    cx.update_entity(&combined, |buffer, cx| {
        let old_error = buffer
            .edit(
                vec![Edit::insert(ByteOffset::new("上下文\n".len() + 1), "不能写").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect_err("旧侧只允许选择和导航");
        assert_eq!(old_error, TextError::Storage(StorageError::ReadOnly));

        buffer
            .edit(
                vec![Edit::insert(ByteOffset::new("上下文\n旧内容\n".len()), "可写").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("新侧行首必须归属于可编辑片段");
    });

    let current_text = cx.read_entity(&current_buffer, |buffer, _| {
        let snapshot = buffer.text_snapshot();
        snapshot
            .slice_byte_range(ByteOffset::ZERO, snapshot.len_bytes())
            .unwrap()
            .as_str()
            .to_owned()
    });
    assert_eq!(current_text, "上下文\n可写新内容\n之后\n");
    cx.update_entity(&combined, |buffer, cx| {
        assert_eq!(
            String::from_utf8(buffer.snapshot(cx).text_bytes()).unwrap(),
            "上下文\n旧内容\n可写新内容\n之后\n"
        );
    });
}

/// 文档起点的零长度 excerpt（空文件）必须被 excerpts() 访问；
/// 统一用 Bias::Left 起始遍历，避免跳过零长度边界节点。
#[gpui::test]
fn zero_length_excerpt_at_document_start_is_visited(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let empty = singleton("src/empty.rs", "", cx);
    let other = singleton("src/other.rs", "x\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(empty, 0..1, cx)], cx);
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(other, 0..1, cx)], cx);
    });

    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let paths = snapshot
        .excerpts()
        .map(|excerpt| excerpt.path().to_path_buf())
        .collect::<Vec<_>>();
    assert_eq!(
        paths,
        vec![PathBuf::from("src/empty.rs"), PathBuf::from("src/other.rs")],
        "零长度 excerpt 位于文档起点时不能被跳过"
    );
    assert_eq!(snapshot.excerpts().count(), 2);
}

#[gpui::test]
fn dirty_summary_tracks_unique_sources_save_and_removal(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "one\ntwo\nthree\n", cx);
    let second = singleton("src/b.rs", "other\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(first.clone(), 1..3, cx),
            ],
            cx,
        );
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(second.clone(), 0..1, cx)], cx);
        assert_eq!(buffer.snapshot(cx).file_buffer_ids().count(), 2);
    });
    first.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(1), "X").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap()
    });
    second.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(1), "Y").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap()
    });
    cx.run_until_parked();
    assert!(combined.update(cx, |buffer, cx| buffer.snapshot(cx).is_dirty()));
    first.update(cx, |source, cx| source.did_save(source.version(), cx));
    cx.run_until_parked();
    assert!(
        combined.update(cx, |buffer, cx| buffer.snapshot(cx).is_dirty()),
        "保存一个源不能清除另一个源的未保存状态"
    );
    let before = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    second.update(cx, |source, cx| source.did_save(source.version(), cx));
    cx.run_until_parked();
    let saved = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert!(!saved.is_dirty());
    assert_eq!(before.version(), saved.version(), "保存只推进元数据");
    assert!(saved.metadata_version() > before.metadata_version());
    second.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(1), "Z").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap()
    });
    cx.run_until_parked();
    combined.update(cx, |buffer, cx| {
        buffer.remove_excerpts_for_path(Path::new("src/b.rs"), cx);
        let snapshot = buffer.snapshot(cx);
        assert!(!snapshot.is_dirty(), "退出逻辑窗口的源不得进入文档保存状态");
        assert_eq!(snapshot.file_buffer_ids().count(), 1);
        buffer
            .edit(
                vec![Edit::insert(ByteOffset::ZERO, "立即修改").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        assert!(
            buffer.snapshot(cx).is_dirty(),
            "文本同步必须同时发布源的保存状态"
        );
    });
}

#[gpui::test]
fn deleted_side_anchors_keep_order_and_detach_when_collapsed(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let working = singleton("src/a.rs", "before\nnew\nafter\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(
            vec![test_diff_file(
                working,
                "src/a.rs",
                "before\nold\nafter\n",
                cx,
            )],
            cx,
        );
    });
    cx.run_until_parked();
    let (first, second) = combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        let first = snapshot.anchor_at("before\n".len(), Affinity::After);
        let second = snapshot.anchor_at("before\nol".len(), Affinity::After);
        assert_eq!(first.cmp(&second, &snapshot), Ordering::Less);
        assert_eq!(
            snapshot.anchor_offset(&second).unwrap().get(),
            "before\nol".len()
        );
        let MultiBufferAnchor::Excerpt(mut invalid) = second else {
            panic!("删除侧必须生成源 Anchor")
        };
        let base = invalid.diff_base_anchor.as_mut().unwrap();
        base.text_anchor = Anchor::new(BufferVersion::new(u64::MAX), base.text_anchor.offset());
        assert!(
            snapshot
                .anchor_offset(&MultiBufferAnchor::Excerpt(invalid))
                .is_err(),
            "基线版本错误不能降级为脱离投影"
        );
        (first, second)
    });
    combined.update(cx, |buffer, cx| {
        buffer.set_diff_hunks_expanded_by_default(false, cx);
        let snapshot = buffer.snapshot(cx);
        assert!(snapshot.projected_anchor_offset(&first).unwrap().is_none());
        assert!(snapshot.projected_anchor_offset(&second).unwrap().is_none());
        assert_eq!(
            snapshot.anchor_offset(&first).unwrap(),
            snapshot.anchor_offset(&second).unwrap()
        );
    });
}

/// 参考摘要：由 zcv_text 快照的行宽索引聚合，供组合摘要对照。
fn reference_summary(text: &zcv_text::Snapshot, start: usize, end: usize) -> MBTextSummary {
    let range =
        TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).expect("参考范围必须正序");
    let summary = text
        .text_summary_for_range(range)
        .expect("参考范围必须属于快照");
    MBTextSummary {
        len: summary.len,
        chars: summary.chars,
        len_utf16: summary.len_utf16,
        lines: summary.lines,
        first_line_chars: summary.first_line_chars,
        last_line_len: if summary.lines == 0 {
            range.len()
        } else {
            text.byte_to_point(range.end())
                .expect("参考范围终点必须有效")
                .1
        },
        last_line_chars: summary.last_line_chars,
        longest_row: summary.longest_row,
        longest_row_chars: summary.longest_row_chars,
    }
}

/// 组合快照的任意字符边界范围摘要都必须与同一文本的 zcv_text 快照一致。
fn assert_summary_matches_text(snapshot: &MultiBufferSnapshot, expected_text: &str) {
    let reference = Buffer::from_text(expected_text.to_owned(), BufferConfig::default())
        .expect("参考文本应能建立 Buffer")
        .snapshot();
    assert_eq!(
        snapshot.text_bytes(),
        expected_text.as_bytes(),
        "组合文本必须与参考文本一致"
    );
    let len = snapshot.len_bytes().get();
    for start in 0..=len {
        if !expected_text.is_char_boundary(start) {
            continue;
        }
        for end in start..=len {
            if !expected_text.is_char_boundary(end) {
                continue;
            }
            let actual = snapshot
                .text_summary_for_range(
                    MultiBufferRange::new(
                        MultiBufferOffset::new(start),
                        MultiBufferOffset::new(end),
                    )
                    .expect("组合范围必须正序"),
                )
                .expect("组合范围必须有效");
            assert_eq!(
                actual,
                reference_summary(&reference, start, end),
                "组合范围 {start}..{end} 的摘要必须与源行宽索引一致"
            );
        }
    }
}

/// 单片段编辑与任意切分拼接后，组合范围摘要的行宽维度都必须与源快照一致。
#[gpui::test]
fn text_summary_matches_source_across_edits_and_splits(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/summary.rs", "alpha\nβeta\n\nlongest line here\nz", cx);
    let buffer = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let before = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_summary_matches_text(&before, "alpha\nβeta\n\nlongest line here\nz");

    source.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(5), "XYZ").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();
    let middle = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    assert_summary_matches_text(&middle, "alphaXYZ\nβeta\n\nlongest line here\nz");

    source.update(cx, |source, cx| {
        source
            .edit(
                [Edit::insert(ByteOffset::new(3), "!").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("源编辑应成功");
    });
    cx.run_until_parked();
    let after = buffer.update(cx, |buffer, cx| buffer.snapshot(cx));
    let edited = "alp!haXYZ\nβeta\n\nlongest line here\nz";
    assert_summary_matches_text(&after, edited);

    // 行宽维度不可减：任意切分处两半摘要的 AddAssign 必须等于整段摘要。
    let total = after
        .text_summary_for_range(
            MultiBufferRange::new(MultiBufferOffset::ZERO, after.len_bytes())
                .expect("全文范围必须有效"),
        )
        .expect("全文摘要必须有效");
    for split in 0..=after.len_bytes().get() {
        if !edited.is_char_boundary(split) {
            continue;
        }
        let mut joined = after
            .text_summary_for_range(
                MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(split))
                    .expect("左半范围必须正序"),
            )
            .expect("左半摘要必须有效");
        joined += after
            .text_summary_for_range(
                MultiBufferRange::new(MultiBufferOffset::new(split), after.len_bytes())
                    .expect("右半范围必须正序"),
            )
            .expect("右半摘要必须有效");
        assert_eq!(joined, total, "切分点 {split} 的摘要拼接必须等于整段摘要");
    }
}

/// 多个 excerpt 拼接后，组合全文摘要必须等于各源摘要与结构分隔换行的聚合。
#[gpui::test]
fn text_summary_matches_concatenated_excerpts(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/a.rs", "aa\nbbb\ncc", cx);
    let second = singleton("src/b.rs", "无尾换行", cx);
    let combined = cx.new(MultiBuffer::empty);
    cx.update_entity(&combined, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first.clone(), 0..3, cx),
                ExcerptRange::line_range(second.clone(), 0..1, cx),
            ],
            cx,
        );
    });
    let snapshot = cx.update_entity(&combined, |buffer, cx| buffer.snapshot(cx));
    let expected = "aa\nbbb\ncc\n无尾换行";
    assert_summary_matches_text(&snapshot, expected);

    let first_text = first.read_with(cx, |source, _| source.text_snapshot());
    let second_text = second.read_with(cx, |source, _| source.text_snapshot());
    let first_len = first_text.len_bytes().get();
    let second_start = first_len + 1;
    let second_end = second_start + second_text.len_bytes().get();
    let first_expected = reference_summary(&first_text, 0, first_len);
    let second_expected = reference_summary(&second_text, 0, second_text.len_bytes().get());
    assert_eq!(
        snapshot
            .text_summary_for_range(
                MultiBufferRange::new(MultiBufferOffset::ZERO, MultiBufferOffset::new(first_len))
                    .expect("首片段范围必须正序"),
            )
            .expect("首片段摘要必须有效"),
        first_expected
    );
    assert_eq!(
        snapshot
            .text_summary_for_range(
                MultiBufferRange::new(
                    MultiBufferOffset::new(second_start),
                    MultiBufferOffset::new(second_end),
                )
                .expect("次片段范围必须正序"),
            )
            .expect("次片段摘要必须有效"),
        second_expected
    );
    let mut combined_expected = first_expected;
    combined_expected += MBTextSummary::newline();
    combined_expected += second_expected;
    assert_eq!(
        snapshot
            .text_summary_for_range(
                MultiBufferRange::new(MultiBufferOffset::ZERO, snapshot.len_bytes())
                    .expect("全文范围必须正序"),
            )
            .expect("全文摘要必须有效"),
        combined_expected
    );
}

#[gpui::test]
fn coordinate_cursor_anchors_match_snapshot_across_excerpt_boundaries(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("src/first.rs", "甲乙", cx);
    let second = singleton("src/second.rs", "last", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                ExcerptRange::line_range(first, 0..1, cx),
                ExcerptRange::line_range(second, 0..1, cx),
            ],
            cx,
        );
    });
    let snapshot = combined.update(cx, |buffer, cx| buffer.snapshot(cx));
    let mut cursor = MultiBufferCoordinateCursor::new(&snapshot);
    for offset in [0, 3, 6, 7, 8, snapshot.len_bytes().get()] {
        let offset = MultiBufferOffset::new(offset);
        for affinity in [Affinity::Before, Affinity::After] {
            assert_eq!(
                cursor.anchor_at(offset, affinity),
                snapshot.anchor_at(offset, affinity),
                "偏移 {offset:?} 的游标锚点必须与随机定位一致"
            );
        }
    }
}

#[test]
fn project_path_keys_order_by_stable_root_id_before_relative_path() {
    let first_root = ProjectRootId::new(1);
    let second_root = ProjectRootId::new(2);
    let relative =
        |path: &str| RelativePathBuf::from_path(Path::new(path)).expect("相对路径应有效");

    let first_root_z = PathKey::for_project_path(
        ProjectPath::new(first_root, relative("z.rs")),
        PathOrder::Natural,
    );
    let second_root_a = PathKey::for_project_path(
        ProjectPath::new(second_root, relative("a.rs")),
        PathOrder::Natural,
    );
    assert!(
        first_root_z < second_root_a,
        "跨根顺序必须先按根 id，而不是按根内相对路径或绝对路径"
    );

    let first_root_a = PathKey::for_project_path(
        ProjectPath::new(first_root, relative("a.rs")),
        PathOrder::Natural,
    );
    assert!(first_root_a < first_root_z, "同根内仍按自然路径顺序");
    assert_ne!(
        first_root_a,
        PathKey::for_project_path(
            ProjectPath::new(second_root, relative("a.rs")),
            PathOrder::Natural
        )
    );
}

#[gpui::test]
fn diff_labels_do_not_identify_or_replace_source_documents(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let first = singleton("/repo/a.rs", "new a\n", cx);
    let second = singleton("/repo/b.rs", "new b\n", cx);
    let multi = cx.new(MultiBuffer::empty);
    multi.update(cx, |multi, cx| {
        let mut a = test_diff_file(first.clone(), "/repo/a.rs", "old a\n", cx);
        a.display_path = PathBuf::from("shared.rs");
        let mut b = test_diff_file(second.clone(), "/repo/b.rs", "old b\n", cx);
        b.display_path = PathBuf::from("shared.rs");
        multi.add_diff(a, cx);
        multi.add_diff(b, cx);
    });
    cx.run_until_parked();
    multi.update(cx, |multi, cx| {
        assert_eq!(
            multi.diff_paths(cx).len(),
            2,
            "相同显示标签不能替换不同源文档"
        );
        let file = DiffFile {
            diff: multi
                .diffs
                .iter()
                .find(|file| file.diff.read(cx).path() == Path::new("/repo/a.rs"))
                .unwrap()
                .diff
                .clone(),
            display_path: PathBuf::from("renamed-label.rs"),
            excerpt_ranges: DiffExcerptRanges::FullFile,
        };
        multi.add_diff(file, cx);
        assert_eq!(multi.diff_paths(cx).len(), 2);
        let source_ids = multi
            .snapshot(cx)
            .excerpts()
            .map(|excerpt| excerpt.buffer_id())
            .collect::<HashSet<_>>();
        assert!(source_ids.contains(&first.read(cx).buffer_id()));
        assert!(source_ids.contains(&second.read(cx).buffer_id()));
        assert!(multi.remove_diff(Path::new("/repo/a.rs"), cx));
        assert_eq!(multi.diff_paths(cx), vec![PathBuf::from("/repo/b.rs")]);
    });
}

#[gpui::test]
fn detached_anchor_keeps_source_identity_until_projection_returns(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let a = singleton("src/a.rs", "a\n", cx);
    let b = singleton("src/b.rs", "b\n", cx);
    let multi = cx.new(MultiBuffer::empty);
    let anchor = multi.update(cx, |multi, cx| {
        multi.set_excerpts(
            vec![
                ExcerptRange::line_range(a, 0..1, cx),
                ExcerptRange::line_range(b.clone(), 0..1, cx),
            ],
            cx,
        );
        let snapshot = multi.snapshot(cx);
        let start = snapshot
            .excerpts()
            .find(|excerpt| excerpt.path() == Path::new("src/b.rs"))
            .unwrap()
            .output_range()
            .start()
            .get();
        snapshot.anchor_at(start + 1, Affinity::After)
    });
    multi.update(cx, |multi, cx| {
        multi.remove_excerpts_for_path(Path::new("src/b.rs"), cx);
        let snapshot = multi.snapshot(cx);
        assert_eq!(
            snapshot.source_path_for_anchor(&anchor),
            Some(Path::new("src/b.rs"))
        );
        assert!(snapshot.projected_anchor_offset(&anchor).unwrap().is_none());
        assert_eq!(
            snapshot.anchor_offset(&anchor).unwrap(),
            snapshot.len_bytes()
        );
        assert!(
            snapshot
                .source_path_for_anchor(&MultiBufferAnchor::Min)
                .is_none()
        );
        multi.set_excerpts_for_path(vec![ExcerptRange::line_range(b, 0..1, cx)], cx);
        assert!(
            multi
                .snapshot(cx)
                .projected_anchor_offset(&anchor)
                .unwrap()
                .is_some()
        );
    });
}
