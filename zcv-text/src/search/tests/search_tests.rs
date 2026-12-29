use crate::{
    Buffer, BufferConfig, ByteOffset, Edit, Snapshot, TextRange, TransactionMetadata,
    WordBoundaryPolicy,
};

use super::*;

fn buffer(text: &str) -> Buffer {
    Buffer::from_text(text.to_string(), BufferConfig::default()).unwrap()
}

fn range(start: usize, end: usize) -> TextRange {
    TextRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap()
}

fn query(text: &str, case_sensitive: bool, whole_word: bool, regex: bool) -> SearchQuery {
    SearchQuery {
        query: text.to_string(),
        case_sensitive,
        whole_word,
        regex,
    }
}

fn search_regex(
    snapshot: &Snapshot,
    pattern: &str,
    options: RegexSearchOptions,
) -> Result<RegexSearchResult, SearchError> {
    let regex = build_bytes_regex(pattern, options)?;
    search_regex_streaming_with_regex(snapshot, snapshot.version(), pattern, &regex, options)
}

#[test]
fn unified_search_query_dispatches_literal_regex_whole_word_and_empty_error() {
    let policy = WordBoundaryPolicy::default();
    let snap = buffer("Cat catalog cat c42").snapshot();

    let literal = query("cat", false, true, false)
        .prepare()
        .unwrap()
        .search(&snap, policy)
        .unwrap();
    assert!(matches!(literal, SearchQueryResult::Literal(_)));
    assert_eq!(
        literal.ranges().collect::<Vec<_>>(),
        vec![range(0, 3), range(12, 15)]
    );

    let regex = query(r"c\d+", false, false, true)
        .prepare()
        .unwrap()
        .search(&snap, policy)
        .unwrap();
    assert!(matches!(regex, SearchQueryResult::Regex(_)));
    assert_eq!(regex.ranges().collect::<Vec<_>>(), vec![range(16, 19)]);

    let whole = query("foo", false, true, false)
        .prepare()
        .unwrap()
        .search(&buffer("foo food foo_bar foo").snapshot(), policy)
        .unwrap();
    assert_eq!(
        whole.ranges().collect::<Vec<_>>(),
        vec![range(0, 3), range(17, 20)]
    );

    assert!(matches!(
        SearchQuery::default().prepare(),
        Err(SearchError::EmptyQuery)
    ));
}

#[test]
fn literal_search_versioning_options_and_stale_refresh() {
    let policy = WordBoundaryPolicy::default();
    let buf = buffer("Alpha alpha ALPHA");
    let snap = buf.snapshot();
    let result = search_in_text(
        &snap,
        snap.version(),
        policy,
        "alpha",
        SearchOptions {
            range: Some(range(0, 11)),
            case_sensitive: false,
            whole_word: false,
        },
    )
    .unwrap();
    assert_eq!((result.version(), result.query()), (buf.version(), "alpha"));
    assert_eq!(
        result.ranges().collect::<Vec<_>>(),
        vec![range(0, 5), range(6, 11)]
    );
    assert_eq!(result.match_at(1).unwrap().ordinal, 1);
    assert!(!result.is_stale(buf.version()));

    // 编辑后旧结果过期，重新搜索得到新版本坐标。
    let mut buf = buffer("aa bb aa");
    let snap = buf.snapshot();
    let old = search_in_text(&snap, snap.version(), policy, "aa", SearchOptions::new()).unwrap();
    assert_eq!(
        old.ranges().collect::<Vec<_>>(),
        vec![range(0, 2), range(6, 8)]
    );

    buf.edit([Edit::delete(range(0, 2))], TransactionMetadata::default())
        .unwrap();
    let snap = buf.snapshot();
    assert!(old.is_stale(snap.version()));
    let refreshed =
        search_in_text(&snap, snap.version(), policy, "aa", SearchOptions::new()).unwrap();
    assert_eq!(refreshed.version(), buf.version());
    assert_eq!(refreshed.ranges().collect::<Vec<_>>(), vec![range(4, 6)]);
}

#[test]
fn regex_search_options_invalid_pattern_and_capture_replacement() {
    let snap = buffer("a1\nb22\nc333").snapshot();
    let opts = RegexSearchOptions {
        multi_line: true,
        ..RegexSearchOptions::new()
    };
    let result = search_regex(&snap, r"(?m)^[a-z]\d+", opts).unwrap();
    assert_eq!(result.ranges().count(), 3);
    assert_eq!(
        result.ranges().collect::<Vec<_>>(),
        vec![range(0, 2), range(3, 6), range(7, 11)]
    );
    assert!(matches!(
        build_bytes_regex("(", RegexSearchOptions::new()).unwrap_err(),
        SearchError::InvalidRegex { .. }
    ));

    // 正则捕获组替换。
    let mut buf = buffer("one=1 two=22");
    let snap = buf.snapshot();
    let result = search_regex(&snap, r"([a-z]+)=(\d+)", RegexSearchOptions::new()).unwrap();
    let edits: Vec<_> = regex_replacements_in_text(&snap, &result, "$1($2)")
        .unwrap()
        .map(|edit| {
            let (r, repl) = edit.unwrap();
            Edit::replace(r, repl)
        })
        .collect();
    buf.edit(edits, TransactionMetadata::default()).unwrap();
    let snap = buf.snapshot();
    assert_eq!(
        snap.slice_byte_range(ByteOffset::ZERO, buf.len_bytes())
            .unwrap()
            .as_str(),
        "one(1) two(22)"
    );
}

#[test]
fn regex_search_should_not_reject_haystacks_beyond_the_old_8mib_cap() {
    // 旧版有 8 MiB 硬限；放开后应正常完成物化与匹配。
    let chunk = "alpha bravo charlie\n";
    let text = chunk.repeat((10 * 1024 * 1024) / chunk.len() + 1);
    let snap = buffer(&text).snapshot();
    let result = search_regex(&snap, "bravo", RegexSearchOptions::new()).unwrap();
    let expected_hits = text.matches("bravo").count();
    assert_eq!(result.ranges().count(), expected_hits);
    assert!(expected_hits > (8 * 1024 * 1024) / chunk.len());
}

#[test]
fn prepared_query_is_match_str_and_escape_regex_literal() {
    let policy = WordBoundaryPolicy::default();
    let escaped = SearchQuery::escape_regex_literal("a.b+c*(d)?[e]");
    for (q, matches, non_matches) in [
        (
            query("fix", false, true, false),
            &["FIX: crash on startup"][..],
            &["prefix suffix", "fix_up"][..],
        ),
        (
            query("Fix", true, true, false),
            &["Fix: issue"][..],
            &["fix: issue"][..],
        ),
        (
            query(r"issue #\d+", false, false, true),
            &["Close ISSUE #42"][..],
            &["Close issue #abc"][..],
        ),
        (
            query(&escaped, true, false, true),
            &["prefix a.b+c*(d)?[e] suffix"][..],
            &["prefix axb+c*(d)?[e] suffix"][..],
        ),
    ] {
        let prepared = q.prepare().unwrap();
        for text in matches {
            assert!(prepared.is_match_str(text, policy), "{text:?} 应匹配");
        }
        for text in non_matches {
            assert!(!prepared.is_match_str(text, policy), "{text:?} 不应匹配");
        }
    }
}
