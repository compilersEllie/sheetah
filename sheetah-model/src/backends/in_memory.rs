use crate::backend::{Backend, BackendFeature, BackendKind, BackendOptions, TableSummary};
use crate::editor::{Index, Pos, View};
use crate::error::{Result, SheetahError};
use crate::schema::{ColumnKind, ColumnSchema, SchemaSource, infer_column, is_blank, is_formula};
use crate::shape::{FieldId, FieldInfo};
use crate::table::{Table, TableId, TableName};
use crate::tags::{TagSummary, TaggedItem, normalize_tag};
use crate::value::ValueInfo;
use crate::value::{Value, Values, Values2D, Values2DRef};
use crate::view::{ViewDefinition, ViewId};
use async_trait::async_trait;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Debug;
use std::sync::Arc;
use tokio::sync::RwLock;

pub type InMemoryTable = Values2D;

#[derive(Clone, Debug)]
pub struct InMemoryBackend {
    options: BackendOptions,
    tables: HashMap<TableId, Table>,
    table_data: HashMap<TableId, InMemoryTable>,
    tags: HashMap<TaggedItem, BTreeSet<String>>,
    views: Vec<ViewDefinition>,
    active_table: Option<TableId>,
    /// Active view per table, mirroring the persistent per-table meta rows of other backends.
    active_views: HashMap<TableId, ViewId>,
}

impl InMemoryBackend {
    pub fn new(options: BackendOptions) -> Self {
        Self {
            options,
            tables: HashMap::new(),
            table_data: HashMap::new(),
            tags: HashMap::new(),
            views: Vec::new(),
            active_table: None,
            active_views: HashMap::new(),
        }
    }

    pub(crate) fn views(&self) -> &[ViewDefinition] {
        &self.views
    }

    /// Replace every stored view. Used when a persistent backend loads its mirror.
    pub(crate) fn replace_views(&mut self, views: Vec<ViewDefinition>) {
        self.views = views;
    }

    pub(crate) fn tables(&self) -> &HashMap<TableId, Table> {
        &self.tables
    }

    pub(crate) fn table_data(&self) -> &HashMap<TableId, Values2D> {
        &self.table_data
    }

    pub(crate) fn tags(&self) -> &HashMap<TaggedItem, BTreeSet<String>> {
        &self.tags
    }

    pub(crate) fn replace_tags(&mut self, tags: HashMap<TaggedItem, BTreeSet<String>>) {
        self.tags = tags;
    }

    /// Clone only the given tables (and optionally the tags/views sections)
    /// into a fresh store. Used by the SQLite backend to snapshot just the
    /// dirty tables for a flush job instead of cloning the whole mirror.
    /// Ids absent from the mirror (removed tables) are simply omitted.
    pub(crate) fn subset(&self, tables: &HashSet<TableId>, include_meta: bool) -> Self {
        let mut out = Self::new(self.options.clone());
        for id in tables {
            if let Some(table) = self.tables.get(id) {
                out.tables.insert(*id, table.clone());
            }
            if let Some(data) = self.table_data.get(id) {
                out.table_data.insert(*id, data.clone());
            }
        }
        if include_meta {
            out.tags = self.tags.clone();
            out.views = self.views.clone();
        }
        out
    }

    /// Insert a table and its already-decoded cells. Used when loading typed SQLite storage where
    /// the stored schema must be preserved exactly.
    pub(crate) fn insert_with_data(
        &mut self,
        table_id: TableId,
        table_info: Table,
        data: Values2D,
    ) -> Result<()> {
        if let Some(name) = &table_info.name {
            TableName::validate(name.display_name())?;
        }
        if self.tables.contains_key(&table_id) {
            return Err(SheetahError::BackendError(format!(
                "Backend {} already has table {:?}",
                self.options.name, table_id
            )));
        }
        self.tables.insert(table_id, table_info);
        self.table_data.insert(table_id, data);
        Ok(())
    }

    fn refresh_column_schema(
        &mut self,
        table: TableId,
        field_id: FieldId,
        column: u32,
    ) -> Result<()> {
        self.refresh_column_schema_maybe(table, field_id, column, None)
    }

    fn refresh_column_schema_maybe(
        &mut self,
        table: TableId,
        field_id: FieldId,
        column: u32,
        new_kind_hint: Option<Option<ColumnKind>>,
    ) -> Result<()> {
        let (manual, current) = {
            let table_info = self
                .tables
                .get(&table)
                .ok_or(SheetahError::TableNotFound(table))?;
            let Some(field) = table_info.shape.field(field_id) else {
                return Ok(());
            };
            (
                field.schema().source == SchemaSource::Manual,
                field.schema().kind,
            )
        };
        if manual {
            return Ok(());
        }
        if let Some(Some(nk)) = new_kind_hint {
            if nk == current {
                // Same kind as the already-consistent schema: cannot widen or narrow.
                return Ok(());
            }
            let merged = crate::schema::merge_kind(current, nk);
            if merged != current {
                let table_info = self
                    .tables
                    .get_mut(&table)
                    .ok_or(SheetahError::TableNotFound(table))?;
                if let Some(field) = table_info.shape.field_mut(field_id) {
                    field.set_schema(field.schema().refined(merged));
                }
                return Ok(());
            }
            // merged == current but new kind differs (e.g. narrower): old value may have
            // forced the current width; fall through to a full scan.
        }
        // No hint, or blank/formula hint: fall through to a full scan.

        let data = self
            .table_data
            .get(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        let values: Vec<&dyn Value> = (0..data.rows().raw())
            .map(|row| {
                data.get(Index::new(column), Index::new(row))
                    .expect("column value exists")
            })
            .collect();
        let inferred = infer_column(&values);
        let table_info = self
            .tables
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        let Some(field) = table_info.shape.field_mut(field_id) else {
            return Ok(());
        };
        field.set_schema(field.schema().refined(inferred));
        Ok(())
    }
}

fn ensure_column_fields(table: &mut Table) -> Result<()> {
    let missing: Vec<FieldId> = table
        .shape
        .columns
        .order()
        .iter()
        .copied()
        .filter(|field_id| table.shape.field(*field_id).is_none())
        .collect();
    for field_id in missing {
        table
            .shape
            .add_field(FieldInfo::new(field_id, None, ValueInfo::default()))?;
    }
    Ok(())
}

inventory::submit!(BackendKind {
    id: "memory",
    name: "In Memory (volatile)",
    create: &|options| {
        Arc::new(RwLock::new(InMemoryBackend {
            options,
            tables: HashMap::new(),
            table_data: HashMap::new(),
            tags: HashMap::new(),
            views: Vec::new(),
            active_table: None,
            active_views: HashMap::new(),
        }))
    },
});

#[async_trait]
impl Backend for InMemoryBackend {
    fn name(&self) -> &str {
        &self.options.name
    }

    fn kind(&self) -> &str {
        "In Memory (volatile)"
    }

    fn supported_features(&self) -> &'static [BackendFeature] {
        &[BackendFeature::Tags, BackendFeature::Views]
    }

    async fn get<'a>(&'a self, table_id: &TableId) -> Result<&'a Table> {
        let Some(table_info) = self.tables.get(table_id) else {
            return Err(SheetahError::TableNotFound(*table_id));
        };
        Ok(table_info)
    }

    async fn get_mut<'a>(&'a mut self, table_id: &TableId) -> Result<&'a mut Table> {
        let Some(table_info) = self.tables.get_mut(table_id) else {
            return Err(SheetahError::TableNotFound(*table_id));
        };
        Ok(table_info)
    }

    async fn list_tables(&self) -> Result<Vec<TableSummary>> {
        let mut summaries: Vec<_> = self
            .tables
            .iter()
            .map(|(id, table)| TableSummary {
                id: *id,
                name: table.display_name().to_string(),
            })
            .collect();
        summaries.sort_by(|left, right| {
            left.name
                .cmp(&right.name)
                .then_with(|| left.id.raw().cmp(&right.id.raw()))
        });
        Ok(summaries)
    }

    async fn list_tags(&self) -> Result<Vec<TagSummary>> {
        let mut summaries = Vec::new();
        for (item, tags) in &self.tags {
            summaries.extend(tags.iter().map(|tag| TagSummary {
                item: *item,
                tag: tag.clone(),
            }));
        }
        summaries.sort();
        Ok(summaries)
    }

    async fn tags_for(&self, item: TaggedItem) -> Result<Vec<String>> {
        Ok(self
            .tags
            .get(&item)
            .map(|tags| tags.iter().cloned().collect())
            .unwrap_or_default())
    }

    async fn set_tags(&mut self, item: TaggedItem, tags: Vec<String>) -> Result<()> {
        match item {
            TaggedItem::Table(table_id) => {
                if !self.tables.contains_key(&table_id) {
                    return Err(SheetahError::TableNotFound(table_id));
                }
            }
        }

        let mut normalized = BTreeSet::new();
        for raw in tags {
            let tag = normalize_tag(&raw)
                .ok_or_else(|| SheetahError::BackendError(format!("invalid tag: {raw}")))?;
            normalized.insert(tag);
        }
        if normalized.is_empty() {
            self.tags.remove(&item);
        } else {
            self.tags.insert(item, normalized);
        }
        Ok(())
    }

    async fn items_with_tag(&self, tag: &str) -> Result<Vec<TaggedItem>> {
        let tag = normalize_tag(tag)
            .ok_or_else(|| SheetahError::BackendError(format!("invalid tag: {tag}")))?;
        let mut items: Vec<_> = self
            .tags
            .iter()
            .filter(|(_, tags)| tags.contains(&tag))
            .map(|(item, _)| *item)
            .collect();
        items.sort();
        Ok(items)
    }

    async fn list_views(&self, table_id: TableId) -> Result<Vec<ViewDefinition>> {
        let mut views = self
            .views
            .iter()
            .filter(|view| view.table_id == table_id)
            .cloned()
            .collect::<Vec<_>>();
        views.sort_by(|left, right| {
            (left.ordinal, left.id.raw()).cmp(&(right.ordinal, right.id.raw()))
        });
        Ok(views)
    }

    async fn set_view(&mut self, view: &ViewDefinition) -> Result<()> {
        match self
            .views
            .iter_mut()
            .find(|existing| existing.table_id == view.table_id && existing.id == view.id)
        {
            Some(existing) => *existing = view.clone(),
            None => self.views.push(view.clone()),
        }
        Ok(())
    }

    async fn remove_view(&mut self, table_id: TableId, view_id: ViewId) -> Result<()> {
        self.views
            .retain(|view| !(view.table_id == table_id && view.id == view_id));
        Ok(())
    }

    async fn active_view(&self, table_id: TableId) -> Result<Option<ViewId>> {
        Ok(self.active_views.get(&table_id).copied())
    }

    async fn set_active_view(&mut self, table_id: TableId, view_id: Option<ViewId>) -> Result<()> {
        match view_id {
            Some(view_id) => {
                self.active_views.insert(table_id, view_id);
            }
            None => {
                self.active_views.remove(&table_id);
            }
        }
        Ok(())
    }

    async fn rename_table(&mut self, table_id: TableId, name: String) -> Result<()> {
        TableName::validate(&name)?;
        let existing = self
            .tables
            .get(&table_id)
            .ok_or(SheetahError::TableNotFound(table_id))?;
        let mut proposed = existing.name.clone().unwrap_or(TableName {
            name: None,
            clash: 0,
        });
        proposed.name = Some(name);
        if self
            .tables
            .iter()
            .any(|(id, table)| *id != table_id && table.display_name() == proposed.display_name())
        {
            return Err(SheetahError::DuplicateTable(Some(proposed)));
        }
        let table = self
            .tables
            .get_mut(&table_id)
            .ok_or(SheetahError::TableNotFound(table_id))?;
        table.name = Some(proposed);
        Ok(())
    }

    async fn remove_table(&mut self, table_id: TableId) -> Result<()> {
        if self.tables.remove(&table_id).is_none() {
            return Err(SheetahError::TableNotFound(table_id));
        }
        self.table_data.remove(&table_id);
        self.tags.remove(&TaggedItem::Table(table_id));
        self.views.retain(|view| view.table_id != table_id);
        self.active_views.remove(&table_id);
        if self.active_table == Some(table_id) {
            self.active_table = None;
        }
        Ok(())
    }

    async fn active_table(&self) -> Result<Option<TableId>> {
        Ok(self.active_table)
    }

    async fn set_active_table(&mut self, table_id: Option<TableId>) -> Result<()> {
        self.active_table = table_id;
        Ok(())
    }

    async fn snapshot(&self, table_id: &TableId) -> Result<Vec<Vec<String>>> {
        if !self.tables.contains_key(table_id) {
            return Err(SheetahError::TableNotFound(*table_id));
        }
        let data = self.table_data.get(table_id).ok_or_else(|| {
            SheetahError::BackendError(format!("Could not get table data for table {table_id:?}"))
        })?;
        // Use the data grid's dimensions, matching SqliteBackend::snapshot. The grid is the source
        // of truth for cell values after row/column growth.
        let columns = data.columns().raw() as usize;
        let rows = data.rows().raw() as usize;
        if columns == 0 || rows == 0 {
            return Ok(Vec::new());
        }

        let mut snapshot = Vec::with_capacity(rows);
        for row in 0..rows {
            let mut values = Vec::with_capacity(columns);
            for column in 0..columns {
                values.push(
                    data.get(Index::new(column as u32), Index::new(row as u32))?
                        .to_text(),
                );
            }
            snapshot.push(values);
        }
        Ok(snapshot)
    }

    async fn get_data(&self, view: &View) -> Result<Values2DRef> {
        let View {
            table,
            cursor: _,
            window,
            text_start: _,
            text_length: _,
            selected: _,
            shape: _, // TODO(feat): Handle shape #1
        } = view;
        let table_data = self.table_data.get(table).ok_or_else(|| {
            SheetahError::BackendError(format!("Could not get table data for table {:?}", table))
        })?;

        let mut values = Vec::with_capacity((window.rows * window.columns) as usize);
        let start_row = window.start.row.raw();
        let start_col = window.start.column.raw();
        for row in start_row..start_row + window.rows.raw() {
            for col in start_col..start_col + window.columns.raw() {
                values.push(table_data.get(Index::new(col), Index::new(row))?);
            }
        }
        Ok(Values2DRef::new(window.columns, window.rows, values)?)
    }

    async fn set_data<'a, 'b>(
        &'a mut self,
        table: TableId,
        pos: &Pos,
        data: Values2D,
    ) -> Result<()> {
        let table_info = self.get(&table).await?;

        if pos.column + data.columns() > table_info.dims().column {
            return Err(SheetahError::DimensionMismatch {
                expected: table_info.dims().column,
                found: pos.column + data.columns(),
            });
        }

        if pos.row + data.rows() > table_info.dims().row {
            return Err(SheetahError::DimensionMismatch {
                expected: table_info.dims().row,
                found: pos.row + data.rows(),
            });
        }

        let touched: Vec<(u32, FieldId)> = (0..data.columns().raw())
            .filter_map(|offset| {
                table_info
                    .shape
                    .columns
                    .order()
                    .get((pos.column.raw() + offset) as usize)
                    .copied()
                    .map(|field_id| (pos.column.raw() + offset, field_id))
            })
            .collect();

        let single_new_kind: Option<Option<ColumnKind>> = {
            let table_data = self.table_data.get_mut(&table).ok_or_else(|| {
                SheetahError::BackendError(format!(
                    "Could not get table data for table {:?}",
                    table
                ))
            })?;

            for index in 0..(data.len() as u32) {
                let cursor = data.pos(index.into())?;
                table_data.set(
                    pos.column + cursor.column,
                    pos.row + cursor.row,
                    data.get(cursor.column, cursor.row)?.cloned(),
                )?;
            }
            if data.columns().raw() == 1 && data.rows().raw() == 1 {
                let v = table_data.get(pos.column, pos.row)?;
                Some(if is_blank(v) || is_formula(v) {
                    None
                } else {
                    Some(infer_column(&[v]))
                })
            } else {
                None
            }
        };
        for (column, field_id) in touched {
            self.refresh_column_schema_maybe(table, field_id, column, single_new_kind)?;
        }
        Ok(())
    }

    async fn add_row<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        row_index: Index,
        row: Values,
    ) -> Result<()> {
        let table_data = self.table_data.get_mut(&table).ok_or_else(|| {
            SheetahError::BackendError(format!("Could not get table data for table {:?}", table))
        })?;
        table_data.add_row(row_index, row)?;

        let table_info = self
            .tables
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        table_info
            .shape
            .rows
            .add(Some(row_index.raw() as usize), field_id)?;

        Ok(())
    }

    async fn add_column<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        column_index: Index,
        column: Values,
    ) -> Result<()> {
        let table_data = self.table_data.get_mut(&table).ok_or_else(|| {
            SheetahError::BackendError(format!("Could not get table data for table {:?}", table))
        })?;
        table_data.add_column(column_index, column)?;

        let table_info = self
            .tables
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        table_info
            .shape
            .columns
            .add(Some(column_index.raw() as usize), field_id)?;
        if table_info.shape.field(field_id).is_none() {
            table_info
                .shape
                .add_field(FieldInfo::new(field_id, None, ValueInfo::default()))?;
        }
        let new_column = table_info
            .shape
            .columns
            .order()
            .iter()
            .position(|id| *id == field_id)
            .unwrap_or(column_index.raw() as usize) as u32;

        self.refresh_column_schema(table, field_id, new_column)?;
        Ok(())
    }

    async fn remove_row(&mut self, table: TableId, row_index: Index) -> Result<()> {
        // Validate against both the grid and the row order before mutating either, so a failure
        // cannot leave the grid shifted without its dimension entry.
        let table_info = self
            .tables
            .get(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        let row_field = table_info
            .shape
            .rows
            .order()
            .get(row_index.raw() as usize)
            .copied();
        let data = self.table_data.get(&table).ok_or_else(|| {
            SheetahError::BackendError(format!("Could not get table data for table {table:?}"))
        })?;
        let row_field = match row_field {
            Some(field_id) if row_index.raw() < data.rows().raw() => field_id,
            _ => {
                return Err(SheetahError::InternalError(format!(
                    "Row index {} out of range 0..{}",
                    row_index.raw(),
                    data.rows().raw()
                )));
            }
        };
        let columns = data.columns().raw();

        let table_data = self
            .table_data
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        table_data.remove_row(row_index)?;
        let table_info = self
            .tables
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        table_info.shape.rows.remove(row_field);
        // Fewer values can change what a column infers, so refresh every column schema.
        let touched: Vec<(u32, FieldId)> = (0..columns)
            .filter_map(|column| {
                table_info
                    .shape
                    .columns
                    .order()
                    .get(column as usize)
                    .copied()
                    .map(|field_id| (column, field_id))
            })
            .collect();
        for (column, field_id) in touched {
            self.refresh_column_schema(table, field_id, column)?;
        }
        Ok(())
    }

    async fn remove_column(&mut self, table: TableId, field_id: FieldId) -> Result<()> {
        // Resolve the field's grid position before touching anything, so a missing field cannot
        // leave a half-removed column behind.
        let table_info = self
            .tables
            .get(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        let position = table_info
            .shape
            .columns
            .order()
            .iter()
            .position(|existing| *existing == field_id);
        let data = self.table_data.get(&table).ok_or_else(|| {
            SheetahError::BackendError(format!("Could not get table data for table {table:?}"))
        })?;
        let position = match position {
            Some(position) if position < data.columns().raw() as usize => position,
            Some(position) => {
                return Err(SheetahError::InternalError(format!(
                    "Column for field {field_id} at position {position} is outside the stored grid of table {table:?}"
                )));
            }
            None => {
                return Err(SheetahError::BackendError(format!(
                    "Field {field_id} not found in the column order of table {table:?}"
                )));
            }
        };

        let table_data = self
            .table_data
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        table_data.remove_column(Index::new(position as u32))?;
        let table_info = self
            .tables
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        // Dimension removal also drops the column's sort entries; field metadata removal is a
        // separate decision, so both are explicit here.
        table_info.shape.columns.remove(field_id);
        table_info.shape.remove_field(field_id);
        // Stored view entries referencing the removed field are dropped, never an error: loading
        // a view must not fail because one of its fields is gone.
        for view in &mut self.views {
            if view.table_id == table {
                view.spec
                    .sorts
                    .retain(|(existing, _)| *existing != field_id);
            }
        }
        Ok(())
    }

    async fn move_column(&mut self, table: TableId, from: Index, to: Index) -> Result<()> {
        let table_info = self
            .tables
            .get(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        let len = table_info.shape.columns.order().len();
        let data = self.table_data.get(&table).ok_or_else(|| {
            SheetahError::BackendError(format!("Could not get table data for table {table:?}"))
        })?;
        let data_columns = data.columns().raw() as usize;
        if from.raw() as usize >= len || to.raw() as usize >= len || len != data_columns {
            return Err(SheetahError::InternalError(format!(
                "Column position {} or {} out of range 0..{len}",
                from.raw(),
                to.raw()
            )));
        }

        // The grid and the column order move together so cell data stays with its field.
        let table_data = self
            .table_data
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        table_data.move_column(from, to)?;
        let table_info = self
            .tables
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        table_info
            .shape
            .columns
            .move_field(from.raw() as usize, to.raw() as usize)
    }

    async fn set_column_schema(
        &mut self,
        table: TableId,
        field_id: FieldId,
        schema: ColumnSchema,
    ) -> Result<()> {
        let table_info = self
            .tables
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        let field = table_info.shape.field_mut(field_id).ok_or_else(|| {
            SheetahError::BackendError(format!("Field {field_id} not found in table {table:?}"))
        })?;
        field.set_schema(schema);
        Ok(())
    }

    async fn rename_field(
        &mut self,
        table: TableId,
        field_id: FieldId,
        name: String,
    ) -> Result<()> {
        let table_info = self
            .tables
            .get_mut(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        let field = table_info.shape.field_mut(field_id).ok_or_else(|| {
            SheetahError::BackendError(format!("Field {field_id} not found in table {table:?}"))
        })?;
        field.set_name(name)?;
        Ok(())
    }

    async fn insert(&mut self, table: TableId, mut table_info: Table) -> Result<()> {
        let dims = table_info.dims();
        let num_elements = (dims.column.raw() * dims.row.raw()) as usize;
        let mut values: Vec<Box<dyn Value>> = Vec::with_capacity(num_elements);
        for _ in 0..num_elements {
            values.push(Box::new(0i32));
        }
        let table_data = Values2D::new(dims.column, dims.row, values)?;
        ensure_column_fields(&mut table_info)?;
        let fields: Vec<(u32, FieldId)> = table_info
            .shape
            .columns
            .order()
            .iter()
            .copied()
            .enumerate()
            .map(|(column, field_id)| (column as u32, field_id))
            .collect();

        self.insert_with_data(table, table_info, table_data)?;
        for (column, field_id) in fields {
            self.refresh_column_schema(table, field_id, column)?;
        }
        Ok(())
    }

    /// Setup files for the backend.
    async fn setup(&mut self) -> Result<()> {
        Ok(())
    }

    /// Ensure all data is stored to the backend.
    async fn flush(&mut self) -> Result<()> {
        Ok(())
    }

    async fn destroy(&mut self) -> Result<()> {
        self.active_table = None;
        self.active_views.clear();
        self.tags.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::TableSummary;
    use crate::editor::Rect;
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
        })
    }

    #[tokio::test]
    async fn test_backend_new() -> Result<()> {
        let options = BackendOptions {
            name: "test".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from("."),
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
        };
        let mut backend = InMemoryBackend::new(options);
        let table_id = TableId::new(1);
        let table = Table::unnamed();

        backend.insert(table_id, table.clone()).await?;
        let retrieved = backend.get(&table_id).await?;
        assert_eq!(retrieved.name(), table.name());
        Ok(())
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
}
