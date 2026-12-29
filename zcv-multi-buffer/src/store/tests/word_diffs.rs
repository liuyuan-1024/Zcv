use gpui::{AppContext as _, Context, TestAppContext};

use zcv_buffer_diff::DiffHunkKind;
use zcv_text::Line;

use super::{super::*, support::*};

fn diff_hunk_word_diffs(buffer: &mut MultiBuffer, cx: &mut Context<MultiBuffer>) -> Vec<WordDiffs> {
    resolved_hunks(buffer, cx)
        .into_iter()
        .map(|(_, resolved)| resolved.word_diffs)
        .collect()
}

/// 新增块无旧侧内容，整行背景由展开策略默认值决定；展开修改块词级范围落在组合坐标且跟随 working 编辑。
#[gpui::test]
fn word_diffs_cover_expansion_policy_composite_coords_and_live_tracking(cx: &mut TestAppContext) {
    init_settings(cx);
    // 1. 纯新增 hunk 展开状态跟随默认策略（普通文档默认折叠，差异视图默认展开）。
    let (_, added) = singleton_with_diff("src/a.rs", "a\nb\nc\n", "a\nc\n", false, cx);
    assert_eq!(added.update(cx, |b, cx| diff_hunks(b, cx).len()), 1);
    assert_eq!(added.update(cx, diff_hunk_expanded), vec![false]);
    added.update(cx, |b, cx| b.set_diff_hunks_expanded_by_default(true, cx));
    assert_eq!(added.update(cx, diff_hunk_expanded), vec![true]);

    // 2. 展开的修改块词级范围分别指向 base 与 working 变化词。
    let (source, combined) =
        singleton_with_diff("src/a.rs", "let x = 2;\n", "let x = 1;\n", true, cx);
    let text = snapshot_text(&combined, cx);
    let word_diffs = combined.update(cx, diff_hunk_word_diffs);
    assert_eq!(word_diffs.len(), 1);
    let diffs = &word_diffs[0];
    assert_eq!(diffs.len(), 2);
    assert_eq!(diffs[0].0, DiffHunkKind::Deleted);
    assert_eq!(&text[diffs[0].1.clone()], "1");
    assert_eq!(diffs[1].0, DiffHunkKind::Added);
    assert_eq!(&text[diffs[1].1.clone()], "2");

    // 3. 在词级范围前插入文本且后台 diff 尚未重算时，词级 Anchor 仍按当前 working 快照解析。
    insert_source(&source, 0, "AB", cx);
    let text = snapshot_text(&combined, cx);
    let word_diffs = combined.update(cx, diff_hunk_word_diffs);
    let added = word_diffs
        .iter()
        .flatten()
        .find(|(kind, _)| *kind == DiffHunkKind::Added)
        .expect("应有新增词级范围");
    assert_eq!(&text[added.1.clone()], "2");
}

/// 逐行视口只返回相交的词级范围；展开状态、源版本推进及词级退化为空均保持正确筛选。
#[gpui::test]
fn visible_word_diffs_match_the_current_full_projection(cx: &mut TestAppContext) {
    init_settings(cx);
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
        combined.update(cx, |b, cx| {
            b.set_diff_hunks_expanded_by_default(expanded, cx)
        });
        for edited in [false, true] {
            if edited {
                insert_source(&source, 0, "前 ", cx);
            }
            let snapshot = snapshot_of(&combined, cx);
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
                let expected: Vec<_> = full[0]
                    .1
                    .word_diffs
                    .iter()
                    .filter(|(_, range)| range.start < end && start < range.end)
                    .cloned()
                    .collect();
                let visible = snapshot.diff_hunks_in_lines(line..line + 1);
                let actual: Vec<_> = visible
                    .iter()
                    .flat_map(|(_, hunk)| hunk.word_diffs.clone())
                    .collect();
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

    // 删除旧词级范围使其退化为空后，不得进入可见高亮。
    let first_word = 2 * "前 ".len() + "let item_0 = ".len();
    replace_source(&source, first_word..first_word + 3, "", cx);
    let snapshot = snapshot_of(&combined, cx);
    let full = snapshot.resolved_diff_hunks();
    assert_eq!(full[0].1.word_diffs.len(), 4 * lines - 1);
    let first_line = full[0].1.hunk.range.start;
    let visible = snapshot.diff_hunks_in_lines(first_line..first_line + 1);
    let words = &visible[0].1.word_diffs;
    assert_eq!(words.len(), 1);
    assert_eq!(words[0].0, DiffHunkKind::Added);
    assert_eq!(&snapshot.text_bytes()[words[0].1.clone()], b"301");
}
