use crate::backend::{Backend, BackendFeature, BackendKind, BackendOptions, TableSummary};
use crate::editor::{Index, Pos, View};
use crate::error::{Result, SheetahError};
use crate::schema::ColumnSchema;
use crate::shape::FieldId;
use crate::table::{Table, TableId};
use crate::value::{Values, Values2D, Values2DRef};
use async_trait::async_trait;
use std::fmt::Debug;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Wave 0 spike: first remote backend kind.
///
/// Design decisions (see `docs/remote_backends_and_blob_sync.md`):
/// - config carries non-secret connection references; creds come from env/secret refs
/// - mounted remotes always have a local SQLite cache
/// - this skeleton registers the kind and proves the config/trait shape compiles
///
/// The actual SQL data path (sqlx/Postgres) is intentionally not implemented yet.
#[derive(Clone, Debug)]
pub struct PostgresBackend {
    options: BackendOptions,
}

impl PostgresBackend {
    pub fn new(options: BackendOptions) -> Self {
        Self { options }
    }

    fn spike_error(&self, op: &str) -> SheetahError {
        SheetahError::InternalError(format!(
            "postgres backend spike ({}): {op} is not implemented yet; see docs/remote_backends_and_blob_sync.md",
            self.options.name
        ))
    }
}

fn create_postgres_backend(options: BackendOptions) -> Arc<RwLock<dyn Backend>> {
    Arc::new(RwLock::new(PostgresBackend::new(options)))
}

inventory::submit! {
    BackendKind {
        id: "postgres",
        name: "Postgres (remote, spike)",
        create: &create_postgres_backend,
    }
}

#[async_trait]
impl Backend for PostgresBackend {
    fn name(&self) -> &str {
        &self.options.name
    }

    fn kind(&self) -> &str {
        "Postgres (remote, spike)"
    }

    fn supported_features(&self) -> &'static [BackendFeature] {
        &[]
    }

    async fn get<'a>(&'a self, _table_id: &TableId) -> Result<&'a Table> {
        Err(self.spike_error("get"))
    }

    async fn get_mut<'a>(&'a mut self, _table_id: &TableId) -> Result<&'a mut Table> {
        Err(self.spike_error("get_mut"))
    }

    async fn insert(&mut self, _table_id: TableId, _table: Table) -> Result<()> {
        Err(self.spike_error("insert"))
    }

    async fn list_tables(&self) -> Result<Vec<TableSummary>> {
        Err(self.spike_error("list_tables"))
    }

    async fn rename_table(&mut self, _table_id: TableId, _name: String) -> Result<()> {
        Err(self.spike_error("rename_table"))
    }

    async fn remove_table(&mut self, _table_id: TableId) -> Result<()> {
        Err(self.spike_error("remove_table"))
    }

    async fn set_column_schema(
        &mut self,
        _table: TableId,
        _field_id: FieldId,
        _schema: ColumnSchema,
    ) -> Result<()> {
        Err(self.spike_error("set_column_schema"))
    }

    async fn rename_field(
        &mut self,
        _table: TableId,
        _field_id: FieldId,
        _name: String,
    ) -> Result<()> {
        Err(self.spike_error("rename_field"))
    }

    async fn active_table(&self) -> Result<Option<TableId>> {
        Err(self.spike_error("active_table"))
    }

    async fn set_active_table(&mut self, _table_id: Option<TableId>) -> Result<()> {
        Err(self.spike_error("set_active_table"))
    }

    async fn snapshot(&self, _table_id: &TableId) -> Result<Vec<Vec<String>>> {
        Err(self.spike_error("snapshot"))
    }

    async fn get_data<'a>(&'a self, _view: &View) -> Result<Values2DRef<'a>> {
        Err(self.spike_error("get_data"))
    }

    async fn set_data<'a, 'b>(
        &'a mut self,
        _table: TableId,
        _pos: &Pos,
        _data: Values2D,
    ) -> Result<()> {
        Err(self.spike_error("set_data"))
    }

    async fn add_row<'a>(
        &'a mut self,
        _table: TableId,
        _field_id: FieldId,
        _row_index: Index,
        _row: Values,
    ) -> Result<()> {
        Err(self.spike_error("add_row"))
    }

    async fn add_column<'a>(
        &'a mut self,
        _table: TableId,
        _field_id: FieldId,
        _column_index: Index,
        _column_transposed: Values,
    ) -> Result<()> {
        Err(self.spike_error("add_column"))
    }

    async fn remove_row<'a>(&'a mut self, _table: TableId, _row_index: Index) -> Result<()> {
        Err(self.spike_error("remove_row"))
    }

    async fn remove_column<'a>(&'a mut self, _table: TableId, _field_id: FieldId) -> Result<()> {
        Err(self.spike_error("remove_column"))
    }

    async fn move_column<'a>(
        &'a mut self,
        _table: TableId,
        _from: Index,
        _to: Index,
    ) -> Result<()> {
        Err(self.spike_error("move_column"))
    }

    async fn setup(&mut self) -> Result<()> {
        Err(self.spike_error("setup"))
    }

    async fn flush(&mut self) -> Result<()> {
        Err(self.spike_error("flush"))
    }

    async fn destroy(&mut self) -> Result<()> {
        Err(self.spike_error("destroy"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::backend_kind_by_id_or_name;

    #[test]
    fn postgres_kind_is_registered() {
        let kind = backend_kind_by_id_or_name("postgres").expect("postgres kind registered");
        assert_eq!(kind.id, "postgres");
        assert_eq!(kind.name, "Postgres (remote, spike)");
    }

    #[test]
    fn postgres_backend_reports_name_and_kind() {
        let backend = PostgresBackend::new(BackendOptions {
            name: "team".to_string(),
            version: "0".to_string(),
            relative_path: ".sheetah/cache/team.sqlite".into(),
        });
        assert_eq!(backend.name(), "team");
        assert_eq!(backend.kind(), "Postgres (remote, spike)");
        assert!(backend.supported_features().is_empty());
    }
}
