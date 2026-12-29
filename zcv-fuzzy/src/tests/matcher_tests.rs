use super::*;

#[test]
fn scoring_ranking_and_match_positions() {
    // 有序 Unicode 子序列匹配，不编造乱序或残缺匹配。
    let mut unicode = Matcher::new("数模").unwrap();
    assert!(unicode.score("数据模型").is_some());
    assert!(unicode.score("模型数据").is_none());
    assert!(unicode.score("数据").is_none());

    // 精确 > 前缀 > 子串 > 离散；词边界优于普通离散；大小写不拒配；主字段同分优先。
    let mut search = Matcher::new("search").unwrap();
    let scores = [
        "search",
        "search_panel",
        "global_search",
        "some-example-archive",
    ]
    .map(|candidate| search.score(candidate).unwrap());
    assert!(scores.windows(2).all(|pair| pair[0] > pair[1]));

    let mut boundary = Matcher::new("gsc").unwrap();
    assert!(boundary.score("g_s_c").unwrap() > boundary.score("gxxsxxc").unwrap());

    let mut case_matcher = Matcher::new("Bld").unwrap();
    assert!(case_matcher.score("build").is_some());
    assert!(case_matcher.score("Build").is_some());

    let mut field_matcher = Matcher::new("src").unwrap();
    assert!(
        field_matcher.score_fields("src", "nested/src").unwrap()
            > field_matcher.score_fields("other", "src").unwrap()
    );

    // 精确、前缀、子串、模糊及未命中的高亮位置。
    let mut exact = Matcher::new("中A").unwrap();
    assert_eq!(exact.match_positions("中a"), [0, 1]);
    assert_eq!(exact.score("中a").unwrap().class, 3);
    assert!(exact.match_positions("中").is_empty());
    assert!(exact.score("中").is_none());
    for (query, expected) in [
        ("qui", &[0, 1, 2][..]),
        ("acc", &[6, 7, 8][..]),
        ("qa", &[0, 6][..]),
        ("xyz", &[][..]),
    ] {
        assert_eq!(
            Matcher::new(query)
                .unwrap()
                .match_positions("quick_access.rs"),
            expected
        );
    }

    // 排序保持并列顺序，空白查询跳过打分。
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
