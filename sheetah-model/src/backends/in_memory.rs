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

    pub(crate) fn set_active_table_loaded(&mut self, table_id: Option<TableId>) {
        self.active_table = table_id;
    }

    pub(crate) fn set_active_view_loaded(&mut self, table_id: TableId, view_id: Option<ViewId>) {
        match view_id {
            Some(view_id) => {
                self.active_views.insert(table_id, view_id);
            }
            None => {
                self.active_views.remove(&table_id);
            }
        }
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
                view.spec.filters.retain(|filter| filter.field != field_id);
                view.spec
                    .column_widths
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

#[async_trait]
impl crate::sync::ReplicationSync for InMemoryBackend {
    async fn export_snapshot(&self) -> Result<crate::sync::BackendSnapshot> {
        crate::sync::export_backend_snapshot(self).await
    }

    async fn import_snapshot(
        &mut self,
        snapshot: crate::sync::BackendSnapshot,
    ) -> Result<crate::sync::SyncReport> {
        crate::cached_remote::apply_snapshot_keep_both(self, snapshot).await
    }
}

#[cfg(test)]
#[path = "in_memory_test.rs"]
mod tests;
