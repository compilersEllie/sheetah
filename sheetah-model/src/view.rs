//! Stored view definitions: how a base table is presented without rewriting it.
//!
//! A view is calculated state. Its spec (sort keys and row filters today, derivations, and chart
//! DSL fragments later) is persisted in backend metadata — `sheetah_views` for SQLite — and the
//! presentation is recomputed from the spec on every load. Stored row order and cell values are
//! never rewritten by a view.

use crate::shape::{FieldId, SortOrder};
use crate::table::TableId;

/// Stored identity of a view. Like `TableId`, this is a stored key: it is assigned once and must
/// never be recomputed from content. The default id matches the implicit per-table view's id.
#[derive(
    Copy,
    Clone,
    Debug,
    Default,
    Eq,
    PartialEq,
    Ord,
    PartialOrd,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct ViewId {
    id: u32,
}

impl ViewId {
    pub fn new(id: u32) -> Self {
        Self { id }
    }

    pub fn raw(&self) -> u32 {
        self.id
    }
}

/// How a view is calculated, in the storage format. The first members are the sort key list and
/// row filters; derivations and chart fragments follow the same pattern so the definition can grow.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ViewSpec {
    /// Field sort keys applied in order.
    pub sorts: Vec<(FieldId, SortOrder)>,
    /// Row filters applied together: a row is visible only when it passes every filter. Defaults
    /// to empty so definitions stored before filters existed still load.
    #[serde(default)]
    pub filters: Vec<ViewFilter>,
    /// Manual column widths in character units, keyed by field id. Missing entries mean auto.
    /// Defaults to empty so definitions stored before widths existed still load.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_widths: Vec<(FieldId, u16)>,
}

/// One filter rule: a row is visible only when `field`'s displayed value passes `predicate`.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ViewFilter {
    pub field: FieldId,
    pub predicate: Predicate,
}

/// A row filter over a cell's displayed value.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Predicate {
    /// Case-insensitive substring match.
    Contains(String),
    /// Case-insensitive equality, after trimming both sides.
    Equals(String),
    /// The displayed value is not blank.
    NonBlank,
}

impl Predicate {
    /// Does a cell's displayed value pass? Text predicates are case-insensitive; blank cells fail
    /// every predicate.
    pub fn matches(&self, value: &str) -> bool {
        match self {
            Predicate::Contains(text) => value.to_lowercase().contains(&text.to_lowercase()),
            Predicate::Equals(text) => value.trim().to_lowercase() == text.trim().to_lowercase(),
            Predicate::NonBlank => !value.trim().is_empty(),
        }
    }

    /// The filter-draft text that parses back into this predicate: `=text` for an exact match,
    /// `*` for non-blank, the bare text for a substring match.
    pub fn to_draft_text(&self) -> String {
        match self {
            Predicate::Contains(text) => text.clone(),
            Predicate::Equals(text) => format!("={text}"),
            Predicate::NonBlank => "*".to_string(),
        }
    }
}

/// Parse filter-draft text into a predicate: `=text` is an exact match, `*` matches non-blank
/// cells, and anything else is a substring match. The text is trimmed, and so is the exact
/// match after `=`; a bare `=` is a substring search for `=`. A blank draft is `None`, which
/// clears the column's filter.
pub fn parse_filter_text(text: &str) -> Option<Predicate> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "*" {
        return Some(Predicate::NonBlank);
    }
    if let Some(exact) = trimmed
        .strip_prefix('=')
        .map(str::trim)
        .filter(|exact| !exact.is_empty())
    {
        return Some(Predicate::Equals(exact.to_string()));
    }
    Some(Predicate::Contains(trimmed.to_string()))
}

/// A stored view: a named way of presenting one base table.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ViewDefinition {
    pub id: ViewId,
    pub table_id: TableId,
    pub name: String,
    pub ordinal: u32,
    pub spec: ViewSpec,
}

impl ViewDefinition {
    /// The implicit per-table view used before anything is stored. The first stored change (for
    /// example `cycle_sort`) upserts it into the backend.
    pub fn implicit(table_id: TableId) -> Self {
        Self {
            id: ViewId::new(0),
            table_id,
            name: "default".to_string(),
            ordinal: 0,
            spec: ViewSpec::default(),
        }
    }
}
