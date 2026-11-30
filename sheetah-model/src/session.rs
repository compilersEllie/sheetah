//! Shared spreadsheet session used by every frontend.
//!
//! Frontends own input mapping and rendering only. Table lifecycle, cell editing, growth,
//! persistence, and the resulting UI state live here so the GPUI shell and TUI cannot drift.

use crate::backend::{Backend, TableSummary};
use crate::editor::{Index, Pos, Rect, View};
use crate::error::{Result, SheetahError};
use crate::schema::{
    ColumnKind, ColumnSchema, NumberKind, SchemaSource, infer_column, is_blank, parse_for,
    parse_value,
};
use crate::shape::{FieldId, FieldInfo};
use crate::table::{Table, TableId, TableName};
use crate::value::{Value, Values, Values2D};
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

/// All state a frontend needs in order to render the spreadsheet and handle input.
#[derive(Clone, Debug)]
pub struct SpreadsheetState {
    pub tables: Vec<TableSummary>,
    pub table_id: Option<TableId>,
    pub cells: Vec<Vec<String>>,
    pub selected: Pos,
    pub draft: String,
    pub editing: bool,
    pub rename_draft: String,
    pub renaming: bool,
    pub pending_delete: Option<TableId>,
    pub status: String,
    pub next_field_id: u32,
    pub column_field_ids: Vec<FieldId>,
    pub column_names: Vec<String>,
    pub column_schemas: Vec<ColumnSchema>,
    pub column_editor: Option<ColumnEditor>,
}

/// Draft state for the column-heading editor. The type index points into `ColumnKind::OPTIONS`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColumnEditor {
    pub column: u32,
    pub name: String,
    pub kind_index: usize,
}

impl ColumnEditor {
    pub fn kind(&self) -> ColumnKind {
        ColumnKind::OPTIONS[self.kind_index]
    }
}

/// Which input mode a frontend is in. Both frontends use this instead of re-deriving mode priority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputMode {
    ConfirmDelete,
    ColumnEditor,
    Renaming,
    Editing,
    Grid,
}

impl SpreadsheetState {
    pub fn active_table_name(&self) -> &str {
        self.tables
            .iter()
            .find(|table| Some(table.id) == self.table_id)
            .map_or("Untitled", |table| table.name.as_str())
    }

    pub fn current_cell(&self) -> &str {
        self.cells
            .get(self.selected.row.raw() as usize)
            .and_then(|row| row.get(self.selected.column.raw() as usize))
            .map_or("", String::as_str)
    }

    pub fn is_selected(&self, column: u32, row: u32) -> bool {
        self.selected.column.raw() == column && self.selected.row.raw() == row
    }

    pub fn selected_column(&self) -> u32 {
        self.selected.column.raw()
    }

    pub fn selected_row(&self) -> u32 {
        self.selected.row.raw()
    }

    /// The text a cell should display: the in-progress draft for the selected cell while editing,
    /// otherwise the saved value. Shared by every frontend so renderers cannot drift.
    pub fn displayed_cell(&self, column: u32, row: u32) -> String {
        if self.is_selected(column, row) && self.editing {
            self.draft.clone()
        } else {
            self.cells
                .get(row as usize)
                .and_then(|values| values.get(column as usize))
                .cloned()
                .unwrap_or_default()
        }
    }

    /// Display name for a column, falling back to a spreadsheet-style label for unnamed fields.
    pub fn column_name(&self, column: u32) -> String {
        self.column_names
            .get(column as usize)
            .cloned()
            .unwrap_or_else(|| spreadsheet_column_name(column as usize))
    }

    /// Effective type metadata for a displayed column.
    pub fn column_schema(&self, column: u32) -> Option<ColumnSchema> {
        self.column_schemas.get(column as usize).copied()
    }

    /// Heading containing the column's name and effective type on one line.
    pub fn column_heading(&self, column: u32) -> String {
        format!(
            "{} · {}",
            self.column_name(column),
            self.column_schema(column)
                .map_or_else(|| "no schema".to_string(), |schema| schema.compact_label())
        )
    }

    /// Compact read-only summary of the active table's column schemas for frontends to display.
    pub fn schema_line(&self) -> String {
        if self.column_schemas.is_empty() {
            return "no columns".to_string();
        }
        self.column_schemas
            .iter()
            .enumerate()
            .map(|(column, schema)| format!("{column}: {}", schema.label()))
            .collect::<Vec<_>>()
            .join("  ")
    }

    pub fn input_mode(&self) -> InputMode {
        if self.pending_delete.is_some() {
            InputMode::ConfirmDelete
        } else if self.column_editor.is_some() {
            InputMode::ColumnEditor
        } else if self.renaming {
            InputMode::Renaming
        } else if self.editing {
            InputMode::Editing
        } else {
            InputMode::Grid
        }
    }
}

#[derive(Clone, Debug)]
pub struct LoadedTable {
    pub id: TableId,
    pub cells: Vec<Vec<String>>,
    pub next_field_id: u32,
    pub column_field_ids: Vec<FieldId>,
    pub column_names: Vec<String>,
    pub column_schemas: Vec<ColumnSchema>,
}

/// Independent guards for the kinds of async work a frontend can start. A table-changing command
/// invalidates all in-flight results; an edit only invalidates other data commands, and a rename
/// only invalidates other rename commands.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Epochs {
    table: u64,
    data: u64,
    rename: u64,
}

/// Which counter a command's completion must match before it may update the UI state.
#[derive(Clone, Copy, Debug)]
enum Guard {
    All,
    Data,
    Rename,
}

/// A cloneable handle to one spreadsheet session. The state is shared so async commands can be
/// spawned by a frontend while the UI keeps rendering the latest snapshot.
pub struct SpreadsheetSession<B: Backend> {
    backend: Arc<RwLock<B>>,
    state: Arc<Mutex<SpreadsheetState>>,
    epochs: Arc<Mutex<Epochs>>,
}

impl<B: Backend> Clone for SpreadsheetSession<B> {
    fn clone(&self) -> Self {
        Self {
            backend: Arc::clone(&self.backend),
            state: Arc::clone(&self.state),
            epochs: Arc::clone(&self.epochs),
        }
    }
}

impl<B: Backend> SpreadsheetSession<B> {
    /// Construct a session before the backend is opened. Frontends can render the loading state
    /// immediately and call [`SpreadsheetSession::open`] from an async task.
    pub fn new(backend: Arc<RwLock<B>>) -> Self {
        Self {
            backend,
            state: Arc::new(Mutex::new(SpreadsheetState {
                tables: Vec::new(),
                table_id: None,
                cells: vec![vec![String::new(); 4]; 4],
                selected: Pos::default(),
                draft: String::new(),
                editing: false,
                rename_draft: String::new(),
                renaming: false,
                pending_delete: None,
                status: "loading".to_string(),
                next_field_id: 100,
                column_field_ids: (1..=4).collect(),
                column_names: (0..4).map(spreadsheet_column_name).collect(),
                column_schemas: vec![ColumnSchema::default(); 4],
                column_editor: None,
            })),
            epochs: Arc::new(Mutex::new(Epochs::default())),
        }
    }

    /// Convenience constructor that also opens the backend. Prefer [`Self::new`] plus [`Self::open`]
    /// in frontends that need to render while loading.
    pub async fn opened(backend: Arc<RwLock<B>>) -> Result<Self> {
        let session = Self::new(backend);
        session.open().await?;
        Ok(session)
    }

    /// Set up the backend, restore the active table, and seed `Sheet1` when no tables exist.
    pub async fn open(&self) -> Result<()> {
        let expected = self.bump(Guard::All);
        let result = async {
            let mut guard = self.backend.write().await;
            guard.setup().await?;
            let stored_tables = guard.list_tables().await?;
            let active = guard.active_table().await?;
            let id = match startup_table_id(active, &stored_tables) {
                Some(id) => id,
                None => {
                    let id = next_table_id(&stored_tables);
                    guard.insert(id, seed_table()?).await?;
                    guard.flush().await?;
                    guard.set_active_table(Some(id)).await?;
                    id
                }
            };
            let loaded = load_table(&*guard, id).await?;
            guard.set_active_table(Some(id)).await?;
            let tables = guard.list_tables().await?;
            Ok::<_, SheetahError>((tables, loaded))
        }
        .await;

        match result {
            Ok((tables, loaded)) => {
                self.try_apply(Guard::All, expected, |state| {
                    apply_loaded(state, tables, loaded, "ready");
                });
                Ok(())
            }
            Err(error) => {
                let status = error_status(&error);
                self.try_apply(Guard::All, expected, |state| state.status = status);
                Err(error)
            }
        }
    }

    /// Take a snapshot of the state for rendering or input handling.
    pub fn state(&self) -> SpreadsheetState {
        self.state.lock().expect("session state lock").clone()
    }

    /// Set a status message directly. Frontends use this sparingly; async commands set status via
    /// the epoch-guarded paths below.
    pub fn set_status(&self, status: impl Into<String>) {
        self.state.lock().expect("session state lock").status = status.into();
    }

    /// Advance the relevant epoch(s) and return the value a completion must still see to apply.
    fn bump(&self, guard: Guard) -> u64 {
        let mut epochs = self.epochs.lock().expect("session epoch lock");
        match guard {
            Guard::All => {
                epochs.table += 1;
                epochs.data += 1;
                epochs.rename += 1;
                epochs.table
            }
            Guard::Data => {
                epochs.data += 1;
                epochs.data
            }
            Guard::Rename => {
                epochs.rename += 1;
                epochs.rename
            }
        }
    }

    fn epoch(guard: Guard, epochs: &Epochs) -> u64 {
        match guard {
            Guard::All => epochs.table,
            Guard::Data => epochs.data,
            Guard::Rename => epochs.rename,
        }
    }

    /// Check the captured epoch and mutate the state atomically. Holding the epoch lock across
    /// the state write prevents a newer command from bumping the epoch in between.
    fn try_apply(&self, guard: Guard, expected: u64, apply: impl FnOnce(&mut SpreadsheetState)) {
        let epochs = self.epochs.lock().expect("session epoch lock");
        if Self::epoch(guard, &epochs) != expected {
            return;
        }
        let mut state = self.state.lock().expect("session state lock");
        apply(&mut state);
    }

    fn apply_error(&self, guard: Guard, expected: u64, error: SheetahError) {
        let status = error_status(&error);
        self.try_apply(guard, expected, |state| state.status = status);
    }

    pub fn select_cell(&self, column: u32, row: u32) {
        let mut state = self.state.lock().expect("session state lock");
        state.selected = Pos {
            column: Index::new(column),
            row: Index::new(row),
        };
        state.editing = false;
        state.draft.clear();
    }

    pub async fn select_table(&self, id: TableId) -> Result<()> {
        let tables = {
            let state = self.state.lock().expect("session state lock");
            if state.table_id.is_none() || Some(id) == state.table_id {
                return Ok(());
            }
            state.tables.clone()
        };
        let expected = self.bump(Guard::All);
        self.set_status("loading");

        let result = async {
            let mut guard = self.backend.write().await;
            let loaded = load_table(&*guard, id).await?;
            guard.set_active_table(Some(id)).await?;
            Ok::<_, SheetahError>(loaded)
        }
        .await;

        match result {
            Ok(loaded) => self.try_apply(Guard::All, expected, |state| {
                apply_loaded(state, tables, loaded, "ready");
            }),
            Err(error) => self.apply_error(Guard::All, expected, error),
        }
        Ok(())
    }

    pub async fn create_table(&self) -> Result<()> {
        {
            let state = self.state.lock().expect("session state lock");
            if state.table_id.is_none() {
                return Ok(());
            }
        }
        let expected = self.bump(Guard::All);
        self.set_status("loading");
        let result = async {
            let mut guard = self.backend.write().await;
            let tables = guard.list_tables().await?;
            let name = next_table_name(&tables);
            let id = next_table_id(&tables);
            guard.insert(id, new_table(&name)?).await?;
            guard.flush().await?;
            guard.set_active_table(Some(id)).await?;
            let loaded = load_table(&*guard, id).await?;
            let tables = guard.list_tables().await?;
            Ok::<_, SheetahError>((tables, loaded))
        }
        .await;

        match result {
            Ok((tables, loaded)) => self.try_apply(Guard::All, expected, |state| {
                apply_loaded(state, tables, loaded, "saved");
            }),
            Err(error) => self.apply_error(Guard::All, expected, error),
        }
        Ok(())
    }

    pub fn begin_rename(&self) {
        self.bump(Guard::Rename);
        let mut state = self.state.lock().expect("session state lock");
        if state.table_id.is_none() {
            return;
        }
        state.renaming = true;
        state.rename_draft = state.active_table_name().to_string();
        state.editing = false;
        state.draft.clear();
    }

    /// Replace the rename draft wholesale (useful for select-all editing in a frontend).
    pub fn set_rename_draft(&self, text: impl Into<String>) {
        self.state.lock().expect("session state lock").rename_draft = text.into();
    }

    pub fn push_rename_char(&self, character: char) {
        self.state
            .lock()
            .expect("session state lock")
            .rename_draft
            .push(character);
    }

    pub fn pop_rename_char(&self) {
        self.state
            .lock()
            .expect("session state lock")
            .rename_draft
            .pop();
    }

    pub fn cancel_rename(&self) {
        self.bump(Guard::Rename);
        let mut state = self.state.lock().expect("session state lock");
        state.renaming = false;
        state.rename_draft.clear();
        state.status = "ready".to_string();
    }

    pub async fn commit_rename(&self) -> Result<()> {
        let (id, name) = {
            let mut state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let name = state.rename_draft.trim().to_string();
            if TableName::validate(&name).is_err() {
                state.status = "error: table name cannot be empty".to_string();
                return Ok(());
            }
            (id, name)
        };
        let expected = self.bump(Guard::Rename);
        self.set_status("loading");

        let result = async {
            let mut guard = self.backend.write().await;
            guard.rename_table(id, name).await?;
            guard.flush().await?;
            guard.list_tables().await
        }
        .await;

        match result {
            Ok(tables) => self.try_apply(Guard::Rename, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                state.tables = tables;
                state.renaming = false;
                state.rename_draft.clear();
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Rename, expected, error),
        }
        Ok(())
    }

    /// Open the editor for a column heading. Existing cell/table-name drafts are discarded.
    pub fn begin_column_editor(&self, column: u32) {
        let draft = {
            let mut state = self.state.lock().expect("session state lock");
            if state.table_id.is_none() || state.column_field_ids.get(column as usize).is_none() {
                return;
            }
            state.pending_delete = None;
            state.editing = false;
            state.draft.clear();
            state.renaming = false;
            state.rename_draft.clear();
            let name = state.column_name(column);
            let kind_index = state
                .column_schema(column)
                .and_then(|schema| {
                    ColumnKind::OPTIONS
                        .iter()
                        .position(|kind| *kind == schema.kind)
                })
                .unwrap_or(0);
            state.column_editor = Some(ColumnEditor {
                column,
                name,
                kind_index,
            });
            if state.status.starts_with("error:") {
                state.status = "ready".to_string();
            }
            state.column_editor.clone()
        };
        // Invalidate any in-flight cell edit so it cannot apply under the open editor.
        self.bump(Guard::Data);
        drop(draft);
    }

    pub fn set_column_editor_name(&self, text: impl Into<String>) {
        if let Some(editor) = self
            .state
            .lock()
            .expect("session state lock")
            .column_editor
            .as_mut()
        {
            editor.name = text.into();
        }
    }

    pub fn push_column_editor_char(&self, character: char) {
        if let Some(editor) = self
            .state
            .lock()
            .expect("session state lock")
            .column_editor
            .as_mut()
        {
            editor.name.push(character);
        }
    }

    pub fn pop_column_editor_char(&self) {
        if let Some(editor) = self
            .state
            .lock()
            .expect("session state lock")
            .column_editor
            .as_mut()
        {
            editor.name.pop();
        }
    }

    /// Move the type dropdown by `delta`, wrapping around the available kinds.
    pub fn cycle_column_editor_kind(&self, delta: i32) {
        if let Some(editor) = self
            .state
            .lock()
            .expect("session state lock")
            .column_editor
            .as_mut()
        {
            let length = ColumnKind::OPTIONS.len() as i32;
            editor.kind_index = (editor.kind_index as i32 + delta).rem_euclid(length) as usize;
        }
    }

    /// Select a dropdown entry by index, ignoring out-of-range clicks.
    pub fn select_column_editor_kind(&self, index: usize) {
        if index >= ColumnKind::OPTIONS.len() {
            return;
        }
        if let Some(editor) = self
            .state
            .lock()
            .expect("session state lock")
            .column_editor
            .as_mut()
        {
            editor.kind_index = index;
        }
    }

    pub fn cancel_column_editor(&self) {
        let was_open = self
            .state
            .lock()
            .expect("session state lock")
            .column_editor
            .take()
            .is_some();
        if !was_open {
            return;
        }
        self.bump(Guard::Data);
        let mut state = self.state.lock().expect("session state lock");
        if state.status.starts_with("error:") {
            state.status = "ready".to_string();
        }
    }

    /// Commit both the heading name and the manually chosen type. Invalid input stays in the
    /// editor with an error status so it can be corrected or cancelled.
    pub async fn commit_column_editor(&self) -> Result<()> {
        let (editor, id, field_id, rows) = {
            let mut state = self.state.lock().expect("session state lock");
            let Some(editor) = state.column_editor.clone() else {
                return Ok(());
            };
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let Some(field_id) = state.column_field_ids.get(editor.column as usize).copied() else {
                return Ok(());
            };
            if !is_valid_column_name(&editor.name) {
                state.status =
                    "error: column name cannot be empty or contain control characters".to_string();
                return Ok(());
            }
            (editor, id, field_id, state.cells.len() as u32)
        };
        let name = editor.name.trim().to_string();
        let schema = ColumnSchema::manual(editor.kind());
        let expected = self.bump(Guard::Data);
        self.set_status("loading");

        let result = async {
            let mut guard = self.backend.write().await;
            let values = column_values(&*guard, id, editor.column, rows).await?;
            for value in &values {
                if !is_blank(value.as_ref()) {
                    parse_for(schema.kind, &value.to_text())?;
                }
            }
            guard.rename_field(id, field_id, name).await?;
            guard.set_column_schema(id, field_id, schema).await?;
            guard.flush().await?;
            current_column_metadata(&*guard, id).await
        }
        .await;

        match result {
            Ok((names, schemas)) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                state.column_names = names;
                state.column_schemas = schemas;
                state.column_editor = None;
                state.status = "saved".to_string();
            }),
            Err(error) => {
                let status = error_status(&error);
                self.try_apply(Guard::Data, expected, |state| {
                    state.status = status;
                });
            }
        }
        Ok(())
    }

    pub fn request_delete(&self) {
        let mut state = self.state.lock().expect("session state lock");
        state.pending_delete = state.table_id;
    }

    pub fn cancel_delete(&self) {
        self.state
            .lock()
            .expect("session state lock")
            .pending_delete = None;
    }

    pub async fn confirm_delete(&self) -> Result<()> {
        let (id, active_id) = {
            let mut state = self.state.lock().expect("session state lock");
            let Some(id) = state.pending_delete else {
                return Ok(());
            };
            let Some(active_id) = state.table_id else {
                return Ok(());
            };
            if id != active_id {
                state.pending_delete = None;
                return Ok(());
            }
            state.pending_delete = None;
            (id, active_id)
        };
        let expected = self.bump(Guard::All);
        self.set_status("loading");

        let result = async {
            let mut guard = self.backend.write().await;
            guard.remove_table(id).await?;
            let mut tables = guard.list_tables().await?;
            let preferred = guard
                .active_table()
                .await?
                .filter(|stored| tables.iter().any(|table| table.id == *stored))
                .or_else(|| {
                    tables
                        .iter()
                        .any(|table| table.id == active_id)
                        .then_some(active_id)
                });
            let next_id = match preferred.or_else(|| tables.first().map(|table| table.id)) {
                Some(id) => id,
                None => {
                    let id = next_table_id(&tables);
                    guard.insert(id, new_table("Sheet1")?).await?;
                    tables = guard.list_tables().await?;
                    id
                }
            };
            guard.flush().await?;
            guard.set_active_table(Some(next_id)).await?;
            let loaded = load_table(&*guard, next_id).await?;
            Ok::<_, SheetahError>((tables, loaded))
        }
        .await;

        match result {
            Ok((tables, loaded)) => self.try_apply(Guard::All, expected, |state| {
                if state.table_id != Some(active_id) {
                    return;
                }
                apply_loaded(state, tables, loaded, "saved");
            }),
            Err(error) => self.apply_error(Guard::All, expected, error),
        }
        Ok(())
    }

    pub fn start_edit(&self) {
        let mut state = self.state.lock().expect("session state lock");
        if state.table_id.is_none() {
            return;
        }
        state.editing = true;
        state.draft = state.current_cell().to_string();
    }

    /// Replace the cell draft wholesale (useful for select-all editing in a frontend).
    pub fn set_edit_draft(&self, text: impl Into<String>) {
        self.state.lock().expect("session state lock").draft = text.into();
    }

    pub fn push_edit_char(&self, character: char) {
        self.state
            .lock()
            .expect("session state lock")
            .draft
            .push(character);
    }

    pub fn pop_edit_char(&self) {
        self.state.lock().expect("session state lock").draft.pop();
    }

    pub fn cancel_edit(&self) {
        if !self.state.lock().expect("session state lock").editing {
            return;
        }
        // Invalidate any in-flight commit so it cannot reapply after the user discards the draft.
        self.bump(Guard::Data);
        let mut state = self.state.lock().expect("session state lock");
        state.editing = false;
        state.draft.clear();
        if state.status.starts_with("error:") {
            state.status = "ready".to_string();
        }
    }

    pub fn move_selection(&self, column_delta: i32, row_delta: i32) {
        let mut state = self.state.lock().expect("session state lock");
        let columns = state.cells.first().map_or(0, Vec::len) as i32;
        let rows = state.cells.len() as i32;
        state.selected = Pos {
            column: Index::new(clamp_axis(
                state.selected.column.raw(),
                column_delta,
                columns,
            )),
            row: Index::new(clamp_axis(state.selected.row.raw(), row_delta, rows)),
        };
        state.editing = false;
        state.draft.clear();
    }

    pub async fn commit_edit(&self) -> Result<()> {
        let (id, pos, text, schema, rows) = {
            let state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok(());
            };
            (
                id,
                state.selected,
                state.draft.clone(),
                state.column_schema(state.selected.column.raw()),
                state.cells.len() as u32,
            )
        };
        let Some(schema) = schema else {
            return Ok(());
        };
        let expected = self.bump(Guard::Data);

        let result = async {
            let mut guard = self.backend.write().await;
            let column = column_values(&*guard, id, pos.column.raw(), rows).await?;
            let value = value_for_edit(schema, &text, &column)?;
            let display = value.to_text();
            guard
                .set_data(
                    id,
                    &pos,
                    Values2D::new(Index::new(1), Index::new(1), vec![value])?,
                )
                .await?;
            guard.flush().await?;
            let schemas = current_column_schemas(&*guard, id).await?;
            Ok::<_, SheetahError>((display, schemas))
        }
        .await;

        match result {
            Ok((display, schemas)) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                if let Some(cell) = state
                    .cells
                    .get_mut(pos.row.raw() as usize)
                    .and_then(|row| row.get_mut(pos.column.raw() as usize))
                {
                    *cell = display;
                }
                state.column_schemas = schemas;
                state.status = "saved".to_string();
                state.editing = false;
                state.draft.clear();
            }),
            Err(error @ SheetahError::InvalidCellValue { .. }) => {
                let status = error_status(&error);
                self.try_apply(Guard::Data, expected, |state| {
                    // Keep the draft open for correction, but only if no newer data command has
                    // superseded this edit.
                    state.status = status;
                });
            }
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    pub async fn add_row(&self) -> Result<()> {
        let (id, field_id, row_index, columns) = {
            let mut state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let row_index = state.cells.len() as u32;
            let field_id = take_field_id(&mut state);
            (
                id,
                field_id,
                row_index,
                state.cells.first().map_or(0, Vec::len),
            )
        };
        let expected = self.bump(Guard::Data);
        let row: Values = (0..columns)
            .map(|_| Box::new(crate::value::Blank) as Box<dyn Value>)
            .collect();

        let result = async {
            let mut guard = self.backend.write().await;
            guard
                .add_row(id, field_id, Index::new(row_index), row)
                .await?;
            guard.flush().await?;
            let schemas = current_column_schemas(&*guard, id).await?;
            Ok::<_, SheetahError>(schemas)
        }
        .await;

        match result {
            Ok(schemas) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                state.cells.push(vec![String::new(); columns]);
                state.column_schemas = schemas;
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    pub async fn add_column(&self) -> Result<()> {
        let (id, field_id, column_index, rows) = {
            let mut state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let column_index = state.cells.first().map_or(0, Vec::len) as u32;
            let field_id = take_field_id(&mut state);
            (id, field_id, column_index, state.cells.len())
        };
        let expected = self.bump(Guard::Data);
        let column: Values = (0..rows)
            .map(|_| Box::new(crate::value::Blank) as Box<dyn Value>)
            .collect();

        let result = async {
            let mut guard = self.backend.write().await;
            guard
                .add_column(id, field_id, Index::new(column_index), column)
                .await?;
            guard.flush().await?;
            let schemas = current_column_schemas(&*guard, id).await?;
            Ok::<_, SheetahError>(schemas)
        }
        .await;

        match result {
            Ok(schemas) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                for cells in &mut state.cells {
                    cells.push(String::new());
                }
                state.column_field_ids.push(field_id);
                state
                    .column_names
                    .push(spreadsheet_column_name(state.column_names.len()));
                state.column_schemas = schemas;
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Set a column's effective schema. Existing values must parse under the requested kind; the
    /// override is then stored as `Manual` so inference cannot replace it.
    pub async fn set_column_schema(&self, column: u32, schema: ColumnSchema) -> Result<()> {
        let (id, field_id, rows) = {
            let state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let Some(field_id) = state.column_field_ids.get(column as usize).copied() else {
                return Ok(());
            };
            (id, field_id, state.cells.len() as u32)
        };

        let expected = self.bump(Guard::Data);
        self.set_status("loading");
        let result = async {
            let mut guard = self.backend.write().await;
            // Validate the typed values actually stored by the backend, not a possibly stale UI
            // snapshot. This check happens under the same lock as the schema change, so a
            // concurrent edit cannot slip an incompatible value past it.
            let values = column_values(&*guard, id, column, rows).await?;
            for value in &values {
                if !is_blank(value.as_ref()) {
                    parse_for(schema.kind, &value.to_text())?;
                }
            }
            guard.set_column_schema(id, field_id, schema).await?;
            guard.flush().await?;
            let schemas = current_column_schemas(&*guard, id).await?;
            Ok::<_, SheetahError>(schemas)
        }
        .await;

        match result {
            Ok(schemas) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                state.column_schemas = schemas;
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    pub async fn save(&self) -> Result<()> {
        let result = async {
            self.backend.write().await.flush().await?;
            Ok::<_, SheetahError>(())
        }
        .await;
        match result {
            Ok(()) => self.set_status("saved"),
            Err(error) => self.set_status(error_status(&error)),
        }
        Ok(())
    }
}

async fn load_table<B: Backend>(backend: &B, id: TableId) -> Result<LoadedTable> {
    let cells = backend.snapshot(&id).await?;
    let table = backend.get(&id).await?;
    let next_field_id = table
        .shape
        .columns
        .order()
        .iter()
        .chain(table.shape.rows.order())
        .chain(table.shape.fields().iter().map(FieldInfo::id))
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let (column_field_ids, column_names, column_schemas) = column_metadata(table);
    Ok(LoadedTable {
        id,
        cells,
        next_field_id,
        column_field_ids,
        column_names,
        column_schemas,
    })
}

fn column_metadata(table: &Table) -> (Vec<FieldId>, Vec<String>, Vec<ColumnSchema>) {
    let field_ids = table.shape.columns.order().to_vec();
    let (names, schemas) = field_ids
        .iter()
        .enumerate()
        .map(|(column, field_id)| {
            let field = table.shape.field(*field_id);
            let name = field
                .and_then(|field| field.stored_name())
                .unwrap_or("")
                .trim()
                .to_string();
            let name = if name.is_empty() {
                spreadsheet_column_name(column)
            } else {
                name
            };
            let schema = field.map_or(ColumnSchema::default(), FieldInfo::schema);
            (name, schema)
        })
        .unzip();
    (field_ids, names, schemas)
}

async fn current_column_metadata<B: Backend>(
    backend: &B,
    id: TableId,
) -> Result<(Vec<String>, Vec<ColumnSchema>)> {
    let table = backend.get(&id).await?;
    let (_, names, schemas) = column_metadata(table);
    Ok((names, schemas))
}

async fn current_column_schemas<B: Backend>(backend: &B, id: TableId) -> Result<Vec<ColumnSchema>> {
    Ok(current_column_metadata(backend, id).await?.1)
}

fn apply_loaded(
    state: &mut SpreadsheetState,
    tables: Vec<TableSummary>,
    loaded: LoadedTable,
    status: &str,
) {
    state.tables = tables;
    state.table_id = Some(loaded.id);
    state.cells = loaded.cells;
    state.next_field_id = loaded.next_field_id;
    state.column_field_ids = loaded.column_field_ids;
    state.column_names = loaded.column_names;
    state.column_schemas = loaded.column_schemas;
    state.column_editor = None;
    state.selected = Pos::default();
    state.draft.clear();
    state.editing = false;
    state.rename_draft.clear();
    state.renaming = false;
    state.pending_delete = None;
    state.status = status.to_string();
}

fn take_field_id(state: &mut SpreadsheetState) -> FieldId {
    let id = state.next_field_id;
    state.next_field_id += 1;
    id
}

fn clamp_axis(current: u32, delta: i32, limit: i32) -> u32 {
    if limit == 0 {
        return 0;
    }
    (current as i32 + delta).clamp(0, limit - 1) as u32
}

/// Read a column as typed values, including blank markers, so inference never depends on display
/// strings.
async fn column_values<B: Backend>(
    backend: &B,
    table: TableId,
    column: u32,
    rows: u32,
) -> Result<Vec<Box<dyn Value>>> {
    let view = View {
        table,
        cursor: Pos::default(),
        window: Rect {
            start: Pos {
                column: Index::new(column),
                row: Index::new(0),
            },
            columns: Index::new(1),
            rows: Index::new(rows),
        },
        text_start: 0,
        text_length: 0,
        selected: Vec::new(),
        shape: Default::default(),
    };
    let data = backend.get_data(&view).await?;
    Ok((0..data.rows().raw())
        .map(|row| data.get(Index::new(0), Index::new(row)).cloned())
        .collect())
}

fn widening_order(kind: NumberKind) -> &'static [NumberKind] {
    match kind {
        NumberKind::I8 => &[
            NumberKind::I8,
            NumberKind::I16,
            NumberKind::I32,
            NumberKind::I64,
            NumberKind::I128,
            NumberKind::F64,
        ],
        NumberKind::I16 => &[
            NumberKind::I16,
            NumberKind::I32,
            NumberKind::I64,
            NumberKind::I128,
            NumberKind::F64,
        ],
        NumberKind::I32 => &[
            NumberKind::I32,
            NumberKind::I64,
            NumberKind::I128,
            NumberKind::F64,
        ],
        NumberKind::I64 => &[NumberKind::I64, NumberKind::I128, NumberKind::F64],
        NumberKind::I128 => &[NumberKind::I128, NumberKind::F64],
        NumberKind::F32 => &[NumberKind::F32, NumberKind::F64],
        NumberKind::F64 => &[NumberKind::F64],
    }
}

fn invalid_cell_error(schema: ColumnSchema, text: &str) -> SheetahError {
    SheetahError::InvalidCellValue {
        kind: schema.kind.name().to_string(),
        value: text.to_string(),
    }
}

/// Resolve a draft against a column's effective schema. Manual schemas are strict; inferred
/// schemas may widen numeric kinds or acquire a type from an otherwise empty column.
fn value_for_edit(
    schema: ColumnSchema,
    text: &str,
    column: &[Box<dyn Value>],
) -> Result<Box<dyn Value>> {
    if text.is_empty() {
        return parse_for(schema.kind, text);
    }
    if schema.source == SchemaSource::Manual {
        return parse_for(schema.kind, text);
    }

    match schema.kind {
        ColumnKind::Text => {
            let candidate = parse_value(text);
            let mut values: Vec<&dyn Value> = column
                .iter()
                .map(|value| value.as_ref())
                .filter(|value| !is_blank(*value))
                .collect();
            values.push(candidate.as_ref());
            parse_for(infer_column(&values), text)
        }
        ColumnKind::Number(number) => {
            let mut candidate = None;
            for kind in widening_order(number) {
                if let Ok(value) = parse_for(ColumnKind::Number(*kind), text) {
                    candidate = Some(value);
                    break;
                }
            }
            let candidate = candidate.ok_or_else(|| invalid_cell_error(schema, text))?;
            let mut values: Vec<&dyn Value> = column
                .iter()
                .map(|value| value.as_ref())
                .filter(|value| !is_blank(*value))
                .collect();
            values.push(candidate.as_ref());
            match infer_column(&values) {
                ColumnKind::Number(kind) => parse_for(ColumnKind::Number(kind), text),
                _ => Err(invalid_cell_error(schema, text)),
            }
        }
        ColumnKind::Bool | ColumnKind::Date => parse_for(schema.kind, text),
    }
}

pub fn parse_cell_value(text: &str) -> Box<dyn Value> {
    parse_value(text)
}

pub fn error_status(error: &SheetahError) -> String {
    match error {
        SheetahError::DuplicateTable(_) => {
            "error: a table with that name already exists".to_string()
        }
        SheetahError::InvalidColumnName(_) => {
            "error: column name cannot be empty or contain control characters".to_string()
        }
        _ => format!("error: {error}"),
    }
}

pub fn is_valid_table_name(name: &str) -> bool {
    TableName::validate(name).is_ok()
}

pub fn is_valid_column_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && !name.chars().any(char::is_control)
}

pub fn startup_table_id(active: Option<TableId>, tables: &[TableSummary]) -> Option<TableId> {
    active
        .filter(|id| tables.iter().any(|table| table.id == *id))
        .or_else(|| tables.first().map(|table| table.id))
}

pub fn next_table_name(tables: &[TableSummary]) -> String {
    (1..)
        .map(|index| format!("Sheet{index}"))
        .find(|name| tables.iter().all(|table| table.name != *name))
        .expect("table names are unbounded")
}

/// Storage ids are independent of table content: reusing a freed display name must not reuse the
/// old stored id.
pub fn next_table_id(tables: &[TableSummary]) -> TableId {
    let highest = tables.iter().map(|table| table.id.raw()).max().unwrap_or(0);
    TableId::new(highest.checked_add(1).expect("table id space exhausted"))
}

/// Spreadsheet-style labels (`A`, `B`, … `AA`) used until a column is renamed.
pub fn spreadsheet_column_name(index: usize) -> String {
    let mut label = String::new();
    let mut remaining = index + 1;
    while remaining > 0 {
        let remainder = ((remaining - 1) % 26) as u32;
        label.insert(
            0,
            char::from_u32(u32::from(b'A') + remainder).expect("letter"),
        );
        remaining = (remaining - 1) / 26;
    }
    label
}

pub fn new_table(name: &str) -> Result<Table> {
    let mut table = Table::named(TableName {
        name: Some(name.to_string()),
        clash: 0,
    });
    for field_id in 1..=4 {
        table
            .shape
            .add_field(FieldInfo::new(field_id, None, Value::make_info(&0i32)))?;
        table.shape.columns.add(None, field_id)?;
        table.shape.rows.add(None, field_id)?;
    }
    Ok(table)
}

pub fn seed_table() -> Result<Table> {
    new_table("Sheet1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendOptions;
    use crate::backends::in_memory::InMemoryBackend;
    use crate::backends::sqlite::SqliteBackend;
    use crate::schema::{ColumnKind, ColumnSchema, NumberKind};
    use std::path::PathBuf;

    fn backend() -> Arc<RwLock<InMemoryBackend>> {
        Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
            name: "session-test".to_string(),
            version: "1".to_string(),
            relative_path: PathBuf::from("memory"),
        })))
    }

    fn summary(id: u128, name: &str) -> TableSummary {
        TableSummary {
            id: TableId::new(id),
            name: name.to_string(),
        }
    }

    #[tokio::test]
    async fn open_seeds_a_zero_filled_active_table() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let state = session.state();
        assert_eq!(state.status, "ready");
        assert_eq!(state.table_id, Some(TableId::new(1)));
        assert_eq!(state.tables, vec![summary(1, "Sheet1")]);
        assert_eq!(state.cells.len(), 4);
        assert!(
            state
                .cells
                .iter()
                .all(|row| { row.len() == 4 && row.iter().all(|cell| cell == "0") })
        );
        Ok(())
    }

    #[test]
    fn schema_line_summarizes_column_schemas() {
        let mut state = SpreadsheetState {
            tables: Vec::new(),
            table_id: None,
            cells: Vec::new(),
            selected: Pos::default(),
            draft: String::new(),
            editing: false,
            rename_draft: String::new(),
            renaming: false,
            pending_delete: None,
            status: "ready".to_string(),
            next_field_id: 3,
            column_field_ids: vec![1, 2],
            column_names: vec!["Amount".to_string(), "Note".to_string()],
            column_schemas: vec![
                ColumnSchema {
                    kind: ColumnKind::Number(NumberKind::I32),
                    source: crate::schema::SchemaSource::Inferred,
                },
                ColumnSchema::manual(ColumnKind::Text),
            ],
            column_editor: None,
        };
        assert_eq!(
            state.schema_line(),
            "0: number(i32, inferred)  1: text (manual)"
        );

        assert_eq!(state.column_heading(0), "Amount · i32");
        assert_eq!(state.column_heading(1), "Note · text (manual)");

        state.column_schemas.clear();
        assert_eq!(state.schema_line(), "no columns");
    }

    #[test]
    fn spreadsheet_column_names_follow_spreadsheet_letters() {
        assert_eq!(spreadsheet_column_name(0), "A");
        assert_eq!(spreadsheet_column_name(25), "Z");
        assert_eq!(spreadsheet_column_name(26), "AA");
    }

    #[tokio::test]
    async fn create_after_rename_does_not_reuse_the_old_stored_id() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.begin_rename();
        session.set_rename_draft("Budget");
        session.commit_rename().await?;
        session.create_table().await?;

        let state = session.state();
        assert_eq!(
            state.tables,
            vec![summary(1, "Budget"), summary(2, "Sheet1")]
        );
        assert_eq!(state.table_id, Some(TableId::new(2)));
        assert_eq!(state.status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn edits_growth_and_save_update_shared_state() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.start_edit();
        session.set_edit_draft("42");
        session.commit_edit().await?;
        session.add_row().await?;
        session.add_column().await?;
        session.save().await?;

        let state = session.state();
        assert_eq!(state.cells[0][0], "42");
        assert_eq!(state.cells.len(), 5);
        assert!(state.cells.iter().all(|row| row.len() == 5));
        assert_eq!(state.cells[4][4], "");
        assert_eq!(state.status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn deleting_the_last_table_reseeds_sheet1() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.request_delete();
        session.confirm_delete().await?;

        let state = session.state();
        assert_eq!(state.tables, vec![summary(1, "Sheet1")]);
        assert_eq!(state.table_id, Some(TableId::new(1)));
        assert_eq!(state.status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn blank_rename_keeps_the_draft_and_reports_an_error() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.begin_rename();
        session.cancel_rename();
        session.begin_rename();
        session.set_rename_draft("");
        session.commit_rename().await?;

        let state = session.state();
        assert!(state.renaming);
        assert_eq!(state.status, "error: table name cannot be empty");
        assert_eq!(state.tables, vec![summary(1, "Sheet1")]);
        Ok(())
    }

    #[test]
    fn seed_table_has_a_four_by_four_grid() {
        let table = seed_table().unwrap();
        assert_eq!(table.dims().column.raw(), 4);
        assert_eq!(table.dims().row.raw(), 4);
    }

    #[test]
    fn table_name_helpers_reject_blank_names() {
        assert!(is_valid_table_name("Budget"));
        assert!(!is_valid_table_name(""));
        assert!(!is_valid_table_name("   "));
    }

    #[test]
    fn next_table_name_fills_the_first_available_slot() {
        assert_eq!(next_table_name(&[]), "Sheet1");
        assert_eq!(next_table_name(&[summary(1, "Sheet1")]), "Sheet2");
        assert_eq!(
            next_table_name(&[summary(1, "Sheet1"), summary(3, "Sheet3")]),
            "Sheet2"
        );
        assert_eq!(
            next_table_name(&[
                summary(1, "Sheet1"),
                summary(2, "Sheet2"),
                summary(3, "Sheet3")
            ]),
            "Sheet4"
        );
    }

    #[test]
    fn next_table_id_does_not_reuse_stored_ids_after_rename() {
        let renamed = summary(1, "Budget");
        assert_eq!(next_table_id(&[renamed]), TableId::new(2));
        assert_eq!(next_table_id(&[]), TableId::new(1));
        assert_eq!(
            next_table_id(&[summary(4, "A"), summary(9, "B")]),
            TableId::new(10)
        );
    }

    #[test]
    fn startup_uses_valid_active_id_or_falls_back() {
        let first = summary(1, "Sheet1");
        let second = summary(2, "Sheet2");
        let tables = vec![first.clone(), second.clone()];

        assert_eq!(startup_table_id(Some(second.id), &tables), Some(second.id));
        assert_eq!(
            startup_table_id(Some(TableId::new(99)), &tables),
            Some(first.id)
        );
        assert_eq!(startup_table_id(None, &tables), Some(first.id));
        assert_eq!(startup_table_id(None, &[]), None);
    }

    #[tokio::test]
    async fn stale_data_command_does_not_overwrite_newer_state() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        session.start_edit();
        session.set_edit_draft("123");

        // Hold the backend lock so the edit completes only after a newer command has bumped the
        // data epoch. The stale completion must leave the newer state untouched.
        let guard = backend.write().await;
        let initial = session.epochs.lock().expect("session epoch lock").data;
        let first = session.clone();
        let task = tokio::spawn(async move { first.commit_edit().await });
        for _ in 0..100 {
            if session.epochs.lock().expect("session epoch lock").data > initial {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(session.epochs.lock().expect("session epoch lock").data > initial);
        session.epochs.lock().expect("session epoch lock").data += 1;
        drop(guard);
        task.await.expect("stale edit task")?;

        let state = session.state();
        assert_eq!(state.cells[0][0], "0");
        assert_eq!(state.status, "ready");
        assert!(state.editing);
        assert_eq!(state.draft, "123");
        Ok(())
    }

    #[tokio::test]
    async fn rename_and_edit_guards_are_independent() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        session.begin_rename();
        session.set_rename_draft("Budget");
        session.start_edit();
        session.set_edit_draft("42");

        let guard = backend.write().await;
        let initial = *session.epochs.lock().expect("session epoch lock");
        let rename = session.clone();
        let rename_task = tokio::spawn(async move { rename.commit_rename().await });
        let edit = session.clone();
        let edit_task = tokio::spawn(async move { edit.commit_edit().await });
        for _ in 0..100 {
            let epochs = session.epochs.lock().expect("session epoch lock");
            if epochs.rename > initial.rename && epochs.data > initial.data {
                break;
            }
            drop(epochs);
            tokio::task::yield_now().await;
        }
        drop(guard);
        rename_task.await.expect("rename task")?;
        edit_task.await.expect("edit task")?;

        let state = session.state();
        assert_eq!(state.tables, vec![summary(1, "Budget")]);
        assert_eq!(state.cells[0][0], "42");
        assert!(!state.renaming);
        assert!(!state.editing);
        Ok(())
    }

    #[test]
    fn error_status_is_friendly_for_duplicate_tables() {
        let duplicate = SheetahError::DuplicateTable(None);
        assert_eq!(
            error_status(&duplicate),
            "error: a table with that name already exists"
        );
        let invalid = SheetahError::InvalidTableName("   ".to_string());
        assert!(error_status(&invalid).contains("Invalid table name"));
    }

    #[test]
    fn cell_values_parse_numbers_and_keep_text() {
        assert_eq!(parse_cell_value("42").to_text(), "42");
        assert_eq!(parse_cell_value("-7").to_text(), "-7");
        assert_eq!(parse_cell_value("hello").to_text(), "hello");
        assert_eq!(parse_cell_value("").to_text(), "");
    }

    #[tokio::test]
    async fn new_session_renders_loading_state_before_open() -> Result<()> {
        let session = SpreadsheetSession::new(backend());
        let state = session.state();
        assert_eq!(state.status, "loading");
        assert!(state.tables.is_empty());
        assert_eq!(state.table_id, None);
        session.open().await?;
        assert_eq!(session.state().status, "ready");
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_session_persists_edits_for_any_frontend() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-session-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: "session-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        session.start_edit();
        session.set_edit_draft("123");
        session.commit_edit().await?;
        session.add_row().await?;
        session.begin_column_editor(0);
        session.set_column_editor_name("Amount");
        session.select_column_editor_kind(8);
        session.commit_column_editor().await?;

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.cells[0][0], "123.0");
        assert_eq!(state.cells.len(), 5);
        assert_eq!(state.column_names[0], "Amount");
        assert_eq!(
            state.column_schemas[0],
            ColumnSchema::manual(ColumnKind::Number(NumberKind::F64))
        );
        assert_eq!(state.status, "ready");
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn opening_an_existing_backend_restores_the_active_table() -> Result<()> {
        let backend = backend();
        let first = SpreadsheetSession::opened(backend.clone()).await?;
        first.begin_rename();
        first.set_rename_draft("Budget");
        first.commit_rename().await?;
        first.create_table().await?;
        let expected = first.state().table_id;

        let restored = SpreadsheetSession::opened(backend).await?;
        let original = first.state();
        assert_eq!(restored.state().table_id, expected);
        assert_eq!(
            restored.state().active_table_name(),
            original.active_table_name()
        );
        Ok(())
    }

    #[tokio::test]
    async fn commit_edit_rejects_text_in_an_inferred_number_column() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.start_edit();
        session.set_edit_draft("abc");
        session.commit_edit().await?;

        let state = session.state();
        assert!(state.status.starts_with("error:"));
        assert!(state.editing);
        assert_eq!(state.draft, "abc");
        assert_eq!(state.cells[0][0], "0");
        Ok(())
    }

    #[tokio::test]
    async fn invalid_edit_can_be_corrected_and_committed() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.start_edit();
        session.set_edit_draft("abc");
        session.commit_edit().await?;

        let rejected = session.state();
        assert!(rejected.status.starts_with("error:"));
        assert!(rejected.editing);
        assert_eq!(rejected.draft, "abc");

        session.set_edit_draft("42");
        session.commit_edit().await?;

        let saved = session.state();
        assert_eq!(saved.status, "saved");
        assert!(!saved.editing);
        assert!(saved.draft.is_empty());
        assert_eq!(saved.cells[0][0], "42");
        Ok(())
    }

    #[tokio::test]
    async fn cancel_edit_clears_the_error_and_restores_the_saved_value() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.start_edit();
        session.set_edit_draft("abc");
        session.commit_edit().await?;
        assert!(session.state().status.starts_with("error:"));

        session.cancel_edit();

        let state = session.state();
        assert!(!state.editing);
        assert!(state.draft.is_empty());
        assert_eq!(state.status, "ready");
        assert_eq!(state.displayed_cell(0, 0), "0");
        Ok(())
    }

    #[tokio::test]
    async fn cancel_edit_supersedes_an_inflight_commit() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        session.start_edit();
        session.set_edit_draft("42");

        // Hold the backend lock until cancel_edit has invalidated the pending commit.
        let held = backend.write().await;
        let before = session.epochs.lock().expect("epoch lock").data;
        let worker = {
            let session = session.clone();
            tokio::spawn(async move { session.commit_edit().await })
        };
        for _ in 0..1000 {
            if session.epochs.lock().expect("epoch lock").data > before {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(session.epochs.lock().expect("epoch lock").data > before);

        session.cancel_edit();
        drop(held);
        worker.await.expect("commit task")?;

        let state = session.state();
        assert_eq!(state.status, "ready");
        assert!(!state.editing);
        assert!(state.draft.is_empty());
        assert_eq!(state.cells[0][0], "0");
        Ok(())
    }

    #[tokio::test]
    async fn inferred_schema_widens_after_a_valid_number_edit() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        assert_eq!(
            session.state().column_schemas[0].kind,
            ColumnKind::Number(NumberKind::I32)
        );

        session.start_edit();
        session.set_edit_draft("2147483648");
        session.commit_edit().await?;

        let state = session.state();
        assert_eq!(state.cells[0][0], "2147483648");
        assert_eq!(
            state.column_schemas[0],
            ColumnSchema {
                kind: ColumnKind::Number(NumberKind::I64),
                source: crate::schema::SchemaSource::Inferred,
            }
        );
        assert_eq!(state.status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn manual_text_override_accepts_text_and_numbers() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
            .await?;

        session.start_edit();
        session.set_edit_draft("hello");
        session.commit_edit().await?;
        assert_eq!(session.state().cells[0][0], "hello");

        session.start_edit();
        session.set_edit_draft("42");
        session.commit_edit().await?;

        let state = session.state();
        assert_eq!(state.cells[0][0], "42");
        assert_eq!(
            state.column_schemas[0],
            ColumnSchema::manual(ColumnKind::Text)
        );
        Ok(())
    }

    #[tokio::test]
    async fn manual_override_rejects_incompatible_values_and_keeps_the_draft() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I32)))
            .await?;

        session.start_edit();
        session.set_edit_draft("nope");
        session.commit_edit().await?;

        let state = session.state();
        assert!(state.status.starts_with("error:"));
        assert!(state.editing);
        assert_eq!(state.draft, "nope");
        assert_eq!(state.cells[0][0], "0");
        assert_eq!(
            state.column_schemas[0],
            ColumnSchema::manual(ColumnKind::Number(NumberKind::I32))
        );
        Ok(())
    }

    #[tokio::test]
    async fn manual_override_survives_a_restart() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-schema-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: "schema-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
            .await?;
        session.start_edit();
        session.set_edit_draft("notes");
        session.commit_edit().await?;

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.cells[0][0], "notes");
        assert_eq!(
            state.column_schemas[0],
            ColumnSchema::manual(ColumnKind::Text)
        );
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn stale_invalid_edit_does_not_overwrite_newer_status() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        session.start_edit();
        session.set_edit_draft("abc");

        // Hold the backend lock so the edit has bumped its epoch but has not completed yet.
        let held = backend.write().await;
        let before = session.epochs.lock().expect("epoch lock").data;
        let worker = {
            let session = session.clone();
            tokio::spawn(async move { session.commit_edit().await })
        };
        for _ in 0..1000 {
            if session.epochs.lock().expect("epoch lock").data > before {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(session.epochs.lock().expect("epoch lock").data > before);

        session.bump(Guard::Data);
        drop(held);
        worker.await.expect("commit task")?;

        let state = session.state();
        assert_eq!(state.status, "ready");
        assert!(state.editing);
        assert_eq!(state.draft, "abc");
        Ok(())
    }

    #[tokio::test]
    async fn set_column_schema_validates_stored_typed_values() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let field_id = session.state().column_field_ids[0];

        {
            let mut guard = backend.write().await;
            guard
                .set_data(
                    id,
                    &Pos {
                        column: Index::new(0),
                        row: Index::new(0),
                    },
                    Values2D::new(
                        Index::new(1),
                        Index::new(1),
                        vec![Box::new("hello".to_string())],
                    )?,
                )
                .await?;
        }
        // Simulate a display snapshot that is stale relative to the backend's typed value.
        session.state.lock().expect("state lock").cells[0][0] = "42".to_string();

        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I32)))
            .await?;

        assert!(session.state().status.starts_with("error:"));
        let guard = backend.read().await;
        let table = guard.get(&id).await?;
        assert_eq!(
            table.shape.field(field_id).expect("stored field").schema(),
            ColumnSchema::default()
        );
        Ok(())
    }

    #[tokio::test]
    async fn column_editor_renames_and_manually_sets_the_type() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let field_id = session.state().column_field_ids[0];

        session.begin_column_editor(0);
        assert_eq!(
            session.state().input_mode(),
            crate::session::InputMode::ColumnEditor
        );
        session.set_column_editor_name("Amount");
        session.select_column_editor_kind(8);
        session.commit_column_editor().await?;

        let state = session.state();
        assert!(state.column_editor.is_none());
        assert_eq!(state.column_names[0], "Amount");
        assert_eq!(
            state.column_schemas[0],
            ColumnSchema::manual(ColumnKind::Number(NumberKind::F64))
        );
        assert_eq!(state.status, "saved");

        let guard = backend.read().await;
        let table = guard.get(&id).await?;
        let field = table.shape.field(field_id).expect("stored field");
        assert_eq!(field.stored_name(), Some("Amount"));
        assert_eq!(
            field.schema(),
            ColumnSchema::manual(ColumnKind::Number(NumberKind::F64))
        );
        Ok(())
    }

    #[tokio::test]
    async fn invalid_column_name_keeps_the_editor_open() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.begin_column_editor(0);
        session.set_column_editor_name("   ");
        session.commit_column_editor().await?;

        let state = session.state();
        assert!(state.column_editor.is_some());
        assert!(state.status.starts_with("error:"));
        assert_eq!(state.column_names[0], "A");

        session.cancel_column_editor();
        assert!(session.state().column_editor.is_none());
        assert_eq!(session.state().status, "ready");
        Ok(())
    }

    #[tokio::test]
    async fn incompatible_manual_type_keeps_the_editor_open() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let field_id = session.state().column_field_ids[0];
        {
            let mut guard = backend.write().await;
            guard
                .set_data(
                    id,
                    &Pos {
                        column: Index::new(0),
                        row: Index::new(0),
                    },
                    Values2D::new(
                        Index::new(1),
                        Index::new(1),
                        vec![Box::new("hello".to_string())],
                    )?,
                )
                .await?;
        }

        session.begin_column_editor(0);
        session.set_column_editor_name("Flag");
        session.select_column_editor_kind(1);
        session.commit_column_editor().await?;

        let state = session.state();
        assert!(state.column_editor.is_some());
        assert!(state.status.starts_with("error:"));
        assert_eq!(state.column_names[0], "A");

        let guard = backend.read().await;
        let table = guard.get(&id).await?;
        let field = table.shape.field(field_id).expect("stored field");
        assert_eq!(field.stored_name(), None);
        assert_eq!(field.schema(), ColumnSchema::default());
        Ok(())
    }

    #[tokio::test]
    async fn column_kind_dropdown_wraps_in_both_directions() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.begin_column_editor(0);
        session.select_column_editor_kind(0);
        session.cycle_column_editor_kind(-1);
        assert_eq!(
            session.state().column_editor.expect("editor").kind(),
            ColumnKind::Date
        );
        session.cycle_column_editor_kind(1);
        assert_eq!(
            session.state().column_editor.expect("editor").kind(),
            ColumnKind::Text
        );
        Ok(())
    }
}
