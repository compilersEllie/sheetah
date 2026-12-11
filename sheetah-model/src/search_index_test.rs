//! Tests for the trigram text index and its regex narrowing.

use crate::search_index::{SearchQuery, TextSearchIndex, parse_search_query, required_literal};

fn index() -> TextSearchIndex {
    let mut index = TextSearchIndex::new();
    index.add(1, "The quick brown fox");
    index.add(2, "jumped over the lazy dog");
    index.add(3, "FOX hunting at dawn");
    index.add(4, "nothing relevant here");
    index
}

#[test]
fn literal_search_is_case_insensitive_and_via_trigrams() {
    let index = index();
    assert_eq!(index.find_literal("fox"), vec![1, 3]);
    assert_eq!(index.find_literal("QUICK"), vec![1]);
    assert_eq!(index.find_literal("absent"), Vec::<u64>::new());
}

#[test]
fn short_literal_queries_scan() {
    let index = index();
    assert_eq!(index.find_literal("ox"), vec![1, 3]);
    assert_eq!(index.find_literal(""), vec![1, 2, 3, 4]);
}

#[test]
fn replace_and_remove_keep_postings_honest() {
    let mut index = index();
    index.add(1, "replaced entirely");
    assert_eq!(index.find_literal("quick"), Vec::<u64>::new());
    assert_eq!(index.find_literal("replaced"), vec![1]);

    index.remove(3);
    assert_eq!(index.find_literal("fox"), Vec::<u64>::new());
    assert_eq!(index.find_literal("hunting"), Vec::<u64>::new());
    assert_eq!(index.find_literal("replaced"), vec![1]);
}

#[test]
fn regex_search_matches_and_reports_invalid_patterns() {
    let index = index();
    assert_eq!(index.find_regex("fox|dog").unwrap(), vec![1, 2]);
    assert_eq!(index.find_regex("^jumped").unwrap(), vec![2]);
    assert!(index.find_regex("([").is_err());
}

#[test]
fn regex_narrowing_never_loses_matches() {
    // The longest literal-looking run is not required (alternation): matches
    // on the other branch must still be found.
    let mut index = TextSearchIndex::new();
    index.add(1, "xx barbaz yy");
    index.add(2, "xx foobar yy");
    assert_eq!(required_literal("foo|barbaz"), None);
    assert_eq!(index.find_regex("foo|barbaz").unwrap(), vec![1, 2]);

    // A mandatory literal after a repetition still narrows correctly.
    assert_eq!(required_literal("ab*c"), None);
    assert_eq!(
        required_literal("zzz[0-9]+needle").as_deref(),
        Some("needle")
    );
    let mut index = TextSearchIndex::new();
    index.add(1, "zzz9needle");
    index.add(2, "zzz needle elsewhere");
    assert_eq!(index.find_regex("zzz[0-9]+needle").unwrap(), vec![1]);
}

#[test]
fn parse_search_query_recognises_slash_regex() {
    assert_eq!(
        parse_search_query("  plain text "),
        SearchQuery::Literal("plain text".to_string())
    );
    assert_eq!(
        parse_search_query("/a+b.*/"),
        SearchQuery::Regex("a+b.*".to_string())
    );
    assert_eq!(
        parse_search_query("/"),
        SearchQuery::Literal("/".to_string())
    );
    assert_eq!(parse_search_query("//"), SearchQuery::Regex(String::new()));
}

#[test]
fn find_dispatches_on_query_kind() {
    let index = index();
    assert_eq!(
        index
            .find(&SearchQuery::Literal("dog".to_string()))
            .unwrap(),
        vec![2]
    );
    assert_eq!(
        index.find(&SearchQuery::Regex("d.g".to_string())).unwrap(),
        vec![2]
    );
}
