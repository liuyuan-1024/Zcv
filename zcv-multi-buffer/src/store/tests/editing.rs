use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, Entity, TestAppContext};

use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_text::{
    Buffer, BufferConfig, ByteOffset, Edit, LargeFilePolicy, StorageError, TextError,
    TransactionMetadata,
};

use super::{super::*, support::*};

/// 在小阈值大文件策略下构造自动只读的源，用于多源编辑预检。
fn read_only_singleton(path: &str, text: &str, cx: &mut TestAppContext) -> Entity<LanguageBuffer> {
    let config = BufferConfig {
        large_file: LargeFilePolicy {
            large_file_threshold_bytes: 1,
            auto_read_only_on_large_file: true,
            ..LargeFilePolicy::default()
        },
    };
    let buffer = Buffer::from_text(text.to_owned(), config).expect("应创建测试 Buffer");
    assert!(buffer.is_read_only());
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

/// 组合编辑后 excerpt 源坐标只映射一次，且同时覆盖直接写入底层源与追踪外部源编辑。
#[gpui::test]
fn composite_single_source_editing_and_tracking(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 组合编辑后 excerpt 源坐标只映射一次（同步 + 异步排空后不重复映射）。
    let source = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(vec![byte_excerpt(source.clone(), 5..9)], cx);
        buffer
            .edit(
                vec![Edit::replace(byte_range(0, 1), "OO")],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        assert_eq!(
            buffer
                .snapshot(cx)
                .excerpts()
                .next()
                .unwrap()
                .source_range(),
            byte_range(5, 10)
        );
    });
    cx.run_until_parked();
    assert_eq!(
        snapshot_of(&combined, cx)
            .excerpts()
            .next()
            .unwrap()
            .source_range(),
        byte_range(5, 10),
        "组合编辑后 excerpt 源坐标应只映射一次"
    );

    // 2. 组合事务编辑回写底层源并传播 dirty 状态。
    let source = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(vec![byte_excerpt(source.clone(), 5..9)], cx);
        buffer.start_transaction(cx).unwrap();
        buffer
            .edit(
                vec![Edit::replace(byte_range(0, 3), "ONE")],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        assert!(buffer.end_transaction(cx).is_some());
    });
    assert_eq!(read_source(&source, cx), "zero\nONE\ntwo\n");
    assert_eq!(snapshot_text(&combined, cx), "ONE\n");
    combined.update(cx, |buffer, cx| {
        let files = buffer.file_buffers(cx);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1, PathBuf::from("src/a.rs"));
        assert!(buffer.is_dirty(cx));
    });

    // 3. 追踪另一编辑器对底层源的直接修改。
    let source = singleton("src/a.rs", "zero\none\ntwo\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(vec![byte_excerpt(source.clone(), 5..9)], cx);
    });
    replace_source(&source, 5..8, "ONE", cx);
    cx.run_until_parked();
    assert_eq!(snapshot_text(&combined, cx), "ONE\n");
}

#[gpui::test]
fn composite_splits_cross_excerpt_edits_across_source_buffers(cx: &mut TestAppContext) {
    init_settings(cx);
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                byte_excerpt(first.clone(), 0..4),
                byte_excerpt(second.clone(), 0..4),
            ],
            cx,
        );
        buffer.start_transaction(cx).unwrap();
        buffer
            .edit(
                vec![Edit::replace(byte_range(1, 7), "X")],
                TransactionMetadata::default(),
                cx,
            )
            .unwrap();
        assert!(buffer.end_transaction(cx).is_some());
    });
    assert_eq!(read_source(&first, cx), "oX");
    assert_eq!(read_source(&second, cx), "o\n");
}

/// 回归：多源编辑中任一源版本推进或只读时，整体失败且不得部分提交其它源。
#[gpui::test]
fn multi_source_edit_rejects_without_partial_commit(cx: &mut TestAppContext) {
    init_settings(cx);
    // 场景 1：第二源在映射建立后推进版本。
    let first = singleton("src/a.rs", "one\n", cx);
    let second = singleton("src/b.rs", "two\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                byte_excerpt(first.clone(), 0..4),
                byte_excerpt(second.clone(), 0..4),
            ],
            cx,
        );
    });
    second.update(cx, |s, cx| s.replace_text(String::new(), cx).unwrap());
    let err = combined
        .update(cx, |buffer, cx| {
            buffer.edit(
                vec![Edit::replace(byte_range(1, 6), "X")],
                TransactionMetadata::default(),
                cx,
            )
        })
        .expect_err("第二源版本已推进时多源编辑必须整体失败");
    assert!(matches!(err, TextError::Transaction(_)), "{err:?}");
    assert_eq!(read_source(&first, cx), "one\n");
    assert_eq!(read_source(&second, cx), "");

    // 场景 2：第二源自动只读。
    let first = singleton("src/a.rs", "one\n", cx);
    let second = read_only_singleton("src/b.rs", "two\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        buffer.set_excerpts(
            vec![
                byte_excerpt(first.clone(), 0..4),
                byte_excerpt(second.clone(), 0..4),
            ],
            cx,
        );
    });
    let err = combined
        .update(cx, |buffer, cx| {
            buffer.edit(
                vec![Edit::replace(byte_range(1, 6), "X")],
                TransactionMetadata::default(),
                cx,
            )
        })
        .expect_err("存在只读源时多源编辑必须整体失败");
    assert!(
        matches!(err, TextError::Storage(StorageError::ReadOnly)),
        "{err:?}"
    );
    assert_eq!(read_source(&first, cx), "one\n");
}

#[gpui::test]
fn read_only_composite_and_diff_old_side_edit_rules(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 只读组合文档拒绝编辑。
    let source = singleton("index.txt", "index 内容\n", cx);
    let ro = cx.new(MultiBuffer::empty_tree_ordered_read_only);
    ro.update(cx, |buffer, cx| {
        buffer.set_excerpts(vec![ExcerptRange::line_range(source, 0..1, cx)], cx);
        assert!(buffer.is_read_only());
        assert_eq!(
            buffer
                .edit(
                    vec![Edit::insert(ByteOffset::ZERO, "不能写入").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap_err(),
            TextError::Storage(StorageError::ReadOnly)
        );
    });

    // 2. 物化的 diff 旧侧可选可定位但只读，新侧可编辑。
    let current = singleton("src/a.rs", "上下文\n新内容\n之后\n", cx);
    let combined = cx.new(MultiBuffer::empty);
    combined.update(cx, |buffer, cx| {
        let file = test_diff_file(current.clone(), "src/a.rs", "上下文\n旧内容\n之后\n", cx);
        buffer.set_diff_hunks_expanded_by_default(true, cx);
        buffer.set_diff_files(vec![file], cx);
    });
    cx.run_until_parked();

    combined.update(cx, |buffer, cx| {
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
                .find(|r| r.diff_kind() == Some(ExcerptDiffKind::Deleted))
                .unwrap()
                .source_line_for_output_line(1),
            None
        );
        assert_eq!(buffer.file_buffers(cx).len(), 1, "旧修订来源不能参与保存");

        let old_offset = "上下文\n".len() + 1;
        let old_anchor = buffer.anchor_at(ByteOffset::new(old_offset), Affinity::After);
        assert_eq!(
            buffer.anchor_offset(&old_anchor).unwrap(),
            Into::into(ByteOffset::new(old_offset))
        );

        assert_eq!(
            buffer
                .edit(
                    vec![Edit::insert(ByteOffset::new(old_offset), "不能写").unwrap()],
                    TransactionMetadata::default(),
                    cx,
                )
                .unwrap_err(),
            TextError::Storage(StorageError::ReadOnly)
        );
        buffer
            .edit(
                vec![Edit::insert(ByteOffset::new("上下文\n旧内容\n".len()), "可写").unwrap()],
                TransactionMetadata::default(),
                cx,
            )
            .expect("新侧行首必须归属于可编辑片段");
    });

    assert_eq!(read_source(&current, cx), "上下文\n可写新内容\n之后\n");
    assert_eq!(
        snapshot_text(&combined, cx),
        "上下文\n旧内容\n可写新内容\n之后\n"
    );
}
