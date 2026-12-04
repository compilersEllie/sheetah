//! Pure note navigation helpers: fuzzy quick-switch matching and full-text body search.
//!
//! Frontends own the overlay and key mapping; the ranking and snippet rules live here so the
//! GPUI shell and any future TUI share one implementation.

use crate::note::{NoteId, NoteSummary, ParsedNote};

/// One row in the quick switcher or full-text search overlay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchHit {
    pub id: NoteId,
    pub title: String,
    /// Secondary text: matching aliases for quick switch, a body snippet for full-text search.
    pub detail: String,
    /// 1-based line of the match for full-text search; `0` when the hit has no line.
    pub line: usize,
}

/// Characters of context kept on each side of a full-text match.
const SNIPPET_CONTEXT: usize = 32;

/// Score how well `query` matches `candidate` as a case-insensitive subsequence.
///
/// Higher is better; `None` means `candidate` cannot satisfy `query`. An empty query matches
/// everything with score `0`, which keeps the quick switcher showing the full list before typing.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let query: Vec<char> = query.chars().collect();
    let candidate: Vec<char> = candidate.chars().collect();
    let mut matched = 0usize;
    let mut score = 0i32;
    let mut previous: Option<usize> = None;
    for (index, character) in candidate.iter().enumerate() {
        if matched == query.len() {
            break;
        }
        if !character.eq_ignore_ascii_case(&query[matched]) {
            continue;
        }
        if previous == Some(index.saturating_sub(1)) {
            score += 8; // contiguous run
        } else {
            score += 1;
        }
        let boundary = index == 0
            || !candidate[index - 1].is_alphanumeric()
            || (candidate[index - 1].is_lowercase() && character.is_uppercase());
        if boundary {
            score += 6;
        }
        previous = Some(index);
        matched += 1;
    }
    (matched == query.len()).then_some(score)
}

/// Quick-switcher rows for `query`, ranked by the best match against a note's title, aliases, or
/// id. An empty query lists every note.
pub fn quick_switch_hits(query: &str, notes: &[NoteSummary]) -> Vec<SearchHit> {
    let query = query.trim();
    let mut scored: Vec<(i32, &NoteSummary)> = notes
        .iter()
        .filter_map(|note| best_score(query, note).map(|score| (score, note)))
        .collect();
    scored.sort_by(|(left_score, left), (right_score, right)| {
        right_score
            .cmp(left_score)
            .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
            .then_with(|| left.id.cmp(&right.id))
    });
    scored
        .into_iter()
        .map(|(_, note)| SearchHit {
            id: note.id.clone(),
            title: note.title.clone(),
            detail: note_detail(note),
            line: 0,
        })
        .collect()
}

/// Full-text rows for `query`, one per note whose body contains the text. An empty query returns
/// no rows so the overlay does not dump every note body.
pub fn body_search_hits(query: &str, notes: &[ParsedNote]) -> Vec<SearchHit> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = query.chars().collect();
    let mut hits: Vec<SearchHit> = Vec::new();
    for note in notes {
        let body: Vec<char> = note.body.chars().collect();
        let Some(start) = find_ignore_ascii_case(&body, &needle) else {
            continue;
        };
        let end = start + needle.len();
        let line = body[..start]
            .iter()
            .filter(|character| **character == '\n')
            .count()
            + 1;
        hits.push(SearchHit {
            id: note.id.clone(),
            title: note.summary().title,
            detail: snippet_around(&body, start, end),
            line,
        });
    }
    hits.sort_by(|left, right| {
        left.title
            .to_lowercase()
            .cmp(&right.title.to_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    hits
}

fn best_score(query: &str, note: &NoteSummary) -> Option<i32> {
    let mut best = fuzzy_score(query, &note.title);
    for candidate in note
        .aliases
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(note.id.as_str()))
    {
        if let Some(score) = fuzzy_score(query, candidate) {
            best = Some(best.map_or(score, |current| current.max(score)));
        }
    }
    best
}

fn note_detail(note: &NoteSummary) -> String {
    if !note.aliases.is_empty() {
        note.aliases.join(", ")
    } else {
        note.tags
            .iter()
            .map(|tag| format!("#{tag}"))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn find_ignore_ascii_case(haystack: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > haystack.len() {
        return None;
    }
    (0..=haystack.len() - needle.len()).find(|&start| {
        haystack[start..start + needle.len()]
            .iter()
            .zip(needle)
            .all(|(hay, needle)| hay.eq_ignore_ascii_case(needle))
    })
}

fn snippet_around(body: &[char], start: usize, end: usize) -> String {
    let from = start.saturating_sub(SNIPPET_CONTEXT);
    let to = (end + SNIPPET_CONTEXT).min(body.len());
    let text: String = body[from..to]
        .iter()
        .map(|character| match character {
            '\n' | '\r' | '\t' => ' ',
            character => *character,
        })
        .collect();
    let mut snippet = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if from > 0 {
        snippet.insert_str(0, "… ");
    }
    if to < body.len() {
        snippet.push_str(" …");
    }
    snippet
}
