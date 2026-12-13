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
    let mut scored: Vec<(i32, String, &NoteSummary)> = notes
        .iter()
        .filter_map(|note| {
            best_score(query, note).map(|score| (score, note.title.to_lowercase(), note))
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
    let mut hits: Vec<SearchHit> = Vec::new();
    for doc_id in doc_ids {
        let Some(note) = notes.get(doc_id as usize) else {
            continue;
        };
        let body: Vec<char> = note.body.chars().collect();
        let Some((start, end)) = match_range(query, &note.body, &body) else {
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

/// The first match of `query` in `body`, as (start, end) char indices.
fn match_range(query: &SearchQuery, body: &str, body_chars: &[char]) -> Option<(usize, usize)> {
    match query {
        SearchQuery::Literal(needle) => {
            let needle_chars: Vec<char> = needle.chars().collect();
            find_ignore_ascii_case(body_chars, &needle_chars)
                .map(|start| (start, start + needle_chars.len()))
        }
        SearchQuery::Regex(pattern) => {
            let regex = regex::Regex::new(pattern).ok()?;
            let found = regex.find(body)?;
            let start = body[..found.start()].chars().count();
            let end = start + found.as_str().chars().count();
            Some((start, end))
        }
    }
}

fn best_score(query: &str, note: &NoteSummary) -> Option<i32> {
    let mut best = fuzzy_score(query, &note.title);
    for candidate in note
        .aliases
        .iter()
        .map(String::as_str)
        .chain(note.tags.iter().map(String::as_str))
        .chain(std::iter::once(note.id.as_str()))
    {
        if let Some(score) = fuzzy_score(query, candidate) {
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
    let mut hits: Vec<SearchHit> = Vec::new();
    for doc_id in doc_ids {
        let Some(note) = notes.get(doc_id as usize) else {
            continue;
        };
        let Some(body) = index.text(doc_id) else {
            continue;
        };
        let body_chars: Vec<char> = body.chars().collect();
        let Some((start, end)) = match_range(query, body, &body_chars) else {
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
    let fuzzy = quick_switch_hits(query, notes);
    let mut merged: Vec<SearchHit> = Vec::with_capacity(fuzzy.len() + body_hits.len());
    for mut hit in fuzzy {
        if let Some(body) = body_hits.iter().find(|body| body.id.uid == hit.id.uid) {
            // Keep the fuzzy hit's display title; borrow the snippet/line.
            hit.detail = body.detail.clone();
            hit.line = body.line;
        }
        merged.push(hit);
    }
    let fuzzy_uids: Vec<NoteUid> = merged.iter().map(|hit| hit.id.uid).collect();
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
