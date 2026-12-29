use std::path::Path;

use gpui::{AppContext as _, TestAppContext};

use zcv_text::{Buffer, BufferConfig, Edit, TextSummary, TransactionMetadata};

use super::{super::*, support::*};

fn mb_summary(snapshot: &MultiBufferSnapshot, start: usize, end: usize) -> TextSummary {
    snapshot
        .text_summary_for_range(
            MultiBufferRange::new(MultiBufferOffset::new(start), MultiBufferOffset::new(end))
                .expect("组合范围必须正序"),
        )
        .expect("组合范围必须有效")
}

fn reference_summary(text: &zcv_text::Snapshot, start: usize, end: usize) -> TextSummary {
    text.text_summary_for_range(byte_range(start, end))
        .expect("参考范围必须属于快照")
}

/// 组合快照的任意字符边界范围摘要都必须与同一文本的 zcv_text 快照一致。
fn assert_summary_matches_text(snapshot: &MultiBufferSnapshot, expected_text: &str) {
    let reference = Buffer::from_text(expected_text.to_owned(), BufferConfig::default())
        .expect("参考文本应能建立 Buffer")
        .snapshot();
    assert_eq!(snapshot.text_bytes(), expected_text.as_bytes());
    let len = snapshot.len_bytes().get();
    for start in (0..=len).filter(|&i| expected_text.is_char_boundary(i)) {
        for end in (start..=len).filter(|&i| expected_text.is_char_boundary(i)) {
            assert_eq!(
                mb_summary(snapshot, start, end),
                reference_summary(&reference, start, end),
                "组合范围 {start}..{end} 的摘要必须与源行宽索引一致"
            );
        }
    }
}

#[gpui::test]
fn dirty_summary_tracks_unique_sources_save_and_removal(cx: &mut TestAppContext) {
    init_settings(cx);
    let first = singleton("src/a.rs", "one\ntwo\nthree\n", cx);
    let second = singleton("src/b.rs", "other\n", cx);
    let combined = composite_lines(
        &[
            (first.clone(), 0..1),
            (first.clone(), 1..3),
            (second.clone(), 0..1),
        ],
        cx,
    );
    assert_eq!(snapshot_of(&combined, cx).file_buffer_ids().count(), 2);

    insert_source(&first, 1, "X", cx);
    insert_source(&second, 1, "Y", cx);
    cx.run_until_parked();
    assert!(snapshot_of(&combined, cx).is_dirty());

    first.update(cx, |s, cx| s.did_save(&s.text_snapshot(), cx));
    cx.run_until_parked();
    assert!(
        snapshot_of(&combined, cx).is_dirty(),
        "保存一个源不能清除另一个源的未保存状态"
    );

    let before = snapshot_of(&combined, cx);
    second.update(cx, |s, cx| s.did_save(&s.text_snapshot(), cx));
    cx.run_until_parked();
    let saved = snapshot_of(&combined, cx);
    assert!(!saved.is_dirty());
    assert_eq!(before.version(), saved.version(), "保存只推进元数据");
    assert!(saved.metadata_version() > before.metadata_version());

    insert_source(&second, 1, "Z", cx);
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
            "文本同步必须同时发布保存状态"
        );
    });
}

/// 单片段编辑、任意切分拼接以及多片段拼接，组合范围摘要的行宽维度都必须与源快照一致。
#[gpui::test]
fn text_summary_matches_source_across_edits_splits_and_excerpts(cx: &mut TestAppContext) {
    init_settings(cx);
    let source = singleton("src/summary.rs", "alpha\nβeta\n\nlongest line here\nz", cx);
    let buffer = cx.new(|cx| MultiBuffer::singleton(source.clone(), cx));
    assert_summary_matches_text(
        &snapshot_of(&buffer, cx),
        "alpha\nβeta\n\nlongest line here\nz",
    );

    for (at, text, expected) in [
        (5, "XYZ", "alphaXYZ\nβeta\n\nlongest line here\nz"),
        (3, "!", "alp!haXYZ\nβeta\n\nlongest line here\nz"),
    ] {
        insert_source(&source, at, text, cx);
        cx.run_until_parked();
        assert_summary_matches_text(&snapshot_of(&buffer, cx), expected);
    }

    // 行宽维度不可减：任意切分处两半摘要的 AddAssign 必须等于整段摘要。
    let after = snapshot_of(&buffer, cx);
    let edited = "alp!haXYZ\nβeta\n\nlongest line here\nz";
    let len = after.len_bytes().get();
    let total = mb_summary(&after, 0, len);
    for split in (0..=len).filter(|&i| edited.is_char_boundary(i)) {
        let mut joined = mb_summary(&after, 0, split);
        joined += mb_summary(&after, split, len);
        assert_eq!(joined, total, "切分点 {split} 的摘要拼接必须等于整段摘要");
    }

    // 多 excerpt 拼接：全文摘要必须等于各源摘要与结构分隔换行的聚合。
    let first = singleton("src/a.rs", "aa\nbbb\ncc", cx);
    let second = singleton("src/b.rs", "无尾换行", cx);
    let combined = composite_lines(&[(first.clone(), 0..3), (second.clone(), 0..1)], cx);
    let snapshot = snapshot_of(&combined, cx);
    assert_summary_matches_text(&snapshot, "aa\nbbb\ncc\n无尾换行");

    let first_text = first.read_with(cx, |s, _| s.text_snapshot());
    let second_text = second.read_with(cx, |s, _| s.text_snapshot());
    let first_len = first_text.len_bytes().get();
    let second_len = second_text.len_bytes().get();
    let first_expected = reference_summary(&first_text, 0, first_len);
    let second_expected = reference_summary(&second_text, 0, second_len);
    assert_eq!(mb_summary(&snapshot, 0, first_len), first_expected);
    assert_eq!(
        mb_summary(&snapshot, first_len + 1, first_len + 1 + second_len),
        second_expected
    );
    let mut combined_expected = first_expected;
    combined_expected += TextSummary::newline();
    combined_expected += second_expected;
    assert_eq!(
        mb_summary(&snapshot, 0, snapshot.len_bytes().get()),
        combined_expected
    );
}
