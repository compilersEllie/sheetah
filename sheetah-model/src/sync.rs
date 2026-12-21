use crate::backend::Backend;
use crate::editor::{Index, Pos, Rect, View};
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

fn values2d_from_ref(
    data: crate::value::Values2DRef<'_>,
    columns: Index,
    rows: Index,
) -> Result<Values2D> {
    let mut values = Vec::with_capacity((columns.raw() * rows.raw()) as usize);
    for row in 0..rows.raw() {
        for column in 0..columns.raw() {
            values.push(data.get(Index::new(column), Index::new(row)).cloned());
        }
    }
    Values2D::new(columns, rows, values)
}

/// Export a whole backend as a [`BackendSnapshot`] using the generic [`Backend`] API.
///
/// This is the v0 concrete snapshot encoding: table definitions + full typed cell
/// data + tags + views + active table. It is backend-agnostic so any backend can
/// be snapshotted without exposing storage internals.
pub async fn export_backend_snapshot(backend: &dyn Backend) -> Result<BackendSnapshot> {
    let mut tables = Vec::new();
    for summary in backend.list_tables().await? {
        let table = backend.get(&summary.id).await?.clone();
        let dims = table.dims();
        let data = if dims.column.raw() == 0 || dims.row.raw() == 0 {
            Values2D::default()
        } else {
            let view = View {
                table: summary.id,
                cursor: Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                window: Rect {
                    start: Pos {
                        column: Index::new(0),
                        row: Index::new(0),
                    },
                    columns: dims.column,
                    rows: dims.row,
                },
                text_start: 0,
                text_length: 0,
                selected: Vec::new(),
                shape: table.shape.clone(),
            };
            let data_ref = backend.get_data(&view).await?;
            values2d_from_ref(data_ref, dims.column, dims.row)?
        };
        tables.push(TableSnapshot {
            id: summary.id,
            table,
            data,
        });
    }

    let tags = backend.list_tags().await?;
    let mut views = Vec::new();
    for table in &tables {
        views.extend(backend.list_views(table.id).await?);
    }
    let active_table = backend.active_table().await?;
    let cursor = None;
    Ok(BackendSnapshot {
        cursor,
        tables,
        tags,
        views,
        active_table,
    })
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

    #[tokio::test]
    async fn export_then_import_roundtrip_via_replication_sync() {
        use crate::backend::BackendOptions;
        use crate::backends::in_memory::InMemoryBackend;
        use crate::shape::FieldInfo;
        use crate::table::TableName;
        use crate::value::{Value, Values2D};

        let mut src = InMemoryBackend::new(BackendOptions::local_sqlite());
        let mut table = Table::named(TableName {
            name: Some("Sales".into()),
            clash: 0,
        });
        let col = 10u32;
        let row = 20u32;
        table
            .shape
            .add_field(FieldInfo::new(col, Some("c".into()), 1i32.make_info()))
            .unwrap();
        table.shape.columns.add(None, col).unwrap();
        table.shape.rows.add(None, row).unwrap();
        let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(42i32)]).unwrap();
        let id = table.id();
        src.insert_with_data(id, table, data).unwrap();

        let snapshot = export_backend_snapshot(&src).await.unwrap();
        assert_eq!(snapshot.tables.len(), 1);
        assert_eq!(snapshot.tables[0].id, id);

        let mut dst = InMemoryBackend::new(BackendOptions::local_sqlite());
        let report = crate::cached_remote::apply_snapshot_keep_both(&mut dst, snapshot)
            .await
            .unwrap();
        assert_eq!(report.tables_applied, 1);
        assert!(report.conflicts.is_empty());
        let listed = dst.list_tables().await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Sales");

        let view = View {
            table: id,
            cursor: Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            window: Rect {
                start: Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                columns: Index::new(1),
                rows: Index::new(1),
            },
            text_start: 0,
            text_length: 0,
            selected: Vec::new(),
            shape: dst.get(&id).await.unwrap().shape.clone(),
        };
        let got = dst.get_data(&view).await.unwrap();
        assert_eq!(got.get(Index::new(0), Index::new(0)).to_text(), "42");
    }
}
