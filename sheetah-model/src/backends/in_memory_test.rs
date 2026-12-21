use super::*;
use crate::backend::{Backend, BackendOptions};
use crate::backends::in_memory::InMemoryBackend;
use crate::editor::{Index, Pos, Rect, View};
use crate::error::Result;
use crate::shape::{Dimension, Shape};
use crate::table::{Table, TableId};
use crate::value::{Values, Values2D};
use std::collections::HashMap;

#[tokio::test]
async fn test_backend_new() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let backend = InMemoryBackend::new(options.clone());
    assert_eq!(backend.name(), "test");
    assert_eq!(backend.kind(), "In Memory (volatile)");
    Ok(())
}

#[tokio::test]
async fn test_backend_insert_get() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);
    let table = Table::unnamed();

    backend.insert(table_id, table.clone()).await?;
    let retrieved = backend.get(&table_id).await?;
    assert_eq!(retrieved, &table);
    Ok(())
}

#[tokio::test]
async fn test_backend_get_mut() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);
    let table = Table::unnamed();

    backend.insert(table_id, table.clone()).await?;
    let retrieved_mut = backend.get_mut(&table_id).await?;
    assert_eq!(retrieved_mut, &table);
    Ok(())
}

#[tokio::test]
async fn test_backend_get_mut_missing() {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let result = backend.get_mut(&TableId::new(999)).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn test_backend_get_data_missing_table() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);
    let view = View {
        table: table_id,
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
        selected: vec![],
        shape: Shape::default(),
    };

    let result = backend.get_data(&view).await;
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn test_backend_data_ops() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);

    let table_id = TableId::new(1);
    let mut shape1 = Shape::default();
    shape1.columns = Dimension::default();
    shape1.columns.add(None, 0)?;
    shape1.rows = Dimension::default();
    shape1.rows.add(None, 0)?;
    let table1 = Table {
        name: None,
        dependencies: HashMap::new(),
        derivation: vec![],
        shape: shape1,
    };
    backend.insert(table_id, table1).await?;

    let pos = Pos {
        column: Index::new(0),
        row: Index::new(0),
    };

    let values1 = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(42i32)])?;
    backend.set_data(table_id, &pos, values1).await?;

    let view = View {
        table: table_id,
        cursor: pos,
        window: Rect {
            start: pos,
            columns: Index::new(1),
            rows: Index::new(1),
        },
        text_start: 0,
        text_length: 0,
        selected: vec![],
        shape: Shape::default(),
    };

    let data_ref = backend.get_data(&view).await?;
    assert_eq!(
        data_ref.get(Index::new(0), Index::new(0)).name(),
        "integer (i32)"
    );

    Ok(())
}

#[tokio::test]
async fn test_backend_set_data_dimension_mismatch_column() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);

    let mut shape = Shape::default();
    shape.columns.add(None, 1)?;
    shape.columns.add(None, 2)?;
    shape.rows.add(None, 1)?;
    shape.rows.add(None, 2)?;
    let table = Table {
        name: None,
        dependencies: HashMap::new(),
        derivation: vec![],
        shape,
    };
    backend.insert(table_id, table).await?;

    let pos = Pos {
        column: Index::new(0),
        row: Index::new(0),
    };

    let values = Values2D::new(
        Index::new(3),
        Index::new(1),
        vec![Box::new(1i32), Box::new(2i32), Box::new(3i32)],
    )?;

    let result = backend.set_data(table_id, &pos, values).await;
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn test_backend_set_data_dimension_mismatch_row() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);

    let mut shape = Shape::default();
    shape.columns.add(None, 1)?;
    shape.rows.add(None, 1)?;
    let table = Table {
        name: None,
        dependencies: HashMap::new(),
        derivation: vec![],
        shape,
    };
    backend.insert(table_id, table).await?;

    let pos = Pos {
        column: Index::new(0),
        row: Index::new(0),
    };

    let values = Values2D::new(
        Index::new(1),
        Index::new(2),
        vec![Box::new(1i32), Box::new(2i32)],
    )?;

    let result = backend.set_data(table_id, &pos, values).await;
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn test_backend_set_data_missing_table() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);
    let pos = Pos {
        column: Index::new(0),
        row: Index::new(0),
    };
    let values = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1i32)])?;
    let result = backend.set_data(table_id, &pos, values).await;
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn test_backend_add_row_missing_table() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);
    let row: Values = vec![Box::new(1i32)];
    let result = backend.add_row(table_id, 1, Index::new(0), row).await;
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn test_backend_add_column_missing_table() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);
    let col: Values = vec![Box::new(1i32)];
    let result = backend.add_column(table_id, 1, Index::new(0), col).await;
    assert!(result.is_err());
    Ok(())
}

#[tokio::test]
async fn test_backend_add_row_column() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);

    let table_id = TableId::new(1);
    let mut shape = Shape::default();
    shape.columns = Dimension::default();
    shape.columns.add(None, 0)?;
    shape.rows = Dimension::default();
    shape.rows.add(None, 0)?;
    let table = Table {
        name: None,
        dependencies: HashMap::new(),
        derivation: vec![],
        shape,
    };
    backend.insert(table_id, table).await?;

    // Initialize table_data
    let empty_data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(0i32)])?;
    backend
        .set_data(
            table_id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            empty_data,
        )
        .await?;

    // Test add_column
    let col_values: Values = vec![Box::new(100i32)];
    let field_id_1 = 1;
    backend
        .add_column(table_id, field_id_1, Index::new(1), col_values)
        .await?;

    // Test add_row
    let row_values: Values = vec![Box::new(200i32), Box::new(300i32)];
    let field_id_2 = 2;
    backend
        .add_row(table_id, field_id_2, Index::new(1), row_values)
        .await?;

    // Check shape update (it's in the table)
    let table_info = backend.get(&table_id).await?;
    assert_eq!(table_info.shape.columns.len(), Index::new(2));
    assert_eq!(table_info.shape.rows.len(), Index::new(2));

    Ok(())
}

#[tokio::test]
async fn rename_field_preserves_the_stored_field_id() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);
    let table = crate::session::new_table("Sheet1", 4, 4)?;
    let field_id = table.shape.columns.order()[0];
    backend.insert(table_id, table).await?;

    backend
        .rename_field(table_id, field_id, "Amount".to_string())
        .await?;

    let stored = backend.get(&table_id).await?;
    assert_eq!(stored.shape.columns.order()[0], field_id);
    assert_eq!(
        stored.shape.field(field_id).expect("field").stored_name(),
        Some("Amount")
    );
    assert!(
        backend
            .rename_field(table_id, 999, "Missing".to_string())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn missing_tables_and_empty_grids_are_handled() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "1".to_string(),
        relative_path: PathBuf::from("memory"),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let missing = TableId::new(999);

    assert!(backend.snapshot(&missing).await.is_err());
    assert!(backend.get_mut(&missing).await.is_err());
    assert!(backend.remove_table(missing).await.is_err());
    assert!(
        backend
            .rename_table(missing, "Renamed".to_string())
            .await
            .is_err()
    );
    assert!(
        backend
            .add_row(missing, 1, Index::new(0), Vec::new())
            .await
            .is_err()
    );
    assert!(
        backend
            .add_column(missing, 1, Index::new(0), Vec::new())
            .await
            .is_err()
    );
    assert!(
        backend
            .set_column_schema(missing, 1, crate::schema::ColumnSchema::default())
            .await
            .is_err()
    );
    assert!(
        backend
            .rename_field(missing, 1, "Renamed".to_string())
            .await
            .is_err()
    );

    let empty_id = TableId::new(1);
    backend.insert(empty_id, Table::unnamed()).await?;
    assert!(backend.snapshot(&empty_id).await?.is_empty());
    Ok(())
}
use crate::backend::TableSummary;
use crate::schema::ColumnKind;
use crate::shape::SortOrder;
use crate::table::TableName;
use crate::view::{Predicate, ViewFilter};
use std::path::PathBuf;

fn setup_backend() -> InMemoryBackend {
    InMemoryBackend::new(BackendOptions {
        name: "Test Backend".to_string(),
        version: "1.0.0".to_string(),
        relative_path: PathBuf::from("test_path"),
        connection: None,
    })
}
#[tokio::test]
async fn test_backend_insert_duplicate() {
    let mut backend = setup_backend();
    let table_id = TableId::new(1);
    let table = Table::unnamed();

    backend.insert(table_id, table.clone()).await.unwrap();
    let result = backend.insert(table_id, table).await;
    assert!(result.is_err());
}
#[tokio::test]
async fn test_backend_get_missing() {
    let backend = setup_backend();
    let result = backend.get(&TableId::new(999)).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn tags_are_normalized_deduplicated_and_searchable() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(7);
    backend.insert(id, Table::unnamed()).await?;
    let item = TaggedItem::Table(id);

    backend
        .set_tags(
            item,
            vec![
                "#Sales".to_string(),
                "sales".to_string(),
                "Finance".to_string(),
            ],
        )
        .await?;

    assert_eq!(
        backend.tags_for(item).await?,
        vec!["finance".to_string(), "sales".to_string()]
    );
    assert_eq!(
        backend.list_tags().await?,
        vec![
            TagSummary {
                item,
                tag: "finance".to_string(),
            },
            TagSummary {
                item,
                tag: "sales".to_string(),
            },
        ]
    );
    assert_eq!(backend.items_with_tag("#Sales").await?, vec![item]);
    assert!(backend.items_with_tag("missing").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn removing_a_table_removes_its_tags() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(8);
    backend.insert(id, Table::unnamed()).await?;
    let item = TaggedItem::Table(id);
    backend.set_tags(item, vec!["sales".to_string()]).await?;

    backend.remove_table(id).await?;

    assert!(backend.list_tags().await?.is_empty());
    assert!(backend.items_with_tag("sales").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn lists_tables_in_display_name_order() -> Result<()> {
    let mut backend = setup_backend();
    let alpha_id = TableId::new(1);
    let beta_id = TableId::new(2);
    backend
        .insert(
            alpha_id,
            Table::named(TableName {
                name: Some("Alpha".to_string()),
                clash: 0,
            }),
        )
        .await?;
    backend
        .insert(
            beta_id,
            Table::named(TableName {
                name: Some("Beta".to_string()),
                clash: 0,
            }),
        )
        .await?;

    assert_eq!(
        backend.list_tables().await?,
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
    Ok(())
}

#[tokio::test]
async fn rename_preserves_id_and_rejects_duplicate_names() -> Result<()> {
    let mut backend = setup_backend();
    let first_id = TableId::new(1);
    let second_id = TableId::new(2);
    backend
        .insert(
            first_id,
            Table::named(TableName {
                name: Some("Sheet1".to_string()),
                clash: 3,
            }),
        )
        .await?;
    backend
        .insert(
            second_id,
            Table::named(TableName {
                name: Some("Sheet2".to_string()),
                clash: 0,
            }),
        )
        .await?;

    backend.rename_table(first_id, "Budget".to_string()).await?;
    assert_eq!(backend.get(&first_id).await?.display_name(), "Budget");
    assert_eq!(
        backend
            .get(&first_id)
            .await?
            .name
            .as_ref()
            .expect("named table")
            .clash,
        3
    );
    assert_eq!(
        backend.list_tables().await?,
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

    let duplicate = backend.rename_table(first_id, "Sheet2".to_string()).await;
    assert!(matches!(duplicate, Err(SheetahError::DuplicateTable(_))));
    assert_eq!(backend.get(&first_id).await?.display_name(), "Budget");

    let missing = backend
        .rename_table(TableId::new(99), "Sheet2".to_string())
        .await;
    assert!(matches!(missing, Err(SheetahError::TableNotFound(_))));
    Ok(())
}

#[tokio::test]
async fn remove_table_drops_it_from_the_public_list() -> Result<()> {
    let mut backend = setup_backend();
    let removed_id = TableId::new(1);
    let kept_id = TableId::new(2);
    backend
        .insert(
            removed_id,
            Table::named(TableName {
                name: Some("Sheet1".to_string()),
                clash: 0,
            }),
        )
        .await?;
    backend
        .insert(
            kept_id,
            Table::named(TableName {
                name: Some("Sheet2".to_string()),
                clash: 0,
            }),
        )
        .await?;

    backend.remove_table(removed_id).await?;
    assert_eq!(
        backend.list_tables().await?,
        vec![TableSummary {
            id: kept_id,
            name: "Sheet2".to_string(),
        }]
    );
    assert!(backend.get(&removed_id).await.is_err());
    assert!(matches!(
        backend.remove_table(removed_id).await,
        Err(SheetahError::TableNotFound(_))
    ));
    Ok(())
}

#[tokio::test]
async fn views_upsert_list_and_follow_their_table() -> Result<()> {
    let mut backend = setup_backend();
    let table_id = TableId::new(1);
    backend.insert(table_id, Table::unnamed()).await?;
    let other_id = TableId::new(2);
    backend.insert(other_id, Table::unnamed()).await?;

    assert!(backend.list_views(table_id).await?.is_empty());

    let mut view = ViewDefinition::implicit(table_id);
    view.name = "first".to_string();
    view.spec.sorts = vec![(1, SortOrder::Ascending)];
    view.spec.filters = vec![ViewFilter {
        field: 1,
        predicate: Predicate::NonBlank,
    }];
    backend.set_view(&view).await?;

    let views = backend.list_views(table_id).await?;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name, "first");
    assert_eq!(
        views[0].spec.filters,
        vec![ViewFilter {
            field: 1,
            predicate: Predicate::NonBlank,
        }]
    );

    // Upserting by identity replaces rather than duplicating.
    view.spec.sorts = vec![(2, SortOrder::Descending)];
    view.spec.filters = Vec::new();
    backend.set_view(&view).await?;
    let views = backend.list_views(table_id).await?;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].spec.sorts, vec![(2, SortOrder::Descending)]);
    assert!(views[0].spec.filters.is_empty());

    // Views are isolated per table and dropped with their table.
    let mut other = ViewDefinition::implicit(other_id);
    other.ordinal = 0;
    backend.set_view(&other).await?;
    assert_eq!(backend.list_views(other_id).await?.len(), 1);
    backend.remove_table(other_id).await?;
    assert!(backend.list_views(other_id).await?.is_empty());
    assert_eq!(backend.list_views(table_id).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn active_view_round_trips_per_table_and_follows_removal() -> Result<()> {
    let mut backend = setup_backend();
    let first = TableId::new(1);
    backend.insert(first, Table::unnamed()).await?;
    let second = TableId::new(2);
    backend.insert(second, Table::unnamed()).await?;

    assert_eq!(backend.active_view(first).await?, None);
    backend.set_active_view(first, Some(ViewId::new(4))).await?;
    backend
        .set_active_view(second, Some(ViewId::new(7)))
        .await?;
    assert_eq!(backend.active_view(first).await?, Some(ViewId::new(4)));
    assert_eq!(backend.active_view(second).await?, Some(ViewId::new(7)));

    backend.set_active_view(first, None).await?;
    assert_eq!(backend.active_view(first).await?, None);

    // Removing a table drops its stored active view; other tables keep theirs.
    backend.remove_table(second).await?;
    assert_eq!(backend.active_view(second).await?, None);
    assert_eq!(backend.active_view(first).await?, None);
    Ok(())
}

#[tokio::test]
async fn removing_a_view_keeps_its_siblings() -> Result<()> {
    let mut backend = setup_backend();
    let table_id = TableId::new(1);
    backend.insert(table_id, Table::unnamed()).await?;

    let mut first = ViewDefinition::implicit(table_id);
    first.name = "first".to_string();
    let mut second = ViewDefinition::implicit(table_id);
    second.id = ViewId::new(2);
    second.name = "second".to_string();
    second.ordinal = 1;
    backend.set_view(&first).await?;
    backend.set_view(&second).await?;

    backend.remove_view(table_id, first.id).await?;
    let views = backend.list_views(table_id).await?;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name, "second");

    // Removing a missing view is a no-op.
    backend.remove_view(table_id, first.id).await?;
    assert_eq!(backend.list_views(table_id).await?.len(), 1);
    Ok(())
}
#[tokio::test]
async fn test_backend_get_data() -> Result<()> {
    let mut backend = setup_backend();
    let table_id = TableId::new(1);
    let table = Table::unnamed();
    backend.insert(table_id, table).await?;

    let table_data = Values2D::new(
        Index::new(2),
        Index::new(2),
        vec![
            Box::new(1i32),
            Box::new(2i32),
            Box::new(3i32),
            Box::new(4i32),
        ],
    )?;
    backend.table_data.insert(table_id, table_data);

    let view = View {
        table: table_id,
        cursor: Pos {
            column: Index::new(0),
            row: Index::new(0),
        },
        window: Rect {
            start: Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            columns: Index::new(2),
            rows: Index::new(2),
        },
        text_start: 0,
        text_length: 10,
        selected: Vec::new(),
        shape: Default::default(),
    };

    let data = backend.get_data(&view).await?;
    assert_eq!(data.len(), 4);
    Ok(())
}
#[tokio::test]
async fn test_backend_set_data() -> Result<()> {
    let mut backend = setup_backend();
    let table_id = TableId::new(1);

    let table_data = Values2D::new(
        Index::new(2),
        Index::new(2),
        vec![
            Box::new(1i32),
            Box::new(2i32),
            Box::new(3i32),
            Box::new(4i32),
        ],
    )?;

    // TODO(bug): It should be impossible for these to get out of sync.... #2
    let mut table = Table::unnamed();
    let new_data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(10i32)])?;

    table.shape.columns.add(None, 1)?;
    table.shape.columns.add(None, 2)?;
    table.shape.rows.add(None, 3)?;
    table.shape.rows.add(None, 4)?;

    assert_eq!(
        table.dims(),
        Pos {
            column: 2.into(),
            row: 2.into()
        }
    );

    backend.insert(table_id, table).await?;
    backend.table_data.insert(table_id, table_data);

    let pos = Pos {
        column: Index::new(1),
        row: Index::new(0),
    };

    backend.set_data(table_id, &pos, new_data).await?;
    let updated_data = backend.table_data.get(&table_id).unwrap();
    assert_eq!(
        updated_data.get(Index::new(1), Index::new(0))?.name(),
        "integer (i32)"
    );
    Ok(())
}
#[tokio::test]
async fn test_backend_add_row() -> Result<()> {
    let mut backend = setup_backend();
    let table_id = TableId::new(1);
    let table = Table::unnamed();
    backend.insert(table_id, table).await?;

    let table_data = Values2D::new(
        Index::new(2),
        Index::new(1),
        vec![Box::new(1i32), Box::new(2i32)],
    )?;
    backend.table_data.insert(table_id, table_data);

    let row: Values = vec![Box::new(3i32), Box::new(4i32)];
    backend.add_row(table_id, 1, Index::new(0), row).await?;

    let updated_data = backend.table_data.get(&table_id).unwrap();
    assert_eq!(updated_data.rows(), Index::new(2));
    Ok(())
}
#[tokio::test]
async fn test_get_direct() -> Result<()> {
    let mut backend = InMemoryBackend::new(BackendOptions {
        name: "test".to_string(),
        version: "1".to_string(),
        relative_path: std::path::PathBuf::from("."),
        connection: None,
    });
    let table_id = TableId::new(1);
    let table = Table::unnamed();
    backend.insert(table_id, table.clone()).await?;

    // Call it directly to ensure it's not a trait dispatch issue if that's the case
    let res = backend.get(&table_id).await?;
    assert_eq!(res.name(), table.name());
    Ok(())
}
#[tokio::test]
async fn test_backend_get_data_missing_table_data() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);
    let table = Table::unnamed();
    backend.insert(table_id, table).await?;

    // Manually remove from table_data to trigger the error
    backend.table_data.remove(&table_id);

    let view = View {
        table: table_id,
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
        selected: vec![],
        shape: Default::default(),
    };

    let result = backend.get_data(&view).await;
    assert!(result.is_err());
    Ok(())
}
#[tokio::test]
async fn test_backend_add_row_missing_table_info() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);

    let table_data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(0i32)])?;
    backend.table_data.insert(table_id, table_data);
    // Note: table_id is NOT in backend.tables

    let row: Values = vec![Box::new(1i32)];
    let result = backend.add_row(table_id, 1, Index::new(0), row).await;
    assert!(result.is_err());
    Ok(())
}

fn shaped_table(columns: &[FieldId], rows: &[FieldId]) -> Result<Table> {
    let mut table = Table::named(TableName {
        name: Some("Sheet1".to_string()),
        clash: 0,
    });
    for field_id in columns.iter().chain(rows) {
        if table.shape.field(*field_id).is_none() {
            table
                .shape
                .add_field(FieldInfo::new(*field_id, None, ValueInfo::default()))?;
        }
    }
    for field_id in columns {
        table.shape.columns.add(None, *field_id)?;
    }
    for row_id in rows {
        table.shape.rows.add(None, *row_id)?;
    }
    Ok(table)
}

fn column_text(backend: &InMemoryBackend, id: TableId, column: u32, row: u32) -> String {
    backend
        .table_data()
        .get(&id)
        .expect("table data")
        .get(Index::new(column), Index::new(row))
        .expect("in-range cell")
        .to_text()
}

#[tokio::test]
async fn remove_row_shifts_the_grid_and_the_row_order() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(id, shaped_table(&[1, 2], &[11, 12, 13])?)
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
                Index::new(3),
                vec![
                    Box::new("x".to_string()),
                    Box::new("y".to_string()),
                    Box::new("z".to_string()),
                ],
            )?,
        )
        .await?;

    backend.remove_row(id, Index::new(1)).await?;

    let data = backend.table_data().get(&id).expect("table data");
    assert_eq!(data.rows(), Index::new(2));
    assert_eq!(column_text(&backend, id, 0, 0), "x");
    assert_eq!(column_text(&backend, id, 0, 1), "z");
    assert_eq!(
        backend.get(&id).await?.shape.rows.order().to_vec(),
        vec![11, 13]
    );

    assert!(backend.remove_row(id, Index::new(5)).await.is_err());
    assert!(
        backend
            .remove_row(TableId::new(99), Index::new(0))
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn remove_column_drops_the_field_metadata_and_grid_column() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(id, shaped_table(&[1, 2, 3], &[7, 8])?)
        .await?;
    backend
        .set_column_schema(id, 2, ColumnSchema::manual(ColumnKind::Text))
        .await?;
    backend.rename_field(id, 2, "Keep".to_string()).await?;
    for (column, values) in [
        (0u32, vec!["a".to_string(), "b".to_string()]),
        (1u32, vec!["c".to_string(), "d".to_string()]),
        (2u32, vec!["e".to_string(), "f".to_string()]),
    ] {
        let values: Values = values
            .into_iter()
            .map(|value| Box::new(value) as Box<dyn Value>)
            .collect();
        backend
            .set_data(
                id,
                &Pos {
                    column: Index::new(column),
                    row: Index::new(0),
                },
                Values2D::new(Index::new(1), Index::new(2), values)?,
            )
            .await?;
    }

    backend.remove_column(id, 2).await?;

    let data = backend.table_data().get(&id).expect("table data");
    assert_eq!(data.columns(), Index::new(2));
    assert_eq!(column_text(&backend, id, 0, 0), "a");
    assert_eq!(column_text(&backend, id, 1, 0), "e");
    assert_eq!(column_text(&backend, id, 0, 1), "b");
    assert_eq!(column_text(&backend, id, 1, 1), "f");

    let table = backend.get(&id).await?;
    assert_eq!(table.shape.columns.order().to_vec(), vec![1, 3]);
    assert!(table.shape.field(2).is_none());
    assert!(table.shape.field(1).is_some());
    assert_eq!(table.shape.field(3).expect("kept field").name(), "unnamed");
    // Row order is untouched: removing a column never rekeys row ids.
    assert_eq!(table.shape.rows.order().to_vec(), vec![7, 8]);

    assert!(backend.remove_column(id, 2).await.is_err());
    assert!(backend.remove_column(TableId::new(99), 1).await.is_err());
    Ok(())
}

#[tokio::test]
async fn move_column_reorders_the_grid_and_the_stored_order() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(id, shaped_table(&[1, 2, 3], &[7, 8])?)
        .await?;
    let values: Values = ["a", "b", "c", "d", "e", "f"]
        .into_iter()
        .map(|value| Box::new(value.to_string()) as Box<dyn Value>)
        .collect();
    backend
        .set_data(
            id,
            &Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            Values2D::new(Index::new(3), Index::new(2), values)?,
        )
        .await?;

    backend
        .move_column(id, Index::new(0), Index::new(2))
        .await?;

    assert_eq!(
        column_text(&backend, id, 0, 0),
        "b",
        "columns after the moved one shift left"
    );
    assert_eq!(column_text(&backend, id, 1, 0), "c");
    assert_eq!(column_text(&backend, id, 2, 0), "a");
    assert_eq!(column_text(&backend, id, 0, 1), "e");
    assert_eq!(column_text(&backend, id, 2, 1), "d");
    assert_eq!(
        backend.get(&id).await?.shape.columns.order().to_vec(),
        vec![2, 3, 1]
    );

    assert!(
        backend
            .move_column(id, Index::new(0), Index::new(3))
            .await
            .is_err()
    );
    assert!(
        backend
            .move_column(TableId::new(99), Index::new(0), Index::new(1))
            .await
            .is_err()
    );
    Ok(())
}
#[tokio::test]
async fn test_backend_add_column_missing_table_info() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    let table_id = TableId::new(1);

    let table_data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(0i32)])?;
    backend.table_data.insert(table_id, table_data);
    // Note: table_id is NOT in backend.tables

    let col: Values = vec![Box::new(1i32)];
    let result = backend.add_column(table_id, 1, Index::new(0), col).await;
    assert!(result.is_err());
    Ok(())
}
#[tokio::test]
async fn test_backend_destroy() -> Result<()> {
    let options = BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: PathBuf::from("."),
        connection: None,
    };
    let mut backend = InMemoryBackend::new(options);
    backend.destroy().await?;
    Ok(())
}

#[tokio::test]
async fn insert_rejects_blank_table_names() -> Result<()> {
    let mut backend = setup_backend();
    let blank = Table::named(TableName {
        name: Some("   ".to_string()),
        clash: 0,
    });

    let result = backend.insert(TableId::new(1), blank).await;
    assert!(matches!(result, Err(SheetahError::InvalidTableName(_))));
    assert!(backend.list_tables().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn insert_seeds_a_zero_filled_grid() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    let mut table = Table::named(TableName {
        name: Some("Sheet1".to_string()),
        clash: 0,
    });
    for field_id in 1..=4 {
        table.shape.columns.add(None, field_id)?;
        table.shape.rows.add(None, field_id)?;
    }
    backend.insert(id, table).await?;

    let data = backend.table_data();
    let grid = data.get(&id).expect("inserted table data");
    assert_eq!(grid.columns().raw(), 4);
    assert_eq!(grid.rows().raw(), 4);
    for column in 0u32..4 {
        for row in 0u32..4 {
            assert_eq!(
                grid.get(Index::new(column), Index::new(row))?.to_text(),
                "0"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn list_tables_sorts_equal_names_by_table_id() -> Result<()> {
    let mut backend = setup_backend();
    let higher = TableId::new(9);
    let lower = TableId::new(2);
    let name = TableName {
        name: Some("Duplicate".to_string()),
        clash: 0,
    };
    backend.insert(higher, Table::named(name.clone())).await?;
    backend.insert(lower, Table::named(name)).await?;

    assert_eq!(
        backend.list_tables().await?,
        vec![
            TableSummary {
                id: lower,
                name: "Duplicate".to_string(),
            },
            TableSummary {
                id: higher,
                name: "Duplicate".to_string(),
            },
        ]
    );
    Ok(())
}

#[tokio::test]
async fn list_tables_reports_unnamed_tables_as_untitled() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(7);
    backend.insert(id, Table::unnamed()).await?;

    assert_eq!(
        backend.list_tables().await?,
        vec![TableSummary {
            id,
            name: "Untitled".to_string(),
        }]
    );
    Ok(())
}

#[tokio::test]
async fn rename_table_to_same_name_is_allowed() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(
            id,
            Table::named(TableName {
                name: Some("Sheet1".to_string()),
                clash: 0,
            }),
        )
        .await?;

    backend.rename_table(id, "Sheet1".to_string()).await?;
    assert_eq!(backend.get(&id).await?.display_name(), "Sheet1");
    Ok(())
}

#[tokio::test]
async fn rename_table_rejects_blank_names() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(
            id,
            Table::named(TableName {
                name: Some("Sheet1".to_string()),
                clash: 0,
            }),
        )
        .await?;

    for name in ["", "   "] {
        let result = backend.rename_table(id, name.to_string()).await;
        assert!(matches!(result, Err(SheetahError::InvalidTableName(_))));
    }
    assert_eq!(backend.get(&id).await?.display_name(), "Sheet1");
    Ok(())
}

#[tokio::test]
async fn remove_table_clears_cell_data() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend.insert(id, Table::unnamed()).await?;
    let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1i32)])?;
    backend.table_data.insert(id, data);

    backend.remove_table(id).await?;

    assert!(backend.table_data().get(&id).is_none());
    assert!(backend.get(&id).await.is_err());
    Ok(())
}

#[tokio::test]
async fn get_mut_returns_the_table_or_reports_missing() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend.insert(id, Table::unnamed()).await?;

    assert!(backend.get_mut(&id).await.is_ok());
    assert!(matches!(
        backend.get_mut(&TableId::new(99)).await,
        Err(SheetahError::TableNotFound(_))
    ));
    Ok(())
}

#[tokio::test]
async fn tags_reject_missing_tables_and_invalid_tags() -> Result<()> {
    let mut backend = setup_backend();
    assert!(matches!(
        backend
            .set_tags(
                TaggedItem::Table(TableId::new(99)),
                vec!["sales".to_string()]
            )
            .await,
        Err(SheetahError::TableNotFound(_))
    ));

    let id = TableId::new(1);
    backend.insert(id, Table::unnamed()).await?;
    let item = TaggedItem::Table(id);
    assert!(matches!(
        backend.set_tags(item, vec!["   ".to_string()]).await,
        Err(SheetahError::BackendError(_))
    ));
    assert!(matches!(
        backend.items_with_tag("   ").await,
        Err(SheetahError::BackendError(_))
    ));

    // Clearing tags removes the item from the index.
    backend.set_tags(item, vec!["sales".to_string()]).await?;
    backend.set_tags(item, Vec::new()).await?;
    assert!(backend.tags_for(item).await?.is_empty());
    assert!(backend.list_tags().await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn snapshot_reads_the_grid_and_reports_missing_tables() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(id, crate::session::new_table("Sheet1", 2, 2)?)
        .await?;

    assert_eq!(
        backend.snapshot(&id).await?,
        vec![vec!["0".to_string(); 2]; 2]
    );
    assert!(matches!(
        backend.snapshot(&TableId::new(99)).await,
        Err(SheetahError::TableNotFound(_))
    ));

    // A table whose cell grid is gone reports the backend error instead of panicking.
    let orphan = TableId::new(2);
    backend.insert(orphan, Table::unnamed()).await?;
    backend.table_data.remove(&orphan);
    assert!(matches!(
        backend.snapshot(&orphan).await,
        Err(SheetahError::BackendError(_))
    ));
    Ok(())
}

#[tokio::test]
async fn get_data_reads_an_offset_window() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(id, crate::session::new_table("Sheet1", 3, 3)?)
        .await?;
    let values = Values2D::new(
        Index::new(3),
        Index::new(3),
        (0..9)
            .map(|value| Box::new(value) as Box<dyn Value>)
            .collect(),
    )?;
    backend.set_data(id, &Pos::default(), values).await?;

    let view = View {
        table: id,
        cursor: Pos::default(),
        window: Rect {
            start: Pos {
                column: Index::new(1),
                row: Index::new(1),
            },
            columns: Index::new(2),
            rows: Index::new(2),
        },
        text_start: 0,
        text_length: 0,
        selected: Vec::new(),
        shape: Default::default(),
    };
    let data = backend.get_data(&view).await?;
    assert_eq!(data.columns(), Index::new(2));
    assert_eq!(data.rows(), Index::new(2));
    assert_eq!(data.get(Index::new(0), Index::new(0)).to_text(), "4");
    assert_eq!(data.get(Index::new(1), Index::new(1)).to_text(), "8");
    Ok(())
}

#[tokio::test]
async fn set_data_rejects_writes_past_the_table_shape() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(id, crate::session::new_table("Sheet1", 2, 2)?)
        .await?;

    let too_wide = Values2D::new(
        Index::new(3),
        Index::new(1),
        vec![Box::new(1i32), Box::new(1i32), Box::new(1i32)],
    )?;
    assert!(matches!(
        backend.set_data(id, &Pos::default(), too_wide).await,
        Err(SheetahError::DimensionMismatch { .. })
    ));

    let too_tall = Values2D::new(
        Index::new(1),
        Index::new(3),
        vec![Box::new(1i32), Box::new(1i32), Box::new(1i32)],
    )?;
    assert!(matches!(
        backend.set_data(id, &Pos::default(), too_tall).await,
        Err(SheetahError::DimensionMismatch { .. })
    ));

    // A write at an offset lands in the addressed cells.
    let value = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(7i32)])?;
    backend
        .set_data(
            id,
            &Pos {
                column: Index::new(1),
                row: Index::new(1),
            },
            value,
        )
        .await?;
    assert_eq!(
        backend
            .table_data()
            .get(&id)
            .expect("grid")
            .get(Index::new(1), Index::new(1))?
            .to_text(),
        "7"
    );
    Ok(())
}

#[tokio::test]
async fn set_data_reports_missing_grid_and_missing_fields() -> Result<()> {
    let mut backend = setup_backend();

    // A table whose cell grid is gone reports the backend error.
    let orphan = TableId::new(1);
    let mut table = Table::unnamed();
    table.shape.columns.add(None, 1)?;
    table.shape.rows.add(None, 2)?;
    backend.insert_with_data(
        orphan,
        table,
        Values2D::new(Index::new(1), Index::new(1), vec![Box::new(0i32)])?,
    )?;
    backend.table_data.remove(&orphan);
    let value = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1i32)])?;
    assert!(matches!(
        backend.set_data(orphan, &Pos::default(), value).await,
        Err(SheetahError::BackendError(_))
    ));

    // A column whose field metadata is missing is skipped when refreshing its schema.
    let fieldless = TableId::new(2);
    let mut table = Table::unnamed();
    table.shape.columns.add(None, 42)?;
    table.shape.rows.add(None, 43)?;
    backend.insert_with_data(
        fieldless,
        table,
        Values2D::new(Index::new(1), Index::new(1), vec![Box::new(0i32)])?,
    )?;
    let value = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(1i32)])?;
    backend.set_data(fieldless, &Pos::default(), value).await?;
    Ok(())
}

#[tokio::test]
async fn add_row_and_column_grow_the_grid_and_register_fields() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(id, crate::session::new_table("Sheet1", 2, 2)?)
        .await?;

    backend
        .add_row(id, 3, Index::new(2), vec![Box::new(1i32), Box::new(2i32)])
        .await?;
    backend
        .add_column(
            id,
            4,
            Index::new(2),
            vec![Box::new(3i32), Box::new(3i32), Box::new(3i32)],
        )
        .await?;

    let table = backend.get(&id).await?;
    assert!(table.shape.rows.order().contains(&3));
    assert!(table.shape.field(4).is_some());
    assert_eq!(
        backend.table_data().get(&id).expect("grid").rows(),
        Index::new(3)
    );
    assert_eq!(
        backend.table_data().get(&id).expect("grid").columns(),
        Index::new(3)
    );
    Ok(())
}

#[tokio::test]
async fn schema_and_field_updates_require_existing_tables_and_fields() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend
        .insert(id, crate::session::new_table("Sheet1", 2, 2)?)
        .await?;

    let schema = ColumnSchema::manual(crate::schema::ColumnKind::Text);
    backend.set_column_schema(id, 1, schema).await?;
    backend.rename_field(id, 1, "Amount".to_string()).await?;
    let table = backend.get(&id).await?;
    assert_eq!(table.shape.field(1).expect("field").schema(), schema);
    assert_eq!(
        table.shape.field(1).expect("field").stored_name(),
        Some("Amount")
    );

    assert!(matches!(
        backend.set_column_schema(id, 99, schema).await,
        Err(SheetahError::BackendError(_))
    ));
    assert!(matches!(
        backend.rename_field(id, 99, "x".to_string()).await,
        Err(SheetahError::BackendError(_))
    ));
    assert!(matches!(
        backend.set_column_schema(TableId::new(9), 1, schema).await,
        Err(SheetahError::TableNotFound(_))
    ));
    assert!(matches!(
        backend
            .rename_field(TableId::new(9), 1, "x".to_string())
            .await,
        Err(SheetahError::TableNotFound(_))
    ));
    Ok(())
}

#[tokio::test]
async fn active_table_round_trips_and_clears_on_remove_and_destroy() -> Result<()> {
    let mut backend = setup_backend();
    let id = TableId::new(1);
    backend.insert(id, Table::unnamed()).await?;

    assert_eq!(backend.active_table().await?, None);
    backend.set_active_table(Some(id)).await?;
    assert_eq!(backend.active_table().await?, Some(id));

    backend.remove_table(id).await?;
    assert_eq!(backend.active_table().await?, None);

    let other = TableId::new(2);
    backend.insert(other, Table::unnamed()).await?;
    backend.set_active_table(Some(other)).await?;
    backend.destroy().await?;
    assert_eq!(backend.active_table().await?, None);
    Ok(())
}
