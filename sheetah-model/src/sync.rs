use crate::backend::Backend;
use crate::error::Result;
use crate::table::{Table, TableId};
use crate::tags::TagSummary;
use crate::value::Values2D;
use crate::view::ViewDefinition;
use async_trait::async_trait;

/// Opaque replication cursor/token for a backend snapshot or change stream.
///
/// For Postgres this can carry an LSN / replication slot position; for other
/// backends it can carry a snapshot version or change-log offset. The meaning is
/// backend-specific, but the type is generic so workspace sync can store and
/// compare it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplicationCursor {
    /// Backend kind that produced the cursor (e.g. `postgres`, `sqlite`).
    pub kind: String,
    /// Opaque backend-specific token (LSN, version id, etc.).
    pub token: String,
}

/// Whole-backend snapshot used by Wave 0 remote sync.
///
/// Scope is intentionally the full mounted backend (tables + metadata), matching
/// the Wave 0 "whole-backend snapshot" decision.
#[derive(Clone, Debug)]
pub struct BackendSnapshot {
    /// Cursor/version this snapshot was taken at, when the backend supports one.
    pub cursor: Option<ReplicationCursor>,
    pub tables: Vec<TableSnapshot>,
    pub tags: Vec<TagSummary>,
    pub views: Vec<ViewDefinition>,
    pub active_table: Option<TableId>,
}

/// Snapshot of one table: definition/shape plus cell data.
#[derive(Clone, Debug)]
pub struct TableSnapshot {
    /// Stable stored table id (backend key). This is the identity used for sync
    /// matching; it may differ from `table.id()` which is a content hash.
    pub id: TableId,
    pub table: Table,
    pub data: Values2D,
}

impl TableSnapshot {
    pub fn id(&self) -> TableId {
        self.id
    }
}

/// How a row-level conflict was resolved (v0: keep both).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConflictResolution {
    /// Kept the existing row and inserted the conflicting remote/local row as a
    /// separate conflict copy with a new row id.
    KeptBoth {
        original_row: u32,
        conflict_row: u32,
    },
}

/// One detected row-level conflict during snapshot import/apply.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RowConflict {
    pub table: TableId,
    /// Stable row field id when the conflict was on an existing row.
    pub row_field_id: Option<u32>,
    pub resolution: ConflictResolution,
    pub note: String,
}

/// Result of importing/applying a snapshot.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SyncReport {
    pub tables_applied: usize,
    pub rows_applied: usize,
    pub conflicts: Vec<RowConflict>,
}

/// Small generic replication/sync seam.
///
/// Backends that can participate in remote sync implement this in addition to
/// [`Backend`]. The surface is intentionally small and backend-agnostic:
/// Postgres may back `changes_since` with logical replication/LSN, while other
/// backends may implement only snapshot export/import.
#[async_trait]
pub trait ReplicationSync: Backend {
    /// Current replication cursor, if this backend can report one.
    async fn replication_cursor(&self) -> Result<Option<ReplicationCursor>> {
        Ok(None)
    }

    /// Export the whole backend as a snapshot.
    async fn export_snapshot(&self) -> Result<BackendSnapshot>;

    /// Import a whole-backend snapshot into this backend.
    ///
    /// Implementations must follow the configured conflict policy; v0 uses
    /// row-level keep-both (never silently overwrite divergent rows).
    async fn import_snapshot(&mut self, snapshot: BackendSnapshot) -> Result<SyncReport>;

    /// Changes since `cursor`, when the backend supports incremental replication.
    ///
    /// Returns `Ok(None)` when incremental changes are unavailable and the caller
    /// should fall back to [`Self::export_snapshot`].
    async fn changes_since(&self, _cursor: &ReplicationCursor) -> Result<Option<BackendSnapshot>> {
        Ok(None)
    }

    /// Apply incremental changes/snapshot delta. Default falls back to
    /// [`Self::import_snapshot`].
    async fn apply_changes(&mut self, changes: BackendSnapshot) -> Result<SyncReport> {
        self.import_snapshot(changes).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_and_report_are_constructible() {
        let cursor = ReplicationCursor {
            kind: "postgres".to_string(),
            token: "0/16B6C50".to_string(),
        };
        assert_eq!(cursor.kind, "postgres");
        let report = SyncReport {
            tables_applied: 1,
            rows_applied: 2,
            conflicts: vec![RowConflict {
                table: TableId::new(1),
                row_field_id: Some(7),
                resolution: ConflictResolution::KeptBoth {
                    original_row: 7,
                    conflict_row: 99,
                },
                note: "divergent row".to_string(),
            }],
        };
        assert_eq!(report.conflicts.len(), 1);
    }
}
