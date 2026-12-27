use std::{path::PathBuf, sync::Arc};

use gpui::{AppContext as _, Context, TestAppContext};

use zcv_buffer_diff::DiffHunkKind;
use zcv_settings::{SettingsStore, UserSettings};
use zcv_text::{ByteOffset, Edit, Line, TextRange, TransactionMetadata};

use super::{super::*, support::*};

fn diff_hunk_word_diffs(buffer: &mut MultiBuffer, cx: &mut Context<MultiBuffer>) -> Vec<WordDiffs> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.word_diffs)
        .collect()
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
    let lines = 12;
    let base = (0..lines)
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
            assert_eq!(
                full[0].1.word_diffs.len(),
                2 * lines * (1 + usize::from(expanded))
            );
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
    assert_eq!(full[0].1.word_diffs.len(), 4 * lines - 1);
    let first_line = full[0].1.hunk.range.start;
    let visible = snapshot.diff_hunks_in_lines(first_line..first_line + 1);
    let words = &visible[0].1.word_diffs;
    assert_eq!(words.len(), 1);
    assert_eq!(words[0].0, DiffHunkKind::Added);
    assert_eq!(&snapshot.text_bytes()[words[0].1.clone()], b"301");
}
