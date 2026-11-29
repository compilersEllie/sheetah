//! Shared spreadsheet session used by every frontend.
//!
//! Frontends own input mapping and rendering only. Table lifecycle, cell editing, growth,
//! persistence, and the resulting UI state live here so the GPUI shell and TUI cannot drift.

use crate::backend::{Backend, TableSummary};
use crate::editor::{Index, Pos};
use crate::error::{Result, SheetahError};
use crate::shape::FieldId;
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
}

/// Which input mode a frontend is in. Both frontends use this instead of re-deriving mode priority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputMode {
    ConfirmDelete,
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

    pub fn input_mode(&self) -> InputMode {
        if self.pending_delete.is_some() {
            InputMode::ConfirmDelete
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
        let mut state = self.state.lock().expect("session state lock");
        state.editing = false;
        state.draft.clear();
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
        let (id, pos, text) = {
            let state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok(());
            };
            (id, state.selected, state.draft.clone())
        };
        let expected = self.bump(Guard::Data);

        let result = async {
            let value = parse_cell_value(&text);
            let display = value.to_text();
            let mut guard = self.backend.write().await;
            guard
                .set_data(
                    id,
                    &pos,
                    Values2D::new(Index::new(1), Index::new(1), vec![value])?,
                )
                .await?;
            guard.flush().await?;
            Ok::<_, SheetahError>(display)
        }
        .await;

        match result {
            Ok(display) => self.try_apply(Guard::Data, expected, |state| {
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
                state.status = "saved".to_string();
                state.editing = false;
                state.draft.clear();
            }),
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
            .map(|_| Box::new(String::new()) as Box<dyn Value>)
            .collect();

        let result = async {
            let mut guard = self.backend.write().await;
            guard
                .add_row(id, field_id, Index::new(row_index), row)
                .await?;
            guard.flush().await?;
            Ok::<_, SheetahError>(())
        }
        .await;

        match result {
            Ok(()) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                state.cells.push(vec![String::new(); columns]);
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
            .map(|_| Box::new(String::new()) as Box<dyn Value>)
            .collect();

        let result = async {
            let mut guard = self.backend.write().await;
            guard
                .add_column(id, field_id, Index::new(column_index), column)
                .await?;
            guard.flush().await?;
            Ok::<_, SheetahError>(())
        }
        .await;

        match result {
            Ok(()) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                for cells in &mut state.cells {
                    cells.push(String::new());
                }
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
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    Ok(LoadedTable {
        id,
        cells,
        next_field_id,
    })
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

pub fn parse_cell_value(text: &str) -> Box<dyn Value> {
    match text.parse::<i32>() {
        Ok(number) => Box::new(number),
        Err(_) => Box::new(text.to_string()),
    }
}

pub fn error_status(error: &SheetahError) -> String {
    if matches!(error, SheetahError::DuplicateTable(_)) {
        "error: a table with that name already exists".to_string()
    } else {
        format!("error: {error}")
    }
}

pub fn is_valid_table_name(name: &str) -> bool {
    TableName::validate(name).is_ok()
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

pub fn new_table(name: &str) -> Result<Table> {
    let mut table = Table::named(TableName {
        name: Some(name.to_string()),
        clash: 0,
    });
    for field_id in 1..=4 {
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
        session.set_edit_draft("stale");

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
        assert_eq!(state.draft, "stale");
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

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.cells[0][0], "123");
        assert_eq!(state.cells.len(), 5);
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
}
