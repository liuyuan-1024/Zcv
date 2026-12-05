use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{AppContext as _, Entity, TestAppContext};

use zcv_language::{FileDiskState, FileHandle, LanguageBuffer, LanguageRegistry};
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{
    Buffer, BufferConfig, ByteOffset, Edit, LargeFilePolicy, StorageError, TextError, TextRange,
    TransactionMetadata,
};

use super::{super::*, support::*};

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
