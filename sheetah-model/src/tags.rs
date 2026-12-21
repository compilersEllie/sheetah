//! Tag identity and parsing shared by every backend and frontend.
//!
//! Tags are normalized to lowercase ASCII identifiers. The optional leading `#` is accepted so
//! the same parser can handle both tag chips (`sales`) and search queries (`#sales`).

use crate::table::TableId;

/// An item that can be tagged. Tables are the first supported owner; the enum leaves room for
/// saved views without changing the persisted owner key format.
#[derive(
    Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum TaggedItem {
    Table(TableId),
}

impl TaggedItem {
    /// Stable value for the `owner_kind` column in backend metadata.
    pub fn owner_kind(&self) -> &'static str {
        match self {
            Self::Table(_) => "table",
        }
    }

    /// Stable persisted key for the owner. Fixed-width hex keeps lexicographic and numeric order
    /// aligned for table ids.
    pub fn owner_id(&self) -> String {
        match self {
            Self::Table(id) => format!("{:032x}", id.raw()),
        }
    }
}

/// One tag assignment returned by a backend.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct TagSummary {
    pub item: TaggedItem,
    pub tag: String,
}

/// Normalize a stored or entered tag. A leading `#` is optional. Tags keep their visible
/// punctuation (including `/` and `:`) so nested/scope tags remain possible; only whitespace and
/// control characters are rejected.
pub fn normalize_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let body = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if body.is_empty() {
        return None;
    }
    if body.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return None;
    }
    Some(body.to_ascii_lowercase())
}

/// Parse a sidebar search query. Unlike [`normalize_tag`], the `#` prefix is required so plain text
/// typed into the grid is never mistaken for a tag search.
pub fn parse_tag_query(input: &str) -> Option<String> {
    let body = input.trim().strip_prefix('#')?;
    normalize_tag(body)
}
