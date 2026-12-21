use crate::backend::{Backend, BackendOptions};
use crate::backends::in_memory::InMemoryBackend;
use crate::cached_remote::apply_snapshot_keep_both;
use crate::editor::Index;
use crate::sync::{BackendSnapshot, TableSnapshot};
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
        tables: vec![TableSnapshot {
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
        tables: vec![TableSnapshot {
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
async fn diverged_table_appends_remote_only_row_and_copies_conflicting_row() {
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
        tables: vec![TableSnapshot {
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
    // Row 20 exists locally (kept as local + incoming conflict copy) and row 30 is remote-only.
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(report.rows_applied, 2);
    let local = cache.get(&id).await.unwrap();
    assert_eq!(local.shape.rows.order(), &[row, 21, 30]);
}

#[tokio::test]
async fn pull_imports_snapshot_from_replication_sync_remote() {
    use crate::cached_remote::CachedRemoteBackend;
    use crate::shape::FieldInfo;
    use crate::value::Value;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    let mut remote = InMemoryBackend::new(BackendOptions::local_sqlite());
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
    remote.insert_with_data(id, table, data).unwrap();

    let cache = Arc::new(RwLock::new(InMemoryBackend::new(
        BackendOptions::local_sqlite(),
    )));
    let remote = Arc::new(RwLock::new(remote));
    let mut wrapper = CachedRemoteBackend::new(cache.clone(), remote);
    let report = wrapper.pull().await.unwrap();
    assert_eq!(report.tables_applied, 1);
    let listed = cache.read().await.list_tables().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "R");
    assert_eq!(listed[0].id, id);
}
