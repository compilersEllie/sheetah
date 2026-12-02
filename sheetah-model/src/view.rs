//! Stored view definitions: how a base table is presented without rewriting it.
//!
//! A view is calculated state. Its spec (sort keys today, filters, derivations, and chart DSL
//! fragments later) is persisted in backend metadata — `sheetah_views` for SQLite — and the
//! presentation is recomputed from the spec on every load. Stored row order and cell values are
//! never rewritten by a view.

use crate::shape::{FieldId, SortOrder};
use crate::table::TableId;

/// Stored identity of a view. Like `TableId`, this is a stored key: it is assigned once and must
/// never be recomputed from content.
#[derive(
    Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize, serde::Deserialize,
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

/// How a view is calculated, in the storage format. The first member is the sort key list;
/// filters, derivations, and chart fragments follow the same pattern so the definition column
/// can grow without schema churn.
#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ViewSpec {
    /// Field sort keys applied in order.
    pub sorts: Vec<(FieldId, SortOrder)>,
}

/// A stored view: a named way of presenting one base table.
#[derive(Clone, Debug, PartialEq)]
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
