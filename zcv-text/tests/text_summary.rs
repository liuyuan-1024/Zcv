//! 增量按行宽度摘要：`Snapshot::text_summary_for_range` 必须与逐行扫描一致，并覆盖插入/删除行、跨行替换、结尾换行、换行规范化、undo/redo、大事务与派生快照。

use zcv_text::{
    Buffer, BufferConfig, ByteOffset, Edit, LargeTransactionPolicy, Snapshot, TextRange,
    TextSummary, TransactionMetadata,
};

fn range(start: usize, end: usize) -> TextRange {
    TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap()
}

fn buffer(text: &str) -> Buffer {
    Buffer::from_text(text.to_string(), BufferConfig::default()).unwrap()
}

fn replace(buf: &mut Buffer, start: usize, end: usize, text: &str) {
    buf.edit(
        [Edit::replace(range(start, end), text)],
        TransactionMetadata::default(),
    )
    .unwrap();
}

fn ascii_summary(
    len: usize,
    lines: usize,
    first_line_chars: usize,
    last_line_len: usize,
    longest_row: usize,
    longest_row_chars: usize,
) -> TextSummary {
    TextSummary {
        len,
        chars: len,
        len_utf16: len,
        lines,
        first_line_chars,
        last_line_len,
        last_line_chars: last_line_len,
        longest_row,
        longest_row_chars,
    }
}

/// 独立参考实现：直接扫描文本，按稳定语义计算多维摘要。
fn scan_summary(text: &str) -> TextSummary {
    let mut summary = TextSummary {
        len: text.len(),
        last_line_len: text
            .rsplit_once('\n')
            .map_or(text.len(), |(_, tail)| tail.len()),
        ..TextSummary::default()
    };
    for ch in text.chars() {
        summary.chars += 1;
        summary.len_utf16 += ch.len_utf16();
        if ch == '\n' {
            summary.lines += 1;
            summary.last_line_chars = 0;
        } else {
            summary.last_line_chars += 1;
        }
        if summary.lines == 0 {
            summary.first_line_chars = summary.last_line_chars;
        }
        if summary.last_line_chars > summary.longest_row_chars {
            summary.longest_row = summary.lines;
            summary.longest_row_chars = summary.last_line_chars;
        }
    }
    summary
}

fn char_boundaries(text: &str) -> Vec<usize> {
    let mut boundaries: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    boundaries.push(text.len());
    boundaries
}

fn snapshot_text(snapshot: &Snapshot) -> String {
    snapshot
        .slice_text(range(0, snapshot.len_bytes().get()))
        .unwrap()
        .as_str()
        .to_string()
}

/// 校验整段以及所有字符边界子区间的摘要都等于同文本的逐行扫描。
fn assert_summary_matches_scan(buffer: &Buffer, text: &str) {
    let snapshot = buffer.snapshot();
    assert_eq!(
        snapshot
            .text_summary_for_range(range(0, text.len()))
            .unwrap(),
        scan_summary(text)
    );
    let boundaries = char_boundaries(text);
    for &start in &boundaries {
        for &end in &boundaries {
            if end >= start {
                assert_eq!(
                    snapshot.text_summary_for_range(range(start, end)).unwrap(),
                    scan_summary(&text[start..end]),
                    "区间 {start}..{end}"
                );
            }
        }
    }
}

#[test]
fn text_summary_for_range_matches_zed_semantics() {
    let snapshot = buffer("ab\nefg\nhklm\nnopqrs\ntuvwxyz").snapshot();
    for (spec, expected) in [
        (0..2, ascii_summary(2, 0, 2, 2, 0, 2)),
        (1..3, ascii_summary(2, 1, 1, 0, 0, 1)),
        (1..12, ascii_summary(11, 3, 1, 0, 2, 4)),
        (0..20, ascii_summary(20, 4, 2, 1, 3, 6)),
        (0..22, ascii_summary(22, 4, 2, 3, 3, 6)),
        (7..22, ascii_summary(15, 2, 4, 3, 1, 6)),
    ] {
        assert_eq!(
            snapshot
                .text_summary_for_range(range(spec.start, spec.end))
                .unwrap(),
            expected,
            "区间 {spec:?}"
        );
    }
}

#[test]
fn targeted_edits_keep_summary_equal_to_scan() {
    let mut buf = buffer("alpha\nbravo\ncharlie\n");
    assert_summary_matches_scan(&buf, "alpha\nbravo\ncharlie\n");
    // 依次：行尾插空行、删整行、跨行合并、去末尾换行。
    for (start, end, text, expected) in [
        (5, 6, "\n\n", "alpha\n\nbravo\ncharlie\n"),
        (7, 13, "", "alpha\n\ncharlie\n"),
        (0, 7, "x\n", "x\ncharlie\n"),
        (9, 10, "", "x\ncharlie"),
    ] {
        replace(&mut buf, start, end, text);
        assert_eq!(snapshot_text(&buf.snapshot()), expected);
        assert_summary_matches_scan(&buf, expected);
    }
}

#[test]
fn trailing_newline_normalized_input_and_multibyte_summaries_are_stable() {
    for text in [
        "",
        "a",
        "a\n",
        "\n",
        "a\r\nb",
        "a\r\n",
        "\r\n",
        "\r\na\r\n\r\n",
        "中\n🙂\r\nb",
    ] {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let summary = buffer(text)
            .snapshot()
            .text_summary_for_range(range(0, normalized.len()))
            .unwrap();
        assert_eq!(summary, scan_summary(&normalized), "文本 {text:?}");
    }
}

#[test]
fn random_edits_keep_summary_equal_to_scan() {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_usize = |bound: usize| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((state >> 33) as usize) % bound.max(1)
    };
    let mut text = "ab\ncde\nf".to_string();
    let mut buf = buffer(&text);
    let replacements = ["", "\n", "\r\n", "x", "中", "ab\n", "\n\n", "hello", "🙂"];

    for _ in 0..250 {
        let boundaries = char_boundaries(&text);
        let si = next_usize(boundaries.len());
        let ei = si + next_usize(boundaries.len() - si);
        let (start, end) = (boundaries[si], boundaries[ei]);
        let mut repl = replacements[next_usize(replacements.len())];
        if text.len() >= 40 && repl.len() > end - start {
            repl = "";
        }
        if text.len() <= 6 && repl.is_empty() && start == end {
            repl = "z";
        }
        if start == end && repl.is_empty() {
            continue;
        }
        replace(&mut buf, start, end, repl);
        text.replace_range(start..end, &repl.replace("\r\n", "\n").replace('\r', "\n"));
        assert_summary_matches_scan(&buf, &text);
    }
}

#[test]
fn undo_redo_large_transaction_derived_snapshot_and_invalid_ranges() {
    // undo / redo
    let mut buf = buffer("ab\ncd");
    replace(&mut buf, 0, 1, "XY\n");
    assert_summary_matches_scan(&buf, &snapshot_text(&buf.snapshot()));
    replace(&mut buf, 3, 4, "");
    assert_summary_matches_scan(&buf, &snapshot_text(&buf.snapshot()));
    while buf.can_undo() {
        buf.undo().unwrap();
        assert_summary_matches_scan(&buf, &snapshot_text(&buf.snapshot()));
    }
    while buf.can_redo() {
        buf.redo().unwrap();
        assert_summary_matches_scan(&buf, &snapshot_text(&buf.snapshot()));
    }

    // 跳过历史的大事务仍推进摘要
    let mut config = BufferConfig::default();
    config.large_file.large_transaction_threshold_bytes = 4;
    config.large_file.large_transaction_policy = LargeTransactionPolicy::SkipHistory;
    let mut big = Buffer::from_text("a\nb\n".to_string(), config).unwrap();
    replace(&mut big, 0, 3, "wide\nline\n");
    assert!(!big.can_undo());
    let text = snapshot_text(&big.snapshot());
    assert_eq!(text, "wide\nline\n\n");
    assert_summary_matches_scan(&big, &text);

    // 派生快照与 fast_forward
    let mut derived_buf = buffer("one\ntwo\nthree");
    let edited = derived_buf
        .snapshot_with_edits([Edit::replace(range(4, 7), "2\n")])
        .unwrap();
    let derived_text = snapshot_text(edited.snapshot());
    assert_eq!(derived_text, "one\n2\n\nthree");
    assert_eq!(
        edited
            .snapshot()
            .text_summary_for_range(range(0, derived_text.len()))
            .unwrap(),
        scan_summary(&derived_text)
    );
    assert_eq!(
        derived_buf
            .snapshot()
            .text_summary_for_range(range(0, 13))
            .unwrap(),
        scan_summary("one\ntwo\nthree")
    );
    derived_buf.fast_forward(edited).unwrap();
    assert_eq!(snapshot_text(&derived_buf.snapshot()), derived_text);
    assert_summary_matches_scan(&derived_buf, &derived_text);

    // 越界与非字符边界拒绝（'中' 占字节 1..4）
    let snap = buffer("a中b").snapshot();
    assert!(snap.text_summary_for_range(range(0, 99)).is_err());
    assert!(snap.text_summary_for_range(range(0, 2)).is_err());
}

#[test]
fn last_line_bytes_and_summary_associativity() {
    assert_eq!(TextSummary::newline(), scan_summary("\n"));
    for text in ["", "abc", "中🦀", "a\n中🦀", "中\n\nabc\n"] {
        assert_summary_matches_scan(&buffer(text), text);
        for i in char_boundaries(text) {
            for j in char_boundaries(&text[i..]) {
                let (a, rest) = text.split_at(i);
                let (b, c) = rest.split_at(j);
                let [a, b, c] = [a, b, c].map(TextSummary::from);
                assert_eq!((a + b) + c, a + (b + c));
                assert_eq!(a + (b + c), scan_summary(text));
            }
        }
    }
}
