use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, TestAppContext};

use zcv_language::{LanguageBuffer, LanguageRegistry};
use zcv_path::{ProjectPath, ProjectRootId, RelativePathBuf};
use zcv_text::{Buffer, BufferConfig, ByteOffset, Line};

use super::{super::*, support::*};

#[gpui::test]
fn ordinary_multi_buffer_uses_natural_path_order_without_directory_grouping(
    cx: &mut TestAppContext,
) {
    init_settings(cx);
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
    assert_eq!(
        excerpt_paths(&snapshot_of(&combined, cx)),
        [
            PathBuf::from("a.rs"),
            PathBuf::from("src/file2.rs"),
            PathBuf::from("src/file10.rs"),
            PathBuf::from("src/sub/b.rs"),
        ]
    );
}

/// 前向行游标必须与无状态的逐行查询一致（空文档、多文件含 CRLF/无尾换行、行中截断、前向跳跃）。
#[gpui::test]
fn line_cursor_matches_stateless_queries(cx: &mut TestAppContext) {
    init_settings(cx);
    let check_all_lines = |snapshot: &MultiBufferSnapshot| {
        let mut cursor = snapshot.line_cursor(Line::ZERO).expect("行游标应能建立");
        for index in 0..snapshot.line_count() {
            let line = Line::new(index);
            assert!(cursor.seek(line), "行游标必须能推进到第 {index} 行");
            assert_eq!(
                cursor.line_content_range(),
                snapshot
                    .line_content_byte_range(line)
                    .map(|r| (r.start.get(), r.end.get() - r.start.get())),
                "第 {index} 行必须与无状态查询一致"
            );
        }
    };

    // 1. 空组合文档第 0 行。
    let empty = cx.new(MultiBuffer::empty);
    let snapshot = snapshot_of(&empty, cx);
    assert_eq!(snapshot.line_count(), 1);
    assert_eq!(
        snapshot.line_content_byte_range(Line::ZERO),
        Some(MultiBufferOffset::ZERO..MultiBufferOffset::ZERO)
    );
    let mut cursor = snapshot.line_cursor(Line::ZERO).unwrap();
    assert_eq!(cursor.line_content_range(), Some((0, 0)));
    assert!(cursor.seek(Line::ZERO));
    assert!(!cursor.seek(Line::new(1)));
    assert!(cursor.source().is_none());
    assert!(cursor.excerpt_snapshot().is_none());

    // 2. 多文件含 CRLF 与无尾换行 + 前向跳跃。
    let first = singleton("src/a.rs", "甲乙\nsecond\r\n\r\nthird", cx);
    let second = singleton("src/b.rs", "无尾换行中文", cx);
    let combined = composite_lines(&[(first, 0..4), (second, 0..1)], cx);
    let snapshot = snapshot_of(&combined, cx);
    check_all_lines(&snapshot);
    let last = Line::new(snapshot.line_count() - 1);
    let mut jumped = snapshot.line_cursor(Line::ZERO).unwrap();
    assert!(jumped.seek(last));
    assert_eq!(
        jumped.line_content_range(),
        snapshot
            .line_content_byte_range(last)
            .map(|r| (r.start.get(), r.end.get() - r.start.get()))
    );

    // 3. 行中截断按片段源范围裁剪。
    let source = singleton("src/a.rs", "前缀中文内容尾\n下一行", cx);
    let clipped = cx.new(MultiBuffer::empty);
    clipped.update(cx, |b, cx| {
        b.set_excerpts(
            vec![byte_excerpt(source, "前缀".len().."前缀中文内容".len())],
            cx,
        );
    });
    check_all_lines(&snapshot_of(&clipped, cx));
}

#[gpui::test]
fn title_uses_path_then_content_then_default(cx: &mut TestAppContext) {
    init_settings(cx);
    let named = singleton("src/main.rs", "fn main() {}\n", cx);
    let mb = cx.new(|cx| MultiBuffer::singleton(named, cx));
    assert_eq!(mb.update(cx, |b, cx| b.title(cx).into_owned()), "main.rs");

    for (content, expected) in [
        ("   hello   world\nsecond", "hello world"),
        ("", MultiBuffer::DEFAULT_TITLE),
    ] {
        let buf = Buffer::from_text(content.to_owned(), BufferConfig::default()).unwrap();
        let src =
            cx.new(|cx| LanguageBuffer::new(buf, None, Arc::new(LanguageRegistry::new()), cx));
        let mb = cx.new(|cx| MultiBuffer::singleton(src, cx));
        assert_eq!(mb.update(cx, |b, cx| b.title(cx).into_owned()), expected);
    }
}

#[gpui::test]
fn excerpt_path_operations_and_ordering(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 按路径替换只影响该路径，同时验证迭代序与按路径筛选。
    let first = singleton("src/a.rs", "a\nb\n", cx);
    let second = singleton("src/b.rs", "c\n", cx);
    let combined = composite_lines(&[(first.clone(), 0..1), (second, 0..1)], cx);
    let snapshot = snapshot_of(&combined, cx);
    assert_eq!(
        excerpt_paths(&snapshot),
        vec![PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")]
    );
    assert_eq!(
        snapshot
            .excerpts()
            .filter(|e| e.path() == Path::new("src/c.rs"))
            .count(),
        0
    );

    combined.update(cx, |b, cx| {
        b.set_excerpts_for_path(
            vec![
                ExcerptRange::line_range(first.clone(), 0..1, cx),
                ExcerptRange::line_range(first, 1..2, cx),
            ],
            cx,
        );
    });
    assert_eq!(
        excerpt_paths(&snapshot_of(&combined, cx)),
        vec![
            PathBuf::from("src/a.rs"),
            PathBuf::from("src/a.rs"),
            PathBuf::from("src/b.rs"),
        ]
    );

    // 2. 移除路径后仅删除该路径，末尾片段不再补合成换行。
    let fa = singleton("src/a.rs", "a", cx);
    let fb = singleton("src/b.rs", "b", cx);
    let combined = composite_lines(&[(fa, 0..1), (fb, 0..1)], cx);
    assert_eq!(
        snapshot_of(&combined, cx).len_bytes(),
        MultiBufferOffset::new(3)
    );
    assert!(combined.update(cx, |b, cx| {
        b.remove_excerpts_for_path(Path::new("src/a.rs"), cx)
    }));
    let snapshot = snapshot_of(&combined, cx);
    assert_eq!(excerpt_paths(&snapshot), vec![PathBuf::from("src/b.rs")]);
    assert_eq!(snapshot.len_bytes(), MultiBufferOffset::new(1));
    assert!(!combined.update(cx, |b, cx| {
        b.remove_excerpts_for_path(Path::new("src/a.rs"), cx)
    }));

    // 3. 插入顺序与 PathKey 序相反时仍按 PathKey 排序。
    let first = singleton("zcv/src/workspace.rs", "zero\none\n", cx);
    let second = singleton("zcv-workspace/src/workspace_state.rs", "alpha\nbeta\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![matched_excerpt(second, 6..10, 6..10)], cx);
        b.set_excerpts_for_path(vec![matched_excerpt(first, 5..8, 5..8)], cx);
    });
    let snapshot = snapshot_of(&combined, cx);
    assert_eq!(
        String::from_utf8(snapshot.text_bytes()).unwrap(),
        "one\nbeta"
    );
    assert_eq!(
        excerpt_paths(&snapshot),
        vec![
            PathBuf::from("zcv/src/workspace.rs"),
            PathBuf::from("zcv-workspace/src/workspace_state.rs"),
        ]
    );
}

#[gpui::test]
fn appended_excerpt_matches_use_final_projected_order(cx: &mut TestAppContext) {
    init_settings(cx);
    let existing = singleton("src/file1.rs", "needle\n", cx);
    let first = singleton("src/file2.rs", "needle\n", cx);
    let second = singleton("src/file10.rs", "needle\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        b.set_excerpts_for_path(vec![matched_excerpt(existing, 0..7, 0..6)], cx);
    });
    let appended = combined.update(cx, |b, cx| {
        b.append_excerpts_for_paths(
            vec![
                vec![matched_excerpt(first, 0..7, 0..6)],
                vec![matched_excerpt(second, 0..7, 0..6)],
            ],
            cx,
        )
    });
    assert_eq!(
        appended
            .match_ranges
            .iter()
            .map(|r| (r.start().get(), r.end().get()))
            .collect::<Vec<_>>(),
        vec![(8, 14), (16, 22)]
    );
    assert_ne!(appended.base_version, appended.version);
    assert_eq!(
        excerpt_paths(&snapshot_of(&combined, cx)),
        vec![
            PathBuf::from("src/file1.rs"),
            PathBuf::from("src/file2.rs"),
            PathBuf::from("src/file10.rs"),
        ]
    );
}

/// excerpt 增删等结构变更必须在文本事务之外。
#[gpui::test]
#[should_panic(expected = "set_excerpts_for_path 必须在文本事务之外")]
fn structural_change_inside_a_transaction_fails(cx: &mut TestAppContext) {
    init_settings(cx);
    let first = singleton("src/a.rs", "a\nb\n", cx);
    let combined = composite_lines(&[(first.clone(), 0..1)], cx);
    combined.update(cx, |buffer, cx| {
        buffer.start_transaction(cx).unwrap();
        buffer.set_excerpts_for_path(vec![ExcerptRange::line_range(first, 0..1, cx)], cx);
    });
}

#[test]
fn plain_snapshot_streams_and_project_path_keys_order_by_root_id() {
    let buffer = Buffer::from_text("alpha\nbeta".to_string(), BufferConfig::default()).unwrap();
    let snapshot = MultiBufferSnapshot::from(buffer.snapshot());
    let chunks: String = snapshot
        .bytes_in_range(MultiBufferOffset::new(2)..MultiBufferOffset::new(8))
        .map(|chunk| chunk.text)
        .collect();
    assert_eq!(chunks, "pha\nbe");
    assert_eq!(
        snapshot.chunk_at_byte(ByteOffset::new(6).into()).unwrap().0,
        "alpha\nbeta"
    );

    let key = |root: u64, path: &str| {
        PathKey::for_project_path(
            ProjectPath::new(
                ProjectRootId::new(root),
                RelativePathBuf::from_path(Path::new(path)).unwrap(),
            ),
            &PathOrder::Natural,
        )
    };
    assert!(key(1, "z.rs") < key(2, "a.rs"), "跨根顺序必须先按根 id");
    assert!(key(1, "a.rs") < key(1, "z.rs"), "同根内按自然路径顺序");
    assert_ne!(key(1, "a.rs"), key(2, "a.rs"));
}

#[gpui::test]
fn snapshot_immutability_and_separate_display_transform_trees(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 源编辑后旧快照保持不可变。
    let source = singleton("src/main.rs", "one\ntwo\n", cx);
    let combined = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    let before = snapshot_of(&combined, cx);
    insert_source(&source, 0, "zero\n", cx);
    cx.run_until_parked();
    let after = snapshot_of(&combined, cx);
    assert_ne!(before.version(), after.version());
    assert_eq!(before.text_bytes(), b"one\ntwo\n");
    assert_eq!(after.text_bytes(), b"zero\none\ntwo\n");
    assert_eq!((before.line_count(), after.line_count()), (3, 4));

    // 2. diff 展开/折叠使用独立 display_transforms 树且旧快照保持不可变。
    let diff_src = singleton("src/diff.rs", "a\nnew\nz", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(diff_src, "src/diff.rs", "a\nold\nz", cx);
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
                .any(|r| r.diff_kind() == Some(ExcerptDiffKind::Deleted))
        );
        buffer.toggle_diff_hunk_at(0, cx);
        let collapsed = buffer.snapshot(cx);
        assert_eq!(collapsed.excerpts().count(), 1);
        assert_eq!(collapsed.text_bytes(), b"a\nnew\nz");
        assert_eq!(snapshot.text_bytes(), b"a\nold\nnew\nz");
    });
}

#[gpui::test]
fn singleton_role_deduplication_and_edge_excerpts(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. singleton 角色与当前 excerpt 形态无关；同一源多片段时 file_buffers 去重。
    let source = singleton("src/main.rs", "first\nsecond\n", cx);
    let working = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    working.update(cx, |b, cx| {
        b.set_excerpts(
            vec![
                ExcerptRange::line_range(source.clone(), 0..1, cx),
                ExcerptRange::line_range(source.clone(), 1..2, cx),
            ],
            cx,
        );
        assert_eq!(b.singleton_source(), Some(source.clone()));
        assert_eq!(b.file_buffers(cx).len(), 1);
    });
    let composite = cx.new(MultiBuffer::empty);
    composite.update(cx, |b, cx| {
        b.set_excerpts(vec![byte_excerpt(source, 0..13)], cx);
        assert!(b.singleton_source().is_none());
    });

    // 2. 末尾无换行片段映射全部输出行。
    let src = singleton("src/a.rs", "a0\na1\na2\na3\na4\na5\na6\n", cx);
    let combined = composite_lines(&[(src, 5..7)], cx);
    let snapshot = snapshot_of(&combined, cx);
    let excerpt = snapshot.excerpts().next().unwrap();
    assert_eq!(
        (excerpt.output_start_line(), excerpt.output_end_line()),
        (0, 2)
    );
    assert_eq!(snapshot.display_source_line(Line::ZERO), Some(6));
    assert_eq!(snapshot.display_source_line(Line::new(1)), Some(7));
    assert!(snapshot.excerpt_for_output_line(2).is_none());

    // 3. 被拒绝的末尾非法片段（非 UTF-8 边界）不残留分隔换行。
    let zh = singleton("a.rs", "中", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |b, cx| {
        b.set_excerpts_for_path(
            vec![byte_excerpt(zh.clone(), 0..3), byte_excerpt(zh, 0..1)],
            cx,
        );
        assert_eq!(b.snapshot(cx).text_bytes(), "中".as_bytes());
    });
}

#[gpui::test]
fn empty_file_excerpts_and_bounded_logical_boundaries(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 两个空文件保留各自组合行与位置映射。
    let first = singleton("deleted/a.rs", "", cx);
    let second = singleton("deleted/b.rs", "", cx);
    let combined = composite_lines(&[(first, 0..1), (second, 0..1)], cx);
    combined.update(cx, |buffer, cx| {
        let snapshot = buffer.snapshot(cx);
        assert_eq!(String::from_utf8(snapshot.text_bytes()).unwrap(), "\n");
        assert_eq!(snapshot.excerpts().next().unwrap().output_start_line(), 0);
        assert_eq!(snapshot.excerpts().nth(1).unwrap().output_start_line(), 1);
        assert_eq!(
            buffer
                .location_for_range(
                    MultiBufferRange::new(ByteOffset::new(1), ByteOffset::new(1)).unwrap()
                )
                .unwrap()
                .path,
            PathBuf::from("deleted/b.rs")
        );
    });

    // 2. 文档起点的零长度 excerpt 必须被 excerpts() 访问。
    let empty = singleton("src/empty.rs", "", cx);
    let other = singleton("src/other.rs", "x\n", cx);
    let combined = composite_lines(&[(empty, 0..1), (other, 0..1)], cx);
    assert_eq!(
        excerpt_paths(&snapshot_of(&combined, cx)),
        vec![PathBuf::from("src/empty.rs"), PathBuf::from("src/other.rs")]
    );

    // 3. 文档首尾均有空文件时边界查询、逻辑片段定位与 buffer_range 均包含末尾空文件。
    let first = singleton("src/a.rs", "", cx);
    let middle = singleton("src/b.rs", "one\ntwo\nthree\n", cx);
    let last = singleton("src/c.rs", "", cx);
    let last_id = last.read_with(cx, |b, _| b.buffer_id());
    let combined = composite_lines(
        &[
            (first, 0..1),
            (middle.clone(), 0..1),
            (middle, 2..3),
            (last, 0..1),
        ],
        cx,
    );
    let snapshot = snapshot_of(&combined, cx);
    let end = snapshot.len_bytes();
    assert_eq!(
        snapshot
            .excerpt_boundaries_in_range(MultiBufferOffset::ZERO..=end)
            .count(),
        4
    );
    let at_start: Vec<_> = snapshot
        .excerpt_boundaries_in_range(MultiBufferOffset::ZERO..=MultiBufferOffset::ZERO)
        .collect();
    assert_eq!(at_start.len(), 1);
    assert_eq!(at_start[0].next().path(), Path::new("src/a.rs"));
    let at_end: Vec<_> = snapshot.excerpt_boundaries_in_range(end..=end).collect();
    assert_eq!(at_end.len(), 1);
    assert_eq!(at_end[0].next().path(), Path::new("src/c.rs"));
    assert_eq!(at_end[0].previous().unwrap().path(), Path::new("src/b.rs"));
    assert_eq!(
        snapshot
            .logical_excerpt_at_output_offset(end)
            .unwrap()
            .path(),
        Path::new("src/c.rs")
    );
    let range = snapshot.buffer_range(last_id).unwrap();
    assert_eq!((range.start(), range.end()), (end, end));
}
