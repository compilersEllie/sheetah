use crate::note::{NoteId, NoteSummary, NoteUid, parse_note};
use crate::note_search::{
    SearchHit, body_hits_from_index, body_search_hits, fuzzy_score, indexed_body_search_hits,
    quick_switch_hits, unified_search_hits,
};
use crate::search_index::{SearchQuery, TextSearchIndex};

fn note(id: &str, title: &str, tags: &[&str], aliases: &[&str]) -> NoteSummary {
    NoteSummary {
        id: note_id(id),
        title: title.to_owned(),
        tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        aliases: aliases.iter().map(|alias| (*alias).to_owned()).collect(),
    }
}

/// Deterministic identity for fixtures: the same name always yields the same uid, so seeded
/// notes and assertions about them construct equal ids.
fn note_id(name: &str) -> NoteId {
    let mut hash: u128 = 0xcbf2_9ce4_8422_2325;
    let slug = name.trim().to_lowercase();

    let slug = slug.strip_suffix(".md").unwrap_or(&slug).replace(' ', "-");

    for byte in slug.bytes() {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    NoteId::new(NoteUid::from_u128(hash | 1), name).expect("test note name should be valid")
}

#[test]
fn fuzzy_score_matches_subsequences_and_rejects_misses() {
    assert_eq!(fuzzy_score("", "Spring Trip"), Some(0));
    assert!(fuzzy_score("spring", "Spring Trip").is_some());
    assert!(fuzzy_score("sprtr", "Spring Trip").is_some());
    assert!(fuzzy_score("xyz", "Spring Trip").is_none());
    assert!(fuzzy_score("trip", "Spring").is_none());
}

#[test]
fn fuzzy_score_prefers_contiguous_prefixes() {
    let prefix = fuzzy_score("pack", "Packing").unwrap();
    let scattered = fuzzy_score("pack", "Paper tack").unwrap();
    assert!(prefix > scattered);
}

#[test]
fn quick_switch_matches_titles_aliases_and_ids() {
    let notes = vec![
        note("spring-trip", "Spring Trip", &["travel"], &["Falls"]),
        note("packing", "Packing", &["travel"], &[]),
    ];

    let by_title = quick_switch_hits("pack", &notes);
    assert_eq!(by_title.len(), 1);
    assert_eq!(by_title[0].id, note_id("packing"));
    assert_eq!(by_title[0].detail, "#travel");

    let by_alias = quick_switch_hits("falls", &notes);
    assert_eq!(by_alias.len(), 1);
    assert_eq!(by_alias[0].id, note_id("spring-trip"));
    assert_eq!(by_alias[0].detail, "Falls");

    let by_id = quick_switch_hits("spring-trip", &notes);
    assert_eq!(by_id.len(), 1);
    assert_eq!(by_id[0].id, note_id("spring-trip"));
}

#[test]
fn quick_switch_empty_query_lists_every_note() {
    let notes = vec![
        note("spring-trip", "Spring Trip", &[], &[]),
        note("packing", "Packing", &[], &[]),
    ];

    let hits = quick_switch_hits("", &notes);
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].title, "Packing");
    assert_eq!(hits[1].title, "Spring Trip");
    assert_eq!(hits[0].line, 0);
}

#[test]
fn quick_switch_matches_tags() {
    let notes = vec![
        note("spring-trip", "Spring Trip", &["travel"], &[]),
        note("packing", "Packing", &["home"], &[]),
    ];

    let hits = quick_switch_hits("travel", &notes);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, note_id("spring-trip"));
}

#[test]
fn unified_search_merges_fuzzy_rank_with_body_hits() {
    let notes = vec![
        note("spring-trip", "Spring Trip", &["travel"], &["Falls"]),
        note("packing", "Packing", &[], &[]),
    ];
    // Both notes match "trip" in the body; Packing matches nowhere else.
    let body_hits = vec![
        SearchHit {
            id: note_id("packing"),
            title: "Packing".to_owned(),
            detail: "See [[Trip]]".to_owned(),
            line: 1,
        },
        SearchHit {
            id: note_id("spring-trip"),
            title: "Spring Trip".to_owned(),
            detail: "…the falls on this trip…".to_owned(),
            line: 3,
        },
    ];

    let merged = unified_search_hits("trip", &notes, &body_hits);
    assert_eq!(merged.len(), 2, "each note appears once");
    // Fuzzy rank first, with the body snippet substituted for the alias detail.
    assert_eq!(merged[0].id, note_id("spring-trip"));
    assert_eq!(merged[0].detail, "…the falls on this trip…");
    assert_eq!(merged[0].line, 3);
    // Body-only hits follow in title order.
    assert_eq!(merged[1].id, note_id("packing"));
}

#[test]
fn body_hits_from_index_maps_positions_to_summaries() {
    let notes = vec![
        note("spring-trip", "Spring Trip", &[], &[]),
        note("packing", "Packing", &[], &[]),
    ];
    let mut index = TextSearchIndex::new();
    index.add(0, "Tents by the falls.");
    index.add(1, "Packing list.");

    let hits = body_hits_from_index(&SearchQuery::Literal("falls".to_owned()), &notes, &index);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, note_id("spring-trip"));
    assert_eq!(hits[0].line, 1);
}

#[test]
fn quick_switch_ranks_prefix_matches_first() {
    let notes = vec![
        note("camping", "Camping", &[], &[]),
        note("packing", "Packing", &[], &[]),
    ];

    let hits = quick_switch_hits("pack", &notes);
    assert_eq!(hits[0].title, "Packing");
}

#[test]
fn body_search_finds_case_insensitive_text_with_snippet_and_line() {
    let note = parse_note(
        "spring-trip",
        "---\ntitle: Spring Trip\n---\n\nline one\nTent and SLEEPING bag\nline three\n",
    )
    .unwrap();

    let hits = body_search_hits("sleeping", std::slice::from_ref(&note));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, note.id);
    assert_eq!(hits[0].title, "Spring Trip");
    assert_eq!(hits[0].line, 2);
    assert!(hits[0].detail.contains("SLEEPING"));
    assert!(hits[0].detail.contains("Tent"));
}

#[test]
fn body_search_ignores_empty_queries_and_notes_without_matches() {
    let note = parse_note("trip", "Packing list.\n").unwrap();

    assert!(body_search_hits("", std::slice::from_ref(&note)).is_empty());
    assert!(body_search_hits("   ", std::slice::from_ref(&note)).is_empty());
    assert!(body_search_hits("glacier", &[note]).is_empty());
}

#[test]
fn body_search_returns_one_row_per_note() {
    let note = parse_note("trip", "Tent first.\nAnother tent later.\n").unwrap();

    let hits = body_search_hits("tent", &[note]);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 1);
}

#[test]
fn indexed_body_search_supports_regex_and_rejects_invalid_patterns() {
    let note = parse_note(
        "trip",
        "---\ntitle: Trip\n---\n\nfirst line\nTent 42 and tent 7\n",
    )
    .unwrap();

    let hits = indexed_body_search_hits(
        &SearchQuery::Regex("tent \\d+".to_string()),
        std::slice::from_ref(&note),
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].line, 2);
    assert!(hits[0].detail.contains("42"));

    // Case-sensitive as written; an invalid pattern matches nothing.
    assert!(
        indexed_body_search_hits(
            &SearchQuery::Regex("TENT".to_string()),
            std::slice::from_ref(&note)
        )
        .is_empty()
    );
    assert!(indexed_body_search_hits(&SearchQuery::Regex("(".to_string()), &[note]).is_empty());
}

#[test]
fn body_search_snippets_truncate_long_bodies() {
    let mut source = String::from("start ");
    source.push_str(&"x".repeat(80));
    source.push_str(" needle ");
    source.push_str(&"y".repeat(80));
    let note = parse_note("long", &source).unwrap();

    let hits = body_search_hits("needle", &[note]);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].detail.starts_with('…'));
    assert!(hits[0].detail.ends_with('…'));
    assert!(hits[0].detail.contains("needle"));
}
