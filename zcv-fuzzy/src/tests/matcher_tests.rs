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
    let prefix = Matcher::new("qui").unwrap();
    assert_eq!(prefix.match_positions("quick_access.rs"), vec![0, 1, 2]);

    let substring = Matcher::new("acc").unwrap();
    assert_eq!(substring.match_positions("quick_access.rs"), vec![6, 7, 8]);

    let fuzzy = Matcher::new("qa").unwrap();
    assert_eq!(fuzzy.match_positions("quick_access.rs"), vec![0, 6]);

    let miss = Matcher::new("xyz").unwrap();
    assert!(miss.match_positions("quick_access.rs").is_empty());
}
