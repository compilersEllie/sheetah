use crate::editor::{Index, Pos, View};
use crate::error::Result;
use crate::schema::ColumnSchema;
use crate::shape::FieldId;
use crate::table::{Table, TableId};
use crate::tags::{TagSummary, TaggedItem};
use crate::value::{Values, Values2D, Values2DRef};
use crate::view::{ViewDefinition, ViewId};
use async_trait::async_trait;
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(
    Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct BackendOptions {
    pub name: String,
    pub version: String,
    // Do not store the absolute filepath in the backend itself.
    pub relative_path: PathBuf,
}

impl BackendOptions {
    /// Options for the local SQLite store used by the shipped desktop and TUI frontends.
    pub fn local_sqlite() -> Self {
        Self {
            name: "local".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from("sheetah.sqlite"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TableSummary {
    pub id: TableId,
    pub name: String,
}

/// A named backend instance as shown in the navigation tree. `kind` is the storage adapter name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BackendSummary {
    pub name: String,
    pub kind: String,
}

#[derive(Clone)]
pub struct BackendKind {
    pub name: &'static str,
    /// Lazily create an on disk store for this backend.
    pub create:
        &'static (dyn Fn(BackendOptions) -> Arc<RwLock<dyn Backend>> + Sync + Send + 'static),
}

inventory::collect!(BackendKind);

#[async_trait]
pub trait Backend: Debug + Send + Sync {
    fn name(&self) -> &str;
    fn kind(&self) -> &str;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_sqlite_options_are_shared_by_frontends() {
        assert_eq!(
            BackendOptions::local_sqlite(),
            BackendOptions {
                name: "local".to_string(),
                version: "0".to_string(),
                relative_path: PathBuf::from("sheetah.sqlite"),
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
        assert!(names.contains(&"In Memory (volatile)"));
        assert!(names.contains(&"SQLite"));
    }
}
