//! Harness self-tests plus real-backend checks (Phase 2).

use sheetah_conformance::{TestFrontend, check_backend, check_frontend};
use sheetah_model::frontend::{Frontend, FrontendFeature};
use sheetah_model::test_support::backend::{Backend, BackendOptions};
use sheetah_model::test_support::backends::in_memory::InMemoryBackend;
use sheetah_model::test_support::backends::sqlite::SqliteBackend;
use sheetah_model::test_support::editor::{Index, Pos, View};
use sheetah_model::test_support::error::{Result, SheetahError};
use sheetah_model::test_support::schema::ColumnSchema;
use sheetah_model::test_support::shape::FieldId;
use sheetah_model::test_support::table::{Table, TableId};
use sheetah_model::test_support::value::{Values, Values2D, Values2DRef};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn test_frontend_double_passes_check() {
    let frontend = TestFrontend {
        name: "test-double",
        features: &[FrontendFeature::Grid, FrontendFeature::Quit],
    };
    check_frontend(&frontend);

    let empty = TestFrontend {
        name: "test-empty",
        features: &[],
    };
    check_frontend(&empty);
}

/// A frontend whose `require()` panics even for a listed feature must fail.
struct PanickyFrontend;

impl Frontend for PanickyFrontend {
    fn name(&self) -> &'static str {
        "panicky"
    }

    fn supported_features(&self) -> &'static [FrontendFeature] {
        &[FrontendFeature::Grid]
    }

    fn require(&self, feature: FrontendFeature) {
        todo!("feat: {} not implemented for {}", feature.id(), self.name());
    }
}

#[test]
#[should_panic(expected = "lists grid but its probe panicked")]
fn check_frontend_catches_listed_feature_that_panics() {
    check_frontend(&PanickyFrontend);
}

fn probe_options() -> BackendOptions {
    BackendOptions {
        name: "conformance-probe".to_owned(),
        version: "0".to_owned(),
        relative_path: "probe.sqlite".into(),
        connection: None,
    }
}

#[tokio::test]
async fn in_memory_backend_passes_check() {
    let mut backend = InMemoryBackend::new(probe_options());
    backend.setup().await.expect("setup memory backend");
    check_backend(&mut backend)
        .await
        .expect("memory backend probes");
}

#[tokio::test]
async fn sqlite_backend_passes_check() {
    static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let directory =
        std::env::temp_dir().join(format!("sheetah-conformance-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("create temp directory");

    let mut backend = SqliteBackend::new(BackendOptions {
        relative_path: directory.join("probe.sqlite"),
        ..probe_options()
    });
    backend.setup().await.expect("setup sqlite backend");
    let outcome = check_backend(&mut backend).await;
    let _ = backend.destroy().await;
    let _ = std::fs::remove_dir_all(&directory);
    outcome.expect("sqlite backend probes");
}

#[test]
fn matrix_parser_reads_frontend_columns() {
    let doc = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/feature_status.md"
    ))
    .expect("read feature_status.md");
    let gpui = sheetah_conformance::matrix_frontend_feature_ids(&doc, "GPUI");
    assert!(gpui.contains(&"grid".to_owned()));
    assert!(gpui.contains(&"file-dialog".to_owned()));
    assert!(!gpui.contains(&"quit".to_owned()));

    let cli = sheetah_conformance::matrix_frontend_feature_ids(&doc, "CLI");
    assert_eq!(cli, vec!["table-management", "notes-browse", "quit"]);

    let parallax = sheetah_conformance::matrix_frontend_feature_ids(&doc, "Parallax");
    assert!(parallax.contains(&"grid".to_owned()));
    assert!(!parallax.contains(&"workspace-tree".to_owned()));
}

/// Minimal backend implementing only the required core: lists no features,
/// so every probe must observe the graceful defaults.
#[derive(Debug, Default)]
struct EmptyBackend {
    table: Option<(TableId, Table)>,
}

#[async_trait::async_trait]
impl Backend for EmptyBackend {
    fn name(&self) -> &str {
        "empty"
    }

    fn kind(&self) -> &str {
        "Empty"
    }

    async fn get<'a>(&'a self, table_id: &TableId) -> Result<&'a Table> {
        match &self.table {
            Some((id, table)) if id == table_id => Ok(table),
            _ => Err(SheetahError::TableNotFound(*table_id)),
        }
    }

    async fn get_mut<'a>(&'a mut self, table_id: &TableId) -> Result<&'a mut Table> {
        match &mut self.table {
            Some((id, table)) if id == table_id => Ok(table),
            _ => Err(SheetahError::TableNotFound(*table_id)),
        }
    }

    async fn insert(&mut self, table_id: TableId, table: Table) -> Result<()> {
        self.table = Some((table_id, table));
        Ok(())
    }

    async fn list_tables(&self) -> Result<Vec<sheetah_model::test_support::backend::TableSummary>> {
        Ok(match &self.table {
            Some((id, table)) => vec![sheetah_model::test_support::backend::TableSummary {
                id: *id,
                name: table.display_name().to_owned(),
            }],
            None => Vec::new(),
        })
    }

    async fn rename_table(&mut self, _table_id: TableId, _name: String) -> Result<()> {
        Ok(())
    }

    async fn remove_table(&mut self, table_id: TableId) -> Result<()> {
        if self.table.as_ref().map(|(id, _)| *id) == Some(table_id) {
            self.table = None;
        }
        Ok(())
    }

    async fn set_column_schema(
        &mut self,
        _table: TableId,
        _field_id: FieldId,
        _schema: ColumnSchema,
    ) -> Result<()> {
        Ok(())
    }

    async fn rename_field(
        &mut self,
        _table: TableId,
        _field_id: FieldId,
        _name: String,
    ) -> Result<()> {
        Ok(())
    }

    async fn active_table(&self) -> Result<Option<TableId>> {
        Ok(self.table.as_ref().map(|(id, _)| *id))
    }

    async fn set_active_table(&mut self, _table_id: Option<TableId>) -> Result<()> {
        Ok(())
    }

    async fn snapshot(&self, _table_id: &TableId) -> Result<Vec<Vec<String>>> {
        Ok(Vec::new())
    }

    async fn get_data<'a>(&'a self, _view: &View) -> Result<Values2DRef<'a>> {
        Values2DRef::new(Index::new(0), Index::new(0), Vec::new())
    }

    async fn set_data<'a, 'b>(
        &'a mut self,
        _table: TableId,
        _pos: &Pos,
        _data: Values2D,
    ) -> Result<()> {
        Ok(())
    }

    async fn add_row<'a>(
        &'a mut self,
        _table: TableId,
        _field_id: FieldId,
        _row_index: Index,
        _row: Values,
    ) -> Result<()> {
        Ok(())
    }

    async fn add_column<'a>(
        &'a mut self,
        _table: TableId,
        _field_id: FieldId,
        _column_index: Index,
        _column_transposed: Values,
    ) -> Result<()> {
        Ok(())
    }

    async fn remove_row<'a>(&'a mut self, _table: TableId, _row_index: Index) -> Result<()> {
        Ok(())
    }

    async fn remove_column<'a>(&'a mut self, _table: TableId, _field_id: FieldId) -> Result<()> {
        Ok(())
    }

    async fn move_column<'a>(
        &'a mut self,
        _table: TableId,
        _from: Index,
        _to: Index,
    ) -> Result<()> {
        Ok(())
    }

    async fn setup(&mut self) -> Result<()> {
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        Ok(())
    }

    async fn destroy(&mut self) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn backend_without_features_passes_unlisted_probes() {
    let mut backend = EmptyBackend::default();
    backend.setup().await.expect("setup empty backend");
    check_backend(&mut backend)
        .await
        .expect("unlisted probes observe graceful defaults");
}
