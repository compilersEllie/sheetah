use crate::backend::{Backend, BackendFeature, BackendKind, BackendOptions, TableSummary};
use crate::backends::in_memory::InMemoryBackend;
use crate::editor::{Index, Pos, View};
use crate::error::{Result, SheetahError};
use crate::schema::ColumnSchema;
use crate::settings::RemoteConnectionConfig;
use crate::shape::FieldId;
use crate::sync::{BackendSnapshot, ReplicationCursor, ReplicationSync, SyncReport, TableSnapshot};
use crate::table::{Table, TableId};
use crate::tags::TagSummary;
use crate::value::{Values, Values2D, Values2DRef};
use crate::view::{ViewDefinition, ViewId};
use async_trait::async_trait;
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Row};
use std::fmt::Debug;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Minimal Postgres/sqlx spike.
///
/// - Connects using [`BackendOptions::connection`] plus a password read from the
///   named environment variable (`password_env`). No secrets are stored in config.
/// - Stores whole-backend snapshots as JSONB rows (`sheetah_tables`) plus small
///   metadata (`sheetah_meta`). This is a spike storage shape, not the final
///   normalized Postgres schema.
/// - Implements [`ReplicationSync`] snapshot export/import for round-trip sync.
/// - Delegates the in-memory [`Backend`] surface to [`InMemoryBackend`] so the
///   existing trait shape (borrow-returning reads) is satisfied.
pub struct PostgresBackend {
    options: BackendOptions,
    inner: InMemoryBackend,
    pool: Option<PgPool>,
}

impl Debug for PostgresBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresBackend")
            .field("name", &self.options.name)
            .field("has_pool", &self.pool.is_some())
            .finish()
    }
}

impl PostgresBackend {
    pub fn new(options: BackendOptions) -> Self {
        let inner = InMemoryBackend::new(options.clone());
        Self {
            options,
            inner,
            pool: None,
        }
    }

    fn connection_config(&self) -> Result<&RemoteConnectionConfig> {
        self.options.connection.as_ref().ok_or_else(|| {
            SheetahError::BackendError(format!(
                "postgres backend '{}' has no connection config",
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
            Err(std::env::VarError::NotPresent) => Err(SheetahError::BackendError(format!(
                "postgres backend password env var '{}' is not set",
                env_name
            ))),
            Err(std::env::VarError::NotUnicode(_)) => Err(SheetahError::BackendError(format!(
                "postgres backend password env var '{}' is not valid unicode",
                env_name
            ))),
        }
    }

    /// Build a Postgres connection URL from non-secret config + env password.
    ///
    /// The password, when present, is read from the environment variable named by
    /// `connection.password_env` and percent-encoded into the URL. The config
    /// itself never contains the secret.
    pub fn connection_url_from_config(connection: &RemoteConnectionConfig) -> Result<String> {
        let user = percent_encode_component(&connection.user);
        let host = connection.host.trim();
        let db = percent_encode_component(&connection.database);
        let mut url = format!(
            "postgres://{user}@{host}:{port}/{db}",
            port = connection.port
        );
        let mut params: Vec<(String, String)> = connection.params.clone().into_iter().collect();
        if let Some(ssl_mode) = &connection.ssl_mode {
            params.push(("sslmode".to_string(), ssl_mode.clone()));
        }
        if let Some(password) = Self::resolve_password(connection)? {
            // Insert password as userinfo; rebuild URL.
            let pass = percent_encode_component(&password);
            url = format!(
                "postgres://{user}:{pass}@{host}:{port}/{db}",
                port = connection.port
            );
        }
        if !params.is_empty() {
            let query = params
                .into_iter()
                .map(|(k, v)| {
                    format!(
                        "{}={}",
                        percent_encode_component(&k),
                        percent_encode_component(&v)
                    )
                })
                .collect::<Vec<_>>()
                .join("&");
            url.push('?');
            url.push_str(&query);
        }
        Ok(url)
    }

    fn connection_url(&self) -> Result<String> {
        // Explicit test/dev escape hatch: full URL in env. Gated by callers/tests;
        // this is not stored in workspace config.
        if let Ok(url) = std::env::var("SHEETAH_TEST_POSTGRES_URL")
            && !url.trim().is_empty()
        {
            return Ok(url);
        }
        let connection = self.connection_config()?;
        Self::connection_url_from_config(connection)
    }

    async fn pool(&self) -> Result<&PgPool> {
        self.pool.as_ref().ok_or_else(|| {
            SheetahError::BackendError(format!(
                "postgres backend '{}' is not connected (call setup first)",
                self.options.name
            ))
        })
    }

    async fn ensure_schema(pool: &PgPool) -> Result<()> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS sheetah_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )",
        )
        .execute(pool)
        .await
        .map_err(pg_err("create sheetah_meta"))?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS sheetah_tables (
                table_id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                table_json JSONB NOT NULL,
                data_json JSONB NOT NULL
            )",
        )
        .execute(pool)
        .await
        .map_err(pg_err("create sheetah_tables"))?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS sheetah_tags (
                item_kind TEXT NOT NULL,
                item_id TEXT NOT NULL,
                tag TEXT NOT NULL,
                PRIMARY KEY (item_kind, item_id, tag)
            )",
        )
        .execute(pool)
        .await
        .map_err(pg_err("create sheetah_tags"))?;

        sqlx::query(
            "CREATE TABLE IF NOT EXISTS sheetah_views (
                table_id TEXT NOT NULL,
                view_id TEXT NOT NULL,
                view_json JSONB NOT NULL,
                PRIMARY KEY (table_id, view_id)
            )",
        )
        .execute(pool)
        .await
        .map_err(pg_err("create sheetah_views"))?;
        Ok(())
    }

    async fn load_snapshot_from_db(pool: &PgPool) -> Result<BackendSnapshot> {
        let rows = sqlx::query(
            "SELECT table_id, table_json, data_json FROM sheetah_tables ORDER BY table_id",
        )
        .fetch_all(pool)
        .await
        .map_err(pg_err("list sheetah_tables"))?;

        let mut tables = Vec::with_capacity(rows.len());
        for row in rows {
            let table_id: String = row.try_get("table_id").map_err(pg_err("read table_id"))?;
            let table_id = table_id
                .parse::<u128>()
                .map_err(|e| SheetahError::BackendError(format!("parse table_id: {e}")))?;
            let table_json: serde_json::Value = row
                .try_get("table_json")
                .map_err(pg_err("read table_json"))?;
            let data_json: serde_json::Value =
                row.try_get("data_json").map_err(pg_err("read data_json"))?;
            let table: Table = serde_json::from_value(table_json)
                .map_err(|e| SheetahError::BackendError(format!("decode table json: {e}")))?;
            let data: Values2D = decode_data_json(data_json)?;
            tables.push(TableSnapshot {
                id: TableId::new(table_id),
                table,
                data,
            });
        }

        let tag_rows =
            sqlx::query("SELECT item_kind, item_id, tag FROM sheetah_tags ORDER BY 1,2,3")
                .fetch_all(pool)
                .await
                .map_err(pg_err("list sheetah_tags"))?;
        let mut tags = Vec::new();
        for row in tag_rows {
            let kind: String = row.try_get("item_kind").map_err(pg_err("read tag kind"))?;
            let item_id: String = row.try_get("item_id").map_err(pg_err("read tag item"))?;
            let tag: String = row.try_get("tag").map_err(pg_err("read tag"))?;
            if let Some(item) = decode_tagged_item(&kind, &item_id) {
                tags.push(TagSummary { item, tag });
            }
        }

        // Views are not persisted in this spike (ViewDefinition lacks serde on main).
        let views = Vec::new();

        let active_table = sqlx::query("SELECT value FROM sheetah_meta WHERE key = 'active_table'")
            .fetch_optional(pool)
            .await
            .map_err(pg_err("read active_table"))?
            .and_then(|row| row.try_get::<String, _>("value").ok())
            .and_then(|s| s.parse::<u128>().ok())
            .map(TableId::new);

        Ok(BackendSnapshot {
            cursor: None,
            tables,
            tags,
            views,
            active_table,
        })
    }

    async fn write_snapshot_to_db(pool: &PgPool, snapshot: &BackendSnapshot) -> Result<()> {
        let mut tx = pool.begin().await.map_err(pg_err("begin snapshot write"))?;

        sqlx::query("DELETE FROM sheetah_tables")
            .execute(&mut *tx)
            .await
            .map_err(pg_err("clear sheetah_tables"))?;
        for t in &snapshot.tables {
            let table_json = serde_json::to_value(&t.table)
                .map_err(|e| SheetahError::BackendError(format!("encode table json: {e}")))?;
            let data_json = encode_data_json(&t.data)?;
            let name = t
                .table
                .name
                .as_ref()
                .map(|n| n.display_name().to_owned())
                .unwrap_or_else(|| format!("Table {}", t.id.raw()));
            sqlx::query(
                "INSERT INTO sheetah_tables (table_id, name, table_json, data_json)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (table_id) DO UPDATE SET name=EXCLUDED.name, table_json=EXCLUDED.table_json, data_json=EXCLUDED.data_json",
            )
            .bind(t.id.raw().to_string())
            .bind(name)
            .bind(table_json)
            .bind(data_json)
            .execute(&mut *tx)
            .await
            .map_err(pg_err("upsert sheetah_tables"))?;
        }

        sqlx::query("DELETE FROM sheetah_tags")
            .execute(&mut *tx)
            .await
            .map_err(pg_err("clear sheetah_tags"))?;
        for tag in &snapshot.tags {
            let (kind, item_id) = encode_tagged_item(tag.item);
            sqlx::query(
                "INSERT INTO sheetah_tags (item_kind, item_id, tag) VALUES ($1,$2,$3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(kind)
            .bind(item_id)
            .bind(&tag.tag)
            .execute(&mut *tx)
            .await
            .map_err(pg_err("insert tag"))?;
        }

        sqlx::query("DELETE FROM sheetah_views")
            .execute(&mut *tx)
            .await
            .map_err(pg_err("clear sheetah_views"))?;
        // Views not persisted in this spike.

        if let Some(active) = snapshot.active_table {
            sqlx::query(
                "INSERT INTO sheetah_meta (key, value) VALUES ('active_table', $1)
                 ON CONFLICT (key) DO UPDATE SET value=EXCLUDED.value",
            )
            .bind(active.raw().to_string())
            .execute(&mut *tx)
            .await
            .map_err(pg_err("set active_table"))?;
        } else {
            sqlx::query("DELETE FROM sheetah_meta WHERE key = 'active_table'")
                .execute(&mut *tx)
                .await
                .map_err(pg_err("clear active_table"))?;
        }

        tx.commit().await.map_err(pg_err("commit snapshot write"))?;
        Ok(())
    }

    async fn replace_inner_from_snapshot(&mut self, snapshot: BackendSnapshot) -> Result<()> {
        let mut fresh = InMemoryBackend::new(self.options.clone());
        // Rebuild in-memory state by inserting tables with data, then tags/views.
        for t in snapshot.tables {
            fresh.insert_with_data(t.id, t.table, t.data)?;
        }
        // tags
        use std::collections::{BTreeSet, HashMap};
        let mut tags: HashMap<crate::tags::TaggedItem, BTreeSet<String>> = HashMap::new();
        for tag in snapshot.tags {
            tags.entry(tag.item).or_default().insert(tag.tag);
        }
        fresh.replace_tags(tags);
        fresh.replace_views(snapshot.views);
        if let Some(active) = snapshot.active_table {
            let _ = fresh.set_active_table(Some(active)).await;
        }
        self.inner = fresh;
        Ok(())
    }
}

fn pg_err(op: &'static str) -> impl Fn(sqlx::Error) -> SheetahError {
    move |e| SheetahError::BackendError(format!("postgres {op}: {e}"))
}

fn encode_data_json(data: &Values2D) -> Result<serde_json::Value> {
    let cols = data.columns().raw();
    let rows = data.rows().raw();
    let mut cells = Vec::with_capacity((cols as usize) * (rows as usize));
    for r in 0..rows {
        for c in 0..cols {
            let v = data.get(Index::new(c), Index::new(r))?;
            let cell = serde_json::to_value(v)
                .map_err(|e| SheetahError::BackendError(format!("encode cell: {e}")))?;
            cells.push(cell);
        }
    }
    Ok(serde_json::json!({"cols": cols, "rows": rows, "cells": cells}))
}

fn decode_data_json(v: serde_json::Value) -> Result<Values2D> {
    let cols = v.get("cols").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let rows = v.get("rows").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let cells_v = v
        .get("cells")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    let mut cells: Vec<Box<dyn crate::value::Value>> = Vec::with_capacity(cells_v.len());
    for cell in cells_v {
        let cell: Box<dyn crate::value::Value> = serde_json::from_value(cell)
            .map_err(|e| SheetahError::BackendError(format!("decode cell: {e}")))?;
        cells.push(cell);
    }
    Values2D::new(Index::new(cols), Index::new(rows), cells)
}

fn percent_encode_component(s: &str) -> String {
    // Minimal percent-encoding for URL userinfo/query components.
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn encode_tagged_item(item: crate::tags::TaggedItem) -> (String, String) {
    match item {
        crate::tags::TaggedItem::Table(id) => ("table".to_string(), id.raw().to_string()),
    }
}

fn decode_tagged_item(kind: &str, id: &str) -> Option<crate::tags::TaggedItem> {
    match kind {
        "table" => id
            .parse::<u128>()
            .ok()
            .map(|n| crate::tags::TaggedItem::Table(TableId::new(n))),
        _ => None,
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

    async fn get_data<'a>(&'a self, view: &View) -> Result<Values2DRef<'a>> {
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

    async fn move_column<'a>(&'a mut self, table: TableId, from: Index, to: Index) -> Result<()> {
        self.inner.move_column(table, from, to).await
    }

    async fn list_tags(&self) -> Result<Vec<TagSummary>> {
        self.inner.list_tags().await
    }

    async fn tags_for(&self, item: crate::tags::TaggedItem) -> Result<Vec<String>> {
        self.inner.tags_for(item).await
    }

    async fn set_tags(&mut self, item: crate::tags::TaggedItem, tags: Vec<String>) -> Result<()> {
        self.inner.set_tags(item, tags).await
    }

    async fn items_with_tag(&self, tag: &str) -> Result<Vec<crate::tags::TaggedItem>> {
        self.inner.items_with_tag(tag).await
    }

    async fn list_views(&self, table_id: TableId) -> Result<Vec<ViewDefinition>> {
        self.inner.list_views(table_id).await
    }

    async fn set_view(&mut self, view: &ViewDefinition) -> Result<()> {
        self.inner.set_view(view).await
    }

    async fn remove_view(&mut self, table_id: TableId, view_id: ViewId) -> Result<()> {
        self.inner.remove_view(table_id, view_id).await
    }

    async fn active_view(&self, table_id: TableId) -> Result<Option<ViewId>> {
        self.inner.active_view(table_id).await
    }

    async fn setup(&mut self) -> Result<()> {
        let url = self.connection_url()?;
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .map_err(pg_err("connect"))?;
        Self::ensure_schema(&pool).await?;
        let snapshot = Self::load_snapshot_from_db(&pool).await?;
        self.pool = Some(pool);
        if !snapshot.tables.is_empty()
            || !snapshot.tags.is_empty()
            || !snapshot.views.is_empty()
            || snapshot.active_table.is_some()
        {
            self.replace_inner_from_snapshot(snapshot).await?;
        } else {
            // Fresh DB: keep inner as-is (empty or pre-populated), and persist if needed.
        }
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        let snapshot = crate::sync::export_backend_snapshot(&self.inner).await?;
        let pool = self.pool().await?.clone();
        Self::write_snapshot_to_db(&pool, &snapshot).await
    }

    async fn destroy(&mut self) -> Result<()> {
        let pool = self.pool().await?.clone();
        sqlx::query("DROP TABLE IF EXISTS sheetah_views")
            .execute(&pool)
            .await
            .map_err(pg_err("drop sheetah_views"))?;
        sqlx::query("DROP TABLE IF EXISTS sheetah_tags")
            .execute(&pool)
            .await
            .map_err(pg_err("drop sheetah_tags"))?;
        sqlx::query("DROP TABLE IF EXISTS sheetah_tables")
            .execute(&pool)
            .await
            .map_err(pg_err("drop sheetah_tables"))?;
        sqlx::query("DROP TABLE IF EXISTS sheetah_meta")
            .execute(&pool)
            .await
            .map_err(pg_err("drop sheetah_meta"))?;
        self.inner = InMemoryBackend::new(self.options.clone());
        Ok(())
    }
}

#[async_trait]
impl ReplicationSync for PostgresBackend {
    async fn replication_cursor(&self) -> Result<Option<ReplicationCursor>> {
        let pool = self.pool().await?;
        // Spike cursor: max table_id + row count as a cheap token. Real logical
        // replication will use LSN/slot position.
        let row = sqlx::query(
            "SELECT COALESCE(MAX(table_id),'0') AS max_id, COUNT(*)::bigint AS n FROM sheetah_tables",
        )
        .fetch_one(pool)
        .await
        .map_err(pg_err("read replication cursor"))?;
        let max_id: String = row
            .try_get("max_id")
            .map_err(pg_err("read cursor max_id"))?;
        let n: i64 = row.try_get("n").map_err(pg_err("read cursor count"))?;
        Ok(Some(ReplicationCursor {
            kind: "postgres".to_string(),
            token: format!("snapshot:max_id={max_id};count={n}"),
        }))
    }

    async fn export_snapshot(&self) -> Result<BackendSnapshot> {
        let mut snapshot = crate::sync::export_backend_snapshot(&self.inner).await?;
        snapshot.cursor = self.replication_cursor().await.ok().flatten();
        Ok(snapshot)
    }

    async fn import_snapshot(&mut self, snapshot: BackendSnapshot) -> Result<SyncReport> {
        // Apply to in-memory working set using keep-both semantics for conflicts.
        let report =
            crate::cached_remote::apply_snapshot_keep_both(&mut self.inner, snapshot).await?;
        // Persist the merged result.
        let merged = crate::sync::export_backend_snapshot(&self.inner).await?;
        let pool = self.pool().await?.clone();
        Self::write_snapshot_to_db(&pool, &merged).await?;
        Ok(report)
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::RemoteConnectionConfig;
    use crate::backend::BackendOptions;
    use pg_embed::pg_enums::PgAuthMethod;
    use pg_embed::pg_fetch::{PG_V17, PgFetchSettings};
    use pg_embed::postgres::{PgEmbed, PgSettings};
    use std::path::PathBuf;
    use std::time::Duration;

    /// Temporary real Postgres harness for DB-related tests.
    /// Uses a local embedded Postgres (pg-embed) unless SHEETAH_TEST_POSTGRES_URL is set.
    pub struct TestPg {
        pub options: BackendOptions,
        pub password_env: String,
        _pg: Option<PgEmbed>,
        _dir: PathBuf,
    }

    impl TestPg {
        pub async fn start(name: &str) -> Result<Self, String> {
            if let Ok(url) = std::env::var("SHEETAH_TEST_POSTGRES_URL") {
                // URL mode: no password env needed by our backend when URL is used directly.
                // Provide a config-less options; postgres backend currently expects connection config
                // for normal config path, so also support env URL via a synthetic config.
                // For URL mode, keep it simple: require the URL to be a postgres URL and use it
                // through host/db/user fields is awkward; instead expose options with no connection
                // and let callers use env URL aware tests.
                let _ = url;
                return Err("SHEETAH_TEST_POSTGRES_URL mode is not supported by this harness; use embedded pg".to_string());
            }

            let base = std::env::temp_dir().join(format!(
                "sheetah-pg-{}-{}-{}",
                name,
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).map_err(|e| format!("create temp dir: {e}"))?;
            let port = pick_free_port().ok_or_else(|| "no free port".to_string())?;
            let password = "sheetah_test_pw".to_string();
            let user = "postgres".to_string();
            let db_name = "sheetah_test".to_string();
            let password_env = format!("SHEETAH_TEST_PG_PASSWORD_{}_{}", name, std::process::id());

            let pg_settings = PgSettings {
                database_dir: base.join("pg"),
                port,
                user: user.clone(),
                password: password.clone(),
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
                .map_err(|e| format!("pg-embed init: {e}"))?;
            pg.setup()
                .await
                .map_err(|e| format!("pg-embed setup: {e}"))?;
            pg.start_db()
                .await
                .map_err(|e| format!("pg-embed start: {e}"))?;

            // Create test database.
            let admin_url = format!("postgres://{user}:{password}@127.0.0.1:{port}/postgres");
            let admin = sqlx::postgres::PgPoolOptions::new()
                .max_connections(1)
                .connect(&admin_url)
                .await
                .map_err(|e| format!("connect admin db: {e}"))?;
            sqlx::query(&format!("CREATE DATABASE {db_name}"))
                .execute(&admin)
                .await
                .map_err(|e| format!("create db: {e}"))?;
            drop(admin);

            // Safety: set env var for this process; tests should use unique names.
            unsafe {
                std::env::set_var(&password_env, &password);
            }

            let options = BackendOptions {
                name: name.to_string(),
                version: "0".to_string(),
                relative_path: "unused".into(),
                connection: Some(RemoteConnectionConfig {
                    host: "127.0.0.1".to_string(),
                    port,
                    database: db_name,
                    user,
                    password_env: Some(password_env.clone()),
                    ssl_mode: None,
                    params: Default::default(),
                }),
            };

            Ok(Self {
                options,
                password_env,
                _pg: Some(pg),
                _dir: base,
            })
        }

        pub async fn stop(mut self) {
            unsafe {
                std::env::remove_var(&self.password_env);
            }
            if let Some(mut pg) = self._pg.take() {
                let _ = pg.stop_db().await;
            }
            let _ = std::fs::remove_dir_all(&self._dir);
        }
    }

    fn pick_free_port() -> Option<u16> {
        std::net::TcpListener::bind(("127.0.0.1", 0))
            .ok()
            .and_then(|l| l.local_addr().ok())
            .map(|a| a.port())
    }

    pub fn make_test_table(
        name: &str,
    ) -> (
        crate::table::TableId,
        crate::table::Table,
        crate::value::Values2D,
    ) {
        use crate::editor::Index;
        use crate::shape::FieldInfo;
        use crate::table::{Table, TableId, TableName};
        use crate::value::{Value, Values2D};

        let mut table = Table::named(TableName {
            name: Some(name.to_string()),
            clash: 0,
        });
        let col = 10u32;
        let row = 20u32;
        table
            .shape
            .add_field(FieldInfo::new(
                col,
                Some("name".into()),
                String::new().make_info(),
            ))
            .unwrap();
        table.shape.columns.add(None, col).unwrap();
        table.shape.rows.add(None, row).unwrap();
        let data = Values2D::new(
            Index::new(1),
            Index::new(1),
            vec![Box::new("Ada".to_string())],
        )
        .unwrap();
        (TableId::new(1), table, data)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{TestPg, make_test_table};
    use super::*;
    use crate::backend::backend_kind_by_id_or_name;
    use crate::editor::Index;
    use crate::sync::ReplicationSync;

    #[test]
    fn postgres_kind_is_registered() {
        let kind = backend_kind_by_id_or_name("postgres").expect("postgres kind registered");
        assert_eq!(kind.id, "postgres");
        assert_eq!(kind.name, "Postgres (remote, spike)");
    }

    #[test]
    fn postgres_connection_requires_password_env_when_configured() {
        let cfg = RemoteConnectionConfig {
            host: "127.0.0.1".to_string(),
            port: 5432,
            database: "db".to_string(),
            user: "user".to_string(),
            password_env: Some("SHEETAH_TEST_PG_PASSWORD_DOES_NOT_EXIST".to_string()),
            ssl_mode: None,
            params: Default::default(),
        };
        let err = PostgresBackend::connection_url_from_config(&cfg)
            .unwrap_err()
            .to_string();
        assert!(err.contains("SHEETAH_TEST_PG_PASSWORD_DOES_NOT_EXIST"));
        assert!(err.contains("not set"));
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
        assert!(backend.supported_features().is_empty());
    }

    /// Real Postgres integration test (temporary embedded server via pg-embed).
    /// Runs when backend-postgres feature is enabled (DB-related CI lane).
    #[cfg(feature = "backend-postgres")]
    #[tokio::test]
    async fn postgres_real_server_round_trip_and_sync() {
        let pg = TestPg::start("rt").await.expect("start embedded postgres");
        let options = pg.options.clone();

        let mut backend = PostgresBackend::new(options.clone());
        backend.setup().await.expect("setup postgres");
        let _ = backend.destroy().await;
        backend.setup().await.expect("recreate schema");

        let (id, table, data) = make_test_table("People");
        backend
            .inner
            .insert_with_data(id, table.clone(), data.clone())
            .unwrap();
        backend.flush().await.expect("flush");

        // Fresh instance reads back persisted state.
        let mut fresh = PostgresBackend::new(options.clone());
        fresh.setup().await.expect("setup fresh");
        let listed = fresh.list_tables().await.expect("list tables");
        assert!(
            listed.iter().any(|t| t.id == id),
            "table present: {listed:?}"
        );

        let snapshot = fresh.export_snapshot().await.expect("export");
        assert_eq!(snapshot.tables.len(), 1);
        assert_eq!(snapshot.tables[0].id, id);
        assert_eq!(snapshot.tables[0].data.columns().raw(), 1);
        assert_eq!(snapshot.tables[0].data.rows().raw(), 1);
        let got = snapshot.tables[0]
            .data
            .get(Index::new(0), Index::new(0))
            .unwrap();
        let expected = data.get(Index::new(0), Index::new(0)).unwrap();
        assert_eq!(
            serde_json::to_value(got).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        let cursor = fresh.replication_cursor().await.expect("cursor");
        assert!(cursor.is_some(), "cursor should be reported after flush");

        // Import into another backend and verify.
        let mut target = PostgresBackend::new(options);
        target.setup().await.expect("setup target");
        let _ = target.destroy().await;
        target.setup().await.expect("recreate target schema");
        let report = target.import_snapshot(snapshot).await.expect("import");
        assert_eq!(report.tables_applied, 1);
        let listed = target.list_tables().await.unwrap();
        assert!(listed.iter().any(|t| t.id == id));

        target.destroy().await.expect("destroy");
        pg.stop().await;
    }
}
