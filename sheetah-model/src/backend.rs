use crate::editor::{Index, Pos, View};
use crate::error::Result;
use crate::schema::ColumnSchema;
use crate::shape::{FieldId, FieldInfo};
use crate::table::{Table, TableId, TableName};
use crate::tags::{TagSummary, TaggedItem};
use crate::value::{Value, Values, Values2D, Values2DRef};
use crate::view::{ViewDefinition, ViewId};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Default on-disk database for the shipped frontends, relative to the working directory.
pub const DEFAULT_DATABASE_PATH: &str = "sheetah.sqlite";

/// Non-secret connection details for a remote backend. Credentials are external
/// to workspace/config storage: the config names where to read them, it does not
/// contain them.
#[derive(
    Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct RemoteConnectionConfig {
    pub host: String,
    #[serde(default = "default_postgres_port")]
    pub port: u16,
    pub database: String,
    pub user: String,
    /// Name of the environment variable holding the password/secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_env: Option<String>,
    /// TLS/SSL mode name (backend-specific; e.g. Postgres `prefer`/`require`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssl_mode: Option<String>,
    /// Free-form backend-specific parameters (no secrets).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
}

fn default_postgres_port() -> u16 {
    5432
}

#[derive(
    Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct BackendOptions {
    pub name: String,
    pub version: String,
    // Do not store the absolute filepath in the backend itself.
    pub relative_path: PathBuf,
    /// Optional remote connection reference (no secrets). Used by remote
    /// backend kinds such as Postgres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<RemoteConnectionConfig>,
}

impl BackendOptions {
    /// Options for the local SQLite store used by the shipped desktop and TUI frontends.
    pub fn local_sqlite() -> Self {
        Self::local_sqlite_at(DEFAULT_DATABASE_PATH)
    }

    /// The local SQLite store at an explicit path (from user settings).
    pub fn local_sqlite_at(path: impl Into<PathBuf>) -> Self {
        Self {
            name: "local".to_string(),
            version: "0".to_string(),
            relative_path: path.into(),
            connection: None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TableSummary {
    pub id: TableId,
    pub name: String,
}

/// Prefix of table names Sheetah owns for its own storage (notes today, links
/// and other cross-surface state later). Hidden from the session's table list;
/// the owning adapter still finds its table through `list_tables`.
pub const RESERVED_TABLE_PREFIX: &str = "_sheetah_";

/// Prefix for soft-deleted (trashed) user tables. These are reserved backend
/// tables that keep the full table data for restore/purge.
pub const TABLE_TRASH_PREFIX: &str = "_sheetah_trash_table__";

/// A user table moved to trash (soft-deleted) inside a backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrashedTable {
    pub id: TableId,
    pub trash_name: String,
    pub table_name: String,
    pub deleted_at_ms: u128,
}

pub fn encode_table_trash_name(table_name: &str, deleted_at_ms: u128) -> String {
    format!("{TABLE_TRASH_PREFIX}{deleted_at_ms}__{table_name}")
}

pub fn decode_table_trash_name(name: &str) -> Option<(u128, String)> {
    let rest = name.strip_prefix(TABLE_TRASH_PREFIX)?;
    let (ms, table_name) = rest.split_once("__")?;
    let ms = ms.parse::<u128>().ok()?;
    Some((ms, table_name.to_owned()))
}

/// Whether a table name belongs to Sheetah rather than the user.
pub fn is_reserved_table_name(name: &str) -> bool {
    name.starts_with(RESERVED_TABLE_PREFIX)
}

/// The user's tables: every summary except Sheetah's own reserved ones.
pub fn user_tables(tables: Vec<TableSummary>) -> Vec<TableSummary> {
    tables
        .into_iter()
        .filter(|table| !is_reserved_table_name(&table.name))
        .collect()
}

/// A free table id above every existing one, reserved tables included.
pub fn next_table_id(tables: &[TableSummary]) -> TableId {
    let highest = tables.iter().map(|table| table.id.raw()).max().unwrap_or(0);
    TableId::new(highest.checked_add(1).expect("table id space exhausted"))
}

/// Find Sheetah's reserved table with this name, if the backend has it.
/// Adapters re-resolve by name on every call, the same way a relaunch
/// would, so no id is ever persisted.
pub async fn find_reserved_table(backend: &dyn Backend, name: &str) -> Result<Option<TableId>> {
    Ok(backend
        .list_tables()
        .await?
        .into_iter()
        .find(|table| table.name == name)
        .map(|table| table.id))
}

/// The reserved table's id, creating it when the backend does not have it:
/// `columns` unnamed text columns and no rows. Callers hold the backend
/// lock; this never locks again.
pub async fn ensure_reserved_table(
    backend: &mut dyn Backend,
    name: &str,
    columns: u32,
) -> Result<TableId> {
    if let Some(found) = find_reserved_table(backend, name).await? {
        return Ok(found);
    }
    let id = next_table_id(&backend.list_tables().await?);
    backend.insert(id, reserved_table(name, columns)?).await?;
    backend.flush().await?;
    Ok(id)
}

/// The empty reserved table: text columns draw field ids from one shared
/// space, the same way session tables do, so a row's dimension id starts
/// above them (see [`next_row_field_id`]).
fn reserved_table(name: &str, columns: u32) -> Result<Table> {
    let mut table = Table::named(TableName {
        name: Some(name.to_owned()),
        clash: 0,
    });
    for field_id in 1..=columns {
        table.shape.add_field(FieldInfo::new(
            field_id,
            None,
            Value::make_info(&String::new()),
        ))?;
        table.shape.columns.add(None, field_id)?;
    }
    Ok(table)
}

/// A free dimension id for a new row: above every id the table already
/// uses, rows and columns alike, since one shared space feeds both axes.
pub async fn next_row_field_id(backend: &dyn Backend, table: &TableId) -> Result<FieldId> {
    let table = backend.get(table).await?;
    Ok(table
        .shape
        .columns
        .order()
        .iter()
        .chain(table.shape.rows.order())
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_add(1))
}

/// A named backend instance as shown in the navigation tree. `kind` is the storage adapter name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackendSummary {
    pub name: String,
    pub kind: String,
}

#[derive(Clone)]
pub struct BackendKind {
    /// Stable machine id stored in workspace configs (`sqlite`, `memory`, ...).
    /// Config files are a format promise: ids never change once shipped.
    pub id: &'static str,
    /// Human-readable display name (backend lists, the add-backend flow).
    pub name: &'static str,
    /// Lazily create an on disk store for this backend.
    pub create:
        &'static (dyn Fn(BackendOptions) -> Arc<RwLock<dyn Backend>> + Sync + Send + 'static),
}

inventory::collect!(BackendKind);

/// Resolve a registered backend kind by stable id or by display name.
/// Workspace configs written before kind ids existed store display names
/// (`SQLite`, `In Memory (volatile)`); accepting both keeps those files
/// loading while new writes canonicalize to ids.
pub fn backend_kind_by_id_or_name(kind: &str) -> Option<&'static BackendKind> {
    inventory::iter::<BackendKind>()
        .find(|registered| registered.id == kind || registered.name == kind)
}

/// Default storage path for a new backend instance: `"{name}.sqlite"` for
/// SQLite backends, the bare name otherwise. Shared by the add-backend flow
/// and the CLI so both default identically.
pub fn default_backend_path(kind: &str, name: &str) -> std::path::PathBuf {
    if backend_kind_by_id_or_name(kind).is_some_and(|registered| registered.id == "sqlite") {
        std::path::PathBuf::from(format!("{name}.sqlite"))
    } else {
        std::path::PathBuf::from(name)
    }
}

/// A capability group a [`Backend`] may implement (see
/// `docs/frontend_backend_traits.md` section 6.3). A group is supported only
/// when every function in it is implemented; backends declare groups through
/// [`Backend::supported_features`]. Ids and labels mirror the backend
/// capability matrix in `docs/feature_status.md` and are cross-checked
/// against it by the contract doc tests.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum BackendFeature {
    Tags,
    Views,
}

impl BackendFeature {
    /// Stable id used by docs, probes and panic messages.
    pub fn id(self) -> &'static str {
        match self {
            Self::Tags => "tags",
            Self::Views => "views",
        }
    }

    /// Human label matching the feature-status backend matrix row.
    pub fn label(self) -> &'static str {
        match self {
            Self::Tags => "Tags",
            Self::Views => "Views",
        }
    }

    /// Every variant, in declaration order.
    pub const ALL: &'static [Self] = &[Self::Tags, Self::Views];
}

#[async_trait]
pub trait Backend: Debug + Send + Sync {
    fn name(&self) -> &str;
    fn kind(&self) -> &str;

    /// Capability groups this backend implements. Exact, not aspirational.
    ///
    /// Backends that implement no optional groups keep the default empty
    /// list; the optional methods below then keep their graceful defaults
    /// (empty results / `Ok(())`) for callers such as the session's
    /// opportunistic tag and view reads. This is the Phase 1a policy in
    /// `docs/contract_plan.md`; callers that truly require a group should
    /// gate on [`Backend::supports`] (or call [`Backend::require`]).
    fn supported_features(&self) -> &'static [BackendFeature] {
        &[]
    }

    /// Whether this backend lists `feature` in [`Backend::supported_features`].
    fn supports(&self, feature: BackendFeature) -> bool {
        self.supported_features().contains(&feature)
    }

    /// Panics with the standard `todo!` message when `feature` is not
    /// supported by this backend. For call sites that cannot proceed without
    /// the capability; opportunistic callers should gate on
    /// [`Backend::supports`] instead.
    fn require(&self, feature: BackendFeature) {
        if !self.supports(feature) {
            todo!(
                "feat: {} not implemented for backend {}",
                feature.id(),
                self.name()
            );
        }
    }

    async fn get<'a>(&'a self, table_id: &TableId) -> Result<&'a Table>;
    async fn get_mut<'a>(&'a mut self, table_id: &TableId) -> Result<&'a mut Table>;
    async fn insert(&mut self, table_id: TableId, table: Table) -> Result<()>;
    async fn list_tables(&self) -> Result<Vec<TableSummary>>;
    async fn rename_table(&mut self, table_id: TableId, name: String) -> Result<()>;
    async fn remove_table(&mut self, table_id: TableId) -> Result<()>;

    /// All tag assignments stored by this backend, sorted by owner and tag.
    async fn list_tags(&self) -> Result<Vec<TagSummary>> {
        Ok(Vec::new())
    }

    /// Tags attached to one item, sorted alphabetically.
    async fn tags_for(&self, _item: TaggedItem) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Replace an item's tags. Implementations normalize and deduplicate tags.
    async fn set_tags(&mut self, _item: TaggedItem, _tags: Vec<String>) -> Result<()> {
        Ok(())
    }

    /// Items directly carrying a tag, without traversing the backend tree.
    async fn items_with_tag(&self, _tag: &str) -> Result<Vec<TaggedItem>> {
        Ok(Vec::new())
    }

    /// Stored view definitions for a table, ordered by (ordinal, id). Backends that do not
    /// persist views report an empty list and callers fall back to an implicit view.
    async fn list_views(&self, _table_id: TableId) -> Result<Vec<ViewDefinition>> {
        Ok(Vec::new())
    }

    /// Upsert one view definition for its base table.
    async fn set_view(&mut self, _view: &ViewDefinition) -> Result<()> {
        Ok(())
    }

    /// Remove one stored view definition for its base table. Backends that do not persist views
    /// accept this as a no-op.
    async fn remove_view(&mut self, _table_id: TableId, _view_id: ViewId) -> Result<()> {
        Ok(())
    }

    /// Return a table's active view id, if the backend tracks one. Callers fall back to the first
    /// listed view when this is `None`.
    async fn active_view(&self, _table_id: TableId) -> Result<Option<ViewId>> {
        Ok(None)
    }

    /// Persist a table's active view id, mirroring [`Backend::set_active_table`].
    async fn set_active_view(
        &mut self,
        _table_id: TableId,
        _view_id: Option<ViewId>,
    ) -> Result<()> {
        Ok(())
    }

    /// Set the effective type for a column. Manual overrides are preserved by inference.
    async fn set_column_schema(
        &mut self,
        table: TableId,
        field_id: FieldId,
        schema: ColumnSchema,
    ) -> Result<()>;

    /// Rename a column's field while preserving its stored id.
    async fn rename_field(&mut self, table: TableId, field_id: FieldId, name: String)
    -> Result<()>;

    /// Return the active table id, if the backend tracks one.
    async fn active_table(&self) -> Result<Option<TableId>>;
    /// Persist the active table id.
    async fn set_active_table(&mut self, table_id: Option<TableId>) -> Result<()>;

    /// Return all cell values as display strings in row-major order.
    async fn snapshot(&self, table_id: &TableId) -> Result<Vec<Vec<String>>>;

    async fn get_data<'a>(&'a self, view: &View) -> Result<Values2DRef<'a>>;

    async fn set_data<'a, 'b>(
        &'a mut self,
        table: TableId,
        pos: &Pos,
        data: Values2D,
    ) -> Result<()>;

    /// Set one cell, persisting it without rebuilding unrelated data when the backend can.
    async fn set_cell(&mut self, table: TableId, pos: &Pos, value: Box<dyn Value>) -> Result<()> {
        let data = Values2D::new(Index::new(1), Index::new(1), vec![value])?;
        self.set_data(table, pos, data).await?;
        self.flush().await
    }

    async fn add_row<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        row_index: Index,
        row: Values,
    ) -> Result<()>;
    async fn add_column<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        column_index: Index,
        column_transposed: Values,
    ) -> Result<()>;

    /// Remove the row at `row_index`, shifting every later stored row up and dropping the row's
    /// entry from the row dimension. Stored field ids are never rekeyed.
    async fn remove_row<'a>(&'a mut self, table: TableId, row_index: Index) -> Result<()>;

    /// Remove the column for `field_id`: its grid column, dimension order entry, field metadata,
    /// and any stored view sort entries referencing it. Dropping view entries never fails; a
    /// missing table or field is an error.
    async fn remove_column<'a>(&'a mut self, table: TableId, field_id: FieldId) -> Result<()>;

    /// Move the column at position `from` to `to`, shifting the columns in between. Cell data
    /// travels with the column so the grid stays aligned with the stored column order.
    async fn move_column<'a>(&'a mut self, table: TableId, from: Index, to: Index) -> Result<()>;

    /// Setup files for the backend.
    async fn setup(&mut self) -> Result<()>;
    /// Ensure all data is stored to  the backend.
    async fn flush(&mut self) -> Result<()>;

    /// Destroy the backend, removing data from disk.
    async fn destroy(&mut self) -> Result<()>;
}

/// List trashed (soft-deleted) user tables hidden in the backend.
pub async fn list_trashed_tables(backend: &dyn Backend) -> Result<Vec<TrashedTable>> {
    let mut items = Vec::new();
    for table in backend.list_tables().await? {
        if let Some((deleted_at_ms, table_name)) = decode_table_trash_name(&table.name) {
            items.push(TrashedTable {
                id: table.id,
                trash_name: table.name.clone(),
                table_name,
                deleted_at_ms,
            });
        }
    }
    items.sort_by(|a, b| {
        b.deleted_at_ms
            .cmp(&a.deleted_at_ms)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(items)
}

/// Soft-delete a user table by renaming it to a reserved trash name.
pub async fn trash_table(
    backend: &mut dyn Backend,
    table_id: TableId,
    table_name: &str,
    deleted_at_ms: u128,
) -> Result<TrashedTable> {
    let trash_name = encode_table_trash_name(table_name, deleted_at_ms);
    backend.rename_table(table_id, trash_name.clone()).await?;
    Ok(TrashedTable {
        id: table_id,
        trash_name,
        table_name: table_name.to_owned(),
        deleted_at_ms,
    })
}

/// Restore a trashed table by renaming it back. If the name conflicts, a numeric suffix is added.
pub async fn restore_trashed_table(
    backend: &mut dyn Backend,
    trash: &TrashedTable,
) -> Result<TableId> {
    let existing = backend.list_tables().await?;
    let mut name = trash.table_name.clone();
    if existing
        .iter()
        .any(|t| !is_reserved_table_name(&t.name) && t.name == name)
    {
        let mut n = 2u32;
        loop {
            let candidate = format!("{} ({n})", trash.table_name);
            if !existing
                .iter()
                .any(|t| !is_reserved_table_name(&t.name) && t.name == candidate)
            {
                name = candidate;
                break;
            }
            n += 1;
            if n > 10_000 {
                break;
            }
        }
    }
    backend.rename_table(trash.id, name).await?;
    Ok(trash.id)
}

/// Permanently delete a trashed table.
pub async fn purge_trashed_table(backend: &mut dyn Backend, trash: &TrashedTable) -> Result<()> {
    backend.remove_table(trash.id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SheetahError;

    #[test]
    fn local_sqlite_options_are_shared_by_frontends() {
        assert_eq!(
            BackendOptions::local_sqlite(),
            BackendOptions {
                name: "local".to_string(),
                version: "0".to_string(),
                relative_path: PathBuf::from("sheetah.sqlite"),
                connection: None,
            }
        );
    }

    #[test]
    fn registered_backend_kinds_create_live_backends() {
        let options = BackendOptions::local_sqlite();
        let mut names = Vec::new();
        for kind in inventory::iter::<BackendKind> {
            names.push(kind.name);
            let backend = (kind.create)(options.clone());
            let guard = backend.blocking_read();
            assert_eq!(guard.name(), options.name);
            assert_eq!(guard.kind(), kind.name);
        }
        if cfg!(feature = "backend-memory") {
            assert!(names.contains(&"In Memory (volatile)"));
        }
        if cfg!(feature = "backend-sqlite") {
            assert!(names.contains(&"SQLite"));
        }
    }

    /// Minimal backend that overrides nothing beyond the required methods, so the trait's
    /// default tag, view, and cell helpers are exercised directly.
    #[derive(Debug, Default)]
    struct DefaultsBackend {
        table: Option<Table>,
        flushed: bool,
    }

    #[async_trait]
    impl Backend for DefaultsBackend {
        fn name(&self) -> &str {
            "defaults"
        }

        fn kind(&self) -> &str {
            "Defaults"
        }

        async fn get<'a>(&'a self, table_id: &TableId) -> Result<&'a Table> {
            self.table
                .as_ref()
                .ok_or(SheetahError::TableNotFound(*table_id))
        }

        async fn get_mut<'a>(&'a mut self, table_id: &TableId) -> Result<&'a mut Table> {
            self.table
                .as_mut()
                .ok_or(SheetahError::TableNotFound(*table_id))
        }

        async fn insert(&mut self, _table_id: TableId, table: Table) -> Result<()> {
            self.table = Some(table);
            Ok(())
        }

        async fn list_tables(&self) -> Result<Vec<TableSummary>> {
            Ok(Vec::new())
        }

        async fn rename_table(&mut self, _table_id: TableId, _name: String) -> Result<()> {
            Ok(())
        }

        async fn remove_table(&mut self, _table_id: TableId) -> Result<()> {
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
            Ok(None)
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

        async fn remove_column<'a>(
            &'a mut self,
            _table: TableId,
            _field_id: FieldId,
        ) -> Result<()> {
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
            self.flushed = true;
            Ok(())
        }

        async fn destroy(&mut self) -> Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn backends_without_tag_or_view_support_get_empty_defaults() -> Result<()> {
        let mut backend = DefaultsBackend::default();
        let item = TaggedItem::Table(TableId::new(1));

        assert!(backend.list_tags().await?.is_empty());
        assert!(backend.tags_for(item).await?.is_empty());
        backend.set_tags(item, vec!["sales".to_string()]).await?;
        assert!(backend.items_with_tag("sales").await?.is_empty());

        assert!(backend.list_views(TableId::new(1)).await?.is_empty());
        backend
            .set_view(&ViewDefinition::implicit(TableId::new(1)))
            .await?;
        Ok(())
    }

    #[test]
    fn backend_feature_ids_labels_and_all_stay_in_sync() {
        let ids: Vec<&str> = BackendFeature::ALL
            .iter()
            .map(|feature| feature.id())
            .collect();
        assert_eq!(ids, ["tags", "views"]);
        assert_eq!(BackendFeature::Tags.label(), "Tags");
        assert_eq!(BackendFeature::Views.label(), "Views");
    }

    #[test]
    fn backend_without_features_supports_none_and_require_panics() {
        let backend = DefaultsBackend::default();
        assert!(backend.supported_features().is_empty());
        assert!(!backend.supports(BackendFeature::Tags));
        assert!(!backend.supports(BackendFeature::Views));
    }

    #[test]
    #[should_panic(expected = "feat: tags not implemented for backend defaults")]
    fn backend_require_panics_for_unsupported_feature() {
        DefaultsBackend::default().require(BackendFeature::Tags);
    }

    #[tokio::test]
    async fn set_cell_writes_through_set_data_and_flush() -> Result<()> {
        let mut backend = DefaultsBackend::default();
        backend
            .set_cell(TableId::new(1), &Pos::default(), Box::new(5i32))
            .await?;
        assert!(backend.flushed);
        Ok(())
    }
}
