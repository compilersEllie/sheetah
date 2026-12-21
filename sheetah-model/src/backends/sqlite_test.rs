use super::*;
use crate::backend::TableSummary;
use crate::optic::OpticId;
use crate::schema::{ColumnKind, ColumnSchema, NumberKind};
use crate::shape::{FieldInfo, SortOrder};
use crate::table::TableName;
use crate::value::{Blank, ValueInfo};
use crate::view::{Predicate, ViewFilter};
use time::Date;

fn options(path: &Path) -> BackendOptions {
    BackendOptions {
        name: "local".to_string(),
        version: "0".to_string(),
        relative_path: path.to_path_buf(),
        connection: None,
    }
}

fn test_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "sheetah-sqlite-{}-{name}.sqlite",
        std::process::id()
    ))
}

fn sheet(name: &str) -> Result<Table> {
    let mut table = Table::named(TableName {
        name: Some(name.to_string()),
        clash: 0,
    });
    for id in 1..=4 {
        table
            .shape
            .add_field(FieldInfo::new(id, None, ValueInfo::default()))?;
    }
    for id in 1..=2 {
        table.shape.columns.add(None, id)?;
        table.shape.rows.add(None, id + 1)?;
    }
    Ok(table)
}

#[tokio::test]
async fn sqlite_set_cell_rejects_out_of_range_positions_without_changing_data() -> Result<()> {
    let path = test_path("set-cell-out-of-range");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;
    let before = backend.snapshot(&id).await?;

    let invalid = Pos {
        column: Index::new(99),
        row: Index::new(0),
    };
    let result = backend
        .set_cell(id, &invalid, Box::new("nope".to_string()))
        .await;
    assert!(matches!(
        result,
        Err(SheetahError::DimensionMismatch { .. })
    ));
    assert_eq!(backend.snapshot(&id).await?, before);
    Ok(())
}

#[tokio::test]
async fn sqlite_set_cell_persists_one_change_without_rewriting_unrelated_cells() -> Result<()> {
    let path = test_path("set-cell");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend
        .set_column_schema(id, 1, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    backend.flush().await?;

    let pos = Pos {
        column: Index::new(0),
        row: Index::new(0),
    };
    backend
        .set_cell(id, &pos, Box::new("hello".to_string()))
        .await?;
    let snapshot = backend.snapshot(&id).await?;
    assert_eq!(snapshot[0][0], "hello");
    assert_eq!(snapshot[0][1], "0");
    assert_eq!(snapshot[1][0], "0");

    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    let snapshot = reopened.snapshot(&id).await?;
    assert_eq!(snapshot[0][0], "hello");
    assert_eq!(snapshot[0][1], "0");
    assert_eq!(snapshot[1][0], "0");
    Ok(())
}

#[tokio::test]
async fn sqlite_set_cell_leaves_unrelated_tables_unchanged() -> Result<()> {
    let path = test_path("set-cell-unrelated-tables");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let target = sheet("Sheet1")?;
    let target_id = target.id();
    backend.insert(target_id, target).await?;

    let other = sheet("Other")?;
    let other_id = other.id();
    backend.insert(other_id, other).await?;
    backend
        .set_data(
            other_id,
            &Pos::default(),
            Values2D::new(Index::new(1), Index::new(1), vec![Box::new(42i32)])?,
        )
        .await?;
    backend.flush().await?;
    let before_other = backend.snapshot(&other_id).await?;

    backend
        .set_cell(target_id, &Pos::default(), Box::new("changed".to_string()))
        .await?;
    assert_eq!(backend.snapshot(&other_id).await?, before_other);

    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    assert_eq!(reopened.snapshot(&other_id).await?, before_other);
    Ok(())
}

#[tokio::test]
async fn sqlite_set_cell_falls_back_to_rebuild_when_schema_changes() -> Result<()> {
    let path = test_path("set-cell-schema-change");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend
        .set_data(
            id,
            &Pos::default(),
            Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1i32)])?,
        )
        .await?;
    backend.flush().await?;

    let pos = Pos {
        column: Index::new(0),
        row: Index::new(1),
    };
    let widened = i32::MAX as i64 + 1;
    backend.set_cell(id, &pos, Box::new(widened)).await?;

    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    let snapshot = reopened.snapshot(&id).await?;
    assert_eq!(snapshot[0][0], "1");
    assert_eq!(snapshot[1][0], widened.to_string());
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_round_trips_cells_and_growth() -> Result<()> {
    let path = test_path("roundtrip");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    for field_id in [1, 2] {
        backend
            .set_column_schema(id, field_id, ColumnSchema::manual(ColumnKind::Text))
            .await?;
    }
    backend
        .set_data(
            id,
            &Pos {
                column: Index::new(1),
                row: Index::new(0),
            },
            Values2D::new(Index::new(1), Index::new(1), vec![Box::new(42i32)])?,
        )
        .await?;
    backend
        .add_row(
            id,
            3,
            Index::new(2),
            vec![Box::new("left".to_string()), Box::new("right".to_string())],
        )
        .await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert!(
        reloaded
            .list_tables()
            .await?
            .iter()
            .any(|table| table.id == id)
    );

    let snapshot = reloaded.snapshot(&id).await?;
    assert_eq!(snapshot.len(), 3);
    assert_eq!(snapshot[0][1], "42");
    assert_eq!(snapshot[2][0], "left");
    assert_eq!(snapshot[2][1], "right");

    reloaded.destroy().await?;
    assert!(!path.exists());
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_lists_persisted_tables() -> Result<()> {
    let path = test_path("list");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let beta = sheet("Beta")?;
    let beta_id = beta.id();
    let alpha = sheet("Alpha")?;
    let alpha_id = alpha.id();
    backend.insert(beta_id, beta).await?;
    backend.insert(alpha_id, alpha).await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert_eq!(
        reloaded.list_tables().await?,
        vec![
            TableSummary {
                id: alpha_id,
                name: "Alpha".to_string(),
            },
            TableSummary {
                id: beta_id,
                name: "Beta".to_string(),
            },
        ]
    );

    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_persists_rename_under_original_id() -> Result<()> {
    let path = test_path("rename");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let first = sheet("Sheet1")?;
    let first_id = first.id();
    let second = sheet("Sheet2")?;
    let second_id = second.id();
    backend.insert(first_id, first).await?;
    backend.insert(second_id, second).await?;
    backend.rename_table(first_id, "Budget".to_string()).await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert_eq!(
        reloaded.list_tables().await?,
        vec![
            TableSummary {
                id: first_id,
                name: "Budget".to_string(),
            },
            TableSummary {
                id: second_id,
                name: "Sheet2".to_string(),
            },
        ]
    );
    assert_eq!(reloaded.snapshot(&first_id).await?.len(), 2);

    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_persists_tags_across_reload() -> Result<()> {
    let path = test_path("tags");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let table_id = table.id();
    backend.insert(table_id, table).await?;
    backend
        .set_tags(
            crate::tags::TaggedItem::Table(table_id),
            vec![
                "#Sales".to_string(),
                "finance".to_string(),
                "sales".to_string(),
            ],
        )
        .await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    let item = crate::tags::TaggedItem::Table(table_id);
    assert_eq!(
        reloaded.tags_for(item).await?,
        vec!["finance".to_string(), "sales".to_string()]
    );
    assert_eq!(reloaded.items_with_tag("#finance").await?, vec![item]);
    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_duplicate_rename() -> Result<()> {
    let path = test_path("duplicate");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let first = sheet("Sheet1")?;
    let first_id = first.id();
    let second = sheet("Sheet2")?;
    let second_id = second.id();
    backend.insert(first_id, first).await?;
    backend.insert(second_id, second).await?;

    let duplicate = backend.rename_table(first_id, "Sheet2".to_string()).await;
    assert!(matches!(duplicate, Err(SheetahError::DuplicateTable(_))));
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert_eq!(
        reloaded.list_tables().await?,
        vec![
            TableSummary {
                id: first_id,
                name: "Sheet1".to_string(),
            },
            TableSummary {
                id: second_id,
                name: "Sheet2".to_string(),
            },
        ]
    );

    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_persists_table_removal() -> Result<()> {
    let path = test_path("remove");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let removed = sheet("Sheet1")?;
    let removed_id = removed.id();
    let kept = sheet("Sheet2")?;
    let kept_id = kept.id();
    backend.insert(removed_id, removed).await?;
    backend.insert(kept_id, kept).await?;
    backend
        .set_data(
            removed_id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(Index::new(1), Index::new(1), vec![Box::new(7i32)])?,
        )
        .await?;
    backend.remove_table(removed_id).await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert_eq!(
        reloaded.list_tables().await?,
        vec![TableSummary {
            id: kept_id,
            name: "Sheet2".to_string(),
        }]
    );
    assert!(reloaded.snapshot(&removed_id).await.is_err());
    assert_eq!(reloaded.snapshot(&kept_id).await?.len(), 2);

    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_persists_active_table_selection() -> Result<()> {
    let path = test_path("active");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    assert_eq!(backend.active_table().await?, None);

    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;
    backend.set_active_table(Some(id)).await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert_eq!(reloaded.active_table().await?, Some(id));

    reloaded.set_active_table(None).await?;
    drop(reloaded);

    let mut cleared = SqliteBackend::new(options(&path));
    cleared.setup().await?;
    assert_eq!(cleared.active_table().await?, None);
    cleared.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_persists_active_view_selection() -> Result<()> {
    let path = test_path("active-view");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;
    assert_eq!(backend.active_view(id).await?, None);

    backend.set_active_view(id, Some(ViewId::new(3))).await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert_eq!(reloaded.active_view(id).await?, Some(ViewId::new(3)));

    // A second table's row is independent.
    let other = sheet("Sheet2")?;
    let other_id = other.id();
    reloaded.insert(other_id, other).await?;
    reloaded
        .set_active_view(other_id, Some(ViewId::new(5)))
        .await?;
    assert_eq!(reloaded.active_view(id).await?, Some(ViewId::new(3)));
    assert_eq!(reloaded.active_view(other_id).await?, Some(ViewId::new(5)));

    reloaded.set_active_view(id, None).await?;
    drop(reloaded);

    let mut cleared = SqliteBackend::new(options(&path));
    cleared.setup().await?;
    assert_eq!(cleared.active_view(id).await?, None);
    assert_eq!(cleared.active_view(other_id).await?, Some(ViewId::new(5)));
    cleared.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_drops_a_removed_tables_active_view_row() -> Result<()> {
    let path = test_path("active-view-remove");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;
    backend.set_active_view(id, Some(ViewId::new(1))).await?;

    backend.remove_table(id).await?;
    drop(backend);

    // The sheetah_meta row is gone immediately, without an intervening flush.
    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert_eq!(reloaded.active_view(id).await?, None);
    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_active_view_tolerates_a_malformed_meta_row() -> Result<()> {
    let path = test_path("active-view-malformed");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    {
        let connection = backend.connection.lock().await;
        let sqlite = connection.as_ref().expect("open sqlite connection");
        sqlite
            .execute(
                "INSERT INTO sheetah_meta (key, value) VALUES (?, ?)",
                params![active_view_key(TableId::new(1)), "not-a-view-id"],
            )
            .expect("insert malformed active view id");
    }

    // Restoring a view must never fail a load, like a stored sort for a missing column:
    // the row is ignored and the caller falls back to the first listed view.
    assert_eq!(backend.active_view(TableId::new(1)).await?, None);
    backend.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn active_view_before_setup_returns_backend_error() {
    let mut backend = SqliteBackend::new(options(&test_path("active-view-before-setup")));

    assert!(matches!(
        backend.active_view(TableId::new(1)).await,
        Err(SheetahError::BackendError(_))
    ));
    assert!(matches!(
        backend
            .set_active_view(TableId::new(1), Some(ViewId::new(1)))
            .await,
        Err(SheetahError::BackendError(_))
    ));
    assert!(matches!(
        backend.set_active_view(TableId::new(1), None).await,
        Err(SheetahError::BackendError(_))
    ));
}

#[tokio::test]
async fn sqlite_backend_flushes_removed_views() -> Result<()> {
    let path = test_path("view-remove");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;

    let mut first = ViewDefinition::implicit(id);
    first.name = "first".to_string();
    let mut second = ViewDefinition::implicit(id);
    second.id = ViewId::new(2);
    second.name = "second".to_string();
    second.ordinal = 1;
    backend.set_view(&first).await?;
    backend.set_view(&second).await?;
    backend.flush().await?;

    backend.remove_view(id, first.id).await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    let views = reloaded.list_views(id).await?;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name, "second");
    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_flushes_unnamed_table() -> Result<()> {
    let path = test_path("empty");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = Table::unnamed();
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;
    backend.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_round_trips_added_column() -> Result<()> {
    let path = test_path("add-column");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend
        .add_column(
            id,
            5,
            Index::new(2),
            vec![
                Box::new("new".to_string()) as Box<dyn Value>,
                Box::new(9i32),
            ],
        )
        .await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    let snapshot = reloaded.snapshot(&id).await?;
    assert_eq!(snapshot.len(), 2);
    assert_eq!(snapshot[0].len(), 3);
    assert_eq!(snapshot[0][2], "new");
    assert_eq!(snapshot[1][2], "9");

    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_round_trips_view_definitions() -> Result<()> {
    let path = test_path("view-roundtrip");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    assert!(backend.list_views(id).await?.is_empty());

    let mut view = ViewDefinition::implicit(id);
    view.name = "sorted".to_string();
    view.ordinal = 3;
    view.spec.sorts = vec![(1, SortOrder::Ascending)];
    view.spec.filters = vec![ViewFilter {
        field: 1,
        predicate: Predicate::Equals("done".to_string()),
    }];
    backend.set_view(&view).await?;
    // Storing an empty sort and filter list must clear the definition, not resurrect the
    // old order on the next load.
    let mut cleared = view.clone();
    cleared.spec.sorts = Vec::new();
    cleared.spec.filters = Vec::new();
    backend.set_view(&cleared).await?;
    backend.flush().await?;

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    let views = reloaded.list_views(id).await?;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name, "sorted");
    assert_eq!(views[0].ordinal, 3);
    assert!(views[0].spec.sorts.is_empty());
    assert!(views[0].spec.filters.is_empty());

    // An upsert keeps a single row with the newest definition.
    let mut updated = view;
    updated.spec.sorts = vec![(2, SortOrder::Descending)];
    updated.spec.filters = vec![ViewFilter {
        field: 2,
        predicate: Predicate::NonBlank,
    }];
    reloaded.set_view(&updated).await?;
    reloaded.flush().await?;
    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    let views = reopened.list_views(id).await?;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].spec.sorts, vec![(2, SortOrder::Descending)]);
    assert_eq!(
        views[0].spec.filters,
        vec![ViewFilter {
            field: 2,
            predicate: Predicate::NonBlank,
        }]
    );

    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_blank_rename() -> Result<()> {
    let path = test_path("blank-rename");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;

    for name in ["", "   "] {
        let result = backend.rename_table(id, name.to_string()).await;
        assert!(matches!(result, Err(SheetahError::InvalidTableName(_))));
    }
    assert_eq!(backend.get(&id).await?.display_name(), "Sheet1");

    backend.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn active_table_before_setup_returns_backend_error() {
    let mut backend = SqliteBackend::new(options(&test_path("active-before-setup")));

    assert!(matches!(
        backend.active_table().await,
        Err(SheetahError::BackendError(_))
    ));
    assert!(matches!(
        backend.set_active_table(Some(TableId::new(1))).await,
        Err(SheetahError::BackendError(_))
    ));
    assert!(matches!(
        backend.set_active_table(None).await,
        Err(SheetahError::BackendError(_))
    ));
}

#[tokio::test]
async fn active_table_rejects_malformed_id() -> Result<()> {
    let path = test_path("malformed-active");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    {
        let connection = backend.connection.lock().await;
        let sqlite = connection.as_ref().expect("open sqlite connection");
        sqlite
            .execute(
                "INSERT INTO sheetah_meta (key, value) VALUES (?, ?)",
                params![ACTIVE_TABLE_KEY, "not-a-table-id"],
            )
            .expect("insert malformed active id");
    }

    assert!(matches!(
        backend.active_table().await,
        Err(SheetahError::BackendError(_))
    ));

    backend.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_flush_before_setup_returns_backend_error() {
    let mut backend = SqliteBackend::new(options(&test_path("flush-before-setup")));
    assert!(matches!(
        backend.flush().await,
        Err(SheetahError::BackendError(_))
    ));
}

#[tokio::test]
async fn sqlite_destroy_before_setup_is_noop() -> Result<()> {
    let path = test_path("destroy-before-setup");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.destroy().await?;

    assert!(!path.exists());
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_stores_values_in_native_typed_columns() -> Result<()> {
    let path = test_path("native-columns");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend
        .set_column_schema(id, 2, ColumnSchema::manual(ColumnKind::Bool))
        .await?;
    backend
        .set_data(
            id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(
                Index::new(1),
                Index::new(2),
                vec![Box::new(42i32), Box::new(43i32)],
            )?,
        )
        .await?;
    backend
        .set_data(
            id,
            &Pos {
                column: Index::new(1),
                row: Index::new(0),
            },
            Values2D::new(
                Index::new(1),
                Index::new(2),
                vec![Box::new(true), Box::new(false)],
            )?,
        )
        .await?;
    backend.flush().await?;
    drop(backend);

    let sqlite = Connection::open(&path).map_err(|error| backend_error("open sqlite", error))?;
    let data_table = data_table_name(id);
    let mut columns = sqlite
        .prepare("SELECT name, type FROM pragma_table_info(?) ORDER BY cid")
        .map_err(|error| backend_error("prepare pragma", error))?;
    let affinities: Vec<(String, String)> = columns
        .query_map(params![data_table], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|error| backend_error("read pragma", error))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|error| backend_error("collect pragma", error))?;
    assert!(affinities.contains(&("col_1".to_string(), "INTEGER".to_string())));
    assert!(affinities.contains(&("col_2".to_string(), "INTEGER".to_string())));
    drop(columns);

    let numbered: (String, i64) = sqlite
        .query_row(
            &format!("SELECT typeof(\"col_1\"), \"col_1\" FROM \"{data_table}\" WHERE _row = 0"),
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| backend_error("read native number", error))?;
    assert_eq!(numbered, ("integer".to_string(), 42));

    let boolean: i64 = sqlite
        .query_row(
            &format!("SELECT \"col_2\" FROM \"{data_table}\" WHERE _row = 0"),
            [],
            |row| row.get(0),
        )
        .map_err(|error| backend_error("read native bool", error))?;
    assert_eq!(boolean, 1);

    let legacy_tables: i64 = sqlite
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('tables', 'cells')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| backend_error("check legacy tables", error))?;
    assert_eq!(legacy_tables, 0);
    let json_columns: i64 = sqlite
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE sql LIKE '%table_json%' OR sql LIKE '%value_json%'",
                [],
                |row| row.get(0),
            )
            .map_err(|error| backend_error("check json columns", error))?;
    assert_eq!(json_columns, 0);

    drop(sqlite);
    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_round_trips_manual_schema_and_dates() -> Result<()> {
    let path = test_path("manual-schema");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend
        .set_column_schema(id, 1, ColumnSchema::manual(ColumnKind::Date))
        .await?;
    let date = Date::from_calendar_date(2026, time::Month::January, 2).expect("valid date");
    backend
        .set_data(
            id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(
                Index::new(1),
                Index::new(2),
                vec![Box::new(date), Box::new(Blank)],
            )?,
        )
        .await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    let field = reloaded
        .get(&id)
        .await?
        .shape
        .field(1)
        .expect("stored field")
        .clone();
    assert_eq!(field.schema(), ColumnSchema::manual(ColumnKind::Date));
    assert_eq!(reloaded.snapshot(&id).await?[0][0], "2026-01-02");

    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_round_trips_value_info_metadata() -> Result<()> {
    let path = test_path("value-info");
    let _ = std::fs::remove_file(&path);

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let mut table = sheet("Sheet1")?;
    let id = table.id();
    let mut kind = ValueInfo::new("custom".to_string(), 99);
    kind.set_format(OpticId::new(7));
    table
        .shape
        .field_mut(1)
        .expect("field 1")
        .set_kind(kind.clone());
    backend.insert(id, table).await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    let field = reloaded
        .get(&id)
        .await?
        .shape
        .field(1)
        .expect("stored field");
    assert_eq!(field.kind().name(), "custom");
    assert_eq!(field.kind().type_id_hash(), 99);
    assert_eq!(field.kind().format(), &Some(OpticId::new(7)));

    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_legacy_json_database() -> Result<()> {
    let path = test_path("legacy-json");
    let _ = std::fs::remove_file(&path);
    {
        let sqlite =
            Connection::open(&path).map_err(|error| backend_error("open sqlite", error))?;
        sqlite
            .execute_batch("CREATE TABLE tables (id TEXT PRIMARY KEY, table_json TEXT NOT NULL);")
            .map_err(|error| backend_error("create legacy table", error))?;
    }

    let mut backend = SqliteBackend::new(options(&path));
    assert!(matches!(
        backend.setup().await,
        Err(SheetahError::LegacySqliteFormat)
    ));

    std::fs::remove_file(path).ok();
    Ok(())
}

#[test]
fn sql_value_uses_native_sqlite_types() -> Result<()> {
    use rusqlite::types::Value as SqlValue;

    assert_eq!(sql_value(&Blank, ColumnKind::Text)?, SqlValue::Null);
    assert_eq!(sql_value(&true, ColumnKind::Bool)?, SqlValue::Integer(1));
    assert_eq!(
        sql_value(&"2026-01-02".to_string(), ColumnKind::Date)?,
        SqlValue::Text("2026-01-02".to_string())
    );
    assert_eq!(
        sql_value(&-7i8, ColumnKind::Number(NumberKind::I8))?,
        SqlValue::Integer(-7)
    );
    assert_eq!(
        sql_value(&1234i16, ColumnKind::Number(NumberKind::I16))?,
        SqlValue::Integer(1234)
    );
    assert_eq!(
        sql_value(&42i32, ColumnKind::Number(NumberKind::I32))?,
        SqlValue::Integer(42)
    );
    assert_eq!(
        sql_value(&9i64, ColumnKind::Number(NumberKind::I64))?,
        SqlValue::Integer(9)
    );
    assert_eq!(
        sql_value(&5i128, ColumnKind::Number(NumberKind::I128))?,
        SqlValue::Integer(5)
    );
    assert_eq!(
        sql_value(&1.25f32, ColumnKind::Number(NumberKind::F32))?,
        SqlValue::Real(1.25)
    );
    assert_eq!(
        sql_value(&2.5f64, ColumnKind::Number(NumberKind::F64))?,
        SqlValue::Real(2.5)
    );
    assert!(
        sql_value(
            &(i64::MAX as i128 + 1),
            ColumnKind::Number(NumberKind::I128)
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn value_from_sql_reads_native_types() -> Result<()> {
    use rusqlite::types::Value as SqlValue;

    let sqlite =
        Connection::open_in_memory().map_err(|error| backend_error("open sqlite", error))?;
    let read = |stored: SqlValue, kind: ColumnKind| -> Result<String> {
        sqlite
            .query_row("SELECT ?1", params![stored], |row| {
                Ok(value_from_sql(row, 0, kind).map(|value| value.to_text()))
            })
            .map_err(|error| backend_error("query sqlite", error))?
    };

    assert_eq!(read(SqlValue::Null, ColumnKind::Text)?, "");
    assert_eq!(read(SqlValue::Integer(1), ColumnKind::Bool)?, "true");
    assert_eq!(read(SqlValue::Integer(42), ColumnKind::Text)?, "42");
    assert_eq!(
        read(SqlValue::Integer(42), ColumnKind::Number(NumberKind::F32))?,
        "42.0"
    );
    assert_eq!(
        read(SqlValue::Integer(42), ColumnKind::Number(NumberKind::I64))?,
        "42"
    );
    assert_eq!(
        read(SqlValue::Integer(42), ColumnKind::Number(NumberKind::I128))?,
        "42"
    );
    assert_eq!(
        read(SqlValue::Real(1.5), ColumnKind::Number(NumberKind::F32))?,
        "1.5"
    );
    assert_eq!(
        read(SqlValue::Real(1.5), ColumnKind::Number(NumberKind::F64))?,
        "1.5"
    );
    assert_eq!(read(SqlValue::Real(1.5), ColumnKind::Text)?, "1.5");
    assert_eq!(
        read(SqlValue::Text("hello".to_string()), ColumnKind::Text)?,
        "hello"
    );

    assert!(
        read(
            SqlValue::Integer(i64::MAX),
            ColumnKind::Number(NumberKind::I8)
        )
        .is_err()
    );
    assert!(
        read(
            SqlValue::Integer(i64::MAX),
            ColumnKind::Number(NumberKind::I16)
        )
        .is_err()
    );
    assert!(
        read(
            SqlValue::Integer(i64::MAX),
            ColumnKind::Number(NumberKind::I32)
        )
        .is_err()
    );
    assert!(read(SqlValue::Real(1.5), ColumnKind::Bool).is_err());
    assert!(read(SqlValue::Blob(vec![0xff]), ColumnKind::Text).is_err());
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_unknown_schema_format() -> Result<()> {
    let path = test_path("unknown-format");
    let _ = std::fs::remove_file(&path);
    {
        let sqlite =
            Connection::open(&path).map_err(|error| backend_error("open sqlite", error))?;
        sqlite
            .execute_batch(SCHEMA)
            .map_err(|error| backend_error("create sqlite schema", error))?;
        sqlite
            .execute(
                "INSERT INTO sheetah_meta (key, value) VALUES (?, ?)",
                params![FORMAT_KEY, "future"],
            )
            .map_err(|error| backend_error("store sqlite format", error))?;
    }

    let mut backend = SqliteBackend::new(options(&path));
    let error = backend.setup().await.expect_err("unknown format");
    assert!(format!("{error}").contains("unsupported sqlite schema format: future"));

    std::fs::remove_file(path).ok();
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_reads_f64_columns_as_floats() -> Result<()> {
    let path = test_path("f64");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let table = sheet("Floats")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend
        .set_column_schema(
            id,
            1,
            ColumnSchema::manual(ColumnKind::Number(NumberKind::F64)),
        )
        .await?;
    backend
        .set_data(
            id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1.5f64)])?,
        )
        .await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert_eq!(reloaded.snapshot(&id).await?[0][0], "1.5");
    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_snapshot_of_an_empty_table_is_empty() -> Result<()> {
    let path = test_path("empty-snapshot");
    let mut backend = SqliteBackend::new(options(&path));
    let id = TableId::new(1);
    backend.insert(id, Table::unnamed()).await?;
    assert!(backend.snapshot(&id).await?.is_empty());
    Ok(())
}

#[test]
fn database_path_resolves_relative_paths_against_the_working_directory() {
    let resolved = database_path(Path::new("data/sheetah.sqlite"));
    assert!(resolved.is_absolute());
    assert!(resolved.ends_with("data/sheetah.sqlite"));

    let absolute = std::env::temp_dir().join("sheetah-absolute.sqlite");
    assert_eq!(database_path(&absolute), absolute);
}

#[tokio::test]
async fn sqlite_backend_round_trips_dependencies_derivations_and_sorts() -> Result<()> {
    let path = test_path("metadata");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let mut table = sheet("Linked")?;
    let dependency = TableName {
        name: Some("Source".to_string()),
        clash: 2,
    };
    table
        .dependencies
        .insert(dependency.clone(), TableId::new(7));
    table.derivation.push(OpticId::new(42));
    table.shape.rows.add_sort(1, SortOrder::Descending);
    table.shape.columns.add_sort(2, SortOrder::Ascending);
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;
    drop(backend);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    let restored = reloaded.get(&id).await?;
    assert_eq!(
        restored.dependencies.get(&dependency),
        Some(&TableId::new(7))
    );
    assert_eq!(restored.derivation, vec![OpticId::new(42)]);
    assert_eq!(restored.shape.rows.sort(), &[(1, SortOrder::Descending)]);
    assert_eq!(restored.shape.columns.sort(), &[(2, SortOrder::Ascending)]);
    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_an_unknown_sort_direction() -> Result<()> {
    let path = test_path("corrupt-sort");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let mut table = sheet("Sheet1")?;
    table.shape.rows.add_sort(1, SortOrder::Ascending);
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;
    drop(backend);

    let sqlite = Connection::open(&path).expect("open raw");
    sqlite
        .execute("UPDATE sheetah_meta_sorts SET direction = 'sideways'", [])
        .expect("corrupt the sort direction");
    drop(sqlite);

    let mut reloaded = SqliteBackend::new(options(&path));
    assert!(reloaded.setup().await.is_err());
    let _ = std::fs::remove_file(&path);
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_skips_unknown_tag_owners_and_invalid_tags() -> Result<()> {
    let path = test_path("odd-tags");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    backend.insert(TableId::new(1), Table::unnamed()).await?;
    backend.flush().await?;
    drop(backend);

    let sqlite = Connection::open(&path).expect("open raw");
    for (owner_kind, owner_id, tag) in [("sheet", "01", "valid"), ("table", "01", "bad tag")] {
        sqlite
            .execute(
                "INSERT INTO sheetah_meta_tags (owner_kind, owner_id, tag) VALUES (?1, ?2, ?3)",
                params![owner_kind, owner_id, tag],
            )
            .expect("insert tag row");
    }
    drop(sqlite);

    let mut reloaded = SqliteBackend::new(options(&path));
    reloaded.setup().await?;
    assert!(reloaded.list_tags().await?.is_empty());
    reloaded.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_a_malformed_tag_owner() -> Result<()> {
    let path = test_path("bad-tag-owner");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    backend.insert(TableId::new(1), Table::unnamed()).await?;
    backend.flush().await?;
    drop(backend);

    let sqlite = Connection::open(&path).expect("open raw");
    sqlite
        .execute(
            "INSERT INTO sheetah_meta_tags (owner_kind, owner_id, tag) VALUES ('table', 'zz', 'x')",
            [],
        )
        .expect("insert malformed owner");
    drop(sqlite);

    let mut reloaded = SqliteBackend::new(options(&path));
    assert!(reloaded.setup().await.is_err());
    let _ = std::fs::remove_file(&path);
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_an_unsupported_tag_schema() -> Result<()> {
    let path = test_path("tag-schema");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    backend.flush().await?;
    drop(backend);

    let sqlite = Connection::open(&path).expect("open raw");
    sqlite
        .execute_batch("DROP TABLE sheetah_meta_tags; CREATE TABLE sheetah_meta_tags (wrong TEXT);")
        .expect("replace tag table");
    drop(sqlite);

    let mut reloaded = SqliteBackend::new(options(&path));
    assert!(reloaded.setup().await.is_err());
    let _ = std::fs::remove_file(&path);
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_unknown_field_kinds_and_sources() -> Result<()> {
    let path = test_path("unknown-field");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    backend.insert(TableId::new(1), sheet("Sheet1")?).await?;
    backend.flush().await?;
    drop(backend);

    let sqlite = Connection::open(&path).expect("open raw");
    sqlite
        .execute("UPDATE sheetah_meta_fields SET column_kind = 'weird'", [])
        .expect("corrupt the column kind");
    drop(sqlite);
    let mut reloaded = SqliteBackend::new(options(&path));
    assert!(reloaded.setup().await.is_err());
    drop(reloaded);

    let sqlite = Connection::open(&path).expect("open raw");
    sqlite
        .execute(
            "UPDATE sheetah_meta_fields SET column_kind = 'text', source = 'weird'",
            [],
        )
        .expect("corrupt the schema source");
    drop(sqlite);
    let mut reloaded = SqliteBackend::new(options(&path));
    assert!(reloaded.setup().await.is_err());
    let _ = std::fs::remove_file(&path);
    Ok(())
}

#[tokio::test]
async fn sqlite_backend_rejects_a_cell_table_with_missing_rows() -> Result<()> {
    let path = test_path("missing-cell-row");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;
    drop(backend);

    let sqlite = Connection::open(&path).expect("open raw");
    sqlite
        .execute(
            &format!(
                "DELETE FROM {} WHERE _row = 1",
                quoted(&data_table_name(id))
            ),
            [],
        )
        .expect("remove a cell row");
    drop(sqlite);

    let mut reloaded = SqliteBackend::new(options(&path));
    assert!(reloaded.setup().await.is_err());
    let _ = std::fs::remove_file(&path);
    Ok(())
}

#[tokio::test]
async fn migrates_the_old_table_namespace() -> Result<()> {
    let path = test_path("meta-namespace");
    let _ = std::fs::remove_file(&path);
    let id = TableId::new(5);
    {
        let mut backend = SqliteBackend::new(options(&path));
        backend.setup().await?;
        backend
            .insert(id, crate::session::new_table("Budget", 2, 2)?)
            .await?;
        backend.flush().await?;
    }
    {
        let connection = Connection::open(&path)
            .map_err(|error| backend_error("open old-format database", error))?;
        connection
            .execute("DROP INDEX IF EXISTS sheetah_meta_tags_by_tag", [])
            .map_err(|error| backend_error("drop new tag index", error))?;
        for (new, old) in [
            ("sheetah_meta_tables", "sheetah_tables"),
            ("sheetah_meta_dependencies", "sheetah_dependencies"),
            ("sheetah_meta_derivations", "sheetah_derivations"),
            ("sheetah_meta_fields", "sheetah_fields"),
            ("sheetah_meta_dimensions", "sheetah_dimensions"),
            ("sheetah_meta_sorts", "sheetah_sorts"),
            ("sheetah_meta_tags", "sheetah_tags"),
            ("sheetah_meta_views", "sheetah_views"),
            ("sheetah_meta", "meta"),
        ] {
            connection
                .execute(&format!("ALTER TABLE {new} RENAME TO {old}"), [])
                .map_err(|error| backend_error("rename to old namespace", error))?;
        }
        let data = data_table_name(id);
        let old_data = format!("table_{:032x}", id.raw());
        connection
            .execute(&format!("ALTER TABLE {data} RENAME TO {old_data}"), [])
            .map_err(|error| backend_error("rename data table", error))?;
    }

    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;
    let tables = backend.list_tables().await?;
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].name, "Budget");
    assert_eq!(backend.snapshot(&id).await?.len(), 2);
    std::fs::remove_file(path).ok();
    Ok(())
}

/// Rewrite one cell directly in the database, bypassing the mirror, so a
/// test can tell whether a later flush rewrote that table or left it be.
async fn raw_set_first_cell(backend: &SqliteBackend, id: TableId, value: &str) -> Result<()> {
    let statement = format!(
        "UPDATE {} SET {} = ? WHERE _row = 0",
        quoted(&data_table_name(id)),
        quoted(&field_column_name(1))
    );
    let value = value.to_string();
    backend
        .run_on_connection(move |sqlite| {
            sqlite
                .execute(&statement, params![value])
                .map_err(|error| backend_error("raw cell update", error))?;
            Ok(())
        })
        .await
}

async fn raw_first_cell(backend: &SqliteBackend, id: TableId) -> Result<String> {
    let statement = format!(
        "SELECT {} FROM {} WHERE _row = 0",
        quoted(&field_column_name(1)),
        quoted(&data_table_name(id))
    );
    backend
        .run_on_connection(move |sqlite| {
            sqlite
                .query_row(&statement, [], |row| row.get::<_, String>(0))
                .map_err(|error| backend_error("raw cell read", error))
        })
        .await
}

#[tokio::test]
async fn dirty_flush_rewrites_only_changed_tables() -> Result<()> {
    let path = test_path("dirty-flush-scoped");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let first = sheet("Sheet1")?;
    let first_id = first.id();
    backend.insert(first_id, first).await?;
    let second = sheet("Sheet2")?;
    let second_id = second.id();
    backend.insert(second_id, second).await?;
    for id in [first_id, second_id] {
        backend
            .set_column_schema(id, 1, ColumnSchema::manual(ColumnKind::Text))
            .await?;
    }
    backend.flush().await?;

    // An out-of-band write to the second table must survive a flush that
    // only the first table is dirty for.
    raw_set_first_cell(&backend, second_id, "external").await?;
    backend
        .set_data(
            first_id,
            &Pos::default(),
            Values2D::new(
                Index::new(1),
                Index::new(1),
                vec![Box::new("mine".to_string())],
            )?,
        )
        .await?;
    backend.flush().await?;

    assert_eq!(raw_first_cell(&backend, first_id).await?, "mine");
    assert_eq!(raw_first_cell(&backend, second_id).await?, "external");

    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    assert_eq!(reopened.snapshot(&first_id).await?[0][0], "mine");
    assert_eq!(reopened.snapshot(&second_id).await?[0][0], "external");
    Ok(())
}

#[tokio::test]
async fn clean_flush_is_noop_and_set_cell_fast_path_stays_clean() -> Result<()> {
    let path = test_path("dirty-flush-clean");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let first = sheet("Sheet1")?;
    let first_id = first.id();
    backend.insert(first_id, first).await?;
    let second = sheet("Sheet2")?;
    let second_id = second.id();
    backend.insert(second_id, second).await?;
    for id in [first_id, second_id] {
        backend
            .set_column_schema(id, 1, ColumnSchema::manual(ColumnKind::Text))
            .await?;
    }
    backend.flush().await?;

    raw_set_first_cell(&backend, second_id, "external").await?;
    // Clean table: the single-cell UPDATE persists directly, so the
    // following flush has nothing to rewrite anywhere.
    backend
        .set_cell(first_id, &Pos::default(), Box::new("fast".to_string()))
        .await?;
    backend.flush().await?;

    assert_eq!(raw_first_cell(&backend, first_id).await?, "fast");
    assert_eq!(raw_first_cell(&backend, second_id).await?, "external");

    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    assert_eq!(reopened.snapshot(&first_id).await?[0][0], "fast");
    assert_eq!(reopened.snapshot(&second_id).await?[0][0], "external");
    Ok(())
}

#[tokio::test]
async fn dirty_meta_flush_persists_tags_and_views_without_table_changes() -> Result<()> {
    let path = test_path("dirty-flush-meta");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let table = sheet("Sheet1")?;
    let id = table.id();
    backend.insert(id, table).await?;
    backend.flush().await?;

    let item = crate::tags::TaggedItem::Table(id);
    backend.set_tags(item, vec!["budget".to_string()]).await?;
    let mut view = ViewDefinition::implicit(id);
    view.name = "Review".to_string();
    backend.set_view(&view).await?;
    backend.flush().await?;

    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    assert_eq!(reopened.tags_for(item).await?, ["budget"]);
    let views = reopened.list_views(id).await?;
    assert!(views.iter().any(|loaded| loaded.name == "Review"));
    Ok(())
}

#[tokio::test]
async fn dirty_flush_drops_removed_table_data_and_metadata() -> Result<()> {
    let path = test_path("dirty-flush-removed");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let first = sheet("Sheet1")?;
    let first_id = first.id();
    backend.insert(first_id, first).await?;
    let second = sheet("Sheet2")?;
    let second_id = second.id();
    backend.insert(second_id, second).await?;
    backend.flush().await?;

    backend.remove_table(second_id).await?;
    backend.flush().await?;

    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    let tables = reopened.list_tables().await?;
    assert_eq!(tables.len(), 1);
    let data_name = data_table_name(second_id);
    let remaining = reopened
        .run_on_connection(move |sqlite| {
            sqlite
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name = ?",
                    params![data_name],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(|error| backend_error("count data tables", error))
        })
        .await?;
    assert_eq!(remaining, 0);
    Ok(())
}

#[tokio::test]
async fn failed_flush_restores_dirty_marks() -> Result<()> {
    let path = test_path("dirty-flush-failure");
    let _ = std::fs::remove_file(&path);
    let mut backend = SqliteBackend::new(options(&path));
    backend.setup().await?;

    let first = sheet("Sheet1")?;
    let first_id = first.id();
    backend.insert(first_id, first).await?;
    backend.flush().await?;

    let second = sheet("Sheet2")?;
    let second_id = second.id();
    backend.insert(second_id, second).await?;

    // Force the flush to fail before its job runs, then restore the
    // connection: the pending insert must still persist on retry.
    let connection = {
        let mut guard = backend.connection.lock().await;
        guard.take().expect("setup opened the connection")
    };
    assert!(backend.flush().await.is_err());
    *backend.connection.lock().await = Some(connection);
    backend.flush().await?;

    let mut reopened = SqliteBackend::new(options(&path));
    reopened.setup().await?;
    let tables = reopened.list_tables().await?;
    assert_eq!(tables.len(), 2);
    Ok(())
}
