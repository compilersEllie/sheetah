//! A trigram inverted index over in-memory texts, shared by note body search
//! and spreadsheet cell search.
//!
//! Documents are stored by a caller-chosen `u64` id. Literal queries are
//! answered by intersecting the posting lists of the query's trigrams
//! (case-insensitive) and verifying the survivors, so repeated searches over
//! a stable corpus touch only candidate documents instead of every text.
//! Queries too short for a trigram fall back to scanning the stored texts.
//!
//! Regex queries compile with the `regex` crate. Where the pattern contains
//! a literal substring every match must contain (extracted from the Hir —
//! see [`required_literal`]), the trigram index narrows the candidates the
//! same way; otherwise every stored text is tested. Verification always
//! uses the real pattern, so narrowing can only affect speed, never results.

use std::collections::HashMap;

/// A parsed search query: plain text, or a regular expression written between
/// slashes (`/pattern/`, the convention frontends surface in prompts).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SearchQuery {
    /// Case-insensitive substring search.
    Literal(String),
    /// Regular expression (`regex` crate syntax), case-sensitive as written.
    Regex(String),
}

/// Parse a typed query: `/.../` (at least the two slashes) is a regex,
/// anything else is a literal. Surrounding whitespace is trimmed first.
pub fn parse_search_query(raw: &str) -> SearchQuery {
    let query = raw.trim();
    if query.len() >= 2 && query.starts_with('/') && query.ends_with('/') {
        SearchQuery::Regex(query[1..query.len() - 1].to_string())
    } else {
        SearchQuery::Literal(query.to_string())
    }
}

/// Trigram key: three lowercased chars packed by value.
type Trigram = [char; 3];

fn trigrams(lowered: &[char]) -> Vec<Trigram> {
    lowered.windows(3).map(|w| [w[0], w[1], w[2]]).collect()
}

fn lowered_chars(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// Inverted trigram index plus the document texts it indexes.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct TextSearchIndex {
    texts: HashMap<u64, String>,
    /// Lowercased characters per document, computed once at index time so
    /// verification never re-lowers a haystack per query.
    lowered: HashMap<u64, Vec<char>>,
    /// Deduped trigrams per document, so replacing/removing one document
    /// touches only its own posting lists instead of scanning every list.
    doc_trigrams: HashMap<u64, Vec<Trigram>>,
    postings: HashMap<Trigram, Vec<u64>>,
}

impl TextSearchIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of indexed documents.
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// Drop every document.
    pub fn clear(&mut self) {
        self.texts.clear();
        self.lowered.clear();
        self.doc_trigrams.clear();
        self.postings.clear();
    }

    /// Index `text` under `id`, replacing any previous document with that id.
    pub fn add(&mut self, id: u64, text: impl Into<String>) {
        self.remove_postings(id);
        let text = text.into();
        let lowered = lowered_chars(&text);
        // One posting per (trigram, document): without dedup a trigram that
        // occurs k times in a document lists the id k times, and candidate
        // verification then re-checks the same document k times.
        let mut grams = trigrams(&lowered);
        grams.sort_unstable();
        grams.dedup();
        for trigram in &grams {
            self.postings.entry(*trigram).or_default().push(id);
        }
        self.doc_trigrams.insert(id, grams);
        self.lowered.insert(id, lowered);
        self.texts.insert(id, text);
    }

    /// Remove the document `id`, if present.
    pub fn remove(&mut self, id: u64) {
        if self.texts.remove(&id).is_some() {
            self.lowered.remove(&id);
            self.remove_postings(id);
        }
    }

    /// Drop `id` from exactly the posting lists its document contributed to.
    fn remove_postings(&mut self, id: u64) {
        if let Some(grams) = self.doc_trigrams.remove(&id) {
            for gram in grams {
                if let Some(list) = self.postings.get_mut(&gram) {
                    list.retain(|candidate| *candidate != id);
                }
            }
        }
    }

    /// Rebuild from scratch: `docs` are `(id, text)` pairs.
    pub fn rebuild(&mut self, docs: impl IntoIterator<Item = (u64, String)>) {
        self.clear();
        for (id, text) in docs {
            self.add(id, text);
        }
    }

    /// Documents containing `needle` (case-insensitive), sorted by id.
    /// `needle` shorter than three characters scans every stored text.
    pub fn find_literal(&self, needle: &str) -> Vec<u64> {
        let needle_chars = lowered_chars(needle);
        if needle_chars.len() < 3 {
            return self.scan_lowered(&needle_chars);
        }
        let mut hits: Vec<u64> = self
            .candidates(&needle_chars)
            .into_iter()
            .filter(|id| {
                self.lowered
                    .get(id)
                    .is_some_and(|chars| contains_chars(chars, &needle_chars))
            })
            .collect();
        hits.sort_unstable();
        hits.dedup();
        hits
    }

    /// Documents matching the regex `pattern`, sorted by id. `Err` carries
    /// the `regex` compile error when the pattern is invalid.
    pub fn find_regex(&self, pattern: &str) -> Result<Vec<u64>, String> {
        let regex = regex::Regex::new(pattern).map_err(|error| error.to_string())?;
        let candidates = required_literal(pattern).and_then(|literal| {
            let chars = lowered_chars(&literal);
            (chars.len() >= 3).then(|| self.candidates(&chars))
        });
        let mut hits: Vec<u64> = match candidates {
            Some(ids) => ids
                .into_iter()
                .filter(|id| self.texts.get(id).is_some_and(|text| regex.is_match(text)))
                .collect(),
            None => self.scan(|text| regex.is_match(text)),
        };
        hits.sort_unstable();
        hits.dedup();
        Ok(hits)
    }

    /// Documents containing `needle`, verified only within `candidates`
    /// (a subset of indexed ids). Candidates still pass verification, so
    /// this narrows a previous result set cheaply.
    pub fn find_literal_within(&self, needle: &str, candidates: &[u64]) -> Vec<u64> {
        let needle_chars = lowered_chars(needle);
        let mut hits: Vec<u64> = candidates
            .iter()
            .copied()
            .filter(|id| {
                self.lowered
                    .get(id)
                    .is_some_and(|chars| contains_chars(chars, &needle_chars))
            })
            .collect();
        hits.sort_unstable();
        hits.dedup();
        hits
    }

    /// Run a parsed [`SearchQuery`]: ids of matching documents, sorted.
    pub fn find(&self, query: &SearchQuery) -> Result<Vec<u64>, String> {
        match query {
            SearchQuery::Literal(needle) => Ok(self.find_literal(needle)),
            SearchQuery::Regex(pattern) => self.find_regex(pattern),
        }
    }

    /// The stored text for `id`, if indexed.
    pub fn text(&self, id: u64) -> Option<&str> {
        self.texts.get(&id).map(String::as_str)
    }

    fn scan_lowered(&self, needle_chars: &[char]) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .lowered
            .iter()
            .filter(|(_, chars)| contains_chars(chars, needle_chars))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    fn scan(&self, matches: impl Fn(&str) -> bool) -> Vec<u64> {
        let mut ids: Vec<u64> = self
            .texts
            .iter()
            .filter(|(_, text)| matches(text))
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Ids whose text contains every trigram of the (already lowercased)
    /// needle: the intersection of the per-trigram posting lists.
    fn candidates(&self, needle_chars: &[char]) -> Vec<u64> {
        // Compute (and dedupe) the needle's trigrams once: intersecting the
        // same posting list twice cannot change the result.
        let mut needle_trigrams = trigrams(needle_chars);
        needle_trigrams.sort_unstable();
        needle_trigrams.dedup();
        let mut lists: Vec<&Vec<u64>> = needle_trigrams
            .iter()
            .filter_map(|trigram| self.postings.get(trigram))
            .collect();
        if lists.len() != needle_trigrams.len() {
            return Vec::new();
        }
        lists.sort_by_key(|list| list.len());
        let Some((first, rest)) = lists.split_first() else {
            return Vec::new();
        };
        first
            .iter()
            .copied()
            .filter(|id| rest.iter().all(|list| list.contains(id)))
            .collect()
    }
}

fn contains_chars(haystack: &[char], needle_chars: &[char]) -> bool {
    if needle_chars.is_empty() {
        return true;
    }
    if needle_chars.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle_chars.len())
        .any(|window| window == needle_chars)
}

/// Count and perform replacements for a parsed query in `haystack`.
/// Literal matches case-insensitively (consistent with search). Regex uses
/// the pattern as written. When `expand_captures` is true, regex
/// replacements expand `$1`/`${name}` capture references.
pub fn replace_matches(
    query: &SearchQuery,
    haystack: &str,
    replacement: &str,
    expand_captures: bool,
) -> Result<(String, usize), String> {
    if matches!(query, SearchQuery::Literal(n) if n.is_empty()) {
        return Ok((haystack.to_string(), 0));
    }
    let regex = match query {
        SearchQuery::Regex(pattern) => regex::Regex::new(pattern).map_err(|e| e.to_string())?,
        SearchQuery::Literal(needle) => {
            regex::Regex::new(&format!("(?i){}", regex::escape(needle)))
                .map_err(|e| e.to_string())?
        }
    };
    if regex.find(haystack).is_none() {
        return Ok((haystack.to_string(), 0));
    }
    let mut count = 0usize;
    let new = if expand_captures && matches!(query, SearchQuery::Regex(_)) {
        let out = regex.replace_all(haystack, replacement).into_owned();
        count = regex.find_iter(haystack).count();
        out
    } else {
        regex
            .replace_all(haystack, |_caps: &regex::Captures<'_>| {
                count += 1;
                replacement.to_string()
            })
            .into_owned()
    };
    Ok((new, count))
}

/// A literal substring that every match of `pattern` must contain, if the
/// pattern has an obvious one. Walks the Hir: concatenation children and
/// min-≥1 repetitions are mandatory, captures are transparent, alternations
/// are not required, so the longest mandatory literal wins. Returns `None`
/// when no mandatory literal of at least three characters exists.
pub fn required_literal(pattern: &str) -> Option<String> {
    use regex_syntax::hir::{HirKind, Literal};
    fn longest_required(kind: &HirKind) -> Option<String> {
        match kind {
            HirKind::Literal(Literal(bytes)) => String::from_utf8(bytes.to_vec()).ok(),
            HirKind::Concat(parts) => parts
                .iter()
                .filter_map(|part| longest_required(part.kind()))
                .max_by_key(|s| s.len()),
            HirKind::Repetition(repetition) => (repetition.min >= 1)
                .then(|| longest_required(repetition.sub.kind()))
                .flatten(),
            HirKind::Capture(capture) => longest_required(capture.sub.kind()),
            _ => None,
        }
    }
    let hir = regex_syntax::parse(pattern).ok()?;
    longest_required(hir.kind()).filter(|literal| literal.chars().count() >= 3)
}
