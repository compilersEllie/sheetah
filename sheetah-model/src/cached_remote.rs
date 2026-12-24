use crate::backend::Backend;
use crate::editor::{Index, Pos};
use crate::error::Result;
use crate::sync::{BackendSnapshot, ConflictResolution, ReplicationSync, RowConflict, SyncReport};
use crate::table::TableId;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Workspace-mounted remote with a local cache that is always on.
///
/// Reads/writes are intended to go to the local cache; sync reconciles
/// cache <-> remote using whole-backend snapshots (Wave 0). The remote is the
/// source of truth for sync; the cache is never the only copy.
pub struct CachedRemoteBackend<C, R> {
    cache: Arc<RwLock<C>>,
    remote: Arc<RwLock<R>>,
    last_pulled_cursor: Option<crate::sync::ReplicationCursor>,
}

impl<C, R> CachedRemoteBackend<C, R>
where
    C: Backend,
    R: ReplicationSync,
{
    pub fn new(cache: Arc<RwLock<C>>, remote: Arc<RwLock<R>>) -> Self {
        Self {
            cache,
            remote,
            last_pulled_cursor: None,
        }
    }

    pub fn cache(&self) -> &Arc<RwLock<C>> {
        &self.cache
    }

    pub fn remote(&self) -> &Arc<RwLock<R>> {
        &self.remote
    }

    pub fn last_pulled_cursor(&self) -> Option<&crate::sync::ReplicationCursor> {
        self.last_pulled_cursor.as_ref()
    }

    /// Pull remote snapshot into the local cache (whole-backend snapshot).
    ///
    /// v0 policy: keep both on row-level conflicts (never silently overwrite).
    pub async fn pull(&mut self) -> Result<SyncReport> {
        let snapshot = {
            let remote = self.remote.read().await;
            match &self.last_pulled_cursor {
                Some(cursor) => remote
                    .changes_since(cursor)
                    .await?
                    .unwrap_or(remote.export_snapshot().await?),
                None => remote.export_snapshot().await?,
            }
        };
        let cursor = snapshot.cursor.clone();
        let report = apply_snapshot_keep_both(&mut *self.cache.write().await, snapshot).await?;
        self.last_pulled_cursor = cursor;
        Ok(report)
    }

    /// Push a whole-backend snapshot to the remote.
    ///
    /// Caller provides the cache snapshot (exporting from an arbitrary `Backend`
    /// is a follow-up helper; `ReplicationSync` implementors can use
    /// `export_snapshot()` directly).
    pub async fn push_snapshot(&mut self, snapshot: BackendSnapshot) -> Result<SyncReport> {
        let mut remote = self.remote.write().await;
        remote.import_snapshot(snapshot).await
    }
}

fn row_values(data: &crate::value::Values2D, row_index: Index) -> Result<crate::value::Values> {
    let cols = data.columns().raw();
    let mut out = Vec::with_capacity(cols as usize);
    for c in 0..cols {
        out.push(data.get(Index::new(c), row_index)?.cloned());
    }
    Ok(out)
}

fn row_index_for_field(table: &crate::table::Table, field_id: u32) -> Option<Index> {
    table
        .shape
        .rows
        .order()
        .iter()
        .position(|id| *id == field_id)
        .map(|ix| Index::new(ix as u32))
}

fn row_values_equal(a: &crate::value::Values, b: &crate::value::Values) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter()
        .zip(b.iter())
        .all(|(av, bv)| av.bytes() == bv.bytes())
}

fn values_equal(a: &crate::value::Values2D, b: &crate::value::Values2D) -> bool {
    if a.columns().raw() != b.columns().raw() || a.rows().raw() != b.rows().raw() {
        return false;
    }
    for row in 0..a.rows().raw() {
        for col in 0..a.columns().raw() {
            let i = Index::new(col);
            let r = Index::new(row);
            let av = a.get(i, r).map(|v| v.bytes());
            let bv = b.get(i, r).map(|v| v.bytes());
            if av.ok() != bv.ok() {
                return false;
            }
        }
    }
    true
}

async fn table_values<C: Backend + ?Sized>(
    cache: &C,
    id: TableId,
    table: &crate::table::Table,
) -> Result<crate::value::Values2D> {
    let dims = table.dims();
    let view = crate::editor::View {
        table: id,
        cursor: Pos::default(),
        window: crate::editor::Rect {
            start: Pos::default(),
            columns: dims.column,
            rows: dims.row,
        },
        text_start: 0,
        text_length: 0,
        selected: Vec::new(),
        shape: table.shape.clone(),
    };
    let data = cache.get_data(&view).await?;
    let mut values = Vec::with_capacity(data.len());
    for row in 0..data.rows().raw() {
        for col in 0..data.columns().raw() {
            values.push(data.get(Index::new(col), Index::new(row)).cloned());
        }
    }
    crate::value::Values2D::new(data.columns(), data.rows(), values)
}

/// Apply a whole-backend snapshot into `cache` using row-level keep-both.
///
/// v0 behavior (conservative, never silently overwrite):
/// - tables missing locally are inserted with their snapshot data.
/// - tables present locally: row ids present in both are reported as keep-both
///   conflicts (local kept; conflict copy materialization pending). Row ids only
///   in the snapshot are reported as pending appends (no overwrite).
pub async fn apply_snapshot_keep_both(
    cache: &mut dyn Backend,
    snapshot: BackendSnapshot,
) -> Result<SyncReport> {
    let mut report = SyncReport::default();
    let existing: HashSet<TableId> = cache
        .list_tables()
        .await?
        .into_iter()
        .map(|t| t.id)
        .collect();

    for table_snapshot in snapshot.tables {
        let id = table_snapshot.id();
        if existing.contains(&id) {
            // Row-level keep-both: detect diverging/shared row ids.
            let local = cache.get(&id).await?.clone();
            if local.shape.columns.order() != table_snapshot.table.shape.columns.order() {
                report.conflicts.push(RowConflict {
                    table: id,
                    row_field_id: None,
                    resolution: ConflictResolution::KeptBoth {
                        original_row: 0,
                        conflict_row: 0,
                    },
                    note:
                        "schema drift: column layout differs; kept local table (row merge skipped)"
                            .to_string(),
                });
                continue;
            }
            // Fast path: identical shape+data => no-op.
            let local_data = table_values(cache, id, &local).await.ok();
            if local.shape == table_snapshot.table.shape
                && let Some(local_data) = local_data.as_ref()
                && values_equal(local_data, &table_snapshot.data)
            {
                continue;
            }
            let local_rows: HashSet<u32> = local.shape.rows.order().iter().copied().collect();
            let mut next_field_id = local
                .shape
                .columns
                .order()
                .iter()
                .chain(local.shape.rows.order())
                .copied()
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            let incoming_rows = table_snapshot.table.shape.rows.order().to_vec();
            for row_id in incoming_rows {
                let Some(src_ix) = row_index_for_field(&table_snapshot.table, row_id) else {
                    continue;
                };
                let Ok(values) = row_values(&table_snapshot.data, src_ix) else {
                    continue;
                };
                let local_len = cache.get(&id).await?.shape.rows.order().len() as u32;
                if local_rows.contains(&row_id) {
                    // Same row id: if content is identical, skip (idempotent sync).
                    let identical = local_data
                        .as_ref()
                        .and_then(|ld| row_index_for_field(&local, row_id).map(|ix| (ld, ix)))
                        .and_then(|(ld, ix)| row_values(ld, ix).ok())
                        .is_some_and(|local_values| row_values_equal(&local_values, &values));
                    if identical {
                        continue;
                    }
                    // Keep local row, append incoming as a conflict copy with a fresh id.
                    let conflict_row = next_field_id;
                    next_field_id = next_field_id.saturating_add(1);
                    let at = Index::new(local_len);
                    match cache.add_row(id, conflict_row, at, values).await {
                        Ok(()) => {
                            report.rows_applied += 1;
                            report.conflicts.push(RowConflict {
                                table: id,
                                row_field_id: Some(row_id),
                                resolution: ConflictResolution::KeptBoth {
                                    original_row: row_id,
                                    conflict_row,
                                },
                                note:
                                    "row conflict: kept local row and appended incoming conflict copy"
                                        .to_string(),
                            });
                        }
                        Err(err) => {
                            report.conflicts.push(RowConflict {
                                table: id,
                                row_field_id: Some(row_id),
                                resolution: ConflictResolution::KeptBoth {
                                    original_row: row_id,
                                    conflict_row: row_id,
                                },
                                note: format!(
                                    "row conflict: local kept; conflict copy failed ({err})"
                                ),
                            });
                        }
                    }
                } else {
                    // Row exists only remotely: append safely (no overwrite).
                    let at = Index::new(local_len);
                    match cache.add_row(id, row_id, at, values).await {
                        Ok(()) => {
                            report.rows_applied += 1;
                        }
                        Err(err) => {
                            report.conflicts.push(RowConflict {
                                table: id,
                                row_field_id: Some(row_id),
                                resolution: ConflictResolution::KeptBoth {
                                    original_row: 0,
                                    conflict_row: row_id,
                                },
                                note: format!("remote-only row append failed ({err})"),
                            });
                        }
                    }
                }
            }
            continue;
        }

        cache.insert(id, table_snapshot.table.clone()).await?;
        let dims = table_snapshot.table.dims();
        if dims.column.raw() > 0 && dims.row.raw() > 0 {
            let pos = Pos {
                column: Index::new(0),
                row: Index::new(0),
            };
            // Best-effort whole-table data import for newly inserted tables.
            if cache
                .set_data(id, &pos, table_snapshot.data.clone())
                .await
                .is_ok()
            {
                report.rows_applied += dims.row.raw() as usize;
            }
        }
        report.tables_applied += 1;
    }

    for tag in snapshot.tags {
        let _ = cache.set_tags(tag.item, vec![tag.tag.clone()]).await;
    }
    for view in snapshot.views {
        let _ = cache.set_view(&view).await;
    }
    if let Some(active) = snapshot.active_table {
        let _ = cache.set_active_table(Some(active)).await;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Backend, BackendOptions, TableSummary};
    use crate::backends::in_memory::InMemoryBackend;
    use crate::editor::View;
    use crate::schema::ColumnSchema;
    use crate::shape::{FieldId, FieldInfo};
    use crate::table::{Table, TableName};
    use crate::tags::TagSummary;
    use crate::value::{Value, Values, Values2D};

    fn snapshot_from_in_memory(
        backend: &InMemoryBackend,
        cursor: Option<crate::sync::ReplicationCursor>,
    ) -> BackendSnapshot {
        let tables = backend
            .tables()
            .iter()
            .map(|(id, table)| {
                let data = backend
                    .table_data()
                    .get(id)
                    .cloned()
                    .unwrap_or_else(Values2D::default);
                crate::sync::TableSnapshot {
                    id: *id,
                    table: table.clone(),
                    data,
                }
            })
            .collect();
        let tags = backend
            .tags()
            .iter()
            .flat_map(|(item, tags)| {
                tags.iter()
                    .cloned()
                    .map(|tag| TagSummary { item: *item, tag })
            })
            .collect();
        BackendSnapshot {
            cursor,
            tables,
            tags,
            views: backend.views().to_vec(),
            active_table: None,
        }
    }

    #[derive(Debug)]
    struct InMemoryRemote {
        inner: InMemoryBackend,
    }

    impl InMemoryRemote {
        fn new() -> Self {
            Self {
                inner: InMemoryBackend::new(BackendOptions::local_sqlite()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Backend for InMemoryRemote {
        fn name(&self) -> &str {
            self.inner.name()
        }
        fn kind(&self) -> &str {
            self.inner.kind()
        }
        async fn get<'a>(&'a self, table_id: &TableId) -> Result<&'a Table> {
            self.inner.get(table_id).await
        }
        async fn get_mut<'a>(&'a mut self, table_id: &TableId) -> Result<&'a mut Table> {
            self.inner.get_mut(table_id).await
        }
        async fn insert(&mut self, table_id: TableId, table: Table) -> Result<()> {
            self.inner.insert(table_id, table).await
        }
        async fn list_tables(&self) -> Result<Vec<TableSummary>> {
            self.inner.list_tables().await
        }
        async fn rename_table(&mut self, table_id: TableId, name: String) -> Result<()> {
            self.inner.rename_table(table_id, name).await
        }
        async fn remove_table(&mut self, table_id: TableId) -> Result<()> {
            self.inner.remove_table(table_id).await
        }
        async fn set_column_schema(
            &mut self,
            table: TableId,
            field_id: FieldId,
            schema: ColumnSchema,
        ) -> Result<()> {
            self.inner.set_column_schema(table, field_id, schema).await
        }
        async fn rename_field(
            &mut self,
            table: TableId,
            field_id: FieldId,
            name: String,
        ) -> Result<()> {
            self.inner.rename_field(table, field_id, name).await
        }
        async fn active_table(&self) -> Result<Option<TableId>> {
            self.inner.active_table().await
        }
        async fn set_active_table(&mut self, table_id: Option<TableId>) -> Result<()> {
            self.inner.set_active_table(table_id).await
        }
        async fn snapshot(&self, table_id: &TableId) -> Result<Vec<Vec<String>>> {
            self.inner.snapshot(table_id).await
        }
        async fn get_data<'a>(&'a self, view: &View) -> Result<crate::value::Values2DRef<'a>> {
            self.inner.get_data(view).await
        }
        async fn set_data<'a, 'b>(
            &'a mut self,
            table: TableId,
            pos: &Pos,
            data: Values2D,
        ) -> Result<()> {
            self.inner.set_data(table, pos, data).await
        }
        async fn add_row<'a>(
            &'a mut self,
            table: TableId,
            field_id: FieldId,
            row_index: Index,
            row: Values,
        ) -> Result<()> {
            self.inner.add_row(table, field_id, row_index, row).await
        }
        async fn add_column<'a>(
            &'a mut self,
            table: TableId,
            field_id: FieldId,
            column_index: Index,
            column_transposed: Values,
        ) -> Result<()> {
            self.inner
                .add_column(table, field_id, column_index, column_transposed)
                .await
        }
        async fn remove_row<'a>(&'a mut self, table: TableId, row_index: Index) -> Result<()> {
            self.inner.remove_row(table, row_index).await
        }
        async fn remove_column<'a>(&'a mut self, table: TableId, field_id: FieldId) -> Result<()> {
            self.inner.remove_column(table, field_id).await
        }
        async fn move_column<'a>(
            &'a mut self,
            table: TableId,
            from: Index,
            to: Index,
        ) -> Result<()> {
            self.inner.move_column(table, from, to).await
        }
        async fn setup(&mut self) -> Result<()> {
            self.inner.setup().await
        }
        async fn flush(&mut self) -> Result<()> {
            self.inner.flush().await
        }
        async fn destroy(&mut self) -> Result<()> {
            self.inner.destroy().await
        }
    }

    #[async_trait::async_trait]
    impl ReplicationSync for InMemoryRemote {
        async fn export_snapshot(&self) -> Result<BackendSnapshot> {
            Ok(snapshot_from_in_memory(&self.inner, None))
        }
        async fn import_snapshot(&mut self, snapshot: BackendSnapshot) -> Result<SyncReport> {
            apply_snapshot_keep_both(&mut self.inner, snapshot).await
        }
    }

    #[tokio::test]
    async fn apply_snapshot_inserts_missing_table() {
        let mut cache = InMemoryBackend::new(BackendOptions::local_sqlite());
        let table = Table::named(TableName {
            name: Some("Remote".to_string()),
            clash: 0,
        });
        let id = table.id();
        let snapshot = BackendSnapshot {
            cursor: None,
            tables: vec![crate::sync::TableSnapshot {
                id,
                table,
                data: Values2D::default(),
            }],
            tags: vec![],
            views: vec![],
            active_table: None,
        };
        let report = apply_snapshot_keep_both(&mut cache, snapshot)
            .await
            .unwrap();
        assert_eq!(report.tables_applied, 1);
        assert!(report.conflicts.is_empty());
        let listed = cache.list_tables().await.unwrap();
        assert!(listed.iter().any(|t| t.id == id));
    }

    #[tokio::test]
    async fn apply_snapshot_keeps_local_on_table_id_conflict() {
        let mut cache = InMemoryBackend::new(BackendOptions::local_sqlite());
        let table = Table::named(TableName {
            name: Some("Same".to_string()),
            clash: 0,
        });
        let id = table.id();
        cache.insert(id, table.clone()).await.unwrap();

        let snapshot = BackendSnapshot {
            cursor: None,
            tables: vec![crate::sync::TableSnapshot {
                id,
                table,
                data: Values2D::default(),
            }],
            tags: vec![],
            views: vec![],
            active_table: None,
        };
        let report = apply_snapshot_keep_both(&mut cache, snapshot)
            .await
            .unwrap();
        assert_eq!(report.tables_applied, 0);
        assert!(report.conflicts.is_empty());
        let listed = cache.list_tables().await.unwrap();
        assert_eq!(listed.len(), 1);
    }

    #[tokio::test]
    async fn shared_row_id_keeps_local_and_appends_conflict_copy() {
        let mut cache = InMemoryBackend::new(BackendOptions::local_sqlite());
        let mut table = Table::named(TableName {
            name: Some("T".into()),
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
        let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1i32)]).unwrap();
        let id = table.id();
        cache.insert_with_data(id, table.clone(), data).unwrap();

        let incoming_data =
            Values2D::new(Index::new(1), Index::new(1), vec![Box::new(9i32)]).unwrap();
        let snapshot = BackendSnapshot {
            cursor: None,
            tables: vec![crate::sync::TableSnapshot {
                id,
                table,
                data: incoming_data,
            }],
            tags: vec![],
            views: vec![],
            active_table: None,
        };
        let report = apply_snapshot_keep_both(&mut cache, snapshot)
            .await
            .unwrap();
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].row_field_id, Some(row));
        let local = cache.get(&id).await.unwrap();
        assert_eq!(local.shape.rows.order(), &[row, 21]);
    }

    #[tokio::test]
    async fn remote_only_row_is_appended_without_conflict() {
        let mut cache = InMemoryBackend::new(BackendOptions::local_sqlite());
        let mut table = Table::named(TableName {
            name: Some("T".into()),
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
        let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1i32)]).unwrap();
        let id = table.id();
        cache.insert_with_data(id, table.clone(), data).unwrap();

        let mut incoming_table = table.clone();
        incoming_table.shape.rows.add(None, 30).unwrap();
        let incoming_data = Values2D::new(
            Index::new(1),
            Index::new(2),
            vec![Box::new(1i32), Box::new(2i32)],
        )
        .unwrap();
        let snapshot = BackendSnapshot {
            cursor: None,
            tables: vec![crate::sync::TableSnapshot {
                id,
                table: incoming_table,
                data: incoming_data,
            }],
            tags: vec![],
            views: vec![],
            active_table: None,
        };
        let report = apply_snapshot_keep_both(&mut cache, snapshot)
            .await
            .unwrap();
        assert_eq!(report.conflicts.len(), 0);
        assert_eq!(report.rows_applied, 1);
        let local = cache.get(&id).await.unwrap();
        assert_eq!(local.shape.rows.order(), &[row, 30]);
    }

    #[tokio::test]
    async fn identical_shared_row_is_idempotent_no_conflict() {
        let mut cache = InMemoryBackend::new(BackendOptions::local_sqlite());
        let mut table = Table::named(TableName {
            name: Some("T".into()),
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
        let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(7i32)]).unwrap();
        let id = table.id();
        cache
            .insert_with_data(id, table.clone(), data.clone())
            .unwrap();

        let snapshot = BackendSnapshot {
            cursor: None,
            tables: vec![crate::sync::TableSnapshot { id, table, data }],
            tags: vec![],
            views: vec![],
            active_table: None,
        };
        let report = apply_snapshot_keep_both(&mut cache, snapshot)
            .await
            .unwrap();
        assert!(report.conflicts.is_empty());
        assert_eq!(report.rows_applied, 0);
        let local = cache.get(&id).await.unwrap();
        assert_eq!(local.shape.rows.order(), &[row]);
    }

    #[tokio::test]
    async fn schema_drift_is_reported_and_local_table_kept() {
        let mut cache = InMemoryBackend::new(BackendOptions::local_sqlite());
        let mut table = Table::named(TableName {
            name: Some("T".into()),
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
        let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1i32)]).unwrap();
        let id = table.id();
        cache.insert_with_data(id, table.clone(), data).unwrap();

        let mut incoming = table.clone();
        let col2 = 99u32;
        incoming
            .shape
            .add_field(FieldInfo::new(col2, Some("d".into()), 1i32.make_info()))
            .unwrap();
        incoming.shape.columns = crate::shape::Dimension::default();
        incoming.shape.columns.add(None, col2).unwrap();
        let incoming_data =
            Values2D::new(Index::new(1), Index::new(1), vec![Box::new(2i32)]).unwrap();
        let snapshot = BackendSnapshot {
            cursor: None,
            tables: vec![crate::sync::TableSnapshot {
                id,
                table: incoming,
                data: incoming_data,
            }],
            tags: vec![],
            views: vec![],
            active_table: None,
        };
        let report = apply_snapshot_keep_both(&mut cache, snapshot)
            .await
            .unwrap();
        assert_eq!(report.conflicts.len(), 1);
        assert!(report.conflicts[0].note.contains("schema drift"));
        let local = cache.get(&id).await.unwrap();
        assert_eq!(local.shape.columns.order(), &[col]);
    }

    #[tokio::test]
    async fn cached_remote_pull_round_trip() {
        let mut remote = InMemoryRemote::new();
        let mut table = Table::named(TableName {
            name: Some("R".into()),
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
        let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(7i32)]).unwrap();
        let id = table.id();
        remote.inner.insert_with_data(id, table, data).unwrap();

        let cache = InMemoryBackend::new(BackendOptions::local_sqlite());
        let mut synced =
            CachedRemoteBackend::new(Arc::new(RwLock::new(cache)), Arc::new(RwLock::new(remote)));
        let report = synced.pull().await.unwrap();
        assert_eq!(report.tables_applied, 1);
        let listed = synced.cache().read().await.list_tables().await.unwrap();
        assert!(listed.iter().any(|t| t.id == id));
    }
}
