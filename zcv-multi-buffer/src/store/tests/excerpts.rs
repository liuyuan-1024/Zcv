use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, TestAppContext};

use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_path::{ProjectPath, ProjectRootId, RelativePathBuf};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::{super::*, support::*};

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

#[test]
fn project_path_keys_order_by_stable_root_id_before_relative_path() {
    let first_root = ProjectRootId::new(1);
    let second_root = ProjectRootId::new(2);
    let relative =
        |path: &str| RelativePathBuf::from_path(Path::new(path)).expect("相对路径应有效");

    let first_root_z = PathKey::for_project_path(
        ProjectPath::new(first_root, relative("z.rs")),
        &PathOrder::Natural,
    );
    let second_root_a = PathKey::for_project_path(
        ProjectPath::new(second_root, relative("a.rs")),
        &PathOrder::Natural,
    );
    assert!(
        first_root_z < second_root_a,
        "跨根顺序必须先按根 id，而不是按根内相对路径或绝对路径"
    );

    let first_root_a = PathKey::for_project_path(
        ProjectPath::new(first_root, relative("a.rs")),
        &PathOrder::Natural,
    );
    assert!(first_root_a < first_root_z, "同根内仍按自然路径顺序");
    assert_ne!(
        first_root_a,
        PathKey::for_project_path(
            ProjectPath::new(second_root, relative("a.rs")),
            &PathOrder::Natural
        )
    );
}

#[gpui::test]
fn trailing_excerpt_without_newline_maps_all_output_lines(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("src/a.rs", "a0\na1\na2\na3\na4\na5\na6\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    let snapshot = combined.update(cx, |combined, cx| {
        combined.set_excerpts_for_path(vec![ExcerptRange::line_range(source, 5..7, cx)], cx);
        combined.snapshot(cx)
    });
    let excerpt = snapshot.excerpts().next().expect("应存在一个 excerpt");
    assert_eq!(excerpt.output_start_line(), 0);
    assert_eq!(excerpt.output_end_line(), 2);
    assert_eq!(snapshot.display_source_line(Line::ZERO), Some(6));
    assert_eq!(snapshot.display_source_line(Line::new(1)), Some(7));
    assert!(snapshot.excerpt_for_output_line(2).is_none());
}

#[gpui::test]
fn rejected_last_excerpt_does_not_leave_a_separator(cx: &mut TestAppContext) {
    cx.set_global(SettingsStore::new(UserSettings::default()));
    let source = singleton("a.rs", "中", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let excerpt = |end| {
            ExcerptRange::new(
                source.clone(),
                TextRange::new(ByteOffset::ZERO, ByteOffset::new(end)).unwrap(),
                Vec::new(),
            )
        };
        buffer.set_excerpts_for_path(vec![excerpt(3), excerpt(1)], cx);
        assert_eq!(buffer.snapshot(cx).text_bytes(), "中".as_bytes());
    });
}
