use super::*;

#[test]
fn matches_ordered_unicode_subsequences_without_fabricating_a_match() {
    let mut matcher = Matcher::new("数模").unwrap();
    assert!(matcher.score("数据模型").is_some());
    assert!(matcher.score("模型数据").is_none());
    assert!(matcher.score("数据").is_none());
}

#[test]
fn exact_prefix_and_contiguous_matches_outrank_scattered_matches() {
    let mut matcher = Matcher::new("search").unwrap();
    let exact = matcher.score("search").unwrap();
    let prefix = matcher.score("search_panel").unwrap();
    let substring = matcher.score("global_search").unwrap();
    let scattered = matcher.score("some-example-archive").unwrap();
    assert!(exact > prefix);
    assert!(prefix > substring);
    assert!(substring > scattered);
}

#[test]
fn word_boundaries_and_contiguous_runs_improve_scattered_match_quality() {
    let mut matcher = Matcher::new("gsc").unwrap();
    let boundaries = matcher.score("g_s_c").unwrap();
    let scattered = matcher.score("gxxsxxc").unwrap();
    assert!(boundaries > scattered);
}

#[test]
fn case_does_not_reject_a_candidate() {
    let mut matcher = Matcher::new("Bld").unwrap();
    assert!(matcher.score("build").is_some());
    assert!(matcher.score("Build").is_some());
}

#[test]
fn primary_field_wins_when_scores_are_equal() {
    let mut matcher = Matcher::new("src").unwrap();
    let name = matcher.score_fields("src", "nested/src").unwrap();
    let path = matcher.score_fields("other", "src").unwrap();
    assert!(name > path);
}

#[test]
fn match_positions_tracks_prefix_substring_and_fuzzy_boundaries() {
    let mut exact = Matcher::new("中A").unwrap();
    assert_eq!(exact.match_positions("中a"), [0, 1]);
    assert_eq!(exact.score("中a").unwrap().class, 3);
    assert!(exact.match_positions("中").is_empty());
    assert!(exact.score("中").is_none());

    let prefix = Matcher::new("qui").unwrap();
    assert_eq!(prefix.match_positions("quick_access.rs"), vec![0, 1, 2]);

    let substring = Matcher::new("acc").unwrap();
    assert_eq!(substring.match_positions("quick_access.rs"), vec![6, 7, 8]);

    let fuzzy = Matcher::new("qa").unwrap();
    assert_eq!(fuzzy.match_positions("quick_access.rs"), vec![0, 6]);

    let miss = Matcher::new("xyz").unwrap();
    assert!(miss.match_positions("quick_access.rs").is_empty());
}

#[test]
fn ranking_preserves_ties_and_skips_scoring_blank_queries() {
    let items = ["abc", "xyz", "ab", "abc"];
    assert_eq!(
        Matcher::rank_indices("ab", &items, |m, s| m.score(s)),
        [2, 0, 3]
    );
    assert_eq!(
        Matcher::rank_indices("  ", &items, |_, _| unreachable!()),
        [0, 1, 2, 3]
    );
    assert_eq!(
        Matcher::rank_indices("xy", &items, |m, s| m.score_fields("name", s)),
        [1]
    );
}

#[test]
fn scores_and_highlights_agree_across_contiguous_and_scattered_matches() {
    for query in ["a", "ab", "Aa", "aB中", "aba"] {
        let mut matcher = Matcher::new(query).unwrap();
        for mut code in 0..5usize.pow(5) {
            let candidate: String = (0..5)
                .map(|_| {
                    let c = ['a', 'A', 'b', '_', '中'][code % 5];
                    code /= 5;
                    c
                })
                .collect();
            let chars: Vec<_> = candidate.chars().collect();
            let mut remaining = chars.iter().copied().map(lowercase);
            let matches = matcher
                .query
                .iter()
                .all(|wanted| remaining.any(|c| c == *wanted));
            let score = matcher.score(&candidate);
            let positions = matcher.match_positions(&candidate);
            assert_eq!(score.is_some(), matches, "{query} / {candidate}");
            assert_eq!(!positions.is_empty(), matches, "{query} / {candidate}");
            let Some(score) = score else { continue };
            assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
            assert_eq!(
                positions
                    .iter()
                    .map(|&i| lowercase(chars[i]))
                    .collect::<Vec<_>>(),
                matcher.query
            );
            let start = positions[0];
            if positions.last().unwrap() - start + 1 == positions.len() {
                let expected = if start == 0 {
                    (2, -5)
                } else {
                    (1, -4 * start as i64 - 5)
                };
                assert_eq!((score.class, score.quality), expected);
            } else {
                let mut quality = -2 * start as i64 - chars.len() as i64;
                for (index, &pos) in positions.iter().enumerate() {
                    quality += char_bonus(&chars, pos, matcher.raw_query[index]);
                    if index > 0 {
                        let gap = pos - positions[index - 1] - 1;
                        quality += if gap == 0 { 8 } else { -(gap as i64) };
                    }
                }
                assert_eq!(
                    (score.class, score.quality),
                    (0, quality),
                    "{query} / {candidate}"
                );
            }
        }
    }
}
