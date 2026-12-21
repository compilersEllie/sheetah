use crate::backend::{Backend, BackendOptions};
use crate::backends::in_memory::InMemoryBackend;
use crate::backends::sqlite::SqliteBackend;
use crate::error::Result;
use crate::schema::{ColumnKind, ColumnSchema, SchemaSource};
use crate::shape::FieldInfo;
use crate::table::{Table, TableId, TableName};
use crate::tags::TaggedItem;
use crate::value::Value;

fn opts(name: &str, path: std::path::PathBuf) -> BackendOptions {
    BackendOptions {
        name: name.to_string(),
        version: "0".to_string(),
        relative_path: path,
            connection: None,
    }
}

fn named_table(name: &str) -> Table {
    Table::named(TableName {
        name: Some(name.to_string()),
        clash: 0,
    })
}

fn table_with_one_column(name: &str) -> (Table, crate::shape::FieldId) {
    let mut table = named_table(name);
    let field = FieldInfo::new(1, Some("A".to_string()), Value::make_info(&String::new()));
    table.shape.add_field(field).unwrap();
    table.shape.columns.add(None, 1).unwrap();
    (table, 1)
}

async fn run_contract<B: Backend>(mut backend: B) -> Result<()> {
    backend.setup().await?;

    let (table, field_id) = table_with_one_column("Budget");
    let id = TableId::new(1);
    backend.insert(id, table.clone()).await?;

    // list/get
    let listed = backend.list_tables().await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert_eq!(listed[0].name, "Budget");
    let got = backend.get(&id).await?;
    assert_eq!(got.display_name(), "Budget");

    // rename
    backend.rename_table(id, "Renamed".to_string()).await?;
    let got = backend.get(&id).await?;
    assert_eq!(got.display_name(), "Renamed");

    // active table
    assert_eq!(backend.active_table().await?, None);
    backend.set_active_table(Some(id)).await?;
    assert_eq!(backend.active_table().await?, Some(id));
    backend.set_active_table(None).await?;
    assert_eq!(backend.active_table().await?, None);

    // tags
    let owner = TaggedItem::Table(id);
    backend
        .set_tags(owner, vec!["sales".to_string(), "q3".to_string()])
        .await?;
    let mut tags = backend.tags_for(owner).await?;
    tags.sort();
    assert_eq!(tags, vec!["q3".to_string(), "sales".to_string()]);
    let summaries = backend.list_tags().await?;
    assert!(
        summaries
            .iter()
            .any(|s| s.item == owner && s.tag == "sales")
    );
    assert!(summaries.iter().any(|s| s.item == owner && s.tag == "q3"));

    // schema
    let schema = ColumnSchema {
        kind: ColumnKind::Text,
        source: SchemaSource::Manual,
    };
    backend.set_column_schema(id, field_id, schema).await?;
    let got = backend.get(&id).await?;
    assert_eq!(got.shape.field(field_id).unwrap().schema(), schema);

    // remove
    backend.remove_table(id).await?;
    assert!(backend.list_tables().await?.is_empty());
    // removing again is an error
    assert!(backend.remove_table(id).await.is_err());

    backend.flush().await?;
    Ok(())
}

#[tokio::test]
async fn in_memory_backend_satisfies_core_contract() -> Result<()> {
    let backend = InMemoryBackend::new(opts("mem", std::path::PathBuf::from(".")));
    run_contract(backend).await
}

#[tokio::test]
async fn sqlite_backend_satisfies_core_contract() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("sheetah-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.sqlite");
    let backend = SqliteBackend::new(opts("sqlite", path.clone()));
    let res = run_contract(backend).await;
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(dir);
    res
}
