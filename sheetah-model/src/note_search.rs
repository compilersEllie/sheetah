//! Pure note navigation helpers: fuzzy quick-switch matching and full-text body search.
//!
//! Frontends own the overlay and key mapping; the ranking and snippet rules live here so the
//! GPUI shell and any future TUI share one implementation.

#[cfg(test)]
use crate::note::ParsedNote;
use crate::note::{NoteId, NoteSummary, NoteUid};
use crate::search_index::{SearchQuery, TextSearchIndex};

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

/// Where a global search hit came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GlobalHitSource {
    Note,
    Table,
}

/// One row in the unified global search surface.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GlobalSearchHit {
    pub source: GlobalHitSource,
    pub title: String,
    pub detail: String,
    pub note_id: Option<NoteId>,
    pub table_id: Option<crate::table::TableId>,
    pub row: Option<u32>,
    pub column: Option<u32>,
    pub line: usize,
}

impl GlobalSearchHit {
    pub fn from_note(hit: SearchHit) -> Self {
        Self {
            source: GlobalHitSource::Note,
            title: hit.title,
            detail: hit.detail,
            note_id: Some(hit.id),
            table_id: None,
            row: None,
            column: None,
            line: hit.line,
        }
    }

    pub fn from_cell(
        table_id: crate::table::TableId,
        table_name: &str,
        column: u32,
        row: u32,
        value: &str,
    ) -> Self {
        Self {
            source: GlobalHitSource::Table,
            title: table_name.to_string(),
            detail: format!("R{}C{}: {}", row + 1, column + 1, value),
            note_id: None,
            table_id: Some(table_id),
            row: Some(row),
            column: Some(column),
            line: 0,
        }
    }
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
    fuzzy_score_chars(&query, candidate)
}

/// [`fuzzy_score`] over a pre-collected query, scanning the candidate in
/// place (no per-candidate `Vec<char>` allocation on either side).
fn fuzzy_score_chars(query: &[char], candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let mut matched = 0usize;
    let mut score = 0i32;
    let mut previous: Option<usize> = None;
    let mut previous_char: Option<char> = None;
    for (index, character) in candidate.chars().enumerate() {
        if matched == query.len() {
            break;
        }
        if !character.eq_ignore_ascii_case(&query[matched]) {
            previous_char = Some(character);
            continue;
        }
        if previous == Some(index.saturating_sub(1)) {
            score += 8; // contiguous run
        } else {
            score += 1;
        }
        let boundary = previous_char.is_none_or(|prev| {
            !prev.is_alphanumeric() || (prev.is_lowercase() && character.is_uppercase())
        });
        if boundary {
            score += 6;
        }
        previous = Some(index);
        previous_char = Some(character);
        matched += 1;
    }
    (matched == query.len()).then_some(score)
}

/// Quick-switcher rows for `query`, ranked by the best match against a note's title, aliases, or
/// id. An empty query lists every note.
pub fn quick_switch_hits(query: &str, notes: &[NoteSummary]) -> Vec<SearchHit> {
    let query = query.trim();
    // Collected once for the whole run instead of per note per field.
    let query_chars: Vec<char> = query.chars().collect();
    let mut scored: Vec<(i32, String, &NoteSummary)> = notes
        .iter()
        .filter_map(|note| {
            best_score(&query_chars, note).map(|score| (score, note.title.to_lowercase(), note))
        })
        .collect();
    scored.sort_by(
        |(left_score, left_title, left), (right_score, right_title, right)| {
            right_score
                .cmp(left_score)
                .then_with(|| left_title.cmp(right_title))
                .then_with(|| left.id.cmp(&right.id))
        },
    );
    scored
        .into_iter()
        .map(|(_, _, note)| SearchHit {
            id: note.id.clone(),
            title: note.title.clone(),
            detail: note_detail(note),
            line: 0,
        })
        .collect()
}

/// Full-text rows for `query`, one per note whose body contains the text. An empty query returns
/// no rows so the overlay does not dump every note body.
#[cfg(test)]
pub fn body_search_hits(query: &str, notes: &[ParsedNote]) -> Vec<SearchHit> {
    use crate::search_index::parse_search_query;
    indexed_body_search_hits(&parse_search_query(query), notes)
}

/// Full-text rows for a parsed `query`, answered through a [`TextSearchIndex`]
/// built over the note bodies: literal queries narrow by trigram postings,
/// regex queries by their required literal when they have one. An invalid
/// regex yields no rows (the caller surfaces the empty result). An empty
/// query returns no rows so the overlay does not dump every note body.
#[cfg(test)]
pub fn indexed_body_search_hits(query: &SearchQuery, notes: &[ParsedNote]) -> Vec<SearchHit> {
    let empty = match query {
        SearchQuery::Literal(text) | SearchQuery::Regex(text) => text.trim().is_empty(),
    };
    if empty {
        return Vec::new();
    }
    let mut index = TextSearchIndex::new();
    index.rebuild(
        notes
            .iter()
            .enumerate()
            .map(|(position, note)| (position as u64, note.body.clone())),
    );
    let Ok(doc_ids) = index.find(query) else {
        return Vec::new();
    };
    let compiled = CompiledQuery::new(query);
    let mut hits: Vec<SearchHit> = Vec::new();
    for doc_id in doc_ids {
        let Some(note) = notes.get(doc_id as usize) else {
            continue;
        };
        let body: Vec<char> = note.body.chars().collect();
        let Some((start, end)) = match_range(query, &note.body, &body, &compiled) else {
            continue;
        };
        let line = body[..start]
            .iter()
            .filter(|character| **character == '\n')
            .count()
            + 1;
        hits.push(SearchHit {
            id: note.id.clone(),
            title: note.title().to_owned(),
            detail: snippet_around(&body, start, end),
            line,
        });
    }
    hits.sort_by_cached_key(|hit| (hit.title.to_lowercase(), hit.id.clone()));
    hits
}

/// A query prepared once for a whole hit loop: the compiled regex (compiled
/// once, not per hit document) and the collected literal needle.
struct CompiledQuery {
    regex: Option<regex::Regex>,
    needle_chars: Option<Vec<char>>,
}

impl CompiledQuery {
    fn new(query: &SearchQuery) -> Self {
        match query {
            SearchQuery::Literal(needle) => Self {
                regex: None,
                needle_chars: Some(needle.chars().collect()),
            },
            SearchQuery::Regex(pattern) => Self {
                regex: regex::Regex::new(pattern).ok(),
                needle_chars: None,
            },
        }
    }
}

/// The first match of `query` in `body`, as (start, end) char indices.
fn match_range(
    query: &SearchQuery,
    body: &str,
    body_chars: &[char],
    compiled: &CompiledQuery,
) -> Option<(usize, usize)> {
    match query {
        SearchQuery::Literal(_) => {
            let needle_chars = compiled.needle_chars.as_ref()?;
            find_ignore_ascii_case(body_chars, needle_chars)
                .map(|start| (start, start + needle_chars.len()))
        }
        SearchQuery::Regex(_) => {
            let regex = compiled.regex.as_ref()?;
            let found = regex.find(body)?;
            let start = body[..found.start()].chars().count();
            let end = start + found.as_str().chars().count();
            Some((start, end))
        }
    }
}

fn best_score(query_chars: &[char], note: &NoteSummary) -> Option<i32> {
    let mut best = fuzzy_score_chars(query_chars, &note.title);
    for candidate in note
        .aliases
        .iter()
        .map(String::as_str)
        .chain(note.tags.iter().map(String::as_str))
        .chain(std::iter::once(note.id.as_str()))
    {
        if let Some(score) = fuzzy_score_chars(query_chars, candidate) {
            best = Some(best.map_or(score, |current| current.max(score)));
        }
    }
    best
}

/// Body hits answered through a cached [`TextSearchIndex`] whose document
/// ids are positions in `notes`: the snippet and line come from the indexed
/// text, so repeated queries over a stable corpus touch no store. Hits are
/// sorted by title, matching [`indexed_body_search_hits`].
pub fn body_hits_from_index(
    query: &SearchQuery,
    notes: &[NoteSummary],
    index: &TextSearchIndex,
) -> Vec<SearchHit> {
    let empty = match query {
        SearchQuery::Literal(text) | SearchQuery::Regex(text) => text.trim().is_empty(),
    };
    if empty {
        return Vec::new();
    }
    let Ok(doc_ids) = index.find(query) else {
        return Vec::new();
    };
    let compiled = CompiledQuery::new(query);
    let mut hits: Vec<SearchHit> = Vec::new();
    for doc_id in doc_ids {
        let Some(note) = notes.get(doc_id as usize) else {
            continue;
        };
        let Some(body) = index.text(doc_id) else {
            continue;
        };
        let body_chars: Vec<char> = body.chars().collect();
        let Some((start, end)) = match_range(query, body, &body_chars, &compiled) else {
            continue;
        };
        let line = body_chars[..start]
            .iter()
            .filter(|character| **character == '\n')
            .count()
            + 1;
        hits.push(SearchHit {
            id: note.id.clone(),
            title: note.title.clone(),
            detail: snippet_around(&body_chars, start, end),
            line,
        });
    }
    hits.sort_by_cached_key(|hit| (hit.title.to_lowercase(), hit.id.clone()));
    hits
}

/// Merge fuzzy title/alias/tag hits with body hits into the one ranked
/// list the unified search shows: fuzzy rank order first (a note matching
/// in the body too keeps its fuzzy position but shows the body snippet),
/// then body-only hits in their given (title) order. Notes matching both
/// appear once.
pub fn unified_search_hits(
    query: &str,
    notes: &[NoteSummary],
    body_hits: &[SearchHit],
) -> Vec<SearchHit> {
    use std::collections::{HashMap, HashSet};
    let fuzzy = quick_switch_hits(query, notes);
    let body_by_uid: HashMap<NoteUid, &SearchHit> =
        body_hits.iter().map(|body| (body.id.uid, body)).collect();
    let mut merged: Vec<SearchHit> = Vec::with_capacity(fuzzy.len() + body_hits.len());
    for mut hit in fuzzy {
        if let Some(body) = body_by_uid.get(&hit.id.uid) {
            // Keep the fuzzy hit's display title; borrow the snippet/line.
            hit.detail = body.detail.clone();
            hit.line = body.line;
        }
        merged.push(hit);
    }
    let fuzzy_uids: HashSet<NoteUid> = merged.iter().map(|hit| hit.id.uid).collect();
    merged.extend(
        body_hits
            .iter()
            .filter(|body| !fuzzy_uids.contains(&body.id.uid))
            .cloned(),
    );
    merged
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
