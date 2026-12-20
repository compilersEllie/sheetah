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

/// Apply a whole-backend snapshot into `cache` using row-level keep-both.
///
/// v0 behavior (conservative, never silently overwrite):
/// - tables missing locally are inserted with their snapshot data.
/// - tables present locally: row ids present in both are reported as keep-both
///   conflicts (local kept; conflict copy materialization pending). Row ids only
///   in the snapshot are reported as pending appends (no overwrite).
pub async fn apply_snapshot_keep_both<C: Backend>(
    cache: &mut C,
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
                    // Keep local row, append incoming as a conflict copy with a fresh id.
                    let conflict_row = next_field_id;
                    next_field_id = next_field_id.saturating_add(1);
                    let at = Index::new(local_len);
                    if cache.add_row(id, conflict_row, at, values).await.is_ok() {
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
                } else {
                    // Row exists only remotely: append safely (no overwrite).
                    let at = Index::new(local_len);
                    cache.add_row(id, row_id, at, values).await?;
                    report.rows_applied += 1;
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
    use crate::backend::BackendOptions;
    use crate::backends::in_memory::InMemoryBackend;
    use crate::table::{Table, TableName};
    use crate::value::Values2D;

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
        // Empty-shape table: no row ids to conflict on; local copy is kept.
        assert!(report.conflicts.is_empty());
        let listed = cache.list_tables().await.unwrap();
        assert_eq!(listed.len(), 1);
    }
    #[tokio::test]
    async fn remote_only_row_is_appended_without_conflict() {
        use crate::shape::FieldInfo;
        use crate::value::Value;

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
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.rows_applied, 2);
        let local = cache.get(&id).await.unwrap();
        assert_eq!(local.shape.rows.order(), &[row, 21, 30]);
    }
}
