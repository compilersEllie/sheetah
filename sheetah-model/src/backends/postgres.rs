use crate::backend::{
    Backend, BackendFeature, BackendKind, BackendOptions, RemoteConnectionConfig, TableSummary,
};
use crate::backends::in_memory::InMemoryBackend;
use crate::editor::{Index, Pos, View};
use crate::error::{Result, SheetahError};
use crate::schema::ColumnSchema;
use crate::shape::FieldId;
use crate::sync::{BackendSnapshot, ReplicationCursor, ReplicationSync, SyncReport};
use crate::table::{Table, TableId};
use crate::tags::{TagSummary, TaggedItem};
use crate::value::{Values, Values2D, Values2DRef};
use crate::view::{ViewDefinition, ViewId};
use async_trait::async_trait;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

/// Minimal Postgres/sqlx backend.
///
/// This stores the backend state as a serialized snapshot in Postgres and keeps an
/// in-memory mirror for the normal `Backend` trait methods. It is intentionally
/// small (Wave 0): enough to prove a real Postgres connection, setup, basic table
/// operations, and snapshot import/export. Mounted remotes still use a local
/// SQLite cache as the normal working backend.
#[derive(Debug)]
pub struct PostgresBackend {
    options: BackendOptions,
    pool: Option<PgPool>,
    memory: InMemoryBackend,
}

impl PostgresBackend {
    pub fn new(options: BackendOptions) -> Self {
        Self {
            memory: InMemoryBackend::new(options.clone()),
            options,
            pool: None,
        }
    }

    fn connection(&self) -> Result<&RemoteConnectionConfig> {
        self.options.connection.as_ref().ok_or_else(|| {
            SheetahError::SettingsError(format!(
                "postgres backend '{}': missing connection config",
                self.options.name
            ))
        })
    }

    fn resolve_password(connection: &RemoteConnectionConfig) -> Result<Option<String>> {
        let Some(env_name) = &connection.password_env else {
            return Ok(None);
        };
        match std::env::var(env_name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Err(SheetahError::SettingsError(format!(
                "postgres backend: password env var '{env_name}' is not set"
            ))),
            Err(std::env::VarError::NotUnicode(_)) => Err(SheetahError::SettingsError(format!(
                "postgres backend: password env var '{env_name}' is not valid unicode"
            ))),
        }
    }

    fn database_url(connection: &RemoteConnectionConfig) -> Result<String> {
        let password = Self::resolve_password(connection)?;
        let mut url = format!(
            "postgres://{}@{}:{}/{}",
            percent_encode(&connection.user),
            connection.host,
            connection.port,
            percent_encode(&connection.database)
        );
        if let Some(password) = password {
            // Insert password after user.
            url = format!(
                "postgres://{}:{}@{}:{}/{}",
                percent_encode(&connection.user),
                percent_encode(&password),
                connection.host,
                connection.port,
                percent_encode(&connection.database)
            );
        }
        // Minimal sslmode support.
        if let Some(ssl_mode) = &connection.ssl_mode {
            url.push_str("?sslmode=");
            url.push_str(&percent_encode(ssl_mode));
        }
        Ok(url)
    }

    async fn ensure_pool(&mut self) -> Result<&PgPool> {
        if self.pool.is_none() {
            let connection = self.connection()?.clone();
            let url = Self::database_url(&connection)?;
            let pool = PgPoolOptions::new()
                .max_connections(5)
                .acquire_timeout(Duration::from_secs(10))
                .connect(&url)
                .await
                .map_err(|error| {
                    SheetahError::BackendError(format!(
                        "postgres backend '{}': connect failed: {error}",
                        self.options.name
                    ))
                })?;
            self.pool = Some(pool);
        }
        Ok(self.pool.as_ref().expect("pool set"))
    }

    async fn create_schema(pool: &PgPool) -> Result<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS sheetah_backend_state (
                name TEXT PRIMARY KEY,
                payload BYTEA NOT NULL
            )",
        )
        .execute(pool)
        .await
        .map_err(|error| {
            SheetahError::BackendError(format!("postgres backend: create schema failed: {error}"))
        })?;
        Ok(())
    }

    async fn load_state(&mut self) -> Result<()> {
        let name = self.options.name.clone();
        let pool = self.ensure_pool().await?.clone();
        let row = sqlx::query("SELECT payload FROM sheetah_backend_state WHERE name = $1")
            .bind(&name)
            .fetch_optional(&pool)
            .await
            .map_err(|error| {
                SheetahError::BackendError(format!("postgres backend: load state failed: {error}"))
            })?;
        let Some(row) = row else {
            return Ok(());
        };
        let payload: Vec<u8> = row.try_get("payload").map_err(|error| {
            SheetahError::BackendError(format!("postgres backend: read payload failed: {error}"))
        })?;
        let state: PersistedState = serde_json::from_slice(&payload).map_err(|error| {
            SheetahError::BackendError(format!("postgres backend: decode state failed: {error}"))
        })?;
        self.memory = state.into_memory(self.options.clone())?;
        Ok(())
    }

    async fn persist_state(&mut self) -> Result<()> {
        let state = PersistedState::from_memory(&self.memory).await?;
        let payload = serde_json::to_vec(&state).map_err(|error| {
            SheetahError::BackendError(format!("postgres backend: encode state failed: {error}"))
        })?;
        let name = self.options.name.clone();
        let pool = self.ensure_pool().await?.clone();
        sqlx::query(
            "INSERT INTO sheetah_backend_state (name, payload) VALUES ($1, $2)
             ON CONFLICT (name) DO UPDATE SET payload = EXCLUDED.payload",
        )
        .bind(&name)
        .bind(payload)
        .execute(&pool)
        .await
        .map_err(|error| {
            SheetahError::BackendError(format!("postgres backend: persist state failed: {error}"))
        })?;
        Ok(())
    }
}

fn percent_encode(input: &str) -> String {
    // Minimal percent-encoding for URL userinfo/path components.
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct PersistedState {
    tables: Vec<TableEntry>,
    tags: Vec<(TaggedItem, Vec<String>)>,
    views: Vec<ViewDefinition>,
    active_table: Option<TableId>,
    active_views: Vec<(TableId, ViewId)>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct TableEntry {
    id: TableId,
    table: Table,
    columns: u32,
    rows: u32,
    values: Vec<Box<dyn crate::value::Value>>,
}

impl PersistedState {
    async fn from_memory(memory: &InMemoryBackend) -> Result<Self> {
        // Use the sync export to get a consistent snapshot-like view, then encode.
        let snapshot = crate::sync::export_backend_snapshot(memory).await?;
        let mut tables = Vec::with_capacity(snapshot.tables.len());
        for t in snapshot.tables {
            let columns = t.data.columns().raw();
            let rows = t.data.rows().raw();
            let mut values = Vec::with_capacity((columns as usize) * (rows as usize));
            for r in 0..rows {
                for c in 0..columns {
                    let v = t.data.get(Index::new(c), Index::new(r))?;
                    values.push(v.cloned());
                }
            }
            tables.push(TableEntry {
                id: t.id,
                table: t.table,
                columns,
                rows,
                values,
            });
        }
        let mut active_views = Vec::new();
        for entry in &tables {
            if let Some(id) = memory.active_view(entry.id).await? {
                active_views.push((entry.id, id));
            }
        }
        Ok(Self {
            tables,
            tags: snapshot
                .tags
                .into_iter()
                .map(|t| (t.item, vec![t.tag]))
                .fold(
                    HashMap::<TaggedItem, BTreeSet<String>>::new(),
                    |mut acc, (item, tags)| {
                        acc.entry(item).or_default().extend(tags);
                        acc
                    },
                )
                .into_iter()
                .map(|(item, tags)| (item, tags.into_iter().collect()))
                .collect(),
            views: snapshot.views,
            active_table: snapshot.active_table,
            active_views,
        })
    }

    fn into_memory(self, options: BackendOptions) -> Result<InMemoryBackend> {
        let mut memory = InMemoryBackend::new(options);
        let mut tags: HashMap<TaggedItem, BTreeSet<String>> = HashMap::new();
        for (item, item_tags) in self.tags {
            tags.insert(item, item_tags.into_iter().collect());
        }
        memory.replace_tags(tags);
        memory.replace_views(self.views);
        for entry in self.tables {
            let values = Values2D::new(
                Index::new(entry.columns),
                Index::new(entry.rows),
                entry.values,
            )?;
            memory.insert_with_data(entry.id, entry.table, values)?;
        }
        // active_table/active_views: set by mutating through backend trait isn't possible here;
        // store active table by inserting then setting via direct helper not exposed. Minimal:
        // we persist active_table in the DB row but InMemoryBackend has no public setter; use a
        // workaround by re-exporting through a small trait impl path.
        // Instead, keep active_table via exported snapshot on next load by setting after construction.
        // We'll set it using an internal helper added below.
        memory.set_active_table_loaded(self.active_table);
        for (table, view) in self.active_views {
            memory.set_active_view_loaded(table, Some(view));
        }
        Ok(memory)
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
        &[BackendFeature::Tags, BackendFeature::Views]
    }

    async fn get<'a>(&'a self, table_id: &TableId) -> Result<&'a Table> {
        self.memory.get(table_id).await
    }

    async fn get_mut<'a>(&'a mut self, table_id: &TableId) -> Result<&'a mut Table> {
        self.memory.get_mut(table_id).await
    }

    async fn insert(&mut self, table_id: TableId, table: Table) -> Result<()> {
        self.memory.insert(table_id, table).await
    }

    async fn list_tables(&self) -> Result<Vec<TableSummary>> {
        self.memory.list_tables().await
    }

    async fn list_tags(&self) -> Result<Vec<TagSummary>> {
        self.memory.list_tags().await
    }

    async fn tags_for(&self, item: TaggedItem) -> Result<Vec<String>> {
        self.memory.tags_for(item).await
    }

    async fn set_tags(&mut self, item: TaggedItem, tags: Vec<String>) -> Result<()> {
        self.memory.set_tags(item, tags).await
    }

    async fn items_with_tag(&self, tag: &str) -> Result<Vec<TaggedItem>> {
        self.memory.items_with_tag(tag).await
    }

    async fn list_views(&self, table_id: TableId) -> Result<Vec<ViewDefinition>> {
        self.memory.list_views(table_id).await
    }

    async fn set_view(&mut self, view: &ViewDefinition) -> Result<()> {
        self.memory.set_view(view).await
    }

    async fn remove_view(&mut self, table_id: TableId, view_id: ViewId) -> Result<()> {
        self.memory.remove_view(table_id, view_id).await
    }

    async fn active_view(&self, table_id: TableId) -> Result<Option<ViewId>> {
        self.memory.active_view(table_id).await
    }

    async fn set_active_view(&mut self, table_id: TableId, view_id: Option<ViewId>) -> Result<()> {
        self.memory.set_active_view(table_id, view_id).await
    }

    async fn rename_table(&mut self, table_id: TableId, name: String) -> Result<()> {
        self.memory.rename_table(table_id, name).await
    }

    async fn remove_table(&mut self, table_id: TableId) -> Result<()> {
        self.memory.remove_table(table_id).await
    }

    async fn set_column_schema(
        &mut self,
        table: TableId,
        field_id: FieldId,
        schema: ColumnSchema,
    ) -> Result<()> {
        self.memory.set_column_schema(table, field_id, schema).await
    }

    async fn rename_field(
        &mut self,
        table: TableId,
        field_id: FieldId,
        name: String,
    ) -> Result<()> {
        self.memory.rename_field(table, field_id, name).await
    }

    async fn active_table(&self) -> Result<Option<TableId>> {
        self.memory.active_table().await
    }

    async fn set_active_table(&mut self, table_id: Option<TableId>) -> Result<()> {
        self.memory.set_active_table(table_id).await
    }

    async fn snapshot(&self, table_id: &TableId) -> Result<Vec<Vec<String>>> {
        self.memory.snapshot(table_id).await
    }

    async fn get_data<'a>(&'a self, view: &View) -> Result<Values2DRef<'a>> {
        self.memory.get_data(view).await
    }

    async fn set_data<'a, 'b>(
        &'a mut self,
        table: TableId,
        pos: &Pos,
        data: Values2D,
    ) -> Result<()> {
        self.memory.set_data(table, pos, data).await
    }

    async fn add_row<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        row_index: Index,
        row: Values,
    ) -> Result<()> {
        self.memory.add_row(table, field_id, row_index, row).await
    }

    async fn add_column<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        column_index: Index,
        column_transposed: Values,
    ) -> Result<()> {
        self.memory
            .add_column(table, field_id, column_index, column_transposed)
            .await
    }

    async fn remove_row<'a>(&'a mut self, table: TableId, row_index: Index) -> Result<()> {
        self.memory.remove_row(table, row_index).await
    }

    async fn remove_column<'a>(&'a mut self, table: TableId, field_id: FieldId) -> Result<()> {
        self.memory.remove_column(table, field_id).await
    }

    async fn move_column<'a>(&'a mut self, table: TableId, from: Index, to: Index) -> Result<()> {
        self.memory.move_column(table, from, to).await
    }

    async fn setup(&mut self) -> Result<()> {
        let pool = self.ensure_pool().await?.clone();
        Self::create_schema(&pool).await?;
        self.load_state().await?;
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        self.persist_state().await
    }

    async fn destroy(&mut self) -> Result<()> {
        let name = self.options.name.clone();
        let pool = self.ensure_pool().await?.clone();
        sqlx::query("DELETE FROM sheetah_backend_state WHERE name = $1")
            .bind(&name)
            .execute(&pool)
            .await
            .map_err(|error| {
                SheetahError::BackendError(format!("postgres backend: destroy failed: {error}"))
            })?;
        self.memory = InMemoryBackend::new(self.options.clone());
        Ok(())
    }
}

#[async_trait]
impl ReplicationSync for PostgresBackend {
    async fn replication_cursor(&self) -> Result<Option<ReplicationCursor>> {
        Ok(None)
    }

    async fn export_snapshot(&self) -> Result<BackendSnapshot> {
        crate::sync::export_backend_snapshot(self).await
    }

    async fn import_snapshot(&mut self, snapshot: BackendSnapshot) -> Result<SyncReport> {
        let report = crate::cached_remote::apply_snapshot_keep_both(self, snapshot).await?;
        self.persist_state().await?;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::backend_kind_by_id_or_name;
    use crate::editor::{Index, Pos};
    use crate::shape::FieldInfo;
    use crate::table::TableName;
    use crate::value::{Value, Values2D};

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
            connection: None,
        });
        assert_eq!(backend.name(), "team");
        assert_eq!(backend.kind(), "Postgres (remote, spike)");
        assert!(!backend.supported_features().is_empty());
    }

    /// Real Postgres integration test (temporary local server via pg-embed).
    /// Gated behind `backend-postgres` feature so it only runs for DB-related work.
    #[cfg(feature = "backend-postgres")]
    #[tokio::test]
    async fn postgres_backend_roundtrip_against_real_server() {
        use pg_embed::pg_enums::PgAuthMethod;
        use pg_embed::pg_fetch::{PG_V17, PgFetchSettings};
        use pg_embed::postgres::{PgEmbed, PgSettings};
        use std::time::Duration;

        let td = std::env::temp_dir().join(format!("sheetah-pg-embed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&td);
        std::fs::create_dir_all(&td).expect("tempdir");
        let port = 15432u16;
        let password = "pw";
        let pg_settings = PgSettings {
            database_dir: td.join("pg"),
            port,
            user: "postgres".to_string(),
            password: password.to_string(),
            auth_method: PgAuthMethod::Plain,
            persistent: false,
            timeout: Some(Duration::from_secs(30)),
            migration_dir: None,
        };
        let fetch_settings = PgFetchSettings {
            version: PG_V17,
            ..Default::default()
        };
        let mut pg = PgEmbed::new(pg_settings, fetch_settings)
            .await
            .expect("pg new");
        pg.setup().await.expect("pg setup");
        pg.start_db().await.expect("pg start");

        // Create test database via sqlx (real server).
        let admin_url = format!("postgres://postgres:{password}@127.0.0.1:{port}/postgres");
        let admin = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect(&admin_url)
            .await
            .expect("connect admin db");
        sqlx::query("CREATE DATABASE sheetah_test")
            .execute(&admin)
            .await
            .expect("create db");
        drop(admin);

        // Password is provided via env var reference (no secret in config).
        unsafe {
            std::env::set_var("SHEETAH_TEST_PG_PASSWORD", password);
        }

        let options = BackendOptions {
            name: "pgtest".to_string(),
            version: "0".to_string(),
            relative_path: "unused".into(),
            connection: Some(RemoteConnectionConfig {
                host: "127.0.0.1".to_string(),
                port,
                database: "sheetah_test".to_string(),
                user: "postgres".to_string(),
                password_env: Some("SHEETAH_TEST_PG_PASSWORD".to_string()),
                ssl_mode: None,
                params: Default::default(),
            }),
        };

        let mut backend = PostgresBackend::new(options.clone());
        backend.setup().await.expect("setup");

        let mut table = Table::named(TableName {
            name: Some("sales".into()),
            clash: 0,
        });
        let col = 1u32;
        let row = 2u32;
        table
            .shape
            .add_field(FieldInfo::new(col, Some("amount".into()), 1i32.make_info()))
            .unwrap();
        table.shape.columns.add(None, col).unwrap();
        table.shape.rows.add(None, row).unwrap();
        let data = Values2D::new(Index::new(1), Index::new(1), vec![Box::new(42i32)]).unwrap();
        let id = table.id();
        backend.insert(id, table).await.expect("insert");
        backend
            .set_data(
                id,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                data,
            )
            .await
            .expect("set_data");
        backend.flush().await.expect("flush");

        let mut backend2 = PostgresBackend::new(options);
        backend2.setup().await.expect("setup2");
        let tables = backend2.list_tables().await.expect("list");
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "sales");
        let snap = crate::sync::export_backend_snapshot(&backend2)
            .await
            .expect("export");
        assert_eq!(snap.tables.len(), 1);
        let got = snap.tables[0]
            .data
            .get(Index::new(0), Index::new(0))
            .unwrap()
            .to_text();
        assert_eq!(got, "42");

        unsafe {
            std::env::remove_var("SHEETAH_TEST_PG_PASSWORD");
        }
        pg.stop_db().await.expect("stop");
    }
}
