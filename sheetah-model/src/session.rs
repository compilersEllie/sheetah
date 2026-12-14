//! Shared spreadsheet session used by every frontend.
//!
//! Frontends own input mapping and rendering only. Table lifecycle, cell editing, growth,
//! persistence, and the resulting UI state live here so the GPUI shell and TUI cannot drift.

use crate::backend::{
    Backend, BackendOptions, BackendSummary, TableSummary, is_reserved_table_name, next_table_id,
    user_tables,
};
use crate::command::{Command, CommandOutcome};
use crate::csv::csv_error;
use crate::editor::{Index, Pos, Rect, View};
use crate::error::{Result, SheetahError};
use crate::formula::{
    CIRCULAR_REFERENCE, CellRef, CellValue, Formula, FormulaCell, dependency_order, error_marker,
    evaluate, number_text, parse_formula, stored_cell_value,
};
use crate::schema::{
    ColumnKind, ColumnSchema, NumberKind, SchemaSource, infer_column, is_blank, parse_for,
    parse_value,
};
use crate::shape::{FieldId, FieldInfo, SortOrder};
use crate::table::{Table, TableId, TableName};
use crate::tags::{TaggedItem, parse_tag_query};
use crate::value::{FormulaValue, Value, Values, Values2D};
use crate::view::{Predicate, ViewFilter, ViewId, parse_filter_text};
use crate::workspace::Workspace;
use std::any::Any;
use std::cmp::Ordering;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

/// The active view's display sort. It reorders rows for display only; the stored row order is
/// never rewritten, so edits still target the original row.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnSort {
    pub column: u32,
    pub field_id: FieldId,
    pub order: SortOrder,
}

/// The active view's display filter for one column. Rows whose displayed value fails the
/// predicate are hidden; the stored cells are never rewritten.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnFilter {
    pub column: u32,
    pub field_id: FieldId,
    pub predicate: Predicate,
}

/// Draft state for the column filter being typed. Opening one is a Grid sub-mode, like the
/// tag-filter draft.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColumnFilterDraft {
    pub column: u32,
    pub text: String,
}

/// Memoized [`SpreadsheetState::desired_column_widths`] cache (see the
/// `widths_cache` field).
pub type WidthsCache = Arc<std::sync::Mutex<Option<(String, Vec<usize>)>>>;

/// All state a frontend needs in order to render the spreadsheet and handle input.
#[derive(Clone, Debug, Default)]
pub struct SpreadsheetState {
    pub tables: Vec<TableSummary>,
    pub backends: Vec<BackendSummary>,
    pub selected_backend: Option<String>,
    pub table_id: Option<TableId>,
    pub cells: Vec<Vec<String>>,
    /// Formula text per stored cell `(column, row)`, including the leading `=`. The display grid
    /// shows each formula's cached result; this map is what a formula cell edits.
    pub formulas: HashMap<CellRef, String>,
    pub selected: Pos,
    pub draft: String,
    pub editing: bool,
    pub rename_draft: String,
    pub renaming: bool,
    pub view_rename_draft: String,
    pub renaming_view: bool,
    pub pending_delete: Option<TableId>,
    /// Open command palette, if any. A Grid sub-mode: Enter runs the highlighted entry, Escape
    /// closes it.
    pub command_palette: Option<crate::command::CommandPalette>,
    /// Open multi-step command flow, if any: Enter answers the current step,
    /// Escape abandons the flow.
    pub command_step: Option<crate::command::CommandStep>,
    /// Column awaiting a delete confirmation, identified by its stored field id. Column deletion
    /// destroys the field, its schema, and every cell in it, so it reuses the pending-delete
    /// confirmation pattern; only one confirmation can be pending at a time.
    pub pending_column_delete: Option<FieldId>,
    /// User-visible command result: `loading`, `ready`, `saved`, or `error: ...`. Frontends render
    /// this instead of interpreting command `Result`s.
    pub status: String,
    pub available_tags: Vec<String>,
    pub selected_table_tags: Vec<String>,
    pub tag_filter_draft: String,
    pub tag_filter_editing: bool,
    pub tag_filter: Option<String>,
    pub tag_results: Vec<TableSummary>,
    /// Open path prompt, if any: the user is typing a file path for that CSV operation.
    pub path_prompt: Option<PathPrompt>,
    /// Draft file path while a path prompt is open.
    pub path_draft: String,
    pub next_field_id: u32,
    pub column_field_ids: Vec<FieldId>,
    pub column_names: Vec<String>,
    pub column_schemas: Vec<ColumnSchema>,
    pub column_editor: Option<ColumnEditor>,
    /// Stored view definitions for the active table, ordered by (ordinal, id). Never empty once a
    /// table is loaded: an implicit view is synthesized when nothing has been stored yet.
    pub views: Vec<crate::view::ViewDefinition>,
    /// Stored id of the active view within `views`. Persisted per table id and restored on load;
    /// a stored id that no longer resolves falls back to the first listed view.
    pub active_view: ViewId,
    /// Active display sort for this view, if any.
    pub sort: Option<ColumnSort>,
    /// Active display filters for this view, at most one per column. A row is visible only when
    /// it passes every filter.
    pub filters: Vec<ColumnFilter>,
    /// The column filter being typed, if any. A Grid sub-mode, like the tag-filter draft.
    pub filter_draft: Option<ColumnFilterDraft>,
    /// Display row index -> stored row index in `cells`: the list of visible rows, sorted then
    /// filtered. Identity when no sort or filter is active.
    pub row_order: Vec<u32>,
    /// Bumped whenever `cells` change; keys the session's maintained cell
    /// search index (see `SpreadsheetSession::search_cells`).
    pub cells_version: u64,
    /// Matches of the last cell search, in (row, column) order.
    pub cell_search_hits: Vec<CellHit>,
    /// Registered backend kinds offered by the attached workspace (`backend.add` flow).
    pub backend_kinds: Vec<String>,
    /// Whether a multi-backend workspace is attached to this session.
    pub workspace_attached: bool,
    /// Directory of the attached workspace, when it is rooted at one.
    pub workspace_dir: Option<PathBuf>,
    /// Recently opened workspace directories, newest first.
    pub recent_workspaces: Vec<PathBuf>,
    /// Resolved notes vault for the attached workspace, when known.
    pub notes_vault_path: Option<PathBuf>,
    /// Every table in every workspace backend, refreshed on open/switch and
    /// when a multi-step flow begins (the export flow picks from these).
    pub workspace_tables: Vec<WorkspaceTable>,
    /// Whether the session's spreadsheet undo history is non-empty. Mirrors
    /// the undo stack so the palette can gate `Undo` on it (see
    /// `CommandContext::UndoAvailable`); the history itself lives on
    /// `SpreadsheetSession`, not in this render snapshot.
    pub can_undo: bool,
    /// Whether an undone spreadsheet mutation can be redone. Mirrors the redo
    /// stack, like `can_undo`.
    pub can_redo: bool,
    /// Memoized [`SpreadsheetState::desired_column_widths`] result for this
    /// snapshot, keyed by everything the widths depend on. Interior-mutable
    /// because snapshots are shared `Arc`s and width calculation takes
    /// `&self`; a post-mutation snapshot starts with an empty cache.
    pub widths_cache: WidthsCache,
}

/// One table in one workspace backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceTable {
    pub backend: String,
    pub table_id: TableId,
    pub name: String,
}

/// One cell matching a `search_cells` query. `row` is a stored row index
/// (into `cells`), not a display row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CellHit {
    pub column: u32,
    pub row: u32,
    pub text: String,
}

/// Draft state for the column-heading editor. The type index points into `ColumnKind::OPTIONS`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColumnEditor {
    pub column: u32,
    pub name: String,
    pub kind_index: usize,
}

/// The CSV operation a path prompt is collecting a file path for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathPrompt {
    ImportCsv,
    ExportCsv,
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
    CommandPalette,
    CommandStep,
    ConfirmColumnDelete,
    ColumnEditor,
    Renaming,
    PathPrompt,
    RenamingView,
    Editing,
    Grid,
}

/// Character count capped just past the width clamp: widths are
/// `(count + 2).clamp(10, 32)`, so any count the cap reaches (30+) already
/// yields the clamped maximum and longer texts need no full scan.
///
/// Short texts take the exact `chars().count()` path (its fast counting
/// specialization beats any capped decode at these lengths — measured);
/// long texts count UTF-8 leading bytes (non-continuation) and stop at
/// the cap, which is exact below the cap and clamped-equivalent above it.
fn capped_char_count(text: &str) -> usize {
    if text.len() <= 48 {
        return text.chars().count();
    }
    let mut count = 0usize;
    for byte in text.bytes() {
        if byte & 0xC0 != 0x80 {
            count += 1;
            if count == 31 {
                break;
            }
        }
    }
    count
}

impl SpreadsheetState {
    pub fn active_table_name(&self) -> &str {
        self.tables
            .iter()
            .find(|table| Some(table.id) == self.table_id)
            .map_or("Untitled", |table| table.name.as_str())
    }

    /// The active view's definition: the view whose stored id is `active_view`, falling back to
    /// the first listed view for states assembled before a load.
    pub fn active_view_definition(&self) -> Option<&crate::view::ViewDefinition> {
        self.views
            .iter()
            .find(|view| view.id == self.active_view)
            .or_else(|| self.views.first())
    }

    /// Display name of the active view. Matches the implicit view's name before a load.
    pub fn active_view_name(&self) -> &str {
        self.active_view_definition()
            .map_or("default", |view| view.name.as_str())
    }

    pub fn current_cell(&self) -> &str {
        self.cells
            .get(self.stored_row(self.selected.row.raw()) as usize)
            .and_then(|row| row.get(self.selected.column.raw() as usize))
            .map_or("", String::as_str)
    }

    /// Map a display row index to the index of the row in `cells`.
    pub fn stored_row(&self, display_row: u32) -> u32 {
        self.row_order
            .get(display_row as usize)
            .copied()
            .unwrap_or(display_row)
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
    pub fn displayed_cell(&self, column: u32, row: u32) -> &str {
        if self.is_selected(column, row) && self.editing {
            &self.draft
        } else {
            self.cells
                .get(self.stored_row(row) as usize)
                .and_then(|values| values.get(column as usize))
                .map_or("", String::as_str)
        }
    }

    /// Display name for a column, falling back to a spreadsheet-style label for unnamed fields.
    pub fn column_name(&self, column: u32) -> std::borrow::Cow<'_, str> {
        self.column_names.get(column as usize).map_or_else(
            || std::borrow::Cow::Owned(spreadsheet_column_name(column as usize)),
            |name| std::borrow::Cow::Borrowed(name.as_str()),
        )
    }

    /// Display name of the table pending deletion, or `None` when no deletion
    /// is pending. Shared by every shell's confirmation prompt.
    pub fn pending_delete_name(&self) -> Option<String> {
        let id = self.pending_delete?;
        Some(
            self.tables
                .iter()
                .find(|table| table.id == id)
                .map_or_else(|| "this table".to_string(), |table| table.name.clone()),
        )
    }

    /// Display name of the column pending deletion, resolved from its stored
    /// field id so the prompt follows the column even if the selection moved
    /// since the request. `None` when no deletion is pending.
    pub fn pending_column_delete_name(&self) -> Option<String> {
        let field_id = self.pending_column_delete?;
        Some(
            self.column_field_ids
                .iter()
                .position(|existing| *existing == field_id)
                .map(|column| self.column_name(column as u32).into_owned())
                .unwrap_or_else(|| "this column".to_string()),
        )
    }

    /// The label shown while a CSV path prompt is open: the operation and the
    /// typed draft. `None` when no path prompt is open.
    pub fn path_prompt_label(&self) -> Option<String> {
        match self.path_prompt {
            Some(PathPrompt::ImportCsv) => Some(format!("Import CSV from: {}", self.path_draft)),
            Some(PathPrompt::ExportCsv) => Some(format!("Export CSV to: {}", self.path_draft)),
            None => None,
        }
    }

    /// Effective type metadata for a displayed column.
    pub fn column_schema(&self, column: u32) -> Option<ColumnSchema> {
        self.column_schemas.get(column as usize).copied()
    }

    /// Heading containing the column's name, effective type, and view markers: `▲`/`▼` for the
    /// active sort and `▽` when the column's filter hides rows from this view.
    pub fn column_heading(&self, column: u32) -> String {
        let sort_marker = self
            .sort
            .as_ref()
            .filter(|sort| sort.column == column)
            .map_or("", |sort| match sort.order {
                SortOrder::Ascending => " ▲",
                SortOrder::Descending => " ▼",
            });
        let filter_marker = if self.filters.iter().any(|filter| filter.column == column) {
            " ▽"
        } else {
            ""
        };
        format!(
            "{} · {}{sort_marker}{filter_marker}",
            self.column_name(column),
            self.column_schema(column)
                .map_or_else(|| "no schema".to_string(), |schema| schema.compact_label())
        )
    }

    /// Desired width in characters for a column: wide enough for its heading or any displayed
    /// value, capped so one long cell cannot hide the rest of the grid.
    pub fn desired_column_width(&self, column: u32) -> usize {
        let heading = capped_char_count(&self.column_heading(column));
        let value = self
            .cells
            .iter()
            .enumerate()
            .map(|(row, _)| capped_char_count(self.displayed_cell(column, row as u32)))
            .max()
            .unwrap_or(0);
        (heading.max(value) + 2).clamp(10, 32)
    }

    /// Desired widths for every column in one scan of the displayed cells.
    /// Cache key for [`SpreadsheetState::desired_column_widths`]: every
    /// input that can change a width — cells version, active table,
    /// sort/filters (which rows display), headings (names/schemas), and
    /// a hash of the row order itself.
    fn widths_cache_key(&self) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for row in &self.row_order {
            hash ^= (*row as u64).wrapping_add(0x9e37_79b9_7f4a_7c15);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!(
            "{:?}|{}|{}x{}|{hash:x}|{:?}|{:?}|{:?}|{:?}",
            self.table_id,
            self.cells_version,
            self.cells.first().map_or(0, Vec::len),
            self.cells.len(),
            self.sort,
            self.filters,
            self.column_names,
            self.column_schemas
        )
    }

    pub fn desired_column_widths(&self) -> Vec<usize> {
        let key = self.widths_cache_key();
        {
            let cache = self.widths_cache.lock().expect("widths cache lock");
            if let Some((cached_key, widths)) = &*cache
                && *cached_key == key
            {
                return widths.clone();
            }
        }
        let widths = self.compute_desired_column_widths();
        *self.widths_cache.lock().expect("widths cache lock") = Some((key, widths.clone()));
        widths
    }

    fn compute_desired_column_widths(&self) -> Vec<usize> {
        let columns = self.cells.first().map_or(0, Vec::len);
        let rows = self.cells.len();
        let mut value_widths = vec![0usize; columns];
        for row in 0..rows {
            for (column, widest) in value_widths.iter_mut().enumerate() {
                let width = capped_char_count(self.displayed_cell(column as u32, row as u32));
                *widest = (*widest).max(width);
            }
        }
        value_widths
            .into_iter()
            .enumerate()
            .map(|(column, value)| {
                let heading = capped_char_count(&self.column_heading(column as u32));
                (heading.max(value) + 2).clamp(10, 32)
            })
            .collect()
    }

    pub fn input_mode(&self) -> InputMode {
        if self.pending_delete.is_some() {
            InputMode::ConfirmDelete
        } else if self.command_palette.is_some() {
            InputMode::CommandPalette
        } else if self.command_step.is_some() {
            InputMode::CommandStep
        } else if self.pending_column_delete.is_some() {
            InputMode::ConfirmColumnDelete
        } else if self.column_editor.is_some() {
            InputMode::ColumnEditor
        } else if self.renaming {
            InputMode::Renaming
        } else if self.renaming_view {
            InputMode::RenamingView
        } else if self.path_prompt.is_some() {
            InputMode::PathPrompt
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
    /// Formula text per stored cell `(column, row)`; the cells grid shows the cached results.
    pub formulas: HashMap<CellRef, String>,
    pub next_field_id: u32,
    pub column_field_ids: Vec<FieldId>,
    pub column_names: Vec<String>,
    pub column_schemas: Vec<ColumnSchema>,
    /// Stored views for the table, ordered by (ordinal, id). Never empty: an implicit view is
    /// synthesized when nothing has been stored yet.
    pub views: Vec<crate::view::ViewDefinition>,
    /// Stored id of the table's active view, resolved against `views` on load.
    pub active_view: ViewId,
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

/// Maximum spreadsheet undo/redo history entries kept per session, mirroring
/// the notes editor's cap in `notes_session.rs`: long sessions cannot grow
/// history without bound, and the oldest entries are discarded first. The
/// history is per-session only and is never persisted across restarts.
const HISTORY_LIMIT: usize = 100;
/// Combined byte budget for captured restore points across both history
/// stacks. The count cap alone lets 100 whole-table captures of a large
/// sheet pin gigabytes; the byte cap evicts oldest-first past this.
const HISTORY_BYTE_LIMIT: usize = 64 * 1024 * 1024;

/// The full state of one table, captured before a mutating command runs so
/// undo can restore it wholesale: table metadata (`Backend::get`), typed cell
/// values (`Backend::get_data` over the full rect), stored views
/// (`Backend::list_views` plus the active view), the table's tags, and the
/// backend's active table id at capture time.
#[derive(Debug)]
struct RestorePoint {
    table_id: TableId,
    table: Table,
    columns: Index,
    rows: Index,
    /// Typed cell values in row-major order over the full `columns` x `rows`
    /// rect, cloned from the backend so later edits cannot mutate them.
    values: Vec<Box<dyn Value>>,
    views: Vec<crate::view::ViewDefinition>,
    active_view: Option<ViewId>,
    tags: Vec<String>,
    active_table: Option<TableId>,
}

impl Clone for RestorePoint {
    fn clone(&self) -> Self {
        Self {
            table_id: self.table_id,
            table: self.table.clone(),
            columns: self.columns,
            rows: self.rows,
            values: self.values.iter().map(|value| value.cloned()).collect(),
            views: self.views.clone(),
            active_view: self.active_view,
            tags: self.tags.clone(),
            active_table: self.active_table,
        }
    }
}

impl RestorePoint {
    /// Whether two captures describe the same table content. Typed values
    /// compare by type name and bytes, so `42` as text differs from `42` as
    /// an integer; the captured active table id is excluded because undo
    /// restores each capture's own id and navigation alone is not a mutation
    /// recorded here.
    fn same_table_content(&self, other: &Self) -> bool {
        self.table_id == other.table_id
            && self.table == other.table
            && self.columns == other.columns
            && self.rows == other.rows
            && self.values.len() == other.values.len()
            && self
                .values
                .iter()
                .zip(&other.values)
                .all(|(left, right)| left.name() == right.name() && left.bytes() == right.bytes())
            && self.views == other.views
            && self.active_view == other.active_view
            && self.tags == other.tags
    }
}

/// What undo restores for one history entry.
#[derive(Debug)]
enum RestoreData {
    /// A table that existed before the command: undo re-inserts this capture.
    Existing(Box<RestorePoint>),
    /// A command that created a table (new/imported): undo removes the
    /// created table and reactivates `active_before`. `created_id` is only
    /// known once the command has succeeded, hence the option.
    Created {
        created_id: Option<TableId>,
        active_before: Option<TableId>,
    },
    /// A single-cell commit: undo restores the one cell, any column
    /// schemas the edit widened, and recalcs dependents. `before_table`
    /// is metadata only (shape/schemas), never cell data.
    CellEdit {
        table_id: TableId,
        pos: Pos,
        before_value: Box<dyn Value>,
        before_table: Table,
    },
}

impl Clone for RestoreData {
    fn clone(&self) -> Self {
        match self {
            Self::Existing(point) => Self::Existing(point.clone()),
            Self::Created {
                created_id,
                active_before,
            } => Self::Created {
                created_id: *created_id,
                active_before: *active_before,
            },
            Self::CellEdit {
                table_id,
                pos,
                before_value,
                before_table,
            } => Self::CellEdit {
                table_id: *table_id,
                pos: *pos,
                before_value: before_value.as_ref().cloned(),
                before_table: before_table.clone(),
            },
        }
    }
}

/// One captured cell-edit restore point (see [`RestoreData::CellEdit`]).
struct CellEditCapture {
    table_id: TableId,
    pos: Pos,
    value: Box<dyn Value>,
    table: Table,
}

impl CellEditCapture {
    fn into_restore(self) -> RestoreData {
        RestoreData::CellEdit {
            table_id: self.table_id,
            pos: self.pos,
            before_value: self.value,
            before_table: self.table,
        }
    }

    /// Whether two captures from the same position describe the same
    /// cell and table metadata (the record/skip decision).
    fn same_as(&self, other: &Self) -> bool {
        self.table == other.table
            && self.value.name() == other.value.name()
            && self.value.bytes() == other.value.bytes()
    }
}

/// The table a history entry is about, independent of the restore data a
/// redo entry still has to capture fresh.
#[derive(Clone, Copy, Debug)]
enum HistoryTarget {
    Existing(TableId),
    /// The command created its table; the previous active id travels in
    /// `RestoreData::Created` and is recaptured fresh on redo.
    Created,
}

/// The effective mutation a history entry re-runs on redo, with the
/// parameters captured from the session state before the original command
/// ran (selection, drafts, and paths the bare `Command` no longer carries
/// once it has completed).
#[derive(Clone, Debug)]
enum ReplayAction {
    AddRow,
    InsertRowAt {
        stored_row: u32,
    },
    GrowColumn {
        column: u32,
    },
    DeleteRow {
        stored_row: u32,
    },
    MoveColumn {
        from: u32,
        to: u32,
    },
    CreateTable,
    CreateTableNamed {
        name: String,
    },
    ImportCsv {
        path: String,
    },
    ConfirmDeleteTable {
        table_id: TableId,
    },
    DeleteColumn {
        field_id: FieldId,
    },
    CycleSort {
        column: u32,
    },
    CommitEdit {
        column: u32,
        stored_row: u32,
        text: String,
    },
    RenameTable {
        table_id: TableId,
        name: String,
    },
    RenameView {
        name: String,
    },
    CreateView {
        name: String,
    },
    DeleteView {
        id: crate::view::ViewId,
    },
    CommitColumnEditor {
        column: u32,
        name: String,
        kind_index: usize,
    },
    ApplyFilter {
        column: u32,
        text: String,
    },
}

/// One undo/redo history entry: the dispatched command, the replay that
/// re-runs its mutation on redo, the table it targeted, and the restore
/// point captured before it ran. Redo entries carry `restore: None`: redo
/// captures a fresh restore point before re-running and stores that as the
/// new undo entry. Entries are keyed by the backend/workspace they were
/// recorded in and by the epoch counters (see `SpreadsheetSession::dispatch`)
/// so a stale completion can never be recorded and undo cannot cross a
/// backend switch.
#[derive(Clone, Debug)]
struct HistoryEntry {
    command: Command,
    replay: ReplayAction,
    target: HistoryTarget,
    restore: Option<RestoreData>,
    /// Estimated bytes held by `restore` (for the history byte cap).
    restore_bytes: usize,
    backend_name: Option<String>,
    workspace_dir: Option<PathBuf>,
}

/// Estimate the bytes a restore point holds, for the history byte cap:
/// typed-value bytes (transiently allocated here, once per capture) plus
/// a metadata allowance. Whole-table captures of large sheets are the
/// entries this exists to bound.
fn restore_estimate(restore: &RestoreData) -> usize {
    match restore {
        RestoreData::Existing(point) => {
            point
                .values
                .iter()
                .map(|value| value.bytes().len() + 16)
                .sum::<usize>()
                + point.views.len() * 256
                + point.tags.iter().map(|tag| tag.len() + 16).sum::<usize>()
                + 1024
        }
        RestoreData::Created { .. } => 64,
        RestoreData::CellEdit { before_value, .. } => before_value.bytes().len() + 16 + 1024,
    }
}

/// Evict oldest entries until the stack's estimated restore bytes fit
/// [`HISTORY_BYTE_LIMIT`] (always keeping at least the newest entry).
fn evict_to_byte_cap(stack: &mut std::collections::VecDeque<HistoryEntry>) {
    let mut total: usize = stack.iter().map(|entry| entry.restore_bytes).sum();
    while stack.len() > 1 && total > HISTORY_BYTE_LIMIT {
        let evicted = stack.pop_front().expect("len > 1");
        total -= evicted.restore_bytes;
    }
}

/// Reloaded table state handed from a restore back into the session state.
struct ReloadedTable {
    tables: Vec<TableSummary>,
    loaded: LoadedTable,
    selected_table_tags: Vec<String>,
    available_tags: Vec<String>,
}

/// How a dispatchable command will be recorded, decided from the command and
/// the state before it runs.
struct HistoryPlan {
    replay: ReplayAction,
    kind: HistoryKind,
    /// The epoch guard the command's method bumps; history is recorded only
    /// when that counter advances by exactly `epoch_delta`.
    guard: Guard,
    epoch_delta: u64,
}

enum HistoryKind {
    /// The command mutates the active table captured as the restore point.
    Existing(TableId),
    /// The command creates a new active table; undo removes it instead.
    Created { active_before: Option<TableId> },
    /// A cell commit at a stored position: undo restores one cell (plus
    /// any schema it widened) instead of the whole table.
    CellEdit { table_id: TableId, pos: Pos },
}

impl HistoryKind {
    fn target(&self) -> HistoryTarget {
        match self {
            Self::Existing(id) | Self::CellEdit { table_id: id, .. } => {
                HistoryTarget::Existing(*id)
            }
            Self::Created { .. } => HistoryTarget::Created,
        }
    }
}

/// Whether the epoch counters advanced by exactly `delta` for `guard`
/// between the snapshots taken before and after a command. A delta past the
/// expected bump means a newer command superseded this one while it ran, so
/// its completion is stale and must never record history; no advance means
/// the command declined to run (validation, no active table).
fn epoch_delta_matches(guard: Guard, delta: u64, before: &Epochs, after: &Epochs) -> bool {
    match guard {
        Guard::All => {
            after.table == before.table + delta
                && after.data == before.data + delta
                && after.rename == before.rename + delta
        }
        Guard::Data => after.data == before.data + delta,
        Guard::Rename => after.rename == before.rename + delta,
    }
}

/// A workspace attached to a session for backend switching and management:
/// the shared multi-backend workspace plus its directory (where the
/// workspace config file persists, when the frontend has one).
struct WorkspaceAttachment {
    workspace: Arc<RwLock<Workspace>>,
    dir: Option<PathBuf>,
}

/// Lock guard over an `Arc` state snapshot: reads deref to the shared
/// snapshot; mutable access goes through `Arc::make_mut`, so a snapshot a
/// frontend is still rendering stays stable while the session edits its
/// own copy — and when no snapshot is outstanding the edit is in place.
pub(crate) struct CowGuard<'a, T> {
    guard: std::sync::MutexGuard<'a, Arc<T>>,
}

impl<'a, T> CowGuard<'a, T> {
    pub(crate) fn new(guard: std::sync::MutexGuard<'a, Arc<T>>) -> Self {
        Self { guard }
    }
}

impl<T> std::ops::Deref for CowGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.guard
    }
}

impl<T: Clone> std::ops::DerefMut for CowGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.guard)
    }
}

/// A cloneable handle to one spreadsheet session. The state is shared so async commands can be
/// spawned by a frontend while the UI keeps rendering the latest snapshot.
pub struct SpreadsheetSession {
    /// The active backend handle. Indirected so `switch_backend` can swap in
    /// another workspace backend (see `attach_workspace`) without rebuilding
    /// the session frontends hold.
    backend_handle: Arc<RwLock<Arc<RwLock<dyn Backend>>>>,
    state: Arc<Mutex<Arc<SpreadsheetState>>>,
    epochs: Arc<Mutex<Epochs>>,
    /// Attached workspace for backend switching/management, when the
    /// frontend opened this session from one.
    workspace: Arc<Mutex<Option<WorkspaceAttachment>>>,
    /// Maintained trigram index over the active table's cells, keyed by
    /// (cells_version, table_id); rebuilt by `search_cells` when stale.
    cell_index: Arc<Mutex<(u64, Option<TableId>, crate::search_index::TextSearchIndex)>>,
    /// Spreadsheet undo/redo history for this session only. Entries are
    /// recorded by `dispatch` around mutating commands and are never
    /// persisted: a restarted session starts with empty history. Bounded by
    /// `HISTORY_LIMIT`, mirroring the notes editor.
    undo_stack: Arc<Mutex<VecDeque<HistoryEntry>>>,
    redo_stack: Arc<Mutex<VecDeque<HistoryEntry>>>,
}

impl Clone for SpreadsheetSession {
    fn clone(&self) -> Self {
        Self {
            backend_handle: Arc::clone(&self.backend_handle),
            state: Arc::clone(&self.state),
            epochs: Arc::clone(&self.epochs),
            workspace: Arc::clone(&self.workspace),
            cell_index: Arc::clone(&self.cell_index),
            undo_stack: Arc::clone(&self.undo_stack),
            redo_stack: Arc::clone(&self.redo_stack),
        }
    }
}

impl SpreadsheetSession {
    /// Construct a session before the backend is opened. Frontends can render the loading state
    /// immediately and call [`SpreadsheetSession::open`] from an async task.
    pub fn new(backend: Arc<RwLock<dyn Backend>>) -> Self {
        Self {
            backend_handle: Arc::new(RwLock::new(backend)),
            state: Arc::new(Mutex::new(Arc::new(SpreadsheetState {
                tables: Vec::new(),
                backends: Vec::new(),
                selected_backend: None,
                table_id: None,
                cells: vec![vec![String::new(); 4]; 4],
                formulas: HashMap::new(),
                selected: Pos::default(),
                draft: String::new(),
                editing: false,
                rename_draft: String::new(),
                renaming: false,
                view_rename_draft: String::new(),
                renaming_view: false,
                pending_delete: None,
                command_palette: None,
                command_step: None,
                pending_column_delete: None,
                status: "loading".to_string(),
                available_tags: Vec::new(),
                selected_table_tags: Vec::new(),
                tag_filter_draft: String::new(),
                tag_filter_editing: false,
                tag_filter: None,
                tag_results: Vec::new(),
                path_prompt: None,
                path_draft: String::new(),
                next_field_id: 100,
                column_field_ids: (1..=4).collect(),
                column_names: (0..4).map(spreadsheet_column_name).collect(),
                column_schemas: vec![ColumnSchema::default(); 4],
                column_editor: None,
                views: Vec::new(),
                active_view: ViewId::new(0),
                sort: None,
                filters: Vec::new(),
                filter_draft: None,
                row_order: (0..4).collect(),
                cells_version: 0,
                cell_search_hits: Vec::new(),
                backend_kinds: Vec::new(),
                workspace_attached: false,
                workspace_dir: None,
                recent_workspaces: Vec::new(),
                notes_vault_path: None,
                workspace_tables: Vec::new(),
                can_undo: false,
                can_redo: false,
                widths_cache: Arc::new(Mutex::new(None)),
            }))),
            epochs: Arc::new(Mutex::new(Epochs::default())),
            workspace: Arc::new(Mutex::new(None)),
            cell_index: Arc::new(Mutex::new((
                0,
                None,
                crate::search_index::TextSearchIndex::new(),
            ))),
            undo_stack: Arc::new(Mutex::new(VecDeque::new())),
            redo_stack: Arc::new(Mutex::new(VecDeque::new())),
        }
    }

    /// Convenience constructor that also opens the backend. Prefer [`Self::new`] plus [`Self::open`]
    /// in frontends that need to render while loading.
    pub async fn opened(backend: Arc<RwLock<dyn Backend>>) -> Result<Self> {
        let session = Self::new(backend);
        session.open().await?;
        Ok(session)
    }

    /// The currently active backend handle.
    async fn backend(&self) -> Arc<RwLock<dyn Backend>> {
        self.backend_handle.read().await.clone()
    }

    /// Attach the multi-backend workspace this session switches between.
    /// `dir` is where the workspace config persists (backend add/remove
    /// rewrites it); `None` keeps the workspace in memory only.
    pub fn attach_workspace(
        &self,
        workspace: Arc<RwLock<Workspace>>,
        dir: Option<PathBuf>,
        notes_vault: Option<PathBuf>,
    ) {
        {
            let mut state = self.state_mut();
            state.workspace_dir = dir.clone();
            state.notes_vault_path = notes_vault;
            state.recent_workspaces = crate::settings::Settings::global_recents();
        }
        *self.workspace.lock().expect("workspace attachment lock") =
            Some(WorkspaceAttachment { workspace, dir });
    }

    /// The attached workspace, if any.
    fn workspace_attachment(&self) -> Option<WorkspaceAttachment> {
        let attachment = self.workspace.lock().expect("workspace attachment lock");
        attachment.as_ref().map(|attached| WorkspaceAttachment {
            workspace: Arc::clone(&attached.workspace),
            dir: attached.dir.clone(),
        })
    }

    /// Backend summaries for the state: every live workspace backend when
    /// attached, otherwise just `fallback` (the active backend itself).
    async fn backend_summaries(&self, fallback: &BackendSummary) -> Vec<BackendSummary> {
        let Some(attachment) = self.workspace_attachment() else {
            return vec![fallback.clone()];
        };
        let mut summaries: Vec<BackendSummary> = attachment
            .workspace
            .read()
            .await
            .list_backends()
            .await
            .into_iter()
            .map(|(name, kind)| BackendSummary { name, kind })
            .collect();
        summaries.sort_by(|left, right| left.name.cmp(&right.name));
        if summaries.is_empty() {
            summaries.push(fallback.clone());
        }
        summaries
    }

    /// Name of the backend the session is currently running on, if opened.
    pub fn active_backend_name(&self) -> Option<String> {
        self.state_mut().selected_backend.clone()
    }

    /// Switch the session to another backend in the attached workspace:
    /// flush and swap the active handle, then reload (restore its active
    /// table, seeding `Sheet1` when it has none — the same as `open`).
    pub async fn switch_backend(&self, name: &str) -> Result<()> {
        let Some(attachment) = self.workspace_attachment() else {
            return Err(SheetahError::NoBackendError(name.to_string()));
        };
        let handle = attachment.workspace.read().await.get_backend(name)?;
        self.backend().await.write().await.flush().await?;
        *self.backend_handle.write().await = handle;
        {
            let mut state = self.state_mut();
            state.command_step = None;
            state.command_palette = None;
        }
        self.open().await
    }

    /// Switch the session to the workspace rooted at `dir`: load (or create
    /// the default) `sheetah.workspace.json` there, attach it, and switch to
    /// its first configured backend, reopening state from that backend. The
    /// previously active backend is flushed first, like a backend switch.
    /// A missing directory or config is not an error: the default local
    /// backend is created under `dir` on open.
    pub async fn switch_workspace(&self, dir: &Path) -> Result<()> {
        use crate::settings::{BackendConfig, WORKSPACE_CONFIG_FILE, WorkspaceConfig};
        use crate::workspace::Workspace;

        let dir = dir.to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|error| {
            SheetahError::SettingsError(format!(
                "cannot create workspace directory {}: {error}",
                dir.display()
            ))
        })?;
        let mut config = WorkspaceConfig::load_or_default(&dir.join(WORKSPACE_CONFIG_FILE))?;
        if config.backends.is_empty() {
            config.backends.push(BackendConfig::local_default());
        }
        for backend in &mut config.backends {
            if backend.relative_path.is_relative() {
                backend.relative_path = dir.join(&backend.relative_path);
            }
        }
        let vault = if config.settings.notes.vault_path.is_absolute() {
            config.settings.notes.vault_path.clone()
        } else {
            dir.join(&config.settings.notes.vault_path)
        };
        let first = config.backends[0].name.clone();
        let workspace = Workspace::open_config(&config).await?;
        self.attach_workspace(
            Arc::new(RwLock::new(workspace)),
            Some(dir.clone()),
            Some(vault),
        );
        self.switch_backend(&first).await?;
        // Keep the in-memory recents current; shells persist them to the
        // global settings file when they observe the switch.
        let absolute = if dir.is_absolute() {
            dir
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(dir)
        };
        let mut state = self.state_mut();
        state.recent_workspaces.retain(|recent| recent != &absolute);
        state.recent_workspaces.insert(0, absolute);
        state.recent_workspaces.truncate(8);
        Ok(())
    }

    /// Persist the attached workspace's backend list to its config file,
    /// preserving any settings already in that file. No-op without a
    /// workspace directory.
    pub async fn persist_workspace_config(&self) -> Result<()> {
        let Some(attachment) = self.workspace_attachment() else {
            return Ok(());
        };
        let Some(dir) = &attachment.dir else {
            return Ok(());
        };
        let path = dir.join(crate::settings::WORKSPACE_CONFIG_FILE);
        let mut config = crate::settings::WorkspaceConfig::load_or_default(&path)?;
        // Persist paths relative to the workspace dir when they live under
        // it, so the workspace stays movable.
        config.backends = attachment
            .workspace
            .read()
            .await
            .backend_configs()
            .into_iter()
            .map(|mut backend| {
                if let Ok(relative) = backend.relative_path.strip_prefix(dir) {
                    backend.relative_path = relative.to_path_buf();
                }
                backend
            })
            .collect();
        config.write_to(&path)
    }

    /// Refresh the workspace-derived state: attached flag, backend kinds,
    /// backend summaries, and every table in every backend. Called by
    /// `open` and whenever a multi-step flow begins, so palette flows
    /// always choose from live options.
    pub async fn refresh_backend_state(&self) {
        let Some(attachment) = self.workspace_attachment() else {
            let backend_name = self
                .state_mut()
                .selected_backend
                .clone()
                .unwrap_or_default();
            let backend = self.backend().await;
            let tables = user_tables(backend.read().await.list_tables().await.unwrap_or_default());
            let mut state = self.state_mut();
            state.workspace_attached = false;
            state.backend_kinds.clear();
            state.workspace_tables = tables
                .into_iter()
                .map(|table| WorkspaceTable {
                    backend: backend_name.clone(),
                    table_id: table.id,
                    name: table.name,
                })
                .collect();
            return;
        };
        let (mut backends, mut kinds) = {
            let workspace = attachment.workspace.read().await;
            let mut backends: Vec<BackendSummary> = workspace
                .list_backends()
                .await
                .into_iter()
                .map(|(name, kind)| BackendSummary { name, kind })
                .collect();
            backends.sort_by(|left, right| left.name.cmp(&right.name));
            let mut kinds = workspace.list_backend_kinds().await;
            kinds.sort();
            (backends, kinds)
        };
        let mut tables = Vec::new();
        for summary in &backends {
            let Ok(handle) = attachment.workspace.read().await.get_backend(&summary.name) else {
                continue;
            };
            if let Ok(listed) = handle.read().await.list_tables().await {
                tables.extend(user_tables(listed).into_iter().map(|table| WorkspaceTable {
                    backend: summary.name.clone(),
                    table_id: table.id,
                    name: table.name,
                }));
            }
        }
        let mut state = self.state_mut();
        state.workspace_attached = true;
        state.backend_kinds = std::mem::take(&mut kinds);
        if !backends.is_empty() {
            state.backends = std::mem::take(&mut backends);
        }
        state.workspace_tables = tables;
    }

    /// Add a backend to the attached workspace, persist the config, and
    /// refresh the backend state. The caller switches to it if wanted.
    pub async fn add_backend(&self, kind: &str, name: &str, relative_path: PathBuf) -> Result<()> {
        let Some(attachment) = self.workspace_attachment() else {
            return Err(SheetahError::NoBackendError(name.to_string()));
        };
        attachment
            .workspace
            .write()
            .await
            .create_backend(
                kind.to_string(),
                BackendOptions {
                    name: name.to_string(),
                    version: "0".to_string(),
                    relative_path,
                },
            )
            .await?;
        self.persist_workspace_config().await?;
        self.refresh_backend_state().await;
        Ok(())
    }

    /// Remove a backend from the attached workspace (switching to another
    /// backend first when the removed one is active), persist the config,
    /// and refresh the backend state. Refuses to remove the only backend.
    pub async fn remove_backend(&self, name: &str, destroy: bool) -> Result<()> {
        let Some(attachment) = self.workspace_attachment() else {
            return Err(SheetahError::NoBackendError(name.to_string()));
        };
        if self.active_backend_name().as_deref() == Some(name) {
            let fallback = self
                .state_mut()
                .backends
                .iter()
                .find(|backend| backend.name != name)
                .map(|backend| backend.name.clone());
            let Some(fallback) = fallback else {
                return Err(SheetahError::InternalError(
                    "cannot remove the only backend".to_string(),
                ));
            };
            self.switch_backend(&fallback).await?;
        }
        attachment
            .workspace
            .write()
            .await
            .remove_backend(name.to_string(), destroy)
            .await?;
        self.persist_workspace_config().await?;
        self.refresh_backend_state().await;
        Ok(())
    }

    /// Export one table from the named workspace backend (the active one by
    /// default) to `path` as RFC 4180 CSV.
    pub async fn export_table_from_backend(
        &self,
        backend_name: &str,
        id: TableId,
        path: impl AsRef<Path>,
    ) -> Result<()> {
        let path = path.as_ref().to_path_buf();
        let active = self.active_backend_name();
        let use_active = backend_name.is_empty() || active.as_deref() == Some(backend_name);
        if use_active {
            return self.export_table_csv(id, &path).await;
        }
        let Some(attachment) = self.workspace_attachment() else {
            return self.export_table_csv(id, &path).await;
        };
        let handle = attachment
            .workspace
            .read()
            .await
            .get_backend(backend_name)?;
        let text = {
            let guard = handle.read().await;
            let records = guard.snapshot(&id).await?;
            crate::csv::write(&records)
        };
        std::fs::write(&path, text).map_err(|error| csv_io_error("write", &path, error))?;
        self.state_mut().status = "saved".to_string();
        Ok(())
    }

    /// Set up the backend, restore the active table, and seed `Sheet1` when no tables exist.
    pub async fn open(&self) -> Result<()> {
        let expected = self.bump(Guard::All);
        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.setup().await?;
            let stored_tables = guard.list_tables().await?;
            let active = guard.active_table().await?;
            // Reserved tables never auto-select, and a notes-only workspace
            // still seeds a first user table; ids allocate over every table.
            let id = match startup_table_id(active, &user_tables(stored_tables.clone())) {
                Some(id) => id,
                None => {
                    let id = next_table_id(&stored_tables);
                    guard.insert(id, seed_table()?).await?;
                    guard.flush().await?;
                    guard.set_active_table(Some(id)).await?;
                    id
                }
            };
            let loaded = load_table(&mut *guard, id).await?;
            guard.set_active_table(Some(id)).await?;
            let tables = user_tables(guard.list_tables().await?);
            let selected_table_tags = guard.tags_for(TaggedItem::Table(id)).await?;
            let available_tags = available_tags_from_summaries(&guard.list_tags().await?);
            let backend = BackendSummary {
                name: guard.name().to_string(),
                kind: guard.kind().to_string(),
            };
            Ok::<_, SheetahError>((tables, loaded, backend, selected_table_tags, available_tags))
        }
        .await;

        match result {
            Ok((tables, loaded, backend, selected_table_tags, available_tags)) => {
                let backends = self.backend_summaries(&backend).await;
                self.try_apply(Guard::All, expected, |state| {
                    apply_loaded(state, tables, loaded, "ready");
                    state.selected_backend = Some(backend.name.clone());
                    state.backends = backends;
                    state.selected_table_tags = selected_table_tags;
                    state.available_tags = available_tags;
                });
                self.refresh_backend_state().await;
                Ok(())
            }
            Err(error) => {
                let status = error_status(&error);
                self.try_apply(Guard::All, expected, |state| state.status = status);
                Err(error)
            }
        }
    }

    /// Read one table's cells without changing the active table or session state. Shells use
    /// this to preview or index a table from a render pass instead of selecting it first.
    pub async fn snapshot_table(&self, id: TableId) -> Result<Vec<Vec<String>>> {
        let backend = self.backend().await;
        let guard = backend.read().await;
        guard.snapshot(&id).await
    }

    /// Lock the state for mutation. Mutable access through the guard goes
    /// through `Arc::make_mut` (see [`CowGuard`]), so snapshots already
    /// handed out by [`Self::state`] stay stable.
    fn state_mut(&self) -> CowGuard<'_, SpreadsheetState> {
        CowGuard::new(self.state.lock().expect("session state lock"))
    }

    /// Take a snapshot of the state for rendering or input handling. This
    /// is an `Arc` clone (refcount bump), not a deep clone: the snapshot
    /// stays valid and unchanged while the session keeps editing, because
    /// mutation goes through copy-on-write (see [`CowGuard`]).
    pub fn state(&self) -> Arc<SpreadsheetState> {
        Arc::clone(&self.state.lock().expect("session state lock"))
    }

    /// Borrow the state briefly without cloning it. The closure runs under
    /// the state lock: it must return small owned values (or a decision),
    /// must not call back into the session (the lock is not re-entrant),
    /// and must not be held across an `await`.
    pub fn with_state<R>(&self, read: impl FnOnce(&SpreadsheetState) -> R) -> R {
        read(&self.state_mut())
    }

    /// Table summaries only — the cheap slice of [`Self::state`] that tree
    /// sync and tab strips need on every keypress/frame.
    pub fn tables(&self) -> Vec<TableSummary> {
        self.with_state(|state| state.tables.clone())
    }

    /// The active table, if any.
    pub fn table_id(&self) -> Option<TableId> {
        self.with_state(|state| state.table_id)
    }

    /// Display name of the active table (`"Untitled"` when none).
    pub fn active_table_name(&self) -> String {
        self.with_state(|state| state.active_table_name().to_string())
    }

    /// The current input mode (see [`SpreadsheetState::input_mode`]).
    pub fn input_mode(&self) -> InputMode {
        self.with_state(SpreadsheetState::input_mode)
    }

    /// Workspace directory the session is rooted at, if any.
    pub fn workspace_dir(&self) -> Option<PathBuf> {
        self.with_state(|state| state.workspace_dir.clone())
    }

    /// Whether the command palette is open.
    pub fn has_command_palette(&self) -> bool {
        self.with_state(|state| state.command_palette.is_some())
    }

    /// Whether a multi-step command flow is open.
    pub fn has_command_step(&self) -> bool {
        self.with_state(|state| state.command_step.is_some())
    }

    /// Whether either the command palette or a command step is open.
    pub fn palette_or_step_open(&self) -> bool {
        self.with_state(|state| state.command_palette.is_some() || state.command_step.is_some())
    }

    /// Open CSV path prompt kind, if any.
    pub fn path_prompt(&self) -> Option<PathPrompt> {
        self.with_state(|state| state.path_prompt)
    }

    /// The open column editor, if any (a small value clone).
    pub fn column_editor(&self) -> Option<ColumnEditor> {
        self.with_state(|state| state.column_editor.clone())
    }

    /// The next free `ViewN` name for the active table's views.
    pub fn next_view_name(&self) -> String {
        self.with_state(|state| next_view_name(&state.views))
    }

    /// `(columns, rows)` of the display grid.
    pub fn dimensions(&self) -> (usize, usize) {
        self.with_state(|state| (state.cells.first().map_or(0, Vec::len), state.cells.len()))
    }

    /// The display cells only (clone of the grid, without the rest of the
    /// state snapshot).
    pub fn cells(&self) -> Vec<Vec<String>> {
        self.with_state(|state| state.cells.clone())
    }

    /// Set a status message directly. Only session commands call this; async completions use the
    /// epoch-guarded paths below.
    fn set_status(&self, status: impl Into<String>) {
        self.state_mut().status = status.into();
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
        let mut state = self.state_mut();
        apply(&mut state);
    }

    fn apply_error(&self, guard: Guard, expected: u64, error: SheetahError) {
        let status = error_status(&error);
        self.try_apply(guard, expected, |state| state.status = status);
    }

    pub fn select_cell(&self, column: u32, row: u32) {
        let mut state = self.state_mut();
        state.selected = Pos {
            column: Index::new(column),
            row: Index::new(row),
        };
        state.editing = false;
        state.draft.clear();
    }

    /// Cycle this view's sort for `column`: unsorted -> ascending -> descending -> unsorted, then
    /// store the active view's updated spec so the order survives a reload. Sorting stays
    /// display-only: the stored row order and cell values are never rewritten.
    pub async fn cycle_sort(&self, column: u32) {
        let view = {
            let mut state = self.state_mut();
            if state.table_id.is_none() {
                return;
            }
            let Some(field_id) = state.column_field_ids.get(column as usize).copied() else {
                return;
            };
            let next = match state
                .sort
                .as_ref()
                .filter(|sort| sort.column == column)
                .map(|sort| sort.order.clone())
            {
                Some(SortOrder::Ascending) => Some(SortOrder::Descending),
                Some(SortOrder::Descending) => None,
                None => Some(SortOrder::Ascending),
            };
            state.sort = next.map(|order| ColumnSort {
                column,
                field_id,
                order,
            });

            // Keep the selection on the same underlying row across the reorder.
            let selected_stored = state.stored_row(state.selected.row.raw());
            recompute_row_order(&mut state);
            state.selected.row = Index::new(
                state
                    .row_order
                    .iter()
                    .position(|row| *row == selected_stored)
                    .unwrap_or(0) as u32,
            );
            state.editing = false;
            state.draft.clear();

            // Mirror the change into the active view's stored spec.
            let sorts = state
                .sort
                .as_ref()
                .map(|sort| vec![(sort.field_id, sort.order.clone())])
                .unwrap_or_default();
            let active_view = state.active_view;
            if let Some(view) = state.views.iter_mut().find(|view| view.id == active_view) {
                view.spec.sorts = sorts;
                view.clone()
            } else {
                let id = state.table_id.expect("active table id");
                let mut implicit = crate::view::ViewDefinition::implicit(id);
                implicit.spec.sorts = sorts;
                state.active_view = implicit.id;
                state.views.push(implicit.clone());
                implicit
            }
        };

        // Persist the updated definition; the display state is already applied above.
        self.persist_view(view).await;
    }

    /// Persist an updated view definition and flush, reporting `saved` or the error. The display
    /// state is already applied; this only makes the change durable, exactly like a sort cycle.
    async fn persist_view(&self, view: crate::view::ViewDefinition) {
        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.set_view(&view).await?;
            guard.flush().await?;
            Ok::<_, SheetahError>(())
        }
        .await;
        match result {
            Ok(()) => self.set_status("saved"),
            Err(error) => self.set_status(error_status(&error)),
        }
    }

    /// Open a filter draft for `column`, seeded with the column's current filter text. The draft
    /// is a Grid sub-mode, like the tag filter: Enter applies it, Escape cancels.
    pub fn begin_filter(&self, column: u32) {
        let mut state = self.state_mut();
        if state.table_id.is_none() || state.column_field_ids.get(column as usize).is_none() {
            return;
        }
        let text = state
            .filters
            .iter()
            .find(|filter| filter.column == column)
            .map_or_else(String::new, |filter| filter.predicate.to_draft_text());
        state.filter_draft = Some(ColumnFilterDraft { column, text });
        state.editing = false;
        state.draft.clear();
        if state.status.starts_with("error:") {
            state.status = "ready".to_string();
        }
    }

    pub fn push_filter_char(&self, character: char) {
        if let Some(draft) = self.state_mut().filter_draft.as_mut() {
            draft.text.push(character);
        }
    }

    pub fn pop_filter_char(&self) {
        if let Some(draft) = self.state_mut().filter_draft.as_mut() {
            draft.text.pop();
        }
    }

    pub fn cancel_filter(&self) {
        let mut state = self.state_mut();
        if state.filter_draft.take().is_none() {
            return;
        }
        if state.status.starts_with("error:") {
            state.status = "ready".to_string();
        }
    }

    /// Apply the filter draft: a row stays visible only when the column's displayed value passes
    /// the predicate. An empty draft clears the column's filter instead. The active view's
    /// stored definition is updated immediately, like a sort, so the filter survives a reload.
    pub async fn apply_filter(&self) -> Result<()> {
        let view = {
            let mut state = self.state_mut();
            let Some(draft) = state.filter_draft.clone() else {
                return Ok(());
            };
            if state.table_id.is_none() {
                return Ok(());
            }
            let Some(field_id) = state.column_field_ids.get(draft.column as usize).copied() else {
                return Ok(());
            };
            state.filter_draft = None;
            set_column_filter(
                &mut state,
                draft.column,
                field_id,
                parse_filter_text(&draft.text),
            );
            mirror_view_filters(&mut state)
        };
        if let Some(view) = view {
            self.persist_view(view).await;
        }
        Ok(())
    }

    /// Remove `column`'s filter and restore every row, persisting the updated definition. A
    /// column without a filter is left untouched.
    pub async fn clear_filter(&self, column: u32) -> Result<()> {
        let view = {
            let mut state = self.state_mut();
            if state.table_id.is_none()
                || !state.filters.iter().any(|filter| filter.column == column)
            {
                return Ok(());
            }
            let Some(field_id) = state.column_field_ids.get(column as usize).copied() else {
                return Ok(());
            };
            set_column_filter(&mut state, column, field_id, None);
            mirror_view_filters(&mut state)
        };
        if let Some(view) = view {
            self.persist_view(view).await;
        }
        Ok(())
    }

    /// Move to the next or previous table, wrapping around. Table navigation is shared domain
    /// behavior so frontends do not implement different ordering rules.
    pub async fn select_adjacent_table(&self, direction: i32) -> Result<()> {
        let next = {
            let state = self.state_mut();
            if state.tables.is_empty() {
                return Ok(());
            }
            let current = state
                .tables
                .iter()
                .position(|table| Some(table.id) == state.table_id);
            let Some(current) = current else {
                return Ok(());
            };
            let index = (current as i32 + direction).rem_euclid(state.tables.len() as i32) as usize;
            state.tables[index].id
        };
        self.select_table(next).await
    }

    pub async fn select_table(&self, id: TableId) -> Result<()> {
        let tables = {
            let state = self.state_mut();
            if state.table_id.is_none() || Some(id) == state.table_id {
                return Ok(());
            }
            state.tables.clone()
        };
        let expected = self.bump(Guard::All);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            let loaded = load_table(&mut *guard, id).await?;
            guard.set_active_table(Some(id)).await?;
            let selected_table_tags = guard.tags_for(TaggedItem::Table(id)).await?;
            let available_tags = available_tags_from_summaries(&guard.list_tags().await?);
            Ok::<_, SheetahError>((loaded, selected_table_tags, available_tags))
        }
        .await;

        match result {
            Ok((loaded, selected_table_tags, available_tags)) => {
                self.try_apply(Guard::All, expected, |state| {
                    apply_loaded(state, tables, loaded, "ready");
                    state.selected_table_tags = selected_table_tags;
                    state.available_tags = available_tags;
                })
            }
            Err(error) => self.apply_error(Guard::All, expected, error),
        }
        Ok(())
    }

    pub async fn create_table(&self) -> Result<()> {
        self.create_table_inner(None).await
    }

    /// Create a table with a user-chosen name (de-duplicated against existing
    /// names) and select it. This is the final action of the
    /// `table.new-named` multi-step flow.
    pub async fn create_table_named(&self, name: &str) -> Result<()> {
        self.create_table_inner(Some(name.trim())).await
    }

    async fn create_table_inner(&self, requested_name: Option<&str>) -> Result<()> {
        {
            let state = self.state_mut();
            if state.table_id.is_none() {
                return Ok(());
            }
        }
        let expected = self.bump(Guard::All);
        self.set_status("loading");
        if requested_name.is_some_and(is_reserved_table_name) {
            let mut state = self.state_mut();
            state.status = "error: that name is reserved".to_string();
            return Ok(());
        }
        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            let stored = guard.list_tables().await?;
            let tables = user_tables(stored.clone());
            let name = match requested_name {
                Some(name) if !name.is_empty() => unique_table_name(name, &tables),
                _ => next_table_name(&tables),
            };
            let id = next_table_id(&stored);
            guard.insert(id, new_table(&name, 4, 4)?).await?;
            guard.flush().await?;
            guard.set_active_table(Some(id)).await?;
            let loaded = load_table(&mut *guard, id).await?;
            let tables = user_tables(guard.list_tables().await?);
            let selected_table_tags = guard.tags_for(TaggedItem::Table(id)).await?;
            let available_tags = available_tags_from_summaries(&guard.list_tags().await?);
            Ok::<_, SheetahError>((tables, loaded, selected_table_tags, available_tags))
        }
        .await;

        match result {
            Ok((tables, loaded, selected_table_tags, available_tags)) => {
                self.try_apply(Guard::All, expected, |state| {
                    apply_loaded(state, tables, loaded, "saved");
                    state.selected_table_tags = selected_table_tags;
                    state.available_tags = available_tags;
                })
            }
            Err(error) => self.apply_error(Guard::All, expected, error),
        }
        Ok(())
    }

    /// Switch to a stored view of the active table. The view's own spec becomes the display
    /// state (its sort is restored and the row order is recomputed from it, keeping the
    /// selection on the same underlying row), and the selection is persisted per table, the
    /// same way `select_table` persists the active table.
    pub async fn select_view(&self, id: ViewId) {
        let table_id = {
            let mut state = self.state_mut();
            let Some(table_id) = state.table_id else {
                return;
            };
            if state.active_view == id || !state.views.iter().any(|view| view.id == id) {
                return;
            }
            state.active_view = id;
            apply_view_spec(&mut state);
            table_id
        };

        // Persist the selection; the display state is already applied above.
        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.set_active_view(table_id, Some(id)).await?;
            Ok::<_, SheetahError>(())
        }
        .await;
        match result {
            Ok(()) => self.set_status("ready"),
            Err(error) => self.set_status(error_status(&error)),
        }
    }

    /// Move to the next or previous view of the active table, wrapping around. View navigation
    /// is shared domain behavior so frontends cannot cycle views in different orders.
    pub async fn select_adjacent_view(&self, direction: i32) {
        let next = {
            let state = self.state_mut();
            let Some(current) = state
                .views
                .iter()
                .position(|view| view.id == state.active_view)
            else {
                return;
            };
            let length = state.views.len() as i32;
            state.views[(current as i32 + direction).rem_euclid(length) as usize].id
        };
        self.select_view(next).await;
    }

    /// Create a named view for the active table and switch to it. The new view presents the
    /// stored row order (no sorts of its own) and is persisted immediately; a table with
    /// nothing stored yet keeps its implicit default view by storing it alongside.
    pub async fn create_view(&self, name: &str) -> Result<()> {
        let (table_id, name) = {
            let mut state = self.state_mut();
            let Some(table_id) = state.table_id else {
                return Ok(());
            };
            let name = name.trim().to_string();
            if name.is_empty() {
                state.status = "error: view name cannot be empty".to_string();
                return Ok(());
            }
            if state.views.iter().any(|view| view.name == name) {
                state.status = "error: a view with that name already exists".to_string();
                return Ok(());
            }
            (table_id, name)
        };
        let expected = self.bump(Guard::All);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            let mut stored = guard.list_views(table_id).await?;
            // A table with nothing stored yet still lists the implicit default view; keep it
            // listed by storing it alongside the first user-created view.
            if stored.is_empty() {
                guard
                    .set_view(&crate::view::ViewDefinition::implicit(table_id))
                    .await?;
                stored = guard.list_views(table_id).await?;
            }
            let view = crate::view::ViewDefinition {
                id: next_view_id(&stored),
                table_id,
                name,
                ordinal: next_view_ordinal(&stored),
                spec: crate::view::ViewSpec::default(),
            };
            guard.set_view(&view).await?;
            guard.flush().await?;
            guard.set_active_view(table_id, Some(view.id)).await?;
            reload_views(&*guard, table_id).await
        }
        .await;

        match result {
            Ok((views, active_view)) => self.try_apply(Guard::All, expected, |state| {
                if state.table_id != Some(table_id) {
                    return;
                }
                state.views = views;
                state.active_view = active_view;
                apply_view_spec(state);
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::All, expected, error),
        }
        Ok(())
    }

    /// Delete a stored view of the active table. The last remaining view is refused so a table
    /// always presents one view; deleting the active view falls back to the first listed
    /// remaining view, the same fallback a load uses for a stale stored id.
    pub async fn delete_view(&self, id: ViewId) -> Result<()> {
        let (table_id, was_active, fallback) = {
            let mut state = self.state_mut();
            let Some(table_id) = state.table_id else {
                return Ok(());
            };
            if !state.views.iter().any(|view| view.id == id) {
                return Ok(());
            }
            if state.views.len() <= 1 {
                state.status = "error: cannot delete the last view".to_string();
                return Ok(());
            }
            let was_active = state.active_view == id;
            let fallback = if was_active {
                state
                    .views
                    .iter()
                    .find(|view| view.id != id)
                    .map(|view| view.id)
                    .expect("another view remains")
            } else {
                state.active_view
            };
            (table_id, was_active, fallback)
        };
        let expected = self.bump(Guard::All);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.remove_view(table_id, id).await?;
            guard.flush().await?;
            if was_active {
                guard.set_active_view(table_id, Some(fallback)).await?;
            }
            reload_views(&*guard, table_id).await
        }
        .await;

        match result {
            Ok((views, active_view)) => self.try_apply(Guard::All, expected, |state| {
                if state.table_id != Some(table_id) {
                    return;
                }
                state.views = views;
                state.active_view = active_view;
                apply_view_spec(state);
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::All, expected, error),
        }
        Ok(())
    }

    /// Open a rename draft for the active view, seeded with its current name. A table rename
    /// draft is discarded so only one rename can be in progress at a time.
    pub fn begin_view_rename(&self) {
        self.bump(Guard::Rename);
        let mut state = self.state_mut();
        if state.table_id.is_none() {
            return;
        }
        state.renaming_view = true;
        state.renaming = false;
        state.rename_draft.clear();
        state.view_rename_draft = state.active_view_name().to_string();
        state.editing = false;
        state.draft.clear();
    }

    pub fn push_view_rename_char(&self, character: char) {
        self.state_mut().view_rename_draft.push(character);
    }

    pub fn pop_view_rename_char(&self) {
        self.state_mut().view_rename_draft.pop();
    }

    pub fn cancel_view_rename(&self) {
        self.bump(Guard::Rename);
        let mut state = self.state_mut();
        state.renaming_view = false;
        state.view_rename_draft.clear();
        state.status = "ready".to_string();
    }

    /// Commit the view rename draft. Invalid input stays in the draft with an error status so
    /// it can be corrected or cancelled, mirroring `commit_rename`.
    pub async fn commit_view_rename(&self) -> Result<()> {
        let (table_id, view) = {
            let mut state = self.state_mut();
            let Some(table_id) = state.table_id else {
                return Ok(());
            };
            let Some(mut view) = state.active_view_definition().cloned() else {
                return Ok(());
            };
            let name = state.view_rename_draft.trim().to_string();
            if name.is_empty() {
                state.status = "error: view name cannot be empty".to_string();
                return Ok(());
            }
            if state
                .views
                .iter()
                .any(|other| other.id != view.id && other.name == name)
            {
                state.status = "error: a view with that name already exists".to_string();
                return Ok(());
            }
            view.name = name;
            (table_id, view)
        };
        let expected = self.bump(Guard::Rename);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.set_view(&view).await?;
            guard.flush().await?;
            reload_views(&*guard, table_id).await
        }
        .await;

        match result {
            Ok((views, _)) => self.try_apply(Guard::Rename, expected, |state| {
                if state.table_id != Some(table_id) {
                    return;
                }
                state.views = views;
                state.renaming_view = false;
                state.view_rename_draft.clear();
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Rename, expected, error),
        }
        Ok(())
    }

    pub fn begin_rename(&self) {
        self.bump(Guard::Rename);
        let mut state = self.state_mut();
        if state.table_id.is_none() {
            return;
        }
        state.renaming = true;
        state.renaming_view = false;
        state.view_rename_draft.clear();
        state.rename_draft = state.active_table_name().to_string();
        state.editing = false;
        state.draft.clear();
    }

    pub fn push_rename_char(&self, character: char) {
        self.state_mut().rename_draft.push(character);
    }

    pub fn pop_rename_char(&self) {
        self.state_mut().rename_draft.pop();
    }

    pub fn cancel_rename(&self) {
        self.bump(Guard::Rename);
        let mut state = self.state_mut();
        state.renaming = false;
        state.rename_draft.clear();
        state.status = "ready".to_string();
    }

    pub fn begin_tag_filter(&self) {
        let mut state = self.state_mut();
        state.tag_filter_editing = true;
        state.status = "ready".to_string();
    }

    pub fn push_tag_filter_char(&self, ch: char) {
        let mut state = self.state_mut();
        state.tag_filter_editing = true;
        state.tag_filter_draft.push(ch);
    }

    pub fn set_tag_filter_draft(&self, text: impl Into<String>) {
        let mut state = self.state_mut();
        state.tag_filter_editing = true;
        state.tag_filter_draft = text.into();
    }

    pub fn pop_tag_filter_char(&self) {
        let mut state = self.state_mut();
        state.tag_filter_draft.pop();
    }

    pub fn cancel_tag_filter(&self) {
        let mut state = self.state_mut();
        state.tag_filter_editing = false;
        state.tag_filter_draft.clear();
        state.status = "ready".to_string();
    }

    pub async fn commit_rename(&self) -> Result<()> {
        let (id, name) = {
            let mut state = self.state_mut();
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let name = state.rename_draft.trim().to_string();
            if TableName::validate(&name).is_err() {
                state.status = "error: table name cannot be empty".to_string();
                return Ok(());
            }
            if is_reserved_table_name(&name) {
                state.status = "error: that name is reserved".to_string();
                return Ok(());
            }
            (id, name)
        };
        let expected = self.bump(Guard::Rename);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.rename_table(id, name).await?;
            guard.flush().await?;
            Ok(user_tables(guard.list_tables().await?))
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
        {
            let mut state = self.state_mut();
            if state.table_id.is_none() || state.column_field_ids.get(column as usize).is_none() {
                return;
            }
            state.pending_delete = None;
            state.pending_column_delete = None;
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
                name: name.into_owned(),
                kind_index,
            });
            if state.status.starts_with("error:") {
                state.status = "ready".to_string();
            }
        }
        // Invalidate any in-flight cell edit so it cannot apply under the open editor.
        self.bump(Guard::Data);
    }

    pub fn set_column_editor_name(&self, text: impl Into<String>) {
        if let Some(editor) = self.state_mut().column_editor.as_mut() {
            editor.name = text.into();
        }
    }

    /// Replace the cell edit draft wholesale. For shells whose native text
    /// field syncs whole strings (IME-backed fields) instead of driving the
    /// char-level edit API keystroke by keystroke; call `start_edit` first
    /// when the editor should open on the selected cell.
    pub fn set_edit_draft(&self, text: impl Into<String>) {
        self.state_mut().draft = text.into();
    }

    /// Replace the table rename draft wholesale (whole-string field sync, as
    /// with `set_edit_draft`); call `begin_rename` first.
    pub fn set_rename_draft(&self, text: impl Into<String>) {
        self.state_mut().rename_draft = text.into();
    }

    /// Replace the view rename draft wholesale (whole-string field sync); call
    /// `begin_view_rename` first.
    pub fn set_view_rename_draft(&self, text: impl Into<String>) {
        self.state_mut().view_rename_draft = text.into();
    }

    pub fn push_column_editor_char(&self, character: char) {
        if let Some(editor) = self.state_mut().column_editor.as_mut() {
            editor.name.push(character);
        }
    }

    pub fn pop_column_editor_char(&self) {
        if let Some(editor) = self.state_mut().column_editor.as_mut() {
            editor.name.pop();
        }
    }

    /// Move the type dropdown by `delta`, wrapping around the available kinds.
    pub fn cycle_column_editor_kind(&self, delta: i32) {
        if let Some(editor) = self.state_mut().column_editor.as_mut() {
            let length = ColumnKind::OPTIONS.len() as i32;
            editor.kind_index = (editor.kind_index as i32 + delta).rem_euclid(length) as usize;
        }
    }

    /// Select a dropdown entry by index, ignoring out-of-range clicks.
    pub fn select_column_editor_kind(&self, index: usize) {
        if index >= ColumnKind::OPTIONS.len() {
            return;
        }
        if let Some(editor) = self.state_mut().column_editor.as_mut() {
            editor.kind_index = index;
        }
    }

    pub fn cancel_column_editor(&self) {
        let was_open = self.state_mut().column_editor.take().is_some();
        if !was_open {
            return;
        }
        self.bump(Guard::Data);
        let mut state = self.state_mut();
        if state.status.starts_with("error:") {
            state.status = "ready".to_string();
        }
    }

    /// Commit both the heading name and the manually chosen type. Invalid input stays in the
    /// editor with an error status so it can be corrected or cancelled.
    pub async fn commit_column_editor(&self) -> Result<()> {
        let (editor, name, id, field_id, rows) = {
            let mut state = self.state_mut();
            let Some(editor) = state.column_editor.clone() else {
                return Ok(());
            };
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let Some(field_id) = state.column_field_ids.get(editor.column as usize).copied() else {
                return Ok(());
            };
            let name = match FieldInfo::validate_name(&editor.name) {
                Ok(name) => name,
                Err(error) => {
                    state.status = error_status(&error);
                    return Ok(());
                }
            };
            (editor, name, id, field_id, state.cells.len() as u32)
        };
        let schema = ColumnSchema::manual(editor.kind());
        let expected = self.bump(Guard::Data);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            let values = column_values(&*guard, id, editor.column, rows).await?;
            // Convert cells that can convert; leave invalid + blank; report.
            let mut invalid_count = 0usize;
            for (row_ix, value) in values.iter().enumerate() {
                if is_blank(value.as_ref()) {
                    continue;
                }
                match parse_for(schema.kind, &value.to_text()) {
                    Ok(converted) => {
                        guard
                            .set_cell(
                                id,
                                &Pos {
                                    column: Index::new(editor.column),
                                    row: Index::new(row_ix as u32),
                                },
                                converted,
                            )
                            .await?;
                    }
                    Err(_) => invalid_count += 1,
                }
            }
            guard.rename_field(id, field_id, name).await?;
            guard.set_column_schema(id, field_id, schema).await?;
            guard.flush().await?;
            let (names, schemas) = current_column_metadata(&*guard, id).await?;
            Ok::<_, SheetahError>((names, schemas, invalid_count))
        }
        .await;

        match result {
            Ok((names, schemas, invalid_count)) => {
                self.try_apply(Guard::Data, expected, move |state| {
                    if state.table_id != Some(id) {
                        return;
                    }
                    state.column_names = names;
                    state.column_schemas = schemas;
                    state.column_editor = None;
                    state.status = if invalid_count == 0 {
                        "saved".to_string()
                    } else {
                        format!("saved; {invalid_count} invalid cell(s) to convert")
                    };
                })
            }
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
        let mut state = self.state_mut();
        state.pending_delete = state.table_id;
        state.pending_column_delete = None;
    }

    pub fn cancel_delete(&self) {
        self.state_mut().pending_delete = None;
    }

    pub async fn confirm_delete(&self) -> Result<()> {
        let (id, active_id) = {
            let mut state = self.state_mut();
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
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.remove_table(id).await?;
            let stored = guard.list_tables().await?;
            let mut tables = user_tables(stored.clone());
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
                    let id = next_table_id(&stored);
                    guard.insert(id, new_table("Sheet1", 4, 4)?).await?;
                    tables = user_tables(guard.list_tables().await?);
                    id
                }
            };
            guard.flush().await?;
            guard.set_active_table(Some(next_id)).await?;
            let loaded = load_table(&mut *guard, next_id).await?;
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
        let mut state = self.state_mut();
        if state.table_id.is_none() {
            return;
        }
        state.editing = true;
        // A formula cell edits its stored text; every other cell edits its displayed value.
        let pos = (
            state.selected.column.raw(),
            state.stored_row(state.selected.row.raw()),
        );
        state.draft = state
            .formulas
            .get(&pos)
            .cloned()
            .unwrap_or_else(|| state.current_cell().to_string());
    }

    pub fn push_edit_char(&self, character: char) {
        self.state_mut().draft.push(character);
    }

    pub fn pop_edit_char(&self) {
        self.state_mut().draft.pop();
    }

    pub fn cancel_edit(&self) {
        if !self.state_mut().editing {
            return;
        }
        // Invalidate any in-flight commit so it cannot reapply after the user discards the draft.
        self.bump(Guard::Data);
        let mut state = self.state_mut();
        state.editing = false;
        state.draft.clear();
        if state.status.starts_with("error:") {
            state.status = "ready".to_string();
        }
    }

    pub fn move_selection(&self, column_delta: i32, row_delta: i32) {
        let mut state = self.state_mut();
        let columns = state.cells.first().map_or(0, Vec::len) as i32;
        // Rows clamp to the visible rows, not the stored ones: a filter can hide rows the
        // selection must not move into.
        let rows = state.row_order.len() as i32;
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
        let (id, pos, stored_row, text, schema, rows) = {
            let state = self.state_mut();
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let pos = state.selected;
            (
                id,
                pos,
                state.stored_row(pos.row.raw()),
                state.draft.clone(),
                state.column_schema(pos.column.raw()),
                state.cells.len() as u32,
            )
        };
        let Some(schema) = schema else {
            return Ok(());
        };
        let stored_pos = Pos {
            column: pos.column,
            row: Index::new(stored_row),
        };
        let expected = self.bump(Guard::Data);

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            // A `=`-leading draft is a formula, detected before column-kind validation: the
            // result is validated under the column kind exactly like a normal value, and the
            // stored TEXT is the formula itself. Formula evaluation reads the stored grid
            // through the backend, so it always needs the column fetched.
            let is_formula = text.starts_with('=');
            let needs_column = is_formula
                || (!text.is_empty()
                    && schema.source != SchemaSource::Manual
                    && matches!(schema.kind, ColumnKind::Text | ColumnKind::Number(_)));
            let column = if needs_column {
                column_values(&*guard, id, pos.column.raw(), rows).await?
            } else {
                Vec::new()
            };
            let value = if is_formula {
                formula_for_edit(&*guard, id, schema, &text, &column).await?
            } else {
                value_for_edit(schema, &text, &column)?
            };
            let display = value.to_text();
            guard.set_cell(id, &stored_pos, value).await?;
            // Recalculate every formula cell after the commit, in dependency order.
            let report = recalculate(&mut *guard, id).await?;
            guard.flush().await?;
            let schemas = current_column_schemas(&*guard, id).await?;
            Ok::<_, SheetahError>((display, report, schemas))
        }
        .await;

        match result {
            Ok((display, report, schemas)) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                if let Some(cell) = state
                    .cells
                    .get_mut(stored_row as usize)
                    .and_then(|row| row.get_mut(pos.column.raw() as usize))
                {
                    *cell = display;
                }
                state.cells_version += 1;
                // Formula cells — the edit and every dependent — take their display from the
                // recalculation pass.
                apply_recalculation(state, &report);
                state.column_schemas = schemas;
                // The edited value may have moved the row within the active sort, or hidden it
                // under the active filters; keep the selection on it, clamping into view.
                recompute_row_order(state);
                if let Some(display) = state.row_order.iter().position(|row| *row == stored_row) {
                    state.selected.row = Index::new(display as u32);
                }
                let display = state
                    .row_order
                    .iter()
                    .position(|row| *row == stored_row)
                    .unwrap_or(state.row_order.len().saturating_sub(1));
                state.selected.row = Index::new(display as u32);
                state.status = match report.error.as_deref() {
                    // The edit itself was saved; a dependent formula now shows its own error.
                    Some(detail) => error_marker(detail),
                    None => "saved".to_string(),
                };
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

    /// Append an empty row at the bottom of the active table.
    pub async fn add_row(&self) -> Result<()> {
        let row_index = {
            let state = self.state_mut();
            if state.table_id.is_none() {
                return Ok(());
            }
            state.cells.len() as u32
        };
        self.grow_row(row_index).await
    }

    /// Insert an empty row at the selected display position, shifting the selected row and every
    /// stored row after it down. The selection keeps its display position, which now shows the new
    /// row; under an active sort the new row still finds its own display place.
    pub async fn insert_row_at(&self) -> Result<()> {
        let row_index = {
            let state = self.state_mut();
            if state.table_id.is_none() {
                return Ok(());
            }
            state.stored_row(state.selected.row.raw())
        };
        self.grow_row(row_index).await
    }

    /// Shared append/insert row path: the backend row lands at stored position `row_index` and the
    /// display state follows.
    async fn grow_row(&self, row_index: u32) -> Result<()> {
        let (id, field_id, columns) = {
            let mut state = self.state_mut();
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let field_id = take_field_id(&mut state);
            (id, field_id, state.cells.first().map_or(0, Vec::len))
        };
        let expected = self.bump(Guard::Data);
        let row: Values = (0..columns)
            .map(|_| Box::new(crate::value::Blank) as Box<dyn Value>)
            .collect();

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard
                .add_row(id, field_id, Index::new(row_index), row)
                .await?;
            // Ranges clamp to the grid extent, so growth can change what a formula reads.
            let report = recalculate(&mut *guard, id).await?;
            guard.flush().await?;
            let schemas = current_column_schemas(&*guard, id).await?;
            Ok::<_, SheetahError>((report, schemas))
        }
        .await;

        match result {
            Ok((report, schemas)) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                let target = (row_index as usize).min(state.cells.len());
                state.cells.insert(target, vec![String::new(); columns]);
                state.cells_version += 1;
                apply_recalculation(state, &report);
                recompute_row_order(state);
                state.column_schemas = schemas;
                state.status = match report.error.as_deref() {
                    Some(detail) => error_marker(detail),
                    None => "saved".to_string(),
                };
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Delete the row at the selected display position. Every stored row after it shifts up, the
    /// display order is recomputed so an active sort still tracks the same content, and the
    /// selection clamps to the smaller grid. Rows delete directly: only column deletion is
    /// destructive enough to need a confirmation.
    pub async fn delete_row(&self) -> Result<()> {
        let (id, stored_row) = {
            let state = self.state_mut();
            let Some(id) = state.table_id else {
                return Ok(());
            };
            if state.cells.is_empty() {
                return Ok(());
            }
            (id, state.stored_row(state.selected.row.raw()))
        };
        let expected = self.bump(Guard::Data);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.remove_row(id, Index::new(stored_row)).await?;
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
                if (stored_row as usize) < state.cells.len() {
                    state.cells.remove(stored_row as usize);
                }
                recompute_row_order(state);
                let rows = state.cells.len() as u32;
                state.selected.row =
                    Index::new(state.selected.row.raw().min(rows.saturating_sub(1)));
                state.column_schemas = schemas;
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Append an empty column at the right edge of the active table.
    pub async fn add_column(&self) -> Result<()> {
        let column_index = {
            let state = self.state_mut();
            if state.table_id.is_none() {
                return Ok(());
            }
            state.cells.first().map_or(0, Vec::len) as u32
        };
        self.grow_column(column_index).await
    }

    /// Insert an empty column at the selected display column, shifting the selected column and
    /// every column after it right. The selection keeps its position, which now shows the new
    /// column.
    pub async fn insert_column_at(&self) -> Result<()> {
        let column_index = {
            let state = self.state_mut();
            if state.table_id.is_none() {
                return Ok(());
            }
            state.selected.column.raw()
        };
        self.grow_column(column_index).await
    }

    /// Shared append/insert column path: the backend column lands at position `column_index` and
    /// the display state follows. Column metadata is re-read from the backend so unnamed columns
    /// keep positional spreadsheet labels, exactly as a reload would assign them.
    async fn grow_column(&self, column_index: u32) -> Result<()> {
        let (id, field_id, rows) = {
            let mut state = self.state_mut();
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let field_id = take_field_id(&mut state);
            (id, field_id, state.cells.len())
        };
        let expected = self.bump(Guard::Data);
        let column: Values = (0..rows)
            .map(|_| Box::new(crate::value::Blank) as Box<dyn Value>)
            .collect();

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard
                .add_column(id, field_id, Index::new(column_index), column)
                .await?;
            guard.flush().await?;
            let metadata = column_metadata(guard.get(&id).await?);
            Ok::<_, SheetahError>(metadata)
        }
        .await;

        match result {
            Ok((field_ids, names, schemas)) => self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                let target = (column_index as usize).min(state.cells.first().map_or(0, Vec::len));
                for cells in &mut state.cells {
                    cells.insert(target, String::new());
                }
                state.cells_version += 1;
                state.column_field_ids = field_ids;
                state.column_names = names;
                state.column_schemas = schemas;
                remap_sort_column(state);
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Request confirmation to delete the selected column. Until the request is confirmed or
    /// cancelled, the shared input mode is `ConfirmColumnDelete` and every frontend routes its
    /// confirm/cancel keys to [`Self::confirm_delete_column`] / [`Self::cancel_delete_column`].
    pub fn request_delete_column(&self) {
        let mut state = self.state_mut();
        state.pending_delete = None;
        if let Some(field_id) = state
            .column_field_ids
            .get(state.selected.column.raw() as usize)
            .copied()
        {
            state.pending_column_delete = Some(field_id);
        }
    }

    pub fn cancel_delete_column(&self) {
        self.state_mut().pending_column_delete = None;
    }

    /// Delete the confirmed column: its grid column, field metadata and schema, dimension entry,
    /// and any stored view sort entries referencing it. A field the state no longer knows about
    /// (for example after a switch to another table) is silently dismissed.
    pub async fn confirm_delete_column(&self) -> Result<()> {
        let (id, field_id, position) = {
            let mut state = self.state_mut();
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let Some(field_id) = state.pending_column_delete else {
                return Ok(());
            };
            state.pending_column_delete = None;
            let position = state
                .column_field_ids
                .iter()
                .position(|existing| *existing == field_id)
                .map(|position| position as u32);
            (id, field_id, position)
        };
        let expected = self.bump(Guard::Data);
        let Some(position) = position else {
            return Ok(());
        };
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard.remove_column(id, field_id).await?;
            guard.flush().await?;
            let metadata = column_metadata(guard.get(&id).await?);
            let views = guard.list_views(id).await?;
            Ok::<_, SheetahError>((metadata, views))
        }
        .await;

        match result {
            Ok(((field_ids, names, schemas), views)) => {
                self.try_apply(Guard::Data, expected, |state| {
                    if state.table_id != Some(id) {
                        return;
                    }
                    let target = (position as usize).min(
                        state
                            .cells
                            .first()
                            .map_or(0, |cells| cells.len().saturating_sub(1)),
                    );
                    for cells in &mut state.cells {
                        if target < cells.len() {
                            cells.remove(target);
                        }
                    }
                    state.column_field_ids = field_ids;
                    state.column_names = names;
                    state.column_schemas = schemas;
                    // The backend already dropped the field's stored view entries; the display
                    // sort and filters are restored from the refreshed views like a load would.
                    state.views = views;
                    state.sort = state
                        .active_view_definition()
                        .and_then(|view| restored_sort(view, &state.column_field_ids));
                    state.filters = state
                        .active_view_definition()
                        .map(|view| restored_filters(view, &state.column_field_ids))
                        .unwrap_or_default();
                    recompute_row_order(state);
                    let columns = state.cells.first().map_or(0, Vec::len) as u32;
                    state.selected.column =
                        Index::new(state.selected.column.raw().min(columns.saturating_sub(1)));
                    state.status = "saved".to_string();
                })
            }
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Move the column at display position `from` to `to`, shifting the columns in between. Cell
    /// data travels with the column and stored field ids are never rekeyed; the display sort keeps
    /// tracking the same field at its new position, and the selection follows the moved column.
    pub async fn move_column(&self, from: u32, to: u32) -> Result<()> {
        let id = {
            let state = self.state_mut();
            let Some(id) = state.table_id else {
                return Ok(());
            };
            id
        };
        let expected = self.bump(Guard::Data);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            guard
                .move_column(id, Index::new(from), Index::new(to))
                .await?;
            guard.flush().await?;
            let metadata = column_metadata(guard.get(&id).await?);
            Ok::<_, SheetahError>(metadata)
        }
        .await;

        match result {
            Ok((field_ids, names, schemas)) => {
                self.try_apply(Guard::Data, expected, |state| {
                    if state.table_id != Some(id) {
                        return;
                    }
                    let columns = state.cells.first().map_or(0, Vec::len);
                    let source = (from as usize).min(columns);
                    let target = (to as usize).min(columns.saturating_sub(1));
                    for cells in &mut state.cells {
                        if source < cells.len() && target < cells.len() {
                            let moved = cells.remove(source);
                            cells.insert(target, moved);
                        }
                    }
                    state.column_field_ids = field_ids;
                    state.column_names = names;
                    state.column_schemas = schemas;
                    remap_sort_column(state);
                    // The selection follows the moved column, or shifts with the columns it
                    // crossed.
                    let selected = state.selected.column.raw();
                    let (source, target) = (source as u32, target as u32);
                    let moved_to = if selected == source {
                        target
                    } else if source < selected && selected <= target {
                        selected - 1
                    } else if target <= selected && selected < source {
                        selected + 1
                    } else {
                        selected
                    };
                    state.selected.column = Index::new(moved_to);
                    state.status = "saved".to_string();
                })
            }
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Set a column's effective schema. Existing values must parse under the requested kind; the
    /// override is then stored as `Manual` so inference cannot replace it.
    pub async fn set_column_schema(&self, column: u32, schema: ColumnSchema) -> Result<()> {
        let (id, field_id, rows) = {
            let state = self.state_mut();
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
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            // Convert valid cells; leave invalid cells + report; blank ok.
            // Checks + conversion happen under the same lock as the schema
            // change, so a concurrent edit cannot slip past it.
            let values = column_values(&*guard, id, column, rows).await?;
            let mut invalid_count = 0usize;
            for (row_ix, value) in values.iter().enumerate() {
                if is_blank(value.as_ref()) {
                    continue;
                }
                match parse_for(schema.kind, &value.to_text()) {
                    Ok(converted) => {
                        guard
                            .set_cell(
                                id,
                                &Pos {
                                    column: Index::new(column),
                                    row: Index::new(row_ix as u32),
                                },
                                converted,
                            )
                            .await?;
                    }
                    Err(_) => invalid_count += 1,
                }
            }
            guard.set_column_schema(id, field_id, schema).await?;
            guard.flush().await?;
            let schemas = current_column_schemas(&*guard, id).await?;
            Ok::<_, SheetahError>((schemas, invalid_count))
        }
        .await;

        match result {
            Ok((schemas, invalid_count)) => self.try_apply(Guard::Data, expected, move |state| {
                if state.table_id != Some(id) {
                    return;
                }
                state.column_schemas = schemas;
                state.status = if invalid_count == 0 {
                    "saved".to_string()
                } else {
                    format!("saved; {invalid_count} invalid cell(s) to convert")
                };
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    pub async fn apply_tag_filter(&self) -> Result<()> {
        let expected = self.bump(Guard::Data);
        let draft = self.state_mut().tag_filter_draft.clone();
        let Some(tag) = parse_tag_query(&draft) else {
            let mut state = self.state_mut();
            state.status = "error: enter a tag like #sales".to_string();
            return Ok(());
        };
        self.set_status("loading");
        let backend = self.backend().await;
        let result = async move {
            let guard = backend.read().await;
            let items = guard.items_with_tag(&tag).await?;
            let tables = user_tables(guard.list_tables().await?);
            Ok::<_, SheetahError>((tag, items, tables))
        }
        .await;
        match result {
            Ok((tag, items, tables)) => {
                self.try_apply(Guard::Data, expected, |state| {
                    state.tag_filter = Some(tag);
                    state.tag_filter_editing = false;
                    state.tag_filter_draft =
                        format!("#{}", state.tag_filter.as_deref().unwrap_or(""));
                    state.tag_results = tag_results_from_items(&items, &tables);
                    state.status = "ready".to_string();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(Guard::Data, expected, error);
                Ok(())
            }
        }
    }

    pub async fn clear_tag_filter(&self) -> Result<()> {
        self.bump(Guard::Data);
        let mut state = self.state_mut();
        state.tag_filter = None;
        state.tag_filter_editing = false;
        state.tag_filter_draft.clear();
        state.tag_results.clear();
        state.status = "ready".to_string();
        Ok(())
    }

    pub async fn set_table_tags(&self, table_id: TableId, tags: Vec<String>) -> Result<()> {
        let backend = self.backend().await;
        let state = Arc::clone(&self.state);
        self.set_status("loading");
        let result = async move {
            let mut guard = backend.write().await;
            guard.set_tags(TaggedItem::Table(table_id), tags).await?;
            guard.flush().await?;
            let table_tags = guard.tags_for(TaggedItem::Table(table_id)).await?;
            let available = available_tags_from_summaries(&guard.list_tags().await?);
            let active = state.lock().expect("session state lock").table_id;
            Ok::<_, SheetahError>((table_tags, available, active))
        }
        .await;
        match result {
            Ok((table_tags, available, active)) => {
                let mut state = self.state_mut();
                state.available_tags = available;
                if active == Some(table_id) {
                    state.selected_table_tags = table_tags;
                }
                state.status = "ready".to_string();
                Ok(())
            }
            Err(error) => {
                self.set_status(error_status(&error));
                Err(error)
            }
        }
    }

    pub async fn save(&self) -> Result<()> {
        let expected = self.bump(Guard::Data);
        self.set_status("loading");
        let result = async {
            self.backend().await.write().await.flush().await?;
            Ok::<_, SheetahError>(())
        }
        .await;
        match result {
            Ok(()) => self.try_apply(Guard::Data, expected, |state| {
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Start typing a path to import a CSV file from. Any open editor or draft is discarded.
    pub fn begin_import_csv(&self) {
        self.begin_path_prompt(PathPrompt::ImportCsv);
    }

    /// Start typing a path to export the active table to as CSV. Any open editor or draft is
    /// discarded.
    pub fn begin_export_csv(&self) {
        self.begin_path_prompt(PathPrompt::ExportCsv);
    }

    fn begin_path_prompt(&self, kind: PathPrompt) {
        let mut state = self.state_mut();
        if state.table_id.is_none() {
            return;
        }
        state.pending_delete = None;
        state.editing = false;
        state.draft.clear();
        state.renaming = false;
        state.rename_draft.clear();
        state.column_editor = None;
        state.path_prompt = Some(kind);
        state.path_draft.clear();
        if state.status.starts_with("error:") {
            state.status = "ready".to_string();
        }
    }

    pub fn push_path_char(&self, character: char) {
        self.state_mut().path_draft.push(character);
    }

    pub fn pop_path_char(&self) {
        self.state_mut().path_draft.pop();
    }

    /// Replace the path draft wholesale (native file dialogs sync back this
    /// way, mirroring `set_command_step_draft`).
    pub fn set_path_draft(&self, text: impl Into<String>) {
        self.state_mut().path_draft = text.into();
    }

    pub fn cancel_path_prompt(&self) {
        let mut state = self.state_mut();
        state.path_prompt = None;
        state.path_draft.clear();
        state.status = "ready".to_string();
    }

    /// Run the open path prompt: import or export the CSV file at the typed path. A blank path
    /// reports an error and keeps the prompt open for correction, like a blank rename.
    pub async fn commit_path_prompt(&self) -> Result<()> {
        let (kind, path) = {
            let mut state = self.state_mut();
            let Some(kind) = state.path_prompt else {
                return Ok(());
            };
            let path = state.path_draft.trim().to_string();
            if path.is_empty() {
                state.status = "error: enter a file path".to_string();
                return Ok(());
            }
            (kind, path)
        };
        match kind {
            PathPrompt::ImportCsv => self.import_csv(&path).await,
            PathPrompt::ExportCsv => self.export_csv(&path).await,
        }
    }

    /// Import a CSV file as a new table: parse the records, infer each column's kind from the
    /// parsed values, name the table after the file stem (de-duplicated against existing names),
    /// write the typed cells through the backend, and select the table. A parse failure reports
    /// an error and commits nothing.
    pub async fn import_csv(&self, path: impl AsRef<Path>) -> Result<()> {
        {
            let state = self.state_mut();
            if state.table_id.is_none() {
                return Ok(());
            }
        }
        let path = path.as_ref().to_path_buf();
        let expected = self.bump(Guard::All);
        self.set_status("loading");

        let result = async {
            // Parse and infer before touching the backend: a malformed file changes nothing.
            let text = std::fs::read_to_string(&path)
                .map_err(|error| csv_io_error("read", &path, error))?;
            let records = crate::csv::parse(&text)?;
            if records.is_empty() {
                return Err(csv_error(format!("no records in {}", path.display())));
            }
            let rows = records.len() as u32;
            let columns = records[0].len() as u32;
            let values = typed_values(&records)?;

            let backend = self.backend().await;
            let mut guard = backend.write().await;
            let stored = guard.list_tables().await?;
            let tables = user_tables(stored.clone());
            let name = imported_table_name(&path, &tables)?;
            let id = next_table_id(&stored);
            guard
                .insert(id, new_table(&name, columns as usize, rows as usize)?)
                .await?;
            guard
                .set_data(
                    id,
                    &Pos::default(),
                    Values2D::new(Index::new(columns), Index::new(rows), values)?,
                )
                .await?;
            guard.flush().await?;
            guard.set_active_table(Some(id)).await?;
            let loaded = load_table(&mut *guard, id).await?;
            let tables = user_tables(guard.list_tables().await?);
            let selected_table_tags = guard.tags_for(TaggedItem::Table(id)).await?;
            let available_tags = available_tags_from_summaries(&guard.list_tags().await?);
            Ok::<_, SheetahError>((tables, loaded, selected_table_tags, available_tags))
        }
        .await;

        match result {
            Ok((tables, loaded, selected_table_tags, available_tags)) => {
                self.try_apply(Guard::All, expected, |state| {
                    apply_loaded(state, tables, loaded, "saved");
                    state.selected_table_tags = selected_table_tags;
                    state.available_tags = available_tags;
                })
            }
            Err(error) => self.apply_error(Guard::All, expected, error),
        }
        Ok(())
    }

    /// Write the active table's displayed values to `path` as RFC 4180 CSV text.
    pub async fn export_csv(&self, path: impl AsRef<Path>) -> Result<()> {
        let id = {
            let state = self.state_mut();
            let Some(id) = state.table_id else {
                return Ok(());
            };
            id
        };
        self.export_table_csv(id, path).await
    }

    /// Write one table's displayed values to `path` as RFC 4180 CSV text. This
    /// is the final action of the `table.export` multi-step flow, which lets
    /// the user export any table, not only the active one.
    pub async fn export_table_csv(&self, id: TableId, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref().to_path_buf();
        let expected = self.bump(Guard::Data);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let guard = backend.read().await;
            let records = guard.snapshot(&id).await?;
            let text = crate::csv::write(&records);
            std::fs::write(&path, text).map_err(|error| csv_io_error("write", &path, error))?;
            Ok::<_, SheetahError>(())
        }
        .await;

        match result {
            Ok(()) => self.try_apply(Guard::Data, expected, |state| {
                state.path_prompt = None;
                state.path_draft.clear();
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Open the command palette in Grid mode. Every other mode already owns input.
    pub fn begin_command_palette(&self) {
        let mut state = self.state_mut();
        if state.input_mode() != InputMode::Grid {
            return;
        }
        state.command_palette = Some(crate::command::CommandPalette::open(&state));
    }

    pub fn push_palette_char(&self, character: char) {
        let mut state = self.state_mut();
        let Some(palette) = state.command_palette.as_mut() else {
            return;
        };
        palette.query.push(character);
        refresh_command_palette(&mut state);
    }

    pub fn pop_palette_char(&self) {
        let mut state = self.state_mut();
        let Some(palette) = state.command_palette.as_mut() else {
            return;
        };
        palette.query.pop();
        refresh_command_palette(&mut state);
    }

    /// Replace the palette query wholesale (whole-string field sync for
    /// IME-backed palette fields) and re-rank the entries.
    pub fn set_palette_query(&self, text: impl Into<String>) {
        let text = text.into();
        let mut state = self.state_mut();
        if let Some(palette) = state.command_palette.as_mut() {
            palette.query = text;
        }
        refresh_command_palette(&mut state);
    }

    pub fn move_palette_selection(&self, delta: i32) {
        if let Some(palette) = self.state_mut().command_palette.as_mut() {
            palette.move_selection(delta);
        }
    }

    /// Highlight one palette row, ignoring out-of-range clicks.
    pub fn select_palette_entry(&self, index: usize) {
        let mut state = self.state_mut();
        if let Some(palette) = state.command_palette.as_mut()
            && index < palette.entries.len()
        {
            palette.selected = index;
        }
    }

    pub fn cancel_command_palette(&self) {
        self.state_mut().command_palette = None;
    }

    /// Start the multi-step flow registered under `id` in Grid mode (the mode
    /// a palette selection runs in, and the only mode that owns no draft).
    /// Unknown ids and flows with nothing to choose are no-ops.
    pub fn begin_multi_step(&self, id: &'static str) {
        let mut state = self.state_mut();
        if state.input_mode() != InputMode::Grid {
            return;
        }
        let Some(step) = crate::command::multi_step_flow(id, &state) else {
            return;
        };
        state.command_palette = None;
        state.command_step = Some(step);
    }

    pub fn push_command_step_char(&self, character: char) {
        let mut state = self.state_mut();
        if let Some(step) = state.command_step.as_mut() {
            step.draft.push(character);
            step.selected = 0;
        }
    }

    pub fn pop_command_step_char(&self) {
        let mut state = self.state_mut();
        if let Some(step) = state.command_step.as_mut() {
            step.draft.pop();
            step.selected = 0;
        }
    }

    /// Replace the step draft wholesale (touch frontends sync a text field
    /// this way, mirroring `push_palette_char` syncing).
    pub fn set_command_step_draft(&self, text: impl Into<String>) {
        let mut state = self.state_mut();
        if let Some(step) = state.command_step.as_mut() {
            step.draft = text.into();
            step.selected = 0;
        }
    }

    pub fn move_command_step_selection(&self, delta: i32) {
        if let Some(step) = self.state_mut().command_step.as_mut() {
            step.move_selection(delta);
        }
    }

    /// Highlight one filtered step option, ignoring out-of-range taps. Touch
    /// frontends pair this with a `Commit` dispatch to answer the step.
    pub fn select_command_step_option(&self, index: usize) {
        let mut state = self.state_mut();
        if let Some(step) = state.command_step.as_mut()
            && index < step.filtered_options().len()
        {
            step.selected = index;
        }
    }

    pub fn cancel_command_step(&self) {
        let mut state = self.state_mut();
        state.command_step = None;
        if state.status.starts_with("error:") {
            state.status = "ready".to_string();
        }
    }

    /// Answer the current step. A blank free-text answer reports an error and
    /// keeps the step open; otherwise the answer advances the flow, or runs
    /// its final action when no step remains.
    pub async fn commit_command_step(&self) -> Result<()> {
        let (step, snapshot) = {
            let state = self.state_mut();
            let Some(step) = state.command_step.clone() else {
                return Ok(());
            };
            (step, state.clone())
        };
        let Some(answer) = step.answer() else {
            if step.free_text {
                self.state_mut().status = "error: enter a value".to_string();
            }
            return Ok(());
        };
        if let Some(next) = crate::command::next_command_step(&step, answer.clone(), &snapshot) {
            self.state_mut().command_step = Some(next);
            return Ok(());
        }
        self.state_mut().command_step = None;
        let mut answers = step.answers.clone();
        answers.push(answer);
        let result = match step.flow_id {
            "table.new-named" => self.create_table_named(&answers[0]).await,
            "table.switch" => {
                let id = answers[0]
                    .parse::<u128>()
                    .map(TableId::new)
                    .unwrap_or_else(|_| TableId::new(0));
                self.select_table(id).await
            }
            "table.export" => {
                // Values encode `backend\u{1}table_id` (see the export flow
                // options); a bare id exports from the active backend.
                let (backend, raw_id) = match answers[0].split_once('\u{1}') {
                    Some((backend, raw_id)) => (backend.to_string(), raw_id),
                    None => (String::new(), answers[0].as_str()),
                };
                let id = raw_id
                    .parse::<u128>()
                    .map(TableId::new)
                    .unwrap_or_else(|_| TableId::new(0));
                self.export_table_from_backend(&backend, id, &answers[1])
                    .await
            }
            "table.search" => {
                self.search_cells(&answers[0]);
                Ok(())
            }
            "backend.switch" => self.switch_backend(&answers[0]).await,
            "workspace.switch" => {
                let dir = if answers.len() > 1 {
                    answers[1].clone()
                } else {
                    answers[0].clone()
                };
                self.switch_workspace(std::path::Path::new(&dir)).await
            }
            "workspace.create" => {
                let dir = answers[0].clone();
                self.switch_workspace(std::path::Path::new(&dir)).await
            }
            "backend.add" => {
                let kind = answers[0].clone();
                let name = answers[1].clone();
                let path = answers
                    .get(2)
                    .filter(|path| !path.trim().is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| crate::backend::default_backend_path(&kind, &name));
                match self.add_backend(&kind, &name, path).await {
                    Ok(()) => self.switch_backend(&name).await,
                    Err(error) => Err(error),
                }
            }
            "backend.remove" => match answers[1].as_str() {
                "destroy" => self.remove_backend(&answers[0], true).await,
                "keep" => self.remove_backend(&answers[0], false).await,
                _ => Ok(()),
            },
            "table.import" => {
                let backend = answers[0].clone();
                let path = answers[1].clone();
                match self.switch_backend_if_needed(&backend).await {
                    Ok(()) => self.import_csv(&path).await,
                    Err(error) => Err(error),
                }
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.state_mut().status = error_status(&error);
        }
        Ok(())
    }

    /// Switch to `backend` unless it is already active (or empty).
    async fn switch_backend_if_needed(&self, backend: &str) -> Result<()> {
        if backend.is_empty() || self.active_backend_name().as_deref() == Some(backend) {
            Ok(())
        } else {
            self.switch_backend(backend).await
        }
    }

    /// Search the active table's cells for `raw_query` (literal text, or a
    /// `/regex/`), through the maintained trigram index. Stores the hits in
    /// state, selects the first visible one, and reports the count in the
    /// status. An invalid regex reports an error and matches nothing.
    pub fn search_cells(&self, raw_query: &str) -> Vec<CellHit> {
        use crate::search_index::{TextSearchIndex, parse_search_query};
        let query = parse_search_query(raw_query);
        let (version, table_id, cells) = {
            let state = self.state_mut();
            (state.cells_version, state.table_id, state.cells.clone())
        };
        let mut cache = self.cell_index.lock().expect("cell index lock");
        if cache.0 != version || cache.1 != table_id {
            let mut index = TextSearchIndex::new();
            index.rebuild(cells.iter().enumerate().flat_map(|(row, values)| {
                values
                    .iter()
                    .enumerate()
                    .map(move |(column, text)| (((row as u64) << 32) | column as u64, text.clone()))
            }));
            *cache = (version, table_id, index);
        }
        let (hits, error) = match cache.2.find(&query) {
            Ok(ids) => (
                ids.iter()
                    .map(|id| CellHit {
                        column: (id & 0xffff_ffff) as u32,
                        row: (id >> 32) as u32,
                        text: cache.2.text(*id).unwrap_or_default().to_string(),
                    })
                    .collect::<Vec<_>>(),
                None,
            ),
            Err(error) => (Vec::new(), Some(error)),
        };
        drop(cache);

        let mut state = self.state_mut();
        // The table may have changed while the index rebuilt; only publish
        // hits for the version we searched.
        if state.cells_version != version || state.table_id != table_id {
            return hits;
        }
        state.cell_search_hits = hits.clone();
        if let Some(error) = &error {
            state.status = format!("error: invalid regex: {error}");
            return hits;
        }
        if hits.is_empty() {
            state.status = "search: no matches".to_string();
            return hits;
        }
        state.status = format!("search: {} match(es)", hits.len());
        for hit in &hits {
            if let Some(display_row) = state.row_order.iter().position(|row| *row == hit.row) {
                state.selected = Pos {
                    column: Index::new(hit.column),
                    row: Index::new(display_row as u32),
                };
                state.editing = false;
                state.draft.clear();
                break;
            }
        }
        hits
    }

    /// Capture the full restore point of `table_id` from the active backend:
    /// table metadata, typed cells over the full rect, stored views and the
    /// active view, tags, and the backend's active table id. `None` when the
    /// table cannot be read (missing, or a backend read failed), in which
    /// case the command runs without recording history.
    async fn capture_restore_point(&self, table_id: TableId) -> Option<RestorePoint> {
        let backend = self.backend().await;
        let guard = backend.read().await;
        capture_restore_point_from(&*guard, table_id).await.ok()
    }

    /// Capture the one-cell restore point for a cell commit at `pos`
    /// (stored coordinates): the cell's typed value plus table metadata.
    async fn capture_cell_edit(&self, table_id: TableId, pos: Pos) -> Option<CellEditCapture> {
        let backend = self.backend().await;
        let guard = backend.read().await;
        capture_cell_edit_from(&*guard, table_id, pos).await.ok()
    }

    /// Mirror stack emptiness into the render snapshot's `can_undo` /
    /// `can_redo` flags so palette contexts can gate on them.
    fn refresh_history_flags(&self) {
        let can_undo = !self.undo_stack.lock().expect("undo lock").is_empty();
        let can_redo = !self.redo_stack.lock().expect("redo lock").is_empty();
        let mut state = self.state_mut();
        state.can_undo = can_undo;
        state.can_redo = can_redo;
    }

    /// Record a freshly executed mutation: bounded push onto the undo stack,
    /// and any redo future is discarded, mirroring the notes editor's
    /// `push_undo`.
    fn record_history(&self, entry: HistoryEntry) {
        self.push_undo_entry(entry);
        self.redo_stack.lock().expect("redo lock").clear();
        self.refresh_history_flags();
    }

    /// Bounded push onto the undo stack without touching the redo stack
    /// (redo re-pushes its own fresh restore point this way).
    fn push_undo_entry(&self, entry: HistoryEntry) {
        let mut undo = self.undo_stack.lock().expect("undo lock");
        if undo.len() == HISTORY_LIMIT {
            undo.pop_front();
        }
        undo.push_back(entry);
        evict_to_byte_cap(&mut undo);
        drop(undo);
        self.refresh_history_flags();
    }

    /// Bounded push onto the redo stack without touching the undo stack.
    fn push_redo_entry(&self, entry: HistoryEntry) {
        let mut redo = self.redo_stack.lock().expect("redo lock");
        if redo.len() == HISTORY_LIMIT {
            redo.pop_front();
        }
        redo.push_back(entry);
        evict_to_byte_cap(&mut redo);
        drop(redo);
        self.refresh_history_flags();
    }

    fn clear_history(&self) {
        self.undo_stack.lock().expect("undo lock").clear();
        self.redo_stack.lock().expect("redo lock").clear();
        self.refresh_history_flags();
    }

    /// Whether `entry` was recorded on a different backend or workspace than
    /// the session is attached to now. Restore points are only meaningful in
    /// the backend (and workspace) they were captured from, so undo/redo
    /// refuse across a switch instead of writing one backend's table into
    /// another that happens to reuse its id.
    fn history_mismatch(&self, entry: &HistoryEntry) -> bool {
        let state = self.state_mut();
        (entry.backend_name.is_some()
            && state.selected_backend.is_some()
            && entry.backend_name != state.selected_backend)
            || entry.workspace_dir != state.workspace_dir
    }

    /// Restore one entry's saved table state in the backend and reload the
    /// session state from it. Mirrors the planned design: remove and
    /// re-insert the table, write the typed values back over the full rect,
    /// restore views, active view, tags, and active table id, flush, and
    /// reload. Table-creating commands instead remove the created table and
    /// reactivate the table that was active before them.
    async fn restore_history(&self, restore: &RestoreData) -> Result<ReloadedTable> {
        let backend = self.backend().await;
        let mut guard = backend.write().await;
        let active_target = match restore {
            RestoreData::Existing(point) => {
                if guard.get(&point.table_id).await.is_ok() {
                    guard.remove_table(point.table_id).await?;
                }
                guard.insert(point.table_id, point.table.clone()).await?;
                if point.columns.raw() > 0 && point.rows.raw() > 0 {
                    let values: Vec<Box<dyn Value>> = point
                        .values
                        .iter()
                        .map(|value| value.as_ref().cloned())
                        .collect();
                    guard
                        .set_data(
                            point.table_id,
                            &Pos::default(),
                            Values2D::new(point.columns, point.rows, values)?,
                        )
                        .await?;
                }
                // Re-inserting the table already dropped its stored views;
                // clear anything left behind explicitly, then restore the
                // captured definitions and active view.
                let stored_views = guard.list_views(point.table_id).await?;
                for view in &stored_views {
                    guard.remove_view(point.table_id, view.id).await?;
                }
                for view in &point.views {
                    guard.set_view(view).await?;
                }
                guard
                    .set_active_view(point.table_id, point.active_view)
                    .await?;
                guard
                    .set_tags(TaggedItem::Table(point.table_id), point.tags.clone())
                    .await?;
                guard.flush().await?;
                let tables = user_tables(guard.list_tables().await?);
                let target = point
                    .active_table
                    .filter(|id| tables.iter().any(|table| table.id == *id))
                    .unwrap_or(point.table_id);
                guard.set_active_table(Some(target)).await?;
                target
            }
            RestoreData::CellEdit {
                table_id,
                pos,
                before_value,
                before_table,
            } => {
                // One cell back, schemas the edit widened back with it,
                // dependents recalced (their caches follow the value).
                guard
                    .set_cell(*table_id, pos, before_value.as_ref().cloned())
                    .await?;
                let current = guard.get(table_id).await?.clone();
                for field in current.shape.fields() {
                    if let Some(before) = before_table.shape.field(*field.id())
                        && before.schema() != field.schema()
                    {
                        guard
                            .set_column_schema(*table_id, *field.id(), before.schema())
                            .await?;
                    }
                }
                recalculate(&mut *guard, *table_id).await?;
                guard.flush().await?;
                *table_id
            }
            RestoreData::Created {
                created_id,
                active_before,
            } => {
                if let Some(created) = created_id
                    && guard.get(created).await.is_ok()
                {
                    guard.remove_table(*created).await?;
                }
                guard.flush().await?;
                let stored = guard.list_tables().await?;
                let tables = user_tables(stored.clone());
                let target = match active_before
                    .filter(|id| tables.iter().any(|table| table.id == *id))
                    .or_else(|| tables.first().map(|table| table.id))
                {
                    Some(id) => id,
                    None => {
                        let id = next_table_id(&stored);
                        guard.insert(id, seed_table()?).await?;
                        guard.flush().await?;
                        id
                    }
                };
                guard.set_active_table(Some(target)).await?;
                target
            }
        };
        let loaded = load_table(&mut *guard, active_target).await?;
        let tables = guard.list_tables().await?;
        let selected_table_tags = guard.tags_for(TaggedItem::Table(active_target)).await?;
        let available_tags = available_tags_from_summaries(&guard.list_tags().await?);
        Ok(ReloadedTable {
            tables,
            loaded,
            selected_table_tags,
            available_tags,
        })
    }

    /// Undo the last recorded mutation. Called only through
    /// `Command::Undo` dispatch. An empty history is a no-op status; history
    /// recorded on another backend or workspace is refused and cleared.
    async fn undo(&self) -> Result<()> {
        let entry = self.undo_stack.lock().expect("undo lock").pop_back();
        let Some(entry) = entry else {
            self.set_status("nothing to undo");
            self.refresh_history_flags();
            return Ok(());
        };
        if self.history_mismatch(&entry) {
            self.clear_history();
            self.set_status("error: cannot undo after switching backend");
            return Ok(());
        }
        let Some(restore) = entry.restore.clone() else {
            self.set_status("nothing to undo");
            self.refresh_history_flags();
            return Ok(());
        };
        let expected = self.bump(Guard::All);
        match self.restore_history(&restore).await {
            Ok(reloaded) => {
                self.push_redo_entry(HistoryEntry {
                    command: entry.command.clone(),
                    replay: entry.replay.clone(),
                    target: entry.target,
                    restore: None,
                    restore_bytes: 0,
                    backend_name: entry.backend_name.clone(),
                    workspace_dir: entry.workspace_dir.clone(),
                });
                self.try_apply(Guard::All, expected, |state| {
                    apply_loaded(state, reloaded.tables, reloaded.loaded, "undone");
                    state.selected_table_tags = reloaded.selected_table_tags;
                    state.available_tags = reloaded.available_tags;
                });
                self.refresh_history_flags();
                Ok(())
            }
            Err(error) => {
                // The restore did not complete; keep the entry so undo can
                // be retried once the backend is healthy again.
                self.push_undo_entry(entry);
                self.apply_error(Guard::All, expected, error);
                Ok(())
            }
        }
    }

    /// Redo the last undone mutation by re-running it. Called only through
    /// `Command::Redo` dispatch. A fresh restore point is captured before
    /// the re-run and becomes the new undo entry on success, so the redo
    /// itself is undoable.
    async fn redo(&self) -> Result<()> {
        let entry = self.redo_stack.lock().expect("redo lock").pop_back();
        let Some(entry) = entry else {
            self.set_status("nothing to redo");
            self.refresh_history_flags();
            return Ok(());
        };
        if self.history_mismatch(&entry) {
            self.clear_history();
            self.set_status("error: cannot redo after switching backend");
            return Ok(());
        }
        let (fresh_restore, select_first) = match entry.target {
            HistoryTarget::Existing(id) => {
                // Cell-edit redos recapture a one-cell delta, like the
                // original recording; everything else stays wholesale.
                let cell_pos = match &entry.replay {
                    ReplayAction::CommitEdit {
                        column, stored_row, ..
                    } => Some(Pos {
                        column: Index::new(*column),
                        row: Index::new(*stored_row),
                    }),
                    _ => None,
                };
                let captured = match cell_pos {
                    Some(pos) => self
                        .capture_cell_edit(id, pos)
                        .await
                        .map(CellEditCapture::into_restore),
                    None => self
                        .capture_restore_point(id)
                        .await
                        .map(|point| RestoreData::Existing(Box::new(point))),
                };
                match captured {
                    Some(restore) => (restore, Some(id)),
                    None => {
                        self.push_redo_entry(entry);
                        self.set_status("error: cannot redo: table no longer exists");
                        return Ok(());
                    }
                }
            }
            HistoryTarget::Created => {
                let active_before = self.state_mut().table_id;
                (
                    RestoreData::Created {
                        created_id: None,
                        active_before,
                    },
                    None,
                )
            }
        };
        if let Some(id) = select_first
            && self.state_mut().table_id != Some(id)
        {
            self.select_table(id).await?;
        }
        let replay_result = self.apply_replay(&entry.replay).await;
        // Consuming `fresh_restore` moves the capture into the redo entry
        // instead of cloning every boxed cell again.
        let success_restore = match (fresh_restore, &replay_result) {
            (_, Err(_)) => None,
            (RestoreData::Existing(before), Ok(())) => {
                match self.capture_restore_point(before.table_id).await {
                    Some(after) if !before.same_table_content(&after) => {
                        Some(RestoreData::Existing(before))
                    }
                    None if matches!(entry.replay, ReplayAction::ConfirmDeleteTable { .. }) => {
                        Some(RestoreData::Existing(before))
                    }
                    _ => None,
                }
            }
            (
                RestoreData::CellEdit {
                    table_id,
                    pos,
                    before_value,
                    before_table,
                },
                Ok(()),
            ) => {
                let before = CellEditCapture {
                    table_id,
                    pos,
                    value: before_value,
                    table: before_table,
                };
                match self.capture_cell_edit(table_id, pos).await {
                    Some(after) if !before.same_as(&after) => Some(before.into_restore()),
                    _ => None,
                }
            }
            (RestoreData::Created { active_before, .. }, Ok(())) => {
                let state = self.state_mut();
                state
                    .table_id
                    .filter(|id| {
                        Some(*id) != active_before
                            && state.tables.iter().any(|table| table.id == *id)
                    })
                    .map(|created_id| RestoreData::Created {
                        created_id: Some(created_id),
                        active_before,
                    })
            }
        };
        match (replay_result, success_restore) {
            (Ok(()), Some(restore)) => {
                let target = match &restore {
                    RestoreData::Existing(point) => HistoryTarget::Existing(point.table_id),
                    RestoreData::CellEdit { table_id, .. } => HistoryTarget::Existing(*table_id),
                    RestoreData::Created { .. } => HistoryTarget::Created,
                };
                let restore_bytes = restore_estimate(&restore);
                let (backend_name, workspace_dir) = {
                    let state = self.state_mut();
                    (state.selected_backend.clone(), state.workspace_dir.clone())
                };
                self.push_undo_entry(HistoryEntry {
                    command: entry.command.clone(),
                    replay: entry.replay.clone(),
                    target,
                    restore: Some(restore),
                    restore_bytes,
                    backend_name,
                    workspace_dir,
                });
                self.set_status("redone");
                Ok(())
            }
            (Err(error), _) => {
                self.push_redo_entry(entry);
                let status = error_status(&error);
                self.set_status(status);
                Ok(())
            }
            (Ok(()), None) => {
                self.push_redo_entry(entry);
                let status = self.state_mut().status.clone();
                if !status.starts_with("error:") {
                    self.set_status("error: cannot redo");
                }
                Ok(())
            }
        }
    }

    /// Re-run one recorded mutation through the same session methods the
    /// original dispatch used, with its captured parameters. Recording only
    /// happens in `dispatch`, so a replay never records itself; `redo`
    /// pushes the fresh undo entry.
    async fn apply_replay(&self, replay: &ReplayAction) -> Result<()> {
        match replay {
            ReplayAction::AddRow => self.add_row().await,
            ReplayAction::InsertRowAt { stored_row } => self.grow_row(*stored_row).await,
            ReplayAction::GrowColumn { column } => self.grow_column(*column).await,
            ReplayAction::DeleteRow { stored_row } => {
                let (column, display_row) = {
                    let state = self.state_mut();
                    let Some(position) = state.row_order.iter().position(|row| row == stored_row)
                    else {
                        // The row the undo restored is hidden by the active
                        // filter; selecting its stored index would delete a
                        // different row, so refuse rather than guess.
                        return Err(SheetahError::InternalError(
                            "cannot redo row deletion for a hidden row".to_string(),
                        ));
                    };
                    (state.selected.column.raw(), position as u32)
                };
                self.select_cell(column, display_row);
                self.delete_row().await
            }
            ReplayAction::MoveColumn { from, to } => self.move_column(*from, *to).await,
            ReplayAction::CreateTable => self.create_table().await,
            ReplayAction::CreateTableNamed { name } => self.create_table_named(name).await,
            ReplayAction::ImportCsv { path } => self.import_csv(path.as_str()).await,
            ReplayAction::ConfirmDeleteTable { table_id } => {
                if self.state_mut().table_id != Some(*table_id) {
                    self.select_table(*table_id).await?;
                }
                self.request_delete();
                self.confirm_delete().await
            }
            ReplayAction::DeleteColumn { field_id } => {
                self.state_mut().pending_column_delete = Some(*field_id);
                self.confirm_delete_column().await
            }
            ReplayAction::CycleSort { column } => {
                self.cycle_sort(*column).await;
                Ok(())
            }
            ReplayAction::CommitEdit {
                column,
                stored_row,
                text,
            } => {
                let display_row = {
                    let state = self.state_mut();
                    let Some(position) = state.row_order.iter().position(|row| row == stored_row)
                    else {
                        // As with row deletion, a hidden row cannot be
                        // addressed by display position; refuse the redo
                        // instead of editing whichever row the fallback
                        // index would land on.
                        return Err(SheetahError::InternalError(
                            "cannot redo cell edit for a hidden row".to_string(),
                        ));
                    };
                    position as u32
                };
                self.select_cell(*column, display_row);
                self.start_edit();
                self.state_mut().draft = text.clone();
                self.commit_edit().await
            }
            ReplayAction::RenameTable { table_id, name } => {
                if self.state_mut().table_id != Some(*table_id) {
                    self.select_table(*table_id).await?;
                }
                self.begin_rename();
                self.state_mut().rename_draft = name.clone();
                self.commit_rename().await
            }
            ReplayAction::RenameView { name } => {
                self.begin_view_rename();
                self.state_mut().view_rename_draft = name.clone();
                self.commit_view_rename().await
            }
            ReplayAction::CreateView { name } => self.create_view(name).await,
            ReplayAction::DeleteView { id } => self.delete_view(*id).await,
            ReplayAction::CommitColumnEditor {
                column,
                name,
                kind_index,
            } => {
                self.begin_column_editor(*column);
                if let Some(editor) = self.state_mut().column_editor.as_mut() {
                    editor.name = name.clone();
                    editor.kind_index = *kind_index;
                }
                self.commit_column_editor().await
            }
            ReplayAction::ApplyFilter { column, text } => {
                self.begin_filter(*column);
                if let Some(draft) = self.state_mut().filter_draft.as_mut() {
                    draft.text = text.clone();
                }
                self.apply_filter().await
            }
        }
    }

    /// Run one command through `dispatch_one`, recording one history entry
    /// when the command is a mutating one, it succeeded, and its completion
    /// was not stale. The entry is keyed by the epoch counters snapshotted
    /// before the command ran: the relevant counter must advance by exactly
    /// the bump the command's method performs, so a completion superseded by
    /// a newer command (or one that never ran past validation) records
    /// nothing. The restore point captured before the run is compared with
    /// the table afterwards so failed commands leave no entry either.
    async fn dispatch_recorded(&self, command: Command) -> Result<Option<Command>> {
        let plan = {
            let state = self.state_mut();
            history_plan(&command, &state)
        };
        let Some(plan) = plan else {
            return self.dispatch_one(command).await;
        };
        let epochs_before = *self.epochs.lock().expect("session epoch lock");
        let (backend_name, workspace_dir) = {
            let state = self.state_mut();
            (state.selected_backend.clone(), state.workspace_dir.clone())
        };
        let restore_before = match &plan.kind {
            HistoryKind::Existing(id) => match self.capture_restore_point(*id).await {
                Some(point) => Some(RestoreData::Existing(Box::new(point))),
                // Unreadable table: run the command unrecorded, as before
                // history existed, rather than failing it here.
                None => return self.dispatch_one(command).await,
            },
            HistoryKind::CellEdit { table_id, pos } => {
                match self.capture_cell_edit(*table_id, *pos).await {
                    Some(capture) => Some(capture.into_restore()),
                    None => return self.dispatch_one(command).await,
                }
            }
            HistoryKind::Created { active_before } => Some(RestoreData::Created {
                created_id: None,
                active_before: *active_before,
            }),
        };
        let follow_up = self.dispatch_one(command.clone()).await?;
        let epochs_after = *self.epochs.lock().expect("session epoch lock");
        if !epoch_delta_matches(plan.guard, plan.epoch_delta, &epochs_before, &epochs_after) {
            return Ok(follow_up);
        }
        // `restore_before` is consumed (not borrowed) so recording the entry
        // moves the capture instead of cloning every boxed cell a third time.
        let record_restore = match (&plan.kind, restore_before) {
            (HistoryKind::Existing(id), Some(RestoreData::Existing(before))) => {
                match self.capture_restore_point(*id).await {
                    Some(after) if !before.same_table_content(&after) => {
                        Some(RestoreData::Existing(before))
                    }
                    None if matches!(plan.replay, ReplayAction::ConfirmDeleteTable { .. }) => {
                        Some(RestoreData::Existing(before))
                    }
                    _ => None,
                }
            }
            (
                HistoryKind::CellEdit { table_id, pos },
                Some(RestoreData::CellEdit {
                    before_value,
                    before_table,
                    ..
                }),
            ) => {
                let before = CellEditCapture {
                    table_id: *table_id,
                    pos: *pos,
                    value: before_value,
                    table: before_table,
                };
                match self.capture_cell_edit(*table_id, *pos).await {
                    Some(after) if !before.same_as(&after) => Some(before.into_restore()),
                    _ => None,
                }
            }
            (HistoryKind::Created { active_before }, _) => {
                let state = self.state_mut();
                state
                    .table_id
                    .filter(|id| {
                        Some(*id) != *active_before
                            && state.tables.iter().any(|table| table.id == *id)
                    })
                    .map(|created_id| RestoreData::Created {
                        created_id: Some(created_id),
                        active_before: *active_before,
                    })
            }
            _ => None,
        };
        if let Some(restore) = record_restore {
            let restore_bytes = restore_estimate(&restore);
            self.record_history(HistoryEntry {
                command,
                replay: plan.replay.clone(),
                target: plan.kind.target(),
                restore: Some(restore),
                restore_bytes,
                backend_name,
                workspace_dir,
            });
        }
        Ok(follow_up)
    }

    /// Close the palette and return the highlighted command, if any.
    fn take_palette_command(&self) -> Option<Command> {
        let mut state = self.state_mut();
        let palette = state.command_palette.take()?;
        palette.selected_entry().map(|entry| entry.command.clone())
    }

    /// Run one platform-neutral command against this session. Frontends map native input to
    /// [`Command`]s and render [`SpreadsheetState`]; mode arbitration and persistence live here.
    pub async fn dispatch(&self, command: Command) -> Result<CommandOutcome> {
        let mut pending = Some(command);
        while let Some(command) = pending.take() {
            if command == Command::Quit {
                return Ok(CommandOutcome::Quit);
            }
            pending = self.dispatch_recorded(command).await?;
        }
        Ok(CommandOutcome::Continue)
    }

    /// Run one command. Returns a follow-up command when the palette selection should run next;
    /// [`Self::dispatch`] loops so no async recursion is needed.
    async fn dispatch_one(&self, command: Command) -> Result<Option<Command>> {
        let (mode, filter_open, tag_filter_open) = {
            let state = self.state_mut();
            (
                state.input_mode(),
                state.filter_draft.is_some(),
                state.tag_filter_editing,
            )
        };
        match command {
            Command::InsertText(text) => match mode {
                InputMode::Editing => {
                    for character in text.chars() {
                        self.push_edit_char(character);
                    }
                }
                InputMode::Renaming => {
                    for character in text.chars() {
                        self.push_rename_char(character);
                    }
                }
                InputMode::RenamingView => {
                    for character in text.chars() {
                        self.push_view_rename_char(character);
                    }
                }
                InputMode::ColumnEditor => {
                    for character in text.chars() {
                        self.push_column_editor_char(character);
                    }
                }
                InputMode::PathPrompt => {
                    for character in text.chars() {
                        self.push_path_char(character);
                    }
                }
                InputMode::CommandPalette => {
                    for character in text.chars() {
                        self.push_palette_char(character);
                    }
                }
                InputMode::CommandStep => {
                    for character in text.chars() {
                        self.push_command_step_char(character);
                    }
                }
                InputMode::Grid if filter_open => {
                    for character in text.chars() {
                        self.push_filter_char(character);
                    }
                }
                InputMode::Grid if tag_filter_open => {
                    for character in text.chars() {
                        self.push_tag_filter_char(character);
                    }
                }
                _ => {}
            },
            Command::Backspace => match mode {
                InputMode::Editing => self.pop_edit_char(),
                InputMode::Renaming => self.pop_rename_char(),
                InputMode::RenamingView => self.pop_view_rename_char(),
                InputMode::ColumnEditor => self.pop_column_editor_char(),
                InputMode::PathPrompt => self.pop_path_char(),
                InputMode::CommandPalette => self.pop_palette_char(),
                InputMode::CommandStep => self.pop_command_step_char(),
                InputMode::Grid if filter_open => self.pop_filter_char(),
                InputMode::Grid if tag_filter_open => self.pop_tag_filter_char(),
                _ => {}
            },
            Command::Commit => match mode {
                InputMode::ConfirmDelete => self.confirm_delete().await?,
                InputMode::CommandPalette => return Ok(self.take_palette_command()),
                InputMode::CommandStep => self.commit_command_step().await?,
                InputMode::ColumnEditor => self.commit_column_editor().await?,
                InputMode::Renaming => self.commit_rename().await?,
                InputMode::RenamingView => self.commit_view_rename().await?,
                InputMode::ConfirmColumnDelete => self.confirm_delete_column().await?,
                InputMode::PathPrompt => self.commit_path_prompt().await?,
                InputMode::Editing => self.commit_edit().await?,
                InputMode::Grid if filter_open => self.apply_filter().await?,
                InputMode::Grid if tag_filter_open => self.apply_tag_filter().await?,
                _ => {}
            },
            Command::Cancel => match mode {
                InputMode::ConfirmDelete => self.cancel_delete(),
                InputMode::CommandPalette => self.cancel_command_palette(),
                InputMode::CommandStep => self.cancel_command_step(),
                InputMode::ColumnEditor => self.cancel_column_editor(),
                InputMode::Renaming => self.cancel_rename(),
                InputMode::RenamingView => self.cancel_view_rename(),
                InputMode::ConfirmColumnDelete => self.cancel_delete_column(),
                InputMode::PathPrompt => self.cancel_path_prompt(),
                InputMode::Editing => self.cancel_edit(),
                InputMode::Grid if filter_open => self.cancel_filter(),
                InputMode::Grid if tag_filter_open => self.cancel_tag_filter(),
                _ => {}
            },
            Command::MoveSelection { columns, rows } => self.move_selection(columns, rows),
            Command::SelectCell { column, row } => self.select_cell(column, row),
            Command::CycleColumnKind(delta) => self.cycle_column_editor_kind(delta),
            Command::SelectColumnEditorKindAt(index) => self.select_column_editor_kind(index),
            Command::SelectAdjacentTable(direction) => {
                self.select_adjacent_table(direction).await?
            }
            Command::SelectTable(id) => self.select_table(id).await?,
            Command::SelectAdjacentView(direction) => {
                self.select_adjacent_view(direction).await;
            }
            Command::SelectView(id) => self.select_view(id).await,
            Command::CreateView(name) => self.create_view(&name).await?,
            Command::DeleteView(id) => self.delete_view(id).await?,
            Command::BeginViewRename => self.begin_view_rename(),
            Command::DeleteRow => self.delete_row().await?,
            Command::InsertRowAt => self.insert_row_at().await?,
            Command::InsertColumnAt => self.insert_column_at().await?,
            Command::RequestDeleteColumn => self.request_delete_column(),
            Command::MoveColumn(delta) => {
                let (from, columns) = {
                    let state = self.state_mut();
                    (
                        state.selected_column(),
                        state.cells.first().map_or(0, Vec::len) as i32,
                    )
                };
                let to = from as i32 + delta;
                if (0..columns).contains(&to) {
                    self.move_column(from, to as u32).await?;
                }
            }
            Command::StartEdit => self.start_edit(),
            Command::BeginColumnEditor => {
                let column = self.state_mut().selected_column();
                self.begin_column_editor(column);
            }
            Command::CycleSort => {
                let column = self.state_mut().selected_column();
                self.cycle_sort(column).await;
            }
            Command::CycleSortAt(column) => self.cycle_sort(column).await,
            Command::BeginFilter => {
                let column = self.state_mut().selected_column();
                self.begin_filter(column);
            }
            Command::BeginFilterAt(column) => self.begin_filter(column),
            Command::BeginTagFilter => self.begin_tag_filter(),
            Command::ClearTagFilter => self.clear_tag_filter().await?,
            Command::CreateTable => self.create_table().await?,
            Command::BeginRename => self.begin_rename(),
            Command::BeginImportCsv => self.begin_import_csv(),
            Command::BeginExportCsv => self.begin_export_csv(),
            Command::RequestDelete => self.request_delete(),
            Command::ConfirmDelete => self.confirm_delete().await?,
            Command::AddRow => self.add_row().await?,
            Command::AddColumn => self.add_column().await?,
            Command::Undo => self.undo().await?,
            Command::Redo => self.redo().await?,
            Command::Save => self.save().await?,
            Command::BeginCommandPalette => self.begin_command_palette(),
            Command::MovePaletteSelection(delta) => self.move_palette_selection(delta),
            Command::RunPaletteEntryAt(index) => {
                let valid = {
                    let state = self.state_mut();
                    state
                        .command_palette
                        .as_ref()
                        .is_some_and(|palette| index < palette.entries.len())
                };
                if valid {
                    self.select_palette_entry(index);
                    return Ok(self.take_palette_command());
                }
            }
            Command::BeginMultiStep(id) => {
                self.refresh_backend_state().await;
                self.begin_multi_step(id);
            }
            Command::MoveCommandStepSelection(delta) => self.move_command_step_selection(delta),
            Command::RunCommandStepOptionAt(index) => {
                let valid = {
                    let state = self.state_mut();
                    state
                        .command_step
                        .as_ref()
                        .is_some_and(|step| index < step.filtered_options().len())
                };
                if valid {
                    self.select_command_step_option(index);
                    return Ok(Some(Command::Commit));
                }
            }
            // `dispatch` handles Quit before a command reaches this point.
            Command::Quit => {}
            Command::Tree(_) => {
                return Err(SheetahError::InvalidTreeOperation(
                    "tree commands are dispatched by WorkspaceSession".to_string(),
                ));
            }
        }
        Ok(None)
    }
}

/// Re-rank the open palette after its query changed.
fn refresh_command_palette(state: &mut SpreadsheetState) {
    let Some(palette) = state.command_palette.as_ref() else {
        return;
    };
    let query = palette.query.clone();
    let entries = crate::command::matching_palette_entries(&query, state);
    if let Some(palette) = state.command_palette.as_mut() {
        palette.entries = entries;
        palette.selected = 0;
    }
}

/// Wholesale draft setter used only by model tests (the rename/edit setters
/// above are public for whole-string field sync). Frontends otherwise drive
/// drafts through the public `push_*_char` / `pop_*` commands so they cannot
/// bypass input-mode handling.
#[cfg(test)]
impl SpreadsheetSession {
    fn set_filter_draft(&self, column: u32, text: impl Into<String>) {
        let mut state = self.state_mut();
        state.filter_draft = Some(ColumnFilterDraft {
            column,
            text: text.into(),
        });
    }
}

/// Capture a one-cell restore point from a backend: table metadata via
/// `get` and the single typed value at `pos` via a 1×1 `get_data` view.
async fn capture_cell_edit_from(
    backend: &dyn Backend,
    table_id: TableId,
    pos: Pos,
) -> Result<CellEditCapture> {
    let table = backend.get(&table_id).await?.clone();
    let view = View {
        table: table_id,
        cursor: pos,
        window: Rect {
            start: pos,
            columns: Index::new(1),
            rows: Index::new(1),
        },
        text_start: 0,
        text_length: 0,
        selected: Vec::new(),
        shape: Default::default(),
    };
    let data = backend.get_data(&view).await?;
    let value = data.get(Index::new(0), Index::new(0)).cloned();
    Ok(CellEditCapture {
        table_id,
        pos,
        value,
        table,
    })
}

/// Capture one table's full restore point from a backend: metadata via
/// `get`, typed cells via `get_data` over the full rect, stored views via
/// `list_views`, the active view, tags, and the backend's active table id.
async fn capture_restore_point_from(
    backend: &dyn Backend,
    table_id: TableId,
) -> Result<RestorePoint> {
    let table = backend.get(&table_id).await?.clone();
    let dims = table.dims();
    let view = View {
        table: table_id,
        cursor: Pos::default(),
        window: Rect {
            start: Pos::default(),
            columns: dims.column,
            rows: dims.row,
        },
        text_start: 0,
        text_length: 0,
        selected: Vec::new(),
        shape: Default::default(),
    };
    let data = backend.get_data(&view).await?;
    let mut values = Vec::with_capacity((dims.column.raw() * dims.row.raw()) as usize);
    for row in 0..dims.row.raw() {
        for column in 0..dims.column.raw() {
            values.push(data.get(Index::new(column), Index::new(row)).cloned());
        }
    }
    Ok(RestorePoint {
        table_id,
        table,
        columns: dims.column,
        rows: dims.row,
        values,
        views: backend.list_views(table_id).await?,
        active_view: backend.active_view(table_id).await?,
        tags: backend.tags_for(TaggedItem::Table(table_id)).await?,
        active_table: backend.active_table().await?,
    })
}

/// Decide whether `command` is recorded in spreadsheet history, and how its
/// mutation replays on redo. Only commands whose completion persists a
/// table change qualify: direct structural/lifecycle commands and `Commit`
/// in the modes that persist (cell edit, renames, column editor, column
/// delete confirmation, table delete confirmation, filter application,
/// CSV import through a path prompt, and the `table.new-named` multi-step
/// flow). Navigation, draft openers, palette/step movement, save (a flush),
/// export (a read), tag filtering (a query), and backend/workspace flows
/// record nothing; backend and workspace switches additionally make
/// previously recorded entries unusable (see `history_mismatch`).
fn history_plan(command: &Command, state: &SpreadsheetState) -> Option<HistoryPlan> {
    let table_id = state.table_id?;
    let existing = |replay: ReplayAction, guard: Guard, epoch_delta: u64| {
        Some(HistoryPlan {
            replay,
            kind: HistoryKind::Existing(table_id),
            guard,
            epoch_delta,
        })
    };
    match command {
        Command::CreateTable => Some(HistoryPlan {
            replay: ReplayAction::CreateTable,
            kind: HistoryKind::Created {
                active_before: Some(table_id),
            },
            guard: Guard::All,
            epoch_delta: 1,
        }),
        Command::AddRow => existing(ReplayAction::AddRow, Guard::Data, 1),
        Command::InsertRowAt => existing(
            ReplayAction::InsertRowAt {
                stored_row: state.stored_row(state.selected.row.raw()),
            },
            Guard::Data,
            1,
        ),
        Command::AddColumn => existing(
            ReplayAction::GrowColumn {
                column: state.cells.first().map_or(0, Vec::len) as u32,
            },
            Guard::Data,
            1,
        ),
        Command::InsertColumnAt => existing(
            ReplayAction::GrowColumn {
                column: state.selected.column.raw(),
            },
            Guard::Data,
            1,
        ),
        Command::DeleteRow => existing(
            ReplayAction::DeleteRow {
                stored_row: state.stored_row(state.selected.row.raw()),
            },
            Guard::Data,
            1,
        ),
        Command::MoveColumn(delta) => {
            let from = state.selected.column.raw();
            let to = from as i32 + delta;
            let columns = state.cells.first().map_or(0, Vec::len) as i32;
            (0..columns)
                .contains(&to)
                .then_some(ReplayAction::MoveColumn {
                    from,
                    to: to as u32,
                })
                .and_then(|replay| existing(replay, Guard::Data, 1))
        }
        Command::ConfirmDelete => {
            existing(ReplayAction::ConfirmDeleteTable { table_id }, Guard::All, 1)
        }
        Command::CycleSort => existing(
            ReplayAction::CycleSort {
                column: state.selected.column.raw(),
            },
            // `cycle_sort` persists its view without bumping any epoch; the
            // post-run comparison is what decides whether it changed
            // anything (a failed persist leaves the stored views untouched).
            Guard::Data,
            0,
        ),
        Command::CycleSortAt(column) => {
            existing(ReplayAction::CycleSort { column: *column }, Guard::Data, 0)
        }
        // `create_view`/`delete_view` bump every guard once when they run and
        // refuse (empty/duplicate name, last view) before bumping, so the
        // post-run comparison records only views that actually changed.
        Command::CreateView(name) => existing(
            ReplayAction::CreateView { name: name.clone() },
            Guard::All,
            1,
        ),
        Command::DeleteView(id) => existing(ReplayAction::DeleteView { id: *id }, Guard::All, 1),
        Command::Commit => match state.input_mode() {
            InputMode::Editing => Some(HistoryPlan {
                replay: ReplayAction::CommitEdit {
                    column: state.selected.column.raw(),
                    stored_row: state.stored_row(state.selected.row.raw()),
                    text: state.draft.clone(),
                },
                kind: HistoryKind::CellEdit {
                    table_id,
                    pos: Pos {
                        column: Index::new(state.selected.column.raw()),
                        row: Index::new(state.stored_row(state.selected.row.raw())),
                    },
                },
                guard: Guard::Data,
                epoch_delta: 1,
            }),
            InputMode::Renaming => existing(
                ReplayAction::RenameTable {
                    table_id,
                    name: state.rename_draft.trim().to_string(),
                },
                Guard::Rename,
                1,
            ),
            InputMode::RenamingView => existing(
                ReplayAction::RenameView {
                    name: state.view_rename_draft.trim().to_string(),
                },
                Guard::Rename,
                1,
            ),
            InputMode::ColumnEditor => {
                let editor = state.column_editor.as_ref()?;
                existing(
                    ReplayAction::CommitColumnEditor {
                        column: editor.column,
                        name: editor.name.clone(),
                        kind_index: editor.kind_index,
                    },
                    Guard::Data,
                    1,
                )
            }
            InputMode::ConfirmDelete => {
                existing(ReplayAction::ConfirmDeleteTable { table_id }, Guard::All, 1)
            }
            InputMode::ConfirmColumnDelete => {
                let field_id = state.pending_column_delete?;
                existing(ReplayAction::DeleteColumn { field_id }, Guard::Data, 1)
            }
            InputMode::PathPrompt => match state.path_prompt {
                Some(PathPrompt::ImportCsv) => Some(HistoryPlan {
                    replay: ReplayAction::ImportCsv {
                        path: state.path_draft.trim().to_string(),
                    },
                    kind: HistoryKind::Created {
                        active_before: Some(table_id),
                    },
                    guard: Guard::All,
                    epoch_delta: 1,
                }),
                // Exporting writes a file, not the table.
                _ => None,
            },
            InputMode::CommandStep => {
                let step = state.command_step.as_ref()?;
                // Only the named-table flow mutates the active backend's
                // tables in place; the other flows switch tables, search,
                // export, or manage backends/workspaces, none of which a
                // table restore point can undo.
                (step.flow_id == "table.new-named").then_some(())?;
                let name = step.answer()?;
                Some(HistoryPlan {
                    replay: ReplayAction::CreateTableNamed { name },
                    kind: HistoryKind::Created {
                        active_before: Some(table_id),
                    },
                    guard: Guard::All,
                    epoch_delta: 1,
                })
            }
            InputMode::Grid if state.filter_draft.is_some() => {
                let draft = state.filter_draft.as_ref()?;
                existing(
                    ReplayAction::ApplyFilter {
                        column: draft.column,
                        text: draft.text.clone(),
                    },
                    // Like `cycle_sort`, applying a filter persists the
                    // view without bumping an epoch.
                    Guard::Data,
                    0,
                )
            }
            _ => None,
        },
        _ => None,
    }
}

/// List a table's stored views and its resolved active view id, synthesizing the implicit
/// per-table view when nothing is stored yet. Used by the load path and by every view command
/// so the session state and `sheetah_views`/`meta` agree after each command.
async fn reload_views(
    backend: &dyn Backend,
    id: TableId,
) -> Result<(Vec<crate::view::ViewDefinition>, ViewId)> {
    let mut views = backend.list_views(id).await?;
    let stored_active = backend.active_view(id).await?;
    if views.is_empty() {
        views.push(crate::view::ViewDefinition::implicit(id));
    }
    let active_view = resolve_active_view(&views, stored_active);
    Ok((views, active_view))
}

/// Resolve a table's active view id against its listed views. A stored id that no longer
/// resolves falls back to the first listed view, so a removed view can never fail a load.
fn resolve_active_view(views: &[crate::view::ViewDefinition], stored: Option<ViewId>) -> ViewId {
    stored
        .filter(|view_id| views.iter().any(|view| view.id == *view_id))
        .unwrap_or_else(|| views.first().map_or(ViewId::default(), |view| view.id))
}

async fn load_table(backend: &mut dyn Backend, id: TableId) -> Result<LoadedTable> {
    let mut cells = backend.snapshot(&id).await?;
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
    let (views, active_view) = reload_views(backend, id).await?;
    // Recalculate once on load: a stored formula cell reloads with an empty cache (SQLite keeps
    // only the text) and the display grid shows results, not formulas.
    let report = recalculate(backend, id).await?;
    for ((column, row), display) in &report.displays {
        if let Some(cell) = cells
            .get_mut(*row as usize)
            .and_then(|row| row.get_mut(*column as usize))
        {
            *cell = display.clone();
        }
    }
    Ok(LoadedTable {
        id,
        cells,
        formulas: report.formulas,
        next_field_id,
        column_field_ids,
        column_names,
        column_schemas,
        views,
        active_view,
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

async fn current_column_metadata(
    backend: &dyn Backend,
    id: TableId,
) -> Result<(Vec<String>, Vec<ColumnSchema>)> {
    let table = backend.get(&id).await?;
    let (_, names, schemas) = column_metadata(table);
    Ok((names, schemas))
}

async fn current_column_schemas(backend: &dyn Backend, id: TableId) -> Result<Vec<ColumnSchema>> {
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
    state.cells_version += 1;
    state.cell_search_hits.clear();
    state.formulas = loaded.formulas;
    state.views = loaded.views;
    state.active_view = loaded.active_view;
    state.next_field_id = loaded.next_field_id;
    state.column_field_ids = loaded.column_field_ids;
    state.column_names = loaded.column_names;
    state.column_schemas = loaded.column_schemas;
    // Restore the active view's sort and filters through the loaded table's field ids; keys for
    // fields the table no longer has are ignored so a stored view can never fail a load. The row
    // order is recomputed from the restored sort.
    state.sort = state
        .active_view_definition()
        .and_then(|view| restored_sort(view, &state.column_field_ids));
    state.filters = state
        .active_view_definition()
        .map(|view| restored_filters(view, &state.column_field_ids))
        .unwrap_or_default();
    state.row_order = (0..state.cells.len() as u32).collect();
    recompute_row_order(state);
    state.column_editor = None;
    state.filter_draft = None;
    state.selected = Pos::default();
    state.draft.clear();
    state.editing = false;
    state.rename_draft.clear();
    state.renaming = false;
    state.path_prompt = None;
    state.path_draft.clear();
    state.view_rename_draft.clear();
    state.renaming_view = false;
    state.pending_delete = None;
    state.command_palette = None;
    state.pending_column_delete = None;
    state.selected_table_tags.clear();
    state.status = status.to_string();
}

fn take_field_id(state: &mut SpreadsheetState) -> FieldId {
    let id = state.next_field_id;
    state.next_field_id += 1;
    id
}

/// Apply the active view's stored spec to the display state: restore its sort and recompute
/// the row order from it, keeping the selection on the same underlying row across the
/// reorder, like `cycle_sort` does.
fn apply_view_spec(state: &mut SpreadsheetState) {
    let selected_stored = state.stored_row(state.selected.row.raw());
    state.sort = state
        .active_view_definition()
        .and_then(|view| restored_sort(view, &state.column_field_ids));
    state.row_order = (0..state.cells.len() as u32).collect();
    recompute_row_order(state);
    state.selected.row = Index::new(
        state
            .row_order
            .iter()
            .position(|row| *row == selected_stored)
            .unwrap_or(0) as u32,
    );
    state.editing = false;
    state.draft.clear();
}

/// The view's first sort key, mapped back to a column. A stored key for a field the table no
/// longer has is ignored: restoring a view must never fail a load.
fn restored_sort(
    view: &crate::view::ViewDefinition,
    column_field_ids: &[FieldId],
) -> Option<ColumnSort> {
    let (field_id, order) = view.spec.sorts.first()?.clone();
    let column = column_field_ids.iter().position(|id| *id == field_id)? as u32;
    Some(ColumnSort {
        column,
        field_id,
        order,
    })
}

/// Recompute the display row order from the active sort. Ties fall back to stored row order so
/// repeated sorts are stable.
/// The active view's row filters, mapped back to columns. A filter for a field the table no longer
/// has is ignored: restoring a view must never fail a load. When a stored spec carries several
/// filters for one field, the last one wins.
fn restored_filters(
    view: &crate::view::ViewDefinition,
    column_field_ids: &[FieldId],
) -> Vec<ColumnFilter> {
    let mut filters: Vec<ColumnFilter> = Vec::new();
    for filter in &view.spec.filters {
        let Some(column) = column_field_ids
            .iter()
            .position(|id| *id == filter.field)
            .map(|column| column as u32)
        else {
            continue;
        };
        match filters
            .iter_mut()
            .find(|existing| existing.column == column)
        {
            Some(existing) => existing.predicate = filter.predicate.clone(),
            None => filters.push(ColumnFilter {
                column,
                field_id: filter.field,
                predicate: filter.predicate.clone(),
            }),
        }
    }
    filters
}

/// Replace (or remove, when `predicate` is `None`) one column's display filter, then recompute the
/// visible rows. The selection stays on the same stored row when it is still visible and clamps
/// to the last visible row otherwise.
fn set_column_filter(
    state: &mut SpreadsheetState,
    column: u32,
    field_id: FieldId,
    predicate: Option<Predicate>,
) {
    state.filters.retain(|filter| filter.column != column);
    if let Some(predicate) = predicate {
        state.filters.push(ColumnFilter {
            column,
            field_id,
            predicate,
        });
    }
    let selected_stored = state.stored_row(state.selected.row.raw());
    recompute_row_order(state);
    state.selected.row = Index::new(
        state
            .row_order
            .iter()
            .position(|row| *row == selected_stored)
            .unwrap_or(state.row_order.len().saturating_sub(1)) as u32,
    );
    state.editing = false;
    state.draft.clear();
}

/// Mirror the active display filters into the active view's stored spec and return the definition
/// to persist. Returns `None` only when there is no active table, which no command reaches.
fn mirror_view_filters(state: &mut SpreadsheetState) -> Option<crate::view::ViewDefinition> {
    let filters = state
        .filters
        .iter()
        .map(|filter| ViewFilter {
            field: filter.field_id,
            predicate: filter.predicate.clone(),
        })
        .collect();
    match state.views.first_mut() {
        Some(view) => {
            view.spec.filters = filters;
            Some(view.clone())
        }
        None => {
            let id = state.table_id?;
            let mut implicit = crate::view::ViewDefinition::implicit(id);
            implicit.spec.filters = filters;
            state.views.push(implicit.clone());
            Some(implicit)
        }
    }
}

/// Recompute the display row order from the active sort and filters: rows are sorted first, then
/// reduced to the ones that pass every filter, so `row_order` is the list of visible rows. Ties
/// fall back to stored row order so repeated sorts are stable.
/// Refresh the display sort after the column set or order changed: the sort keeps tracking the
/// same field at its new position, and disappears if the field is gone.
fn remap_sort_column(state: &mut SpreadsheetState) {
    state.sort = state.sort.take().and_then(|sort| {
        let column = state
            .column_field_ids
            .iter()
            .position(|id| *id == sort.field_id)? as u32;
        Some(ColumnSort { column, ..sort })
    });
}

/// Recompute the display row order from the active sort. Ties fall back to stored row order so
/// repeated sorts are stable.
fn recompute_row_order(state: &mut SpreadsheetState) {
    let rows = state.cells.len();
    let mut order: Vec<u32> = (0..rows as u32).collect();
    if let Some(sort) = state.sort.clone() {
        let column = sort.column as usize;
        let descending = sort.order == SortOrder::Descending;
        order.sort_by(|left, right| {
            let left_value = state
                .cells
                .get(*left as usize)
                .and_then(|row| row.get(column))
                .map_or("", String::as_str);
            let right_value = state
                .cells
                .get(*right as usize)
                .and_then(|row| row.get(column))
                .map_or("", String::as_str);
            compare_cell_values(left_value, right_value, descending).then(left.cmp(right))
        });
    }
    if !state.filters.is_empty() {
        order.retain(|stored| row_is_visible(state, *stored));
    }
    state.row_order = order;
}

/// Does a stored row pass every active filter? A missing cell reads as blank, which fails every
/// predicate.
fn row_is_visible(state: &SpreadsheetState, stored_row: u32) -> bool {
    state.filters.iter().all(|filter| {
        let value = state
            .cells
            .get(stored_row as usize)
            .and_then(|row| row.get(filter.column as usize))
            .map_or("", String::as_str);
        filter.predicate.matches(value)
    })
}

/// Compare two displayed cell values. Blanks sort last in both directions; two numeric values
/// compare numerically; everything else uses natural order.
fn compare_cell_values(left: &str, right: &str, descending: bool) -> Ordering {
    let left = left.trim();
    let right = right.trim();
    match (left.is_empty(), right.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        (false, false) => {
            let ordering = compare_non_blank(left, right);
            if descending {
                ordering.reverse()
            } else {
                ordering
            }
        }
    }
}

fn compare_non_blank(left: &str, right: &str) -> Ordering {
    if let (Ok(left), Ok(right)) = (left.parse::<f64>(), right.parse::<f64>())
        && let Some(ordering) = left.partial_cmp(&right)
    {
        return ordering;
    }
    natural_cmp(left, right)
}

/// Lexicographic comparison that treats runs of digits as numbers, so `item2` sorts before
/// `item10`.
fn natural_cmp(left: &str, right: &str) -> Ordering {
    let mut left = left.chars().peekable();
    let mut right = right.chars().peekable();
    loop {
        match (left.peek().copied(), right.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(left_char), Some(right_char)) => {
                if left_char.is_ascii_digit() && right_char.is_ascii_digit() {
                    let ordering =
                        compare_digit_runs(&take_digits(&mut left), &take_digits(&mut right));
                    if ordering != Ordering::Equal {
                        return ordering;
                    }
                } else {
                    let ordering = left_char
                        .to_ascii_lowercase()
                        .cmp(&right_char.to_ascii_lowercase());
                    if ordering != Ordering::Equal {
                        return ordering;
                    }
                    left.next();
                    right.next();
                }
            }
        }
    }
}

fn take_digits(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut run = String::new();
    while let Some(character) = chars.peek().copied() {
        if !character.is_ascii_digit() {
            break;
        }
        run.push(character);
        chars.next();
    }
    run
}

fn compare_digit_runs(left: &str, right: &str) -> Ordering {
    let left = left.trim_start_matches('0');
    let right = right.trim_start_matches('0');
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}

fn clamp_axis(current: u32, delta: i32, limit: i32) -> u32 {
    if limit == 0 {
        return 0;
    }
    (current as i32 + delta).clamp(0, limit - 1) as u32
}

/// Read a column as typed values, including blank markers, so inference never depends on display
/// strings.
async fn column_values(
    backend: &dyn Backend,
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

/// The outcome of one recalculation pass over a table's formula cells.
#[derive(Clone, Debug, Default)]
struct RecalcReport {
    /// Every formula cell's stored position and recomputed display text.
    displays: Vec<(CellRef, String)>,
    /// Formula text per stored cell, for the session's editing state.
    formulas: HashMap<CellRef, String>,
    /// Detail of the first cell whose recomputed display changed into an `error: ...` marker.
    error: Option<String>,
}

/// Flatten a stored-grid position to an index in [`stored_grid`]'s row-major vector.
fn grid_index(bounds: (u32, u32), pos: CellRef) -> usize {
    (pos.1 * bounds.0 + pos.0) as usize
}

/// The stored grid as owned typed values plus its `(columns, rows)` extent. Formulas evaluate
/// against the stored grid, never the display sort or display strings.
async fn stored_grid<B: Backend + ?Sized>(
    backend: &B,
    table: TableId,
) -> Result<(Vec<Box<dyn Value>>, (u32, u32))> {
    let bounds = {
        let info = backend.get(&table).await?;
        (info.dims().column.raw(), info.dims().row.raw())
    };
    let view = View {
        table,
        cursor: Pos::default(),
        window: Rect {
            start: Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            columns: Index::new(bounds.0),
            rows: Index::new(bounds.1),
        },
        text_start: 0,
        text_length: 0,
        selected: Vec::new(),
        shape: Default::default(),
    };
    let data = backend.get_data(&view).await?;
    let mut values = Vec::with_capacity((bounds.0 * bounds.1) as usize);
    for row in 0..bounds.1 {
        for column in 0..bounds.0 {
            values.push(data.get(Index::new(column), Index::new(row)).cloned());
        }
    }
    Ok((values, bounds))
}

/// Recalculate every formula cell of a stored table. A simple full pass over the cells in
/// dependency order is enough at this scale, so no dirty tracking or stored graph is kept:
/// [`crate::formula::dependency_order`] orders the cells, cells in (or downstream of) a
/// reference cycle are marked [`CIRCULAR_REFERENCE`] instead of evaluated, and every other cell
/// is evaluated against the stored grid. Recalculated caches are written back so the backend's
/// typed values (and every later validation) see them; the stored TEXT never changes, so the
/// writebacks need no flush.
async fn recalculate(backend: &mut dyn Backend, id: TableId) -> Result<RecalcReport> {
    let (grid, bounds) = stored_grid(backend, id).await?;

    // Collect every stored formula cell in row-major order, with its text and current display.
    let mut cells: Vec<FormulaCell> = Vec::new();
    let mut stored: Vec<(CellRef, String, String)> = Vec::new();
    let mut broken: Vec<(CellRef, String)> = Vec::new();
    let mut formulas: HashMap<CellRef, String> = HashMap::new();
    for row in 0..bounds.1 {
        for column in 0..bounds.0 {
            let value = grid[grid_index(bounds, (column, row))].as_ref();
            let Some(formula) = (value as &dyn Any).downcast_ref::<FormulaValue>() else {
                continue;
            };
            let pos = (column, row);
            formulas.insert(pos, formula.text.clone());
            stored.push((pos, formula.text.clone(), value.to_text()));
            match parse_formula(&formula.text) {
                Ok(parsed) => cells.push(FormulaCell {
                    pos,
                    formula: parsed,
                }),
                // Committed formula text always parses; a formula written directly to a backend
                // is still shown honestly instead of failing the whole pass.
                Err(detail) => broken.push((pos, detail)),
            }
        }
    }

    // Cycle members (and everything downstream of a cycle) resolve to an error that dependents
    // propagate; the rest are evaluated in dependency order over the stored grid.
    let (ordered, unordered) = dependency_order(&cells, bounds);
    let mut outcomes: HashMap<CellRef, CellValue> = HashMap::new();
    for pos in &unordered {
        outcomes.insert(*pos, CellValue::Error(CIRCULAR_REFERENCE.to_string()));
    }
    for (pos, detail) in &broken {
        outcomes.insert(*pos, CellValue::Error(detail.clone()));
    }
    let by_pos: HashMap<CellRef, &Formula> =
        cells.iter().map(|cell| (cell.pos, &cell.formula)).collect();
    for pos in &ordered {
        let formula = by_pos[pos];
        let outcome = evaluate(formula, bounds, &|cell| {
            outcomes
                .get(&cell)
                .cloned()
                .unwrap_or_else(|| stored_cell_value(grid[grid_index(bounds, cell)].as_ref()))
        });
        outcomes.insert(
            *pos,
            match outcome {
                Ok(number) => CellValue::Number(number),
                Err(detail) => CellValue::Error(detail),
            },
        );
    }

    // Recalculated caches are stored like any other value (whole numbers as integers, fractions
    // as decimals), and error caches are stored as their `error: ...` marker text.
    let mut displays = Vec::new();
    let mut error: Option<String> = None;
    for (pos, text, old_display) in stored {
        let outcome = outcomes
            .get(&pos)
            .expect("every formula cell has an outcome");
        let (display, cache): (String, Box<dyn Value>) = match outcome {
            CellValue::Number(number) => {
                let result = number_text(*number);
                let cache = parse_value(&result);
                (cache.to_text(), cache)
            }
            CellValue::Error(detail) => {
                let display = error_marker(detail);
                (display.clone(), Box::new(display))
            }
            // A formula outcome is only ever a number or an error.
            CellValue::Blank | CellValue::NonNumeric => unreachable!("formula outcomes"),
        };
        let changed = display != old_display;
        if changed {
            backend
                .set_data(
                    id,
                    &Pos {
                        column: Index::new(pos.0),
                        row: Index::new(pos.1),
                    },
                    Values2D::new(
                        Index::new(1),
                        Index::new(1),
                        vec![Box::new(FormulaValue {
                            text,
                            cached: Some(cache),
                        })],
                    )?,
                )
                .await?;
        }
        if changed
            && error.is_none()
            && let CellValue::Error(detail) = outcome
        {
            error = Some(detail.clone());
        }
        displays.push((pos, display));
    }
    Ok(RecalcReport {
        displays,
        formulas,
        error,
    })
}

/// Build the stored value for a `=`-leading draft: parse it, evaluate it against the stored
/// grid, then validate the cached result under the column kind exactly like a normal value —
/// an inferred numeric column can widen for the result, a manual override stays strict. The
/// formula text, not the result, is what the cell stores.
async fn formula_for_edit<B: Backend + ?Sized>(
    backend: &B,
    id: TableId,
    schema: ColumnSchema,
    text: &str,
    column: &[Box<dyn Value>],
) -> Result<Box<dyn Value>> {
    let formula = parse_formula(text).map_err(SheetahError::FormulaError)?;
    let (grid, bounds) = stored_grid(backend, id).await?;
    let result = evaluate(&formula, bounds, &|cell| {
        stored_cell_value(grid[grid_index(bounds, cell)].as_ref())
    })
    .map_err(SheetahError::FormulaError)?;
    let cached = value_for_edit(schema, &number_text(result), column)?;
    Ok(Box::new(FormulaValue {
        text: text.to_string(),
        cached: Some(cached),
    }))
}

/// Apply recalculation output to the session state: the formulas map and every formula cell's
/// recomputed display, in stored coordinates.
fn apply_recalculation(state: &mut SpreadsheetState, report: &RecalcReport) {
    state.formulas = report.formulas.clone();
    for ((column, row), display) in &report.displays {
        if let Some(cell) = state
            .cells
            .get_mut(*row as usize)
            .and_then(|row| row.get_mut(*column as usize))
        {
            *cell = display.clone();
        }
    }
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
        ColumnKind::Bool | ColumnKind::Date | ColumnKind::Note => parse_for(schema.kind, text),
    }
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

pub fn tag_results_from_items(items: &[TaggedItem], tables: &[TableSummary]) -> Vec<TableSummary> {
    let mut results = Vec::new();
    for item in items {
        match item {
            TaggedItem::Table(id) => {
                if let Some(table) = tables.iter().find(|table| &table.id == id) {
                    results.push(table.clone());
                }
            }
        }
    }
    results.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.id.raw().cmp(&right.id.raw()))
    });
    results.dedup_by_key(|table| table.id);
    results
}

fn available_tags_from_summaries(summaries: &[crate::tags::TagSummary]) -> Vec<String> {
    let mut tags: Vec<_> = summaries
        .iter()
        .map(|summary| summary.tag.clone())
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

fn startup_table_id(active: Option<TableId>, tables: &[TableSummary]) -> Option<TableId> {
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

/// `base` de-duplicated against existing table names by appending a counter
/// (`Budget`, `Budget 2`, ...), mirroring `next_table_name`'s first-free-slot
/// rule.
fn unique_table_name(base: &str, tables: &[TableSummary]) -> String {
    if tables.iter().all(|table| table.name != base) {
        return base.to_string();
    }
    (2..)
        .map(|counter| format!("{base} {counter}"))
        .find(|name| tables.iter().all(|table| table.name != *name))
        .expect("table names are unbounded")
}

/// The table name for an imported CSV file: the trimmed file stem, de-duplicated against existing
/// table names by appending a counter, mirroring `next_table_name`'s first-free-slot rule.
fn imported_table_name(path: &Path, tables: &[TableSummary]) -> Result<String> {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().trim().to_string())
        .unwrap_or_default();
    if stem.is_empty() {
        return Err(csv_error(format!(
            "cannot derive a table name from {}",
            path.display()
        )));
    }
    Ok(unique_table_name(&stem, tables))
}

/// CSV file failures carry the path so the status line points at the file the user named.
fn csv_io_error(operation: &str, path: &Path, error: std::io::Error) -> SheetahError {
    csv_error(format!("cannot {operation} {}: {error}", path.display()))
}

/// Parse every record's fields into typed values: infer each column's kind from the values parsed
/// out of its fields (mixed families fall back to text), then parse each field under its column's
/// kind so the stored values always agree with the inferred schema.
fn typed_values(records: &[Vec<String>]) -> Result<Vec<Box<dyn Value>>> {
    let columns = records.first().map_or(0, Vec::len);
    let kinds: Vec<ColumnKind> = (0..columns)
        .map(|column| {
            let candidates: Vec<Box<dyn Value>> = records
                .iter()
                .map(|record| parse_value(&record[column]))
                .collect();
            let references: Vec<&dyn Value> =
                candidates.iter().map(|value| value.as_ref()).collect();
            infer_column(&references)
        })
        .collect();
    let mut values = Vec::with_capacity(records.len() * columns);
    for record in records {
        for (column, field) in record.iter().enumerate() {
            values.push(parse_for(kinds[column], field)?);
        }
    }
    Ok(values)
}

/// The first free name in the sequence `View1`, `View2`, ... for a table's views.
pub fn next_view_name(views: &[crate::view::ViewDefinition]) -> String {
    (1..)
        .map(|index| format!("View{index}"))
        .find(|name| views.iter().all(|view| view.name != *name))
        .expect("view names are unbounded")
}

/// New view ids are allocated one greater than the highest stored id, independently of names,
/// mirroring the table id rule. Like `TableId`, a `ViewId` is a stored key: it is assigned once
/// and never recomputed from content.
fn next_view_id(views: &[crate::view::ViewDefinition]) -> ViewId {
    let highest = views.iter().map(|view| view.id.raw()).max().unwrap_or(0);
    ViewId::new(highest.checked_add(1).expect("view id space exhausted"))
}

/// New views sort after every stored view in the (ordinal, id) list order.
fn next_view_ordinal(views: &[crate::view::ViewDefinition]) -> u32 {
    views.iter().map(|view| view.ordinal).max().unwrap_or(0) + 1
}

/// Storage ids are independent of table content: reusing a freed display name must not reuse the
/// old stored id.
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

/// A named table with a `columns` x `rows` grid. Columns and rows draw field ids from one shared
/// space, as the seeded 4x4 table does; ids beyond one axis's extent serve only the other axis.
pub fn new_table(name: &str, columns: usize, rows: usize) -> Result<Table> {
    let mut table = Table::named(TableName {
        name: Some(name.to_string()),
        clash: 0,
    });
    for field_id in 1..=(columns.max(rows)) as u32 {
        table
            .shape
            .add_field(FieldInfo::new(field_id, None, Value::make_info(&0i32)))?;
        if field_id as usize <= columns {
            table.shape.columns.add(None, field_id)?;
        }
        if field_id as usize <= rows {
            table.shape.rows.add(None, field_id)?;
        }
    }
    Ok(table)
}

pub fn seed_table() -> Result<Table> {
    new_table("Sheet1", 4, 4)
}

// The session tests exercise the SQLite-backed session helpers; under a
// memory-only build they are compiled out (in-memory paths stay covered by
// command_test and the backend tests).
#[cfg(all(test, feature = "backend-sqlite"))]
mod tests {
    use super::*;
    use crate::backend::BackendOptions;
    use crate::backends::in_memory::InMemoryBackend;
    use crate::backends::sqlite::SqliteBackend;
    use crate::schema::{ColumnKind, ColumnSchema, NumberKind, SchemaSource};
    use crate::view::{Predicate, ViewDefinition, ViewFilter, ViewId, ViewSpec};
    use async_trait::async_trait;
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

    async fn seed_first_column(
        backend: &Arc<RwLock<InMemoryBackend>>,
        session: &SpreadsheetSession,
        make_value: fn() -> Box<dyn Value>,
    ) -> Result<()> {
        let id = session.state().table_id.expect("opened table");
        let values = (0..4).map(|_| make_value()).collect();
        backend
            .write()
            .await
            .set_data(
                id,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                Values2D::new(Index::new(1), Index::new(4), values)?,
            )
            .await?;
        session.open().await?;
        Ok(())
    }

    /// Overwrite one column's stored values with display texts, then reload the session state so
    /// the grid under test shows them.
    async fn seed_column_texts<B: Backend + ?Sized>(
        backend: &Arc<RwLock<B>>,
        session: &SpreadsheetSession,
        column: u32,
        texts: &[&str],
    ) -> Result<()> {
        let id = session.state().table_id.expect("opened table");
        let values: Values = texts
            .iter()
            .map(|text| Box::new(text.to_string()) as Box<dyn Value>)
            .collect();
        backend
            .write()
            .await
            .set_data(
                id,
                &Pos {
                    column: Index::new(column),
                    row: Index::new(0),
                },
                Values2D::new(Index::new(1), Index::new(texts.len() as u32), values)?,
            )
            .await?;
        session.open().await?;
        Ok(())
    }

    /// Type four texts into column 0 through the real edit flow, so restart tests exercise the
    /// same path as a user.
    async fn type_column_texts(session: &SpreadsheetSession, texts: [&str; 4]) -> Result<()> {
        for (row, text) in texts.into_iter().enumerate() {
            session.select_cell(0, row as u32);
            session.start_edit();
            session.set_edit_draft(text);
            session.commit_edit().await?;
        }
        Ok(())
    }

    /// A unique temporary SQLite path, mirroring the existing persistence tests.
    fn sqlite_path(prefix: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "sheetah-{prefix}-{}-{unique}.sqlite",
            std::process::id()
        ))
    }

    fn set_active_table(session: &SpreadsheetSession, id: Option<TableId>) {
        session.state_mut().table_id = id;
    }

    fn epoch_value(session: &SpreadsheetSession, guard: Guard) -> u64 {
        let epochs = session.epochs.lock().expect("epoch lock");
        match guard {
            Guard::All => epochs.table,
            Guard::Data => epochs.data,
            Guard::Rename => epochs.rename,
        }
    }

    async fn wait_for_epoch(session: &SpreadsheetSession, guard: Guard, initial: u64) {
        for _ in 0..1000 {
            if epoch_value(session, guard) > initial {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("command did not bump its epoch");
    }

    /// Hold the backend lock while a command is in flight, then point the shared state at another
    /// table so the completion must discard its result.
    async fn run_with_stale_table<F, Fut>(
        store: &Arc<RwLock<InMemoryBackend>>,
        session: &SpreadsheetSession,
        guard: Guard,
        command: F,
    ) -> Result<()>
    where
        F: FnOnce(SpreadsheetSession) -> Fut,
        Fut: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        let initial = epoch_value(session, guard);
        let held = store.write().await;
        let worker = tokio::spawn(command(session.clone()));
        wait_for_epoch(session, guard, initial).await;
        {
            let mut state = session.state_mut();
            state.table_id = Some(TableId::new(999));
        }
        drop(held);
        worker.await.expect("stale command task")
    }

    #[tokio::test]
    async fn open_seeds_a_zero_filled_active_table() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let state = session.state();
        assert_eq!(state.status, "ready");
        assert_eq!(state.table_id, Some(TableId::new(1)));
        assert_eq!(state.tables, vec![summary(1, "Sheet1")]);
        assert_eq!(state.backends.len(), 1);
        assert_eq!(state.backends[0].name, "session-test");
        assert_eq!(state.backends[0].kind, "In Memory (volatile)");
        assert_eq!(state.selected_backend.as_deref(), Some("session-test"));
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
    async fn adjacent_table_navigation_wraps_and_ignores_missing_active_table() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.create_table().await?;
        assert_eq!(session.state().table_id, Some(TableId::new(2)));

        session.select_adjacent_table(1).await?;
        assert_eq!(session.state().table_id, Some(TableId::new(1)));
        session.select_adjacent_table(-1).await?;
        assert_eq!(session.state().table_id, Some(TableId::new(2)));

        session.state_mut().table_id = None;
        session.select_adjacent_table(1).await?;
        assert_eq!(session.state().table_id, None);

        let empty = SpreadsheetSession::new(backend());
        empty.select_adjacent_table(1).await?;
        assert!(empty.state().tables.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn delta_undo_restores_value_and_widened_schema_and_redo_reapplies() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        // Widening edit: 9999999999 does not fit the seeded I32 column.
        session.start_edit();
        session.set_edit_draft("9999999999");
        session.dispatch(Command::Commit).await?;
        {
            let state = session.state();
            assert_eq!(state.cells[0][0], "9999999999");
            assert_eq!(
                state.column_schemas[0].kind,
                ColumnKind::Number(NumberKind::I64)
            );
        }
        session.dispatch(Command::Undo).await?;
        {
            let state = session.state();
            assert_eq!(state.cells[0][0], "0", "undo restores the cell");
            assert_eq!(
                state.column_schemas[0].kind,
                ColumnKind::Number(NumberKind::I32),
                "undo restores the pre-edit schema"
            );
        }
        session.dispatch(Command::Redo).await?;
        {
            let state = session.state();
            assert_eq!(state.cells[0][0], "9999999999", "redo reapplies");
            assert_eq!(
                state.column_schemas[0].kind,
                ColumnKind::Number(NumberKind::I64)
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn delta_undo_recalculates_formula_dependents() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        // B1 = A1 + 1, then edit A1: B's cache follows both ways.
        session.select_cell(1, 0);
        session.start_edit();
        session.set_edit_draft("=A1+1");
        session.dispatch(Command::Commit).await?;
        assert_eq!(session.state().cells[0][1], "1");
        session.select_cell(0, 0);
        session.start_edit();
        session.set_edit_draft("5");
        session.dispatch(Command::Commit).await?;
        assert_eq!(session.state().cells[0][1], "6");
        session.dispatch(Command::Undo).await?;
        {
            let state = session.state();
            assert_eq!(state.cells[0][0], "0");
            assert_eq!(state.cells[0][1], "1", "dependent recalculated on undo");
        }
        session.dispatch(Command::Redo).await?;
        {
            let state = session.state();
            assert_eq!(state.cells[0][0], "5");
            assert_eq!(state.cells[0][1], "6", "dependent recalculated on redo");
        }
        Ok(())
    }

    #[test]
    fn history_byte_cap_evicts_oldest_entries() {
        let session = SpreadsheetSession::new(backend());
        let entry = |restore_bytes: usize| HistoryEntry {
            command: Command::AddRow,
            replay: ReplayAction::AddRow,
            target: HistoryTarget::Created,
            restore: None,
            restore_bytes,
            backend_name: None,
            workspace_dir: None,
        };
        session.push_undo_entry(entry(HISTORY_BYTE_LIMIT / 2));
        session.push_undo_entry(entry(HISTORY_BYTE_LIMIT / 2));
        assert_eq!(session.undo_stack.lock().expect("undo lock").len(), 2);
        // A third half-cap entry pushes the total past the cap: the oldest
        // is evicted, the newest two remain.
        session.push_undo_entry(entry(HISTORY_BYTE_LIMIT / 2));
        let undo = session.undo_stack.lock().expect("undo lock");
        assert_eq!(undo.len(), 2);
        assert_eq!(
            undo.iter().map(|e| e.restore_bytes).sum::<usize>(),
            HISTORY_BYTE_LIMIT
        );
    }

    #[tokio::test]
    async fn cheap_accessors_agree_with_the_state_snapshot() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let state = session.state();

        assert_eq!(session.tables(), state.tables);
        assert_eq!(session.table_id(), state.table_id);
        assert_eq!(session.active_table_name(), state.active_table_name());
        assert_eq!(session.input_mode(), state.input_mode());
        assert_eq!(session.workspace_dir(), state.workspace_dir);
        assert_eq!(
            session.has_command_palette(),
            state.command_palette.is_some()
        );
        assert_eq!(session.has_command_step(), state.command_step.is_some());
        assert!(!session.palette_or_step_open());
        assert_eq!(session.path_prompt(), state.path_prompt);
        assert_eq!(session.column_editor(), state.column_editor);
        assert_eq!(session.next_view_name(), next_view_name(&state.views));
        assert_eq!(
            session.dimensions(),
            (state.cells.first().map_or(0, Vec::len), state.cells.len())
        );
        assert_eq!(session.cells(), state.cells);
        // with_state can read several fields under one brief lock.
        assert_eq!(
            session.with_state(|s| (s.table_id, s.input_mode())),
            (state.table_id, state.input_mode())
        );
        // Snapshots are stable: a later mutation copies-on-write and does
        // not disturb a snapshot a frontend is still rendering from.
        let snapshot = session.state();
        session.select_cell(2, 2);
        assert_eq!(snapshot.selected, Pos::default());
        assert_eq!(
            session.state().selected,
            Pos {
                column: Index::new(2),
                row: Index::new(2)
            }
        );
        Ok(())
    }

    #[tokio::test]
    async fn setting_table_tags_updates_state_and_persists() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let table = TableId::new(1);

        session
            .set_table_tags(table, vec!["#Sales".to_string(), "finance".to_string()])
            .await?;

        let state = session.state();
        assert_eq!(
            state.selected_table_tags,
            vec!["finance".to_string(), "sales".to_string()]
        );
        assert_eq!(
            state.available_tags,
            vec!["finance".to_string(), "sales".to_string()]
        );

        session.create_table().await?;
        assert!(session.state().selected_table_tags.is_empty());
        session.select_table(table).await?;
        assert_eq!(
            session.state().selected_table_tags,
            vec!["finance".to_string(), "sales".to_string()]
        );
        Ok(())
    }

    #[tokio::test]
    async fn tag_filter_returns_matching_tables_without_tree_traversal() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let first = TableId::new(1);
        session.create_table().await?;
        let second = TableId::new(2);

        session
            .set_table_tags(first, vec!["sales".to_string()])
            .await?;
        session
            .set_table_tags(second, vec!["ops".to_string()])
            .await?;

        session.begin_tag_filter();
        for ch in "#sales".chars() {
            session.push_tag_filter_char(ch);
        }
        session.apply_tag_filter().await?;

        let state = session.state();
        assert_eq!(state.tag_filter_draft, "#sales");
        assert_eq!(state.tag_filter.as_deref(), Some("sales"));
        assert_eq!(state.tag_results, vec![summary(1, "Sheet1")]);

        session.clear_tag_filter().await?;
        assert_eq!(session.state().tag_filter, None);
        assert!(session.state().tag_results.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn select_cell_and_select_table_switch_snapshot_and_clear_draft() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.create_table().await?;
        session.start_edit();
        session.set_edit_draft("99");

        session.select_cell(2, 3);
        let state = session.state();
        assert!(state.is_selected(2, 3));
        assert!(!state.editing);
        assert!(state.draft.is_empty());

        session.select_table(TableId::new(1)).await?;
        let state = session.state();
        assert_eq!(state.table_id, Some(TableId::new(1)));
        assert_eq!(state.status, "ready");
        assert!(state.draft.is_empty());
        assert!(!state.editing);

        session.select_table(TableId::new(1)).await?;
        assert_eq!(session.state().status, "ready");
        Ok(())
    }

    #[tokio::test]
    async fn move_selection_clamps_at_grid_edges_and_clears_draft() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.start_edit();
        session.set_edit_draft("42");

        session.move_selection(1, 1);
        let state = session.state();
        assert!(state.is_selected(1, 1));
        assert!(!state.editing);
        assert!(state.draft.is_empty());

        session.select_cell(3, 3);
        session.move_selection(1, 1);
        assert!(session.state().is_selected(3, 3));
        session.move_selection(-2, -2);
        assert!(session.state().is_selected(1, 1));
        Ok(())
    }

    #[tokio::test]
    async fn stale_save_cannot_overwrite_a_newer_status() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        let initial = session.epochs.lock().expect("epoch lock").data;
        let held = backend.write().await;
        let worker = {
            let session = session.clone();
            tokio::spawn(async move { session.save().await })
        };
        for _ in 0..100 {
            let started = {
                let epochs = session.epochs.lock().expect("epoch lock");
                epochs.data > initial
            };
            if started {
                break;
            }
            tokio::task::yield_now().await;
        }
        session.set_status("ready");
        session.bump(Guard::Data);
        drop(held);
        worker.await.expect("save task")?;
        assert_eq!(session.state().status, "ready");
        Ok(())
    }

    #[tokio::test]
    async fn cancel_delete_discards_the_pending_confirmation() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.request_delete();
        assert!(session.state().pending_delete.is_some());
        assert_eq!(session.state().input_mode(), InputMode::ConfirmDelete);

        session.cancel_delete();
        assert_eq!(session.state().pending_delete, None);
        assert_eq!(session.state().input_mode(), InputMode::Grid);
        Ok(())
    }

    #[test]
    fn column_headings_show_name_and_effective_schema() {
        let state = SpreadsheetState {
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
            ..SpreadsheetState::default()
        };
        assert_eq!(state.column_heading(0), "Amount · i32");
        assert_eq!(state.column_heading(1), "Note · text (manual)");
    }

    #[test]
    fn input_mode_uses_one_priority_order_for_every_frontend() {
        let mut state = SpreadsheetState {
            pending_delete: Some(TableId::new(1)),
            command_palette: Some(crate::command::CommandPalette::default()),
            column_editor: Some(ColumnEditor {
                column: 0,
                name: "Amount".to_string(),
                kind_index: 0,
            }),
            renaming: true,
            editing: true,
            ..SpreadsheetState::default()
        };
        assert_eq!(state.input_mode(), InputMode::ConfirmDelete);

        state.pending_delete = None;
        assert_eq!(state.input_mode(), InputMode::CommandPalette);
        state.command_palette = None;
        state.pending_column_delete = Some(1);
        assert_eq!(state.input_mode(), InputMode::ConfirmColumnDelete);
        state.pending_column_delete = None;
        assert_eq!(state.input_mode(), InputMode::ColumnEditor);
        state.column_editor = None;
        assert_eq!(state.input_mode(), InputMode::Renaming);
        state.renaming = false;
        state.path_prompt = Some(PathPrompt::ImportCsv);
        assert_eq!(state.input_mode(), InputMode::PathPrompt);
        state.path_prompt = None;
        assert_eq!(state.input_mode(), InputMode::Editing);
        state.editing = false;
        assert_eq!(state.input_mode(), InputMode::Grid);
    }

    #[test]
    fn confirmations_replace_each_other_instead_of_stacking() {
        let mut state = SpreadsheetState::default();
        assert_eq!(state.input_mode(), InputMode::Grid);

        state.pending_column_delete = Some(2);
        assert_eq!(state.input_mode(), InputMode::ConfirmColumnDelete);
        state.pending_delete = Some(TableId::new(1));
        assert_eq!(state.input_mode(), InputMode::ConfirmDelete);
    }

    #[test]
    fn displayed_cell_shows_the_draft_only_for_the_selected_cell() {
        let state = SpreadsheetState {
            cells: vec![vec!["0".to_string(), "1".to_string()]],
            selected: Pos {
                column: Index::new(0),
                row: Index::new(0),
            },
            draft: "42".to_string(),
            editing: true,
            ..SpreadsheetState::default()
        };
        assert_eq!(state.displayed_cell(0, 0), "42");
        assert_eq!(state.displayed_cell(1, 0), "1");
        assert_eq!(state.current_cell(), "0");
        assert_eq!(state.selected_column(), 0);
        assert_eq!(state.selected_row(), 0);
        assert_eq!(state.column_name(9), "J");
    }

    #[test]
    fn desired_column_width_fits_headings_and_caps_long_values() {
        let state = SpreadsheetState {
            cells: vec![vec!["0".to_string(), "x".repeat(64)]],
            column_names: vec!["Amount".to_string(), "Note".to_string()],
            column_schemas: vec![
                ColumnSchema::default(),
                ColumnSchema::manual(ColumnKind::Text),
            ],
            ..SpreadsheetState::default()
        };
        assert_eq!(state.desired_column_width(0), 15);
        assert_eq!(state.desired_column_width(1), 32);
    }

    #[test]
    fn desired_column_widths_match_per_column() {
        let mut state = SpreadsheetState {
            cells: vec![
                vec!["0".to_string(), "x".repeat(64), "a".to_string()],
                vec!["long value".to_string(), "y".to_string(), "bb".to_string()],
                vec!["3".to_string(), "z".to_string(), "hidden".to_string()],
            ],
            column_names: vec![
                "Amount".to_string(),
                "Note".to_string(),
                "Other".to_string(),
            ],
            column_schemas: vec![
                ColumnSchema::default(),
                ColumnSchema::manual(ColumnKind::Text),
                ColumnSchema::default(),
            ],
            ..SpreadsheetState::default()
        };
        state.row_order = vec![1]; // exclude stored rows to exercise displayed-row mapping.
        let expected = (0..state.cells.first().map_or(0, Vec::len))
            .map(|column| state.desired_column_width(column as u32))
            .collect::<Vec<_>>();
        let actual = state.desired_column_widths();
        assert_eq!(actual, expected);
    }

    #[test]
    fn desired_column_widths_cache_tracks_version_and_view() {
        let mut state = SpreadsheetState {
            cells: vec![
                vec!["short".to_string(), "x".to_string()],
                vec!["a much longer cell value here".to_string(), "y".to_string()],
            ],
            column_names: vec!["A".to_string(), "B".to_string()],
            column_schemas: vec![ColumnSchema::default(), ColumnSchema::default()],
            row_order: vec![0, 1],
            ..SpreadsheetState::default()
        };
        let initial = state.desired_column_widths();
        assert_eq!(
            state.desired_column_widths(),
            initial,
            "second call hits cache"
        );

        // A cell edit bumps cells_version: widths recompute (widest cell
        // now clamps at 32).
        state.cells[0][0] = "z".repeat(40);
        state.cells_version += 1;
        let after_edit = state.desired_column_widths();
        assert_eq!(after_edit[0], 32, "edit recomputed widths: {after_edit:?}");

        // Hiding the long row via the view changes widths without a
        // cells_version bump (the key covers sort/filters/row order):
        // only row 1 (29 chars) displays now.
        state.row_order = vec![1];
        let filtered = state.desired_column_widths();
        assert!(
            filtered[0] < after_edit[0],
            "filtered widths shrink: {filtered:?} vs {after_edit:?}"
        );
        assert_eq!(state.desired_column_widths(), filtered);
    }

    #[test]
    fn desired_column_widths_handles_empty_grids_selection_and_caps() {
        let empty = SpreadsheetState::default();
        assert!(empty.desired_column_widths().is_empty());

        let mut state = SpreadsheetState {
            cells: vec![vec!["short".to_string(), "x".to_string()]],
            column_names: vec!["A".to_string(), "B".to_string()],
            column_schemas: vec![ColumnSchema::default(), ColumnSchema::default()],
            ..SpreadsheetState::default()
        };
        state.selected.column = Index::new(0);
        state.selected.row = Index::new(0);
        state.editing = true;
        state.draft = "x".repeat(80);
        let widths = state.desired_column_widths();
        assert_eq!(widths[0], 32);
        assert_eq!(widths[1], 10);
    }

    #[test]
    fn capped_char_count_matches_full_count() {
        // Short path (exact count) and long path (capped leading-byte scan)
        // must agree below the cap, including multi-byte text over the
        // 48-byte short-path threshold, and clamp to the same width above it.
        for text in [
            "".to_string(),
            "abc".to_string(),
            "é".repeat(20),  // 40 bytes, 20 chars: short path
            "é".repeat(30),  // 60 bytes, 30 chars: long path, exact
            "é".repeat(100), // 200 bytes, 100 chars: capped at 31
            "x".repeat(80),
        ] {
            let expected = text.chars().count().min(31);
            assert_eq!(capped_char_count(&text), expected, "{text:?}");
        }
    }

    #[test]
    fn clamp_axis_handles_empty_grids_and_edges() {
        assert_eq!(clamp_axis(0, 5, 0), 0);
        assert_eq!(clamp_axis(2, 1, 4), 3);
        assert_eq!(clamp_axis(0, -2, 4), 0);
        assert_eq!(clamp_axis(3, 2, 4), 3);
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
        assert!(TableName::validate("Budget").is_ok());
        for blank in ["", "   "] {
            assert!(matches!(
                TableName::validate(blank),
                Err(SheetahError::InvalidTableName(_))
            ));
        }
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
            let ready = {
                let epochs = session.epochs.lock().expect("session epoch lock");
                epochs.rename > initial.rename && epochs.data > initial.data
            };
            if ready {
                break;
            }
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
        let invalid_column = SheetahError::InvalidColumnName("bad\nname".to_string());
        assert_eq!(
            error_status(&invalid_column),
            "error: column name cannot be empty or contain control characters"
        );
    }

    #[test]
    fn cell_values_parse_numbers_and_keep_text() {
        assert_eq!(parse_value("42").to_text(), "42");
        assert_eq!(parse_value("-7").to_text(), "-7");
        assert_eq!(parse_value("hello").to_text(), "hello");
        assert_eq!(parse_value("").to_text(), "");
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
    async fn sqlite_invalid_edit_can_be_corrected_and_committed() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-invalid-edit-{}-{unique}.sqlite",
            std::process::id()
        ));
        let store = Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
            name: "invalid-edit".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        })));
        let store: Arc<RwLock<dyn Backend>> = store;
        let session = SpreadsheetSession::opened(Arc::clone(&store)).await?;
        let id = session.state().table_id.expect("table id");

        session.start_edit();
        session.set_edit_draft("abc");
        session.commit_edit().await?;
        let rejected = session.state();
        assert!(rejected.status.starts_with("error:"));
        assert!(rejected.editing);
        assert_eq!(rejected.draft, "abc");
        assert_eq!(rejected.cells[0][0], "0");
        let snapshot = store.read().await.snapshot(&id).await?;
        assert_eq!(snapshot[0][0], "0");

        session.set_edit_draft("42");
        session.commit_edit().await?;
        let saved = session.state();
        assert_eq!(saved.status, "saved");
        assert_eq!(saved.cells[0][0], "42");
        let snapshot = store.read().await.snapshot(&id).await?;
        assert_eq!(snapshot[0][0], "42");
        std::fs::remove_file(path).ok();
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
    async fn inferred_numeric_edits_widen_from_every_start_kind() -> Result<()> {
        type WidenCase = (fn() -> Box<dyn Value>, &'static str, NumberKind);
        let cases: Vec<WidenCase> = vec![
            (|| Box::new(1i8), "200", NumberKind::I16),
            (|| Box::new(1i16), "40000", NumberKind::I32),
            (|| Box::new(1i32), "2147483648", NumberKind::I64),
            (|| Box::new(1i64), "9223372036854775808", NumberKind::F64),
            (|| Box::new(1i128), "9223372036854775808", NumberKind::F64),
            (|| Box::new(1.5f32), "1e300", NumberKind::F64),
            (|| Box::new(1.5f64), "1e300", NumberKind::F64),
        ];
        for (make_value, draft, expected) in cases {
            let backend = backend();
            let session = SpreadsheetSession::opened(backend.clone()).await?;
            seed_first_column(&backend, &session, make_value).await?;
            session.start_edit();
            session.set_edit_draft(draft);
            session.commit_edit().await?;
            assert_eq!(
                session.state().column_schemas[0].kind,
                ColumnKind::Number(expected),
                "draft {draft}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn inferred_kind_edits_cover_text_bool_date_and_empty_draft() -> Result<()> {
        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            seed_first_column(&store, &session, || Box::new("old".to_string())).await?;
            assert_eq!(session.state().column_schemas[0].kind, ColumnKind::Text);
            for draft in ["hello", "42"] {
                session.start_edit();
                session.set_edit_draft(draft);
                session.commit_edit().await?;
                assert_eq!(session.state().cells[0][0], draft);
                assert_eq!(session.state().column_schemas[0].kind, ColumnKind::Text);
            }
        }

        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            seed_first_column(&store, &session, || {
                parse_for(ColumnKind::Bool, "true").expect("bool value")
            })
            .await?;
            session.start_edit();
            session.set_edit_draft("true");
            session.commit_edit().await?;
            assert_eq!(session.state().cells[0][0], "true");
            assert_eq!(session.state().column_schemas[0].kind, ColumnKind::Bool);
        }

        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            seed_first_column(&store, &session, || {
                parse_for(ColumnKind::Date, "2026-01-02").expect("date value")
            })
            .await?;
            session.start_edit();
            session.set_edit_draft("2026-01-03");
            session.commit_edit().await?;
            assert_eq!(session.state().cells[0][0], "2026-01-03");
            assert_eq!(session.state().column_schemas[0].kind, ColumnKind::Date);
        }

        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            seed_first_column(&store, &session, || Box::new(1i32)).await?;
            session.start_edit();
            session.set_edit_draft("");
            session.commit_edit().await?;
            assert_eq!(session.state().cells[0][0], "");
            assert_eq!(session.state().status, "saved");
        }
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
    async fn set_column_schema_converts_valid_and_reports_invalid_cells() -> Result<()> {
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
            guard
                .set_cell(
                    id,
                    &Pos {
                        column: Index::new(0),
                        row: Index::new(1),
                    },
                    Box::new("42".to_string()),
                )
                .await?;
        }

        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I32)))
            .await?;

        let status = session.state().status.clone();
        assert!(status.starts_with("saved"), "got {status}");
        assert!(
            status.contains("1 invalid"),
            "one invalid cell reported; got {status}"
        );
        let guard = backend.read().await;
        let table = guard.get(&id).await?;
        assert_eq!(
            table.shape.field(field_id).expect("stored field").schema(),
            ColumnSchema::manual(ColumnKind::Number(NumberKind::I32))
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
    async fn incompatible_manual_type_converts_valid_and_reports_invalid() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        let id = session.state().table_id.expect("opened table");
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
        assert!(
            state.column_editor.is_none(),
            "conversion applies; invalid cells don't reject wholesale"
        );
        assert!(state.status.starts_with("saved"), "got {}", state.status);
        assert!(state.status.contains("invalid"), "got {}", state.status);
        Ok(())
    }

    #[tokio::test]
    async fn column_kind_dropdown_wraps_in_both_directions() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.begin_column_editor(0);
        session.select_column_editor_kind(0);
        session.cycle_column_editor_kind(-1);
        assert_eq!(
            session
                .state()
                .column_editor
                .clone()
                .expect("editor")
                .kind(),
            ColumnKind::Note
        );
        session.cycle_column_editor_kind(1);
        assert_eq!(
            session
                .state()
                .column_editor
                .clone()
                .expect("editor")
                .kind(),
            ColumnKind::Text
        );
        Ok(())
    }

    #[tokio::test]
    async fn commands_no_op_before_a_table_is_open() -> Result<()> {
        let session = SpreadsheetSession::new(backend());
        session.create_table().await?;
        session.begin_rename();
        session.push_rename_char('x');
        session.pop_rename_char();
        session.commit_rename().await?;

        session.begin_column_editor(0);
        session.set_column_editor_name("ignored");
        session.push_column_editor_char('x');
        session.pop_column_editor_char();
        session.cycle_column_editor_kind(1);
        session.select_column_editor_kind(usize::MAX);
        session.cancel_column_editor();
        session.commit_column_editor().await?;

        session.request_delete();
        session.cancel_delete();
        session.confirm_delete().await?;

        session.start_edit();
        session.push_edit_char('x');
        session.pop_edit_char();
        session.cancel_edit();
        session.commit_edit().await?;
        session.add_row().await?;
        session.add_column().await?;
        session.begin_filter(0);
        session.push_filter_char('x');
        session.pop_filter_char();
        session.cancel_filter();
        session.apply_filter().await?;
        session.clear_filter(0).await?;
        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
            .await?;

        let state = session.state();
        assert_eq!(state.status, "loading");
        assert!(state.column_editor.is_none());
        assert!(!state.editing);
        assert!(!state.renaming);
        assert_eq!(state.pending_delete, None);
        Ok(())
    }

    #[tokio::test]
    async fn column_editor_draft_helpers_cover_every_input() -> Result<()> {
        let backend = backend();
        let session = SpreadsheetSession::opened(backend.clone()).await?;
        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I16)))
            .await?;
        session.open().await?;

        session.set_status("error: stale");
        session.begin_column_editor(99);
        assert!(session.state().column_editor.is_none());

        session.begin_column_editor(0);
        let state = session.state();
        assert_eq!(state.status, "ready");
        let editor = state.column_editor.clone().expect("editor");
        assert_eq!(editor.name, "A");
        assert_eq!(editor.kind(), ColumnKind::Number(NumberKind::I16));

        session.push_column_editor_char('!');
        assert_eq!(
            session.state().column_editor.clone().expect("editor").name,
            "A!"
        );
        session.pop_column_editor_char();
        session.set_column_editor_name("Amount");
        assert_eq!(
            session.state().column_editor.clone().expect("editor").name,
            "Amount"
        );

        session.cycle_column_editor_kind(-1);
        assert_eq!(
            session
                .state()
                .column_editor
                .clone()
                .expect("editor")
                .kind(),
            ColumnKind::Number(NumberKind::I8)
        );
        session.select_column_editor_kind(2);
        assert_eq!(
            session
                .state()
                .column_editor
                .clone()
                .expect("editor")
                .kind(),
            ColumnKind::Number(NumberKind::I8)
        );
        session.select_column_editor_kind(usize::MAX);
        assert_eq!(
            session
                .state()
                .column_editor
                .clone()
                .expect("editor")
                .kind(),
            ColumnKind::Number(NumberKind::I8)
        );

        session.set_status("error: inside editor");
        session.cancel_column_editor();
        assert!(session.state().column_editor.is_none());
        assert_eq!(session.state().status, "ready");
        Ok(())
    }

    #[tokio::test]
    async fn rename_draft_helpers_edit_then_commit() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.begin_rename();
        session.set_rename_draft("  Budget  ");
        assert_eq!(session.state().rename_draft, "  Budget  ");
        session.push_rename_char('!');
        assert_eq!(session.state().rename_draft, "  Budget  !");
        session.pop_rename_char();
        assert_eq!(session.state().rename_draft, "  Budget  ");

        session.commit_rename().await?;
        let state = session.state();
        assert_eq!(state.tables[0].name, "Budget");
        assert!(!state.renaming);
        assert!(state.rename_draft.is_empty());
        assert_eq!(state.status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn stale_data_commands_ignore_completions_for_a_closed_table() -> Result<()> {
        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            session.start_edit();
            run_with_stale_table(&store, &session, Guard::Data, |session| async move {
                session.commit_edit().await
            })
            .await?;
            assert_eq!(session.state().status, "ready");
        }
        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            run_with_stale_table(&store, &session, Guard::Data, |session| async move {
                session.add_row().await
            })
            .await?;
            assert_eq!(session.state().status, "ready");
        }
        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            run_with_stale_table(&store, &session, Guard::Data, |session| async move {
                session.add_column().await
            })
            .await?;
            assert_eq!(session.state().status, "ready");
        }
        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            run_with_stale_table(&store, &session, Guard::Data, |session| async move {
                session
                    .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
                    .await
            })
            .await?;
            assert_eq!(session.state().status, "loading");
        }
        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            session.begin_column_editor(0);
            run_with_stale_table(&store, &session, Guard::Data, |session| async move {
                session.commit_column_editor().await
            })
            .await?;
            assert_eq!(session.state().status, "loading");
        }
        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            session.begin_rename();
            session.set_rename_draft("Budget");
            run_with_stale_table(&store, &session, Guard::Rename, |session| async move {
                session.commit_rename().await
            })
            .await?;
            assert_eq!(session.state().status, "loading");
        }
        {
            let store = backend();
            let session = SpreadsheetSession::opened(store.clone()).await?;
            session.request_delete();
            run_with_stale_table(&store, &session, Guard::All, |session| async move {
                session.confirm_delete().await
            })
            .await?;
            assert_eq!(session.state().status, "loading");
        }
        Ok(())
    }

    #[tokio::test]
    async fn commands_report_backend_errors_for_missing_tables() -> Result<()> {
        {
            let session = SpreadsheetSession::opened(backend()).await?;
            set_active_table(&session, Some(TableId::new(1)));
            session.select_table(TableId::new(999)).await?;
            assert!(session.state().status.starts_with("error:"));
        }
        {
            let session = SpreadsheetSession::opened(backend()).await?;
            set_active_table(&session, Some(TableId::new(999)));
            session.set_rename_draft("Budget");
            session.commit_rename().await?;
            assert!(session.state().status.starts_with("error:"));
        }
        {
            let session = SpreadsheetSession::opened(backend()).await?;
            session.begin_column_editor(0);
            set_active_table(&session, Some(TableId::new(999)));
            session.commit_column_editor().await?;
            assert!(session.state().status.starts_with("error:"));
        }
        {
            let session = SpreadsheetSession::opened(backend()).await?;
            {
                let mut state = session.state_mut();
                state.table_id = Some(TableId::new(999));
                state.pending_delete = Some(TableId::new(999));
            }
            session.confirm_delete().await?;
            assert!(session.state().status.starts_with("error:"));
        }
        {
            let session = SpreadsheetSession::opened(backend()).await?;
            session.start_edit();
            set_active_table(&session, Some(TableId::new(999)));
            session.commit_edit().await?;
            assert!(session.state().status.starts_with("error:"));
        }
        {
            let session = SpreadsheetSession::opened(backend()).await?;
            set_active_table(&session, Some(TableId::new(999)));
            session.add_row().await?;
            assert!(session.state().status.starts_with("error:"));
        }
        {
            let session = SpreadsheetSession::opened(backend()).await?;
            set_active_table(&session, Some(TableId::new(999)));
            session.add_column().await?;
            assert!(session.state().status.starts_with("error:"));
        }
        {
            let session = SpreadsheetSession::opened(backend()).await?;
            set_active_table(&session, Some(TableId::new(999)));
            session
                .set_column_schema(0, ColumnSchema::manual(ColumnKind::Text))
                .await?;
            assert!(session.state().status.starts_with("error:"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn open_and_save_report_sqlite_setup_failures() -> Result<()> {
        let options = || BackendOptions {
            name: "session-test".to_string(),
            version: "1".to_string(),
            relative_path: PathBuf::from("/dev/null/sheetah.sqlite"),
        };
        let store = Arc::new(RwLock::new(SqliteBackend::new(options())));
        let session = SpreadsheetSession::new(store);
        assert!(session.open().await.is_err());
        assert!(session.state().status.starts_with("error:"));

        let store = Arc::new(RwLock::new(SqliteBackend::new(options())));
        let session = SpreadsheetSession::new(store);
        session.save().await?;
        assert!(session.state().status.starts_with("error:"));
        Ok(())
    }

    #[test]
    fn numeric_widening_rejects_mixed_family_columns() {
        let schema = ColumnSchema {
            kind: ColumnKind::Number(NumberKind::I32),
            source: crate::schema::SchemaSource::Inferred,
        };
        let text: Box<dyn Value> = Box::new("not numeric".to_string());
        let column = vec![text];
        assert!(value_for_edit(schema, "42", &column).is_err());
    }

    #[tokio::test]
    async fn stale_and_out_of_range_inputs_are_ignored() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let active = session.state().table_id.expect("active table");

        {
            let mut state = session.state_mut();
            state.pending_delete = Some(TableId::new(999));
        }
        session.confirm_delete().await?;
        let state = session.state();
        assert_eq!(state.table_id, Some(active));
        assert_eq!(state.pending_delete, None);
        assert_eq!(state.status, "ready");

        session.begin_column_editor(0);
        session
            .state_mut()
            .column_editor
            .as_mut()
            .expect("editor")
            .column = 99;
        session.commit_column_editor().await?;
        assert!(session.state().column_editor.is_some());
        assert_eq!(session.state().status, "ready");

        session.cancel_column_editor();
        session.select_cell(99, 0);
        session.start_edit();
        session.push_edit_char('x');
        session.commit_edit().await?;
        assert_eq!(session.state().status, "ready");

        session
            .set_column_schema(99, ColumnSchema::manual(ColumnKind::Text))
            .await?;
        assert_eq!(session.state().status, "ready");
        Ok(())
    }

    fn set_test_cells(session: &SpreadsheetSession, cells: Vec<Vec<&str>>) {
        let mut state = session.state_mut();
        let columns = cells.first().map_or(0, Vec::len);
        state.cells = cells
            .into_iter()
            .map(|row| row.into_iter().map(str::to_owned).collect())
            .collect();
        state.column_field_ids = (1..=columns as u32).collect();
        state.column_names = (0..columns).map(spreadsheet_column_name).collect();
        state.column_schemas = vec![ColumnSchema::default(); columns];
    }

    #[test]
    fn column_heading_shows_the_active_sort_direction() {
        let mut state = SpreadsheetState {
            column_names: vec!["Value".to_string(), "Other".to_string()],
            column_schemas: vec![ColumnSchema::default(); 2],
            ..SpreadsheetState::default()
        };
        assert_eq!(state.column_heading(0), "Value · text");
        state.sort = Some(ColumnSort {
            column: 0,
            field_id: 1,
            order: SortOrder::Ascending,
        });
        assert_eq!(state.column_heading(0), "Value · text ▲");
        assert_eq!(state.column_heading(1), "Other · text");
        state.sort = Some(ColumnSort {
            column: 0,
            field_id: 1,
            order: SortOrder::Descending,
        });
        assert_eq!(state.column_heading(0), "Value · text ▼");
    }

    #[test]
    fn natural_comparator_orders_numbers_and_digit_runs() {
        assert_eq!(compare_cell_values("2", "10", false), Ordering::Less);
        assert_eq!(
            compare_cell_values("item2", "item10", false),
            Ordering::Less
        );
        assert_eq!(
            compare_cell_values("item10", "item2", false),
            Ordering::Greater
        );
        assert_eq!(
            compare_cell_values("Item1", "item1", false),
            Ordering::Equal
        );
        assert_eq!(compare_cell_values("", "a", false), Ordering::Greater);
        assert_eq!(compare_cell_values("a", "", false), Ordering::Less);
        // Blanks stay at the end in both directions.
        assert_eq!(compare_cell_values("", "a", true), Ordering::Greater);
        assert_eq!(compare_cell_values("2", "10", true), Ordering::Greater);
    }

    #[tokio::test]
    async fn sorting_reorders_display_rows_without_touching_stored_order() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_test_cells(
            &session,
            vec![vec!["10"], vec!["2"], vec![""], vec!["item10"]],
        );

        session.cycle_sort(0).await;
        let state = session.state();
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        assert_eq!(state.row_order, vec![1, 0, 3, 2]);
        assert_eq!(state.displayed_cell(0, 0), "2");
        assert_eq!(state.displayed_cell(0, 2), "item10");
        assert_eq!(state.displayed_cell(0, 3), "");
        // Stored order is untouched.
        assert_eq!(
            state.cells,
            vec![
                vec!["10".to_string()],
                vec!["2".to_string()],
                vec!["".to_string()],
                vec!["item10".to_string()],
            ]
        );

        session.cycle_sort(0).await;
        let state = session.state();
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Descending)
        );
        assert_eq!(state.row_order, vec![3, 0, 1, 2]);

        session.cycle_sort(0).await;
        let state = session.state();
        assert_eq!(state.sort, None);
        assert_eq!(state.row_order, vec![0, 1, 2, 3]);
        Ok(())
    }

    #[tokio::test]
    async fn sorting_keeps_the_selected_stored_row_selected() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
        session.select_cell(0, 0);

        session.cycle_sort(0).await;
        let state = session.state();
        assert_eq!(state.row_order, vec![1, 0]);
        assert_eq!(state.selected_row(), 1);
        assert_eq!(state.current_cell(), "10");
        assert_eq!(state.displayed_cell(0, 1), "10");
        Ok(())
    }

    #[tokio::test]
    async fn sorting_is_ignored_for_a_missing_column() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.cycle_sort(99).await;
        let state = session.state();
        assert_eq!(state.sort, None);
        assert_eq!(state.row_order, vec![0, 1, 2, 3]);
        Ok(())
    }

    #[tokio::test]
    async fn switching_tables_restores_each_tables_stored_view_sort() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let first = session.state().table_id.expect("opened table");
        let values: Values = ["b", "a", "c", "d"]
            .into_iter()
            .map(|value| Box::new(value.to_string()) as Box<dyn Value>)
            .collect();
        store
            .write()
            .await
            .set_data(
                first,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                Values2D::new(Index::new(1), Index::new(4), values)?,
            )
            .await?;
        session.open().await?;

        session.cycle_sort(0).await;
        assert_eq!(session.state().row_order, vec![1, 0, 2, 3]);

        // A freshly created table has no stored views, so it starts unsorted.
        session.create_table().await?;
        let state = session.state();
        assert_eq!(state.sort, None);
        assert_eq!(state.row_order.len(), state.cells.len());
        assert_eq!(
            state.row_order,
            (0..state.cells.len() as u32).collect::<Vec<_>>()
        );

        // Switching back loads the first table's stored view sort.
        session.select_table(first).await?;
        let state = session.state();
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        assert_eq!(state.row_order, vec![1, 0, 2, 3]);
        assert_eq!(state.displayed_cell(0, 0), "a");
        assert_eq!(state.column_heading(0), "A · text ▲");
        Ok(())
    }

    #[tokio::test]
    async fn sorted_edits_are_written_to_the_stored_row() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let values: Values = ["b", "a", "c", "d"]
            .into_iter()
            .map(|value| Box::new(value.to_string()) as Box<dyn Value>)
            .collect();
        store
            .write()
            .await
            .set_data(
                id,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                Values2D::new(Index::new(1), Index::new(4), values)?,
            )
            .await?;
        session.open().await?;

        session.cycle_sort(0).await;
        let state = session.state();
        assert_eq!(state.row_order, vec![1, 0, 2, 3]);
        assert_eq!(state.displayed_cell(0, 0), "a");

        // Display row 0 is stored row 1; commit the edit there, not at stored row 0.
        session.select_cell(0, 0);
        session.start_edit();
        session.pop_edit_char();
        session.push_edit_char('z');
        session.commit_edit().await?;

        let snapshot = store.read().await.snapshot(&id).await?;
        assert_eq!(snapshot[0][0], "b");
        assert_eq!(snapshot[1][0], "z");

        let state = session.state();
        assert_eq!(state.row_order, vec![0, 2, 3, 1]);
        assert_eq!(state.selected_row(), 3);
        assert_eq!(state.current_cell(), "z");
        assert_eq!(state.displayed_cell(0, 3), "z");
        Ok(())
    }

    #[tokio::test]
    async fn cycling_a_sort_persists_the_active_view_definition() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
        let id = session.state().table_id.expect("opened table");

        session.cycle_sort(0).await;
        let state = session.state();
        let view = state.views.first().expect("active view");
        assert_eq!(view.spec.sorts, vec![(1, SortOrder::Ascending)]);
        assert_eq!(state.status, "saved");

        let stored = store.read().await.list_views(id).await?;
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].spec.sorts, vec![(1, SortOrder::Ascending)]);

        // Cycling back to unsorted clears the stored sorts instead of resurrecting the old
        // order on the next load.
        session.cycle_sort(0).await;
        session.cycle_sort(0).await;
        let stored = store.read().await.list_views(id).await?;
        assert_eq!(stored.len(), 1);
        assert!(stored[0].spec.sorts.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn view_sorts_survive_a_full_restart() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-view-restart-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: "view-restart".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        session.start_edit();
        session.set_edit_draft("2");
        session.commit_edit().await?;
        session.select_cell(0, 1);
        session.start_edit();
        session.set_edit_draft("10");
        session.commit_edit().await?;

        session.cycle_sort(0).await;
        let state = session.state();
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        // The seeded cells are "0"; ascending order is 0, 0, 2, 10.
        assert_eq!(state.row_order, vec![2, 3, 0, 1]);

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        assert_eq!(state.row_order, vec![2, 3, 0, 1]);
        // An unnamed column round-trips as "unnamed"; the restored marker is what matters.
        assert!(state.column_heading(0).ends_with("▲"));
        let view = state.views.first().expect("restored view");
        assert_eq!(view.spec.sorts, vec![(1, SortOrder::Ascending)]);
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn a_stored_sort_for_a_missing_column_is_ignored_on_load() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let mut view = ViewDefinition::implicit(id);
        view.spec.sorts = vec![(99, SortOrder::Ascending)];
        store.write().await.set_view(&view).await?;

        session.open().await?;
        let state = session.state();
        assert_eq!(state.sort, None);
        assert_eq!(state.row_order, vec![0, 1, 2, 3]);
        // The definition is still listed untouched; only the restored sort is skipped.
        let loaded = state.views.first().expect("stored view");
        assert_eq!(loaded.spec.sorts, vec![(99, SortOrder::Ascending)]);
        Ok(())
    }

    #[tokio::test]
    async fn removing_a_table_drops_its_stored_views() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        session.create_table().await?;
        let removed = session.state().table_id.expect("created table");
        session.cycle_sort(0).await;
        assert_eq!(store.read().await.list_views(removed).await?.len(), 1);

        {
            let mut state = session.state_mut();
            state.pending_delete = Some(removed);
        }
        session.confirm_delete().await?;

        assert!(store.read().await.list_views(removed).await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn stored_views_keep_their_identity_and_order() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let mut first = ViewDefinition::implicit(id);
        first.name = "first".to_string();
        first.ordinal = 1;
        first.spec.sorts = vec![(1, SortOrder::Ascending)];
        let mut second = ViewDefinition::implicit(id);
        second.id = crate::view::ViewId::new(2);
        second.name = "second".to_string();
        second.ordinal = 0;
        store.write().await.set_view(&first).await?;
        store.write().await.set_view(&second).await?;

        let views = store.read().await.list_views(id).await?;
        assert_eq!(
            views
                .iter()
                .map(|view| view.name.as_str())
                .collect::<Vec<_>>(),
            vec!["second", "first"]
        );

        // Upserting by identity replaces instead of duplicating.
        first.spec.sorts = vec![(2, SortOrder::Descending)];
        store.write().await.set_view(&first).await?;
        let views = store.read().await.list_views(id).await?;
        assert_eq!(views.len(), 2);
        assert_eq!(views[1].spec.sorts, vec![(2, SortOrder::Descending)]);

        // Other tables are unaffected.
        session.create_table().await?;
        let other = session.state().table_id.expect("created table");
        assert!(store.read().await.list_views(other).await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn loading_a_table_restores_its_stored_active_view() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let mut first = ViewDefinition::implicit(id);
        first.spec.sorts = vec![(1, SortOrder::Descending)];
        let mut second = ViewDefinition::implicit(id);
        second.id = ViewId::new(2);
        second.name = "second".to_string();
        second.ordinal = 1;
        second.spec.sorts = vec![(1, SortOrder::Ascending)];
        {
            let mut guard = store.write().await;
            guard.set_view(&first).await?;
            guard.set_view(&second).await?;
            guard.set_active_view(id, Some(second.id)).await?;
        }

        session.open().await?;
        let state = session.state();
        assert_eq!(state.views.len(), 2);
        assert_eq!(state.active_view, second.id);
        assert_eq!(state.active_view_name(), "second");
        // The active view's own sort is restored, not the first listed view's.
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        assert_eq!(state.status, "ready");
        Ok(())
    }

    #[tokio::test]
    async fn a_stale_active_view_id_falls_back_to_the_first_listed_view() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let mut only = ViewDefinition::implicit(id);
        only.name = "only".to_string();
        {
            let mut guard = store.write().await;
            guard.set_view(&only).await?;
            guard.set_active_view(id, Some(ViewId::new(99))).await?;
        }

        session.open().await?;
        let state = session.state();
        assert_eq!(state.active_view, only.id);
        assert_eq!(state.active_view_name(), "only");
        assert_eq!(state.sort, None);
        Ok(())
    }

    #[tokio::test]
    async fn cycling_a_sort_updates_the_active_view_not_the_first_listed_one() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
        let mut first = ViewDefinition::implicit(id);
        first.name = "first".to_string();
        let mut second = ViewDefinition::implicit(id);
        second.id = ViewId::new(2);
        second.name = "second".to_string();
        second.ordinal = 1;
        {
            let mut guard = store.write().await;
            guard.set_view(&first).await?;
            guard.set_view(&second).await?;
            guard.set_active_view(id, Some(second.id)).await?;
        }
        session.open().await?;
        assert_eq!(session.state().active_view, second.id);

        session.cycle_sort(0).await;
        let state = session.state();
        let active = state.active_view_definition().expect("active view");
        assert_eq!(active.name, "second");
        assert_eq!(active.spec.sorts, vec![(1, SortOrder::Ascending)]);
        assert_eq!(state.status, "saved");

        // The first listed view's stored spec is untouched, and the rows agree.
        let stored = store.read().await.list_views(id).await?;
        assert_eq!(stored.len(), 2);
        let stored_first = stored
            .iter()
            .find(|view| view.id == first.id)
            .expect("first view row");
        assert!(stored_first.spec.sorts.is_empty());
        let stored_second = stored
            .iter()
            .find(|view| view.id == second.id)
            .expect("second view row");
        assert_eq!(stored_second.spec.sorts, vec![(1, SortOrder::Ascending)]);
        Ok(())
    }

    #[tokio::test]
    async fn creating_a_view_stores_it_keeps_the_default_and_switches_to_it() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");

        session.create_view("Q3 Summary").await?;
        let state = session.state();
        assert_eq!(state.views.len(), 2);
        assert_eq!(state.views[0].name, "default");
        assert_eq!(state.views[1].name, "Q3 Summary");
        assert_eq!(state.active_view, state.views[1].id);
        assert_eq!(state.active_view_name(), "Q3 Summary");
        // A fresh view presents the stored row order with no sort of its own.
        assert_eq!(state.sort, None);
        assert_eq!(
            state.row_order,
            (0..state.cells.len() as u32).collect::<Vec<_>>()
        );
        assert_eq!(state.status, "saved");

        // The stored rows and meta agree with the session state.
        let guard = store.read().await;
        let stored = guard.list_views(id).await?;
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[0].name, "default");
        assert_eq!(stored[1].name, "Q3 Summary");
        assert_eq!(guard.active_view(id).await?, Some(state.active_view));
        Ok(())
    }

    #[tokio::test]
    async fn creating_a_view_refuses_blank_and_duplicate_names() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");

        session.create_view("   ").await?;
        assert_eq!(session.state().status, "error: view name cannot be empty");

        // The implicit default view is listed in the session, so its name is taken too.
        session.create_view("default").await?;
        assert_eq!(
            session.state().status,
            "error: a view with that name already exists"
        );

        // Nothing was stored by the refused commands.
        assert!(store.read().await.list_views(id).await?.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn renaming_a_view_updates_its_stored_row() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        session.create_view("Q3").await?;
        session.create_view("Other").await?;
        let q3 = session
            .state()
            .views
            .iter()
            .find(|view| view.name == "Q3")
            .expect("Q3 view")
            .id;
        session.select_view(q3).await;

        session.begin_view_rename();
        assert_eq!(session.state().view_rename_draft, "Q3");
        for character in " Summary".chars() {
            session.push_view_rename_char(character);
        }
        session.pop_view_rename_char();
        session.push_view_rename_char('!');
        session.commit_view_rename().await?;

        let state = session.state();
        assert!(!state.renaming_view);
        assert_eq!(state.active_view_name(), "Q3 Summar!");
        assert_eq!(state.status, "saved");

        // A duplicate name is refused and keeps the draft open for correction.
        session.begin_view_rename();
        session.set_view_rename_draft("Other");
        session.commit_view_rename().await?;
        let state = session.state();
        assert_eq!(state.status, "error: a view with that name already exists");
        assert!(state.renaming_view);

        session.set_view_rename_draft("   ");
        session.commit_view_rename().await?;
        assert_eq!(session.state().status, "error: view name cannot be empty");
        session.cancel_view_rename();
        assert!(!session.state().renaming_view);
        assert_eq!(session.state().status, "ready");

        // The stored rows agree: one renamed row, the duplicate untouched.
        let stored = store.read().await.list_views(id).await?;
        assert!(stored.iter().any(|view| view.name == "Q3 Summar!"));
        assert!(stored.iter().any(|view| view.name == "Other"));
        assert!(stored.iter().all(|view| view.name != "Q3"));
        Ok(())
    }

    #[tokio::test]
    async fn deleting_the_last_view_is_refused() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let only = session.state().active_view;

        // The implicit view a fresh table starts with is the last one; it cannot be deleted.
        session.delete_view(only).await?;
        assert_eq!(session.state().status, "error: cannot delete the last view");
        assert_eq!(session.state().views.len(), 1);
        assert!(store.read().await.list_views(id).await?.is_empty());

        // The same refusal applies once the views are stored rows.
        session.create_view("Only").await?;
        session.delete_view(session.state().active_view).await?;
        assert_eq!(session.state().views.len(), 1);
        session.delete_view(session.state().active_view).await?;
        assert_eq!(session.state().status, "error: cannot delete the last view");
        assert_eq!(store.read().await.list_views(id).await?.len(), 1);
        assert_eq!(store.read().await.list_views(id).await?[0].name, "default");
        Ok(())
    }

    #[tokio::test]
    async fn deleting_the_active_view_falls_back_to_the_first_listed_remaining_view() -> Result<()>
    {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        session.create_view("second").await?;
        session.create_view("third").await?;

        // The active view is "third"; deleting it falls back to the first listed remaining view.
        session.delete_view(session.state().active_view).await?;
        let state = session.state();
        assert_eq!(state.views.len(), 2);
        assert_eq!(state.active_view_name(), "default");
        assert_eq!(state.status, "saved");
        assert_eq!(
            store.read().await.active_view(id).await?,
            Some(state.active_view)
        );

        // Deleting a non-active view leaves the selection alone.
        let second = state
            .views
            .iter()
            .find(|view| view.name == "second")
            .expect("second view")
            .id;
        session.delete_view(second).await?;
        let state = session.state();
        assert_eq!(state.views.len(), 1);
        assert_eq!(state.active_view_name(), "default");
        assert_eq!(
            store.read().await.active_view(id).await?,
            Some(state.active_view)
        );

        // An unknown id is a no-op, not an error.
        let status = state.status.clone();
        session.delete_view(ViewId::new(999)).await?;
        let state = session.state();
        assert_eq!(state.views.len(), 1);
        assert_eq!(state.status, status);
        Ok(())
    }

    #[tokio::test]
    async fn deleting_the_first_listed_active_view_falls_back_to_the_next_one() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        session.create_view("second").await?;
        let default = session.state().views[0].id;

        session.select_view(default).await;
        session.delete_view(default).await?;

        let state = session.state();
        assert_eq!(state.views.len(), 1);
        assert_eq!(state.active_view_name(), "second");
        assert_eq!(
            store.read().await.active_view(id).await?,
            Some(state.active_view)
        );
        Ok(())
    }

    #[tokio::test]
    async fn switching_views_restores_each_views_own_sort() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
        let id = session.state().table_id.expect("opened table");
        session.create_view("ascending").await?;
        session.create_view("descending").await?;
        let ascending = session
            .state()
            .views
            .iter()
            .find(|view| view.name == "ascending")
            .expect("ascending view")
            .id;
        let descending = session
            .state()
            .views
            .iter()
            .find(|view| view.name == "descending")
            .expect("descending view")
            .id;

        session.select_view(ascending).await;
        session.cycle_sort(0).await;
        session.select_view(descending).await;
        session.cycle_sort(0).await;
        session.cycle_sort(0).await;
        assert_eq!(
            session.state().sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Descending)
        );

        // Switching restores each view's own sort and row order, keeping the selection on the
        // same underlying row.
        session.select_cell(0, 1);
        let selected_stored = session.state().stored_row(1);
        session.select_view(ascending).await;
        let state = session.state();
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        assert_eq!(state.row_order, vec![1, 0]);
        assert!(state.column_heading(0).ends_with("▲"));
        assert_eq!(state.stored_row(state.selected_row()), selected_stored);
        assert_eq!(state.status, "ready");

        session.select_view(descending).await;
        let state = session.state();
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Descending)
        );
        assert_eq!(state.row_order, vec![0, 1]);
        assert!(state.column_heading(0).ends_with("▼"));

        // Each stored row carries its own spec.
        let stored = store.read().await.list_views(id).await?;
        let stored_ascending = stored
            .iter()
            .find(|view| view.id == ascending)
            .expect("ascending row");
        assert_eq!(stored_ascending.spec.sorts, vec![(1, SortOrder::Ascending)]);
        let stored_descending = stored
            .iter()
            .find(|view| view.id == descending)
            .expect("descending row");
        assert_eq!(
            stored_descending.spec.sorts,
            vec![(1, SortOrder::Descending)]
        );
        Ok(())
    }

    #[tokio::test]
    async fn cycling_views_wraps_around_the_list() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let initial = session.state().active_view;

        // A single view cycles onto itself.
        session.select_adjacent_view(1).await;
        assert_eq!(session.state().active_view, initial);

        session.create_view("second").await?;
        session.create_view("third").await?;
        // The active view is "third"; cycling wraps to the first listed view.
        session.select_adjacent_view(1).await;
        assert_eq!(session.state().active_view_name(), "default");
        session.select_adjacent_view(1).await;
        assert_eq!(session.state().active_view_name(), "second");
        session.select_adjacent_view(1).await;
        assert_eq!(session.state().active_view_name(), "third");
        session.select_adjacent_view(-1).await;
        assert_eq!(session.state().active_view_name(), "second");
        Ok(())
    }

    #[tokio::test]
    async fn each_table_restores_its_own_active_view_and_sort_across_a_restart() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-view-active-restart-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: "view-active-restart".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let store = Arc::new(RwLock::new(SqliteBackend::new(options.clone())));
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let first_table = session.state().table_id.expect("first table");
        session.select_cell(0, 0);
        session.start_edit();
        session.set_edit_draft("10");
        session.commit_edit().await?;
        session.select_cell(0, 1);
        session.start_edit();
        session.set_edit_draft("2");
        session.commit_edit().await?;
        session.create_view("by-amount").await?;
        session.cycle_sort(0).await;

        // A second table keeps its own active view, independent of the first.
        session.create_table().await?;
        let second_table = session.state().table_id.expect("second table");
        assert_ne!(first_table, second_table);
        session.create_view("notes").await?;
        session.cycle_sort(0).await;
        session.cycle_sort(0).await;

        // Switching tables restores each table's own active view and its sort.
        session.select_table(first_table).await?;
        let state = session.state();
        assert_eq!(state.active_view_name(), "by-amount");
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        assert_eq!(state.row_order, vec![2, 3, 1, 0]);
        assert_eq!(
            store.read().await.active_view(first_table).await?,
            Some(state.active_view)
        );

        session.select_table(second_table).await?;
        let state = session.state();
        assert_eq!(state.active_view_name(), "notes");
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Descending)
        );

        // A full restart restores the active table, its active view, and that view's sort.
        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.table_id, Some(second_table));
        assert_eq!(state.active_view_name(), "notes");
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Descending)
        );

        // The first table's stored selection survived as well.
        reopened.select_table(first_table).await?;
        let state = reopened.state();
        assert_eq!(state.active_view_name(), "by-amount");
        assert_eq!(
            state.sort.as_ref().map(|sort| sort.order.clone()),
            Some(SortOrder::Ascending)
        );
        assert_eq!(state.row_order, vec![2, 3, 1, 0]);

        // Switching within the restarted table still restores each view's own sort.
        let default = state
            .views
            .iter()
            .find(|view| view.name == "default")
            .expect("default view")
            .id;
        reopened.select_view(default).await;
        assert_eq!(reopened.state().sort, None);
        assert_eq!(
            reopened.state().row_order,
            (0..reopened.state().cells.len() as u32).collect::<Vec<_>>()
        );
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[test]
    fn an_implicit_view_spec_stores_no_sorts_by_default() {
        let view = ViewDefinition::implicit(TableId::new(1));
        assert_eq!(view.spec, ViewSpec::default());
        assert!(serde_json::to_string(&view.spec).is_ok());
    }

    #[test]
    fn column_heading_marks_filtered_columns() {
        let mut state = SpreadsheetState {
            column_names: vec!["Value".to_string(), "Other".to_string()],
            column_schemas: vec![ColumnSchema::default(); 2],
            ..SpreadsheetState::default()
        };
        assert_eq!(state.column_heading(0), "Value · text");
        state.filters = vec![ColumnFilter {
            column: 0,
            field_id: 1,
            predicate: Predicate::Contains("x".to_string()),
        }];
        // The `▽` marker sits next to the sort marker: the column shows a subset of the rows.
        assert_eq!(state.column_heading(0), "Value · text ▽");
        assert_eq!(state.column_heading(1), "Other · text");
    }

    #[tokio::test]
    async fn filtering_hides_rows_without_touching_stored_cells() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_test_cells(
            &session,
            vec![vec!["10"], vec!["2"], vec![""], vec!["item10"]],
        );

        session.begin_filter(0);
        for ch in "1".chars() {
            session.push_filter_char(ch);
        }
        session.apply_filter().await?;

        let state = session.state();
        assert_eq!(state.row_order, vec![0, 3]);
        assert_eq!(state.displayed_cell(0, 0), "10");
        assert_eq!(state.displayed_cell(0, 1), "item10");
        assert_eq!(state.column_heading(0), "A · text ▽");
        // Stored cells and their order are untouched.
        assert_eq!(
            state.cells,
            vec![
                vec!["10".to_string()],
                vec!["2".to_string()],
                vec!["".to_string()],
                vec!["item10".to_string()],
            ]
        );
        assert_eq!(state.filters.len(), 1);
        assert_eq!(state.status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn equals_and_nonblank_predicates_trim_and_ignore_case() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_test_cells(
            &session,
            vec![vec!["abc"], vec![" ABC "], vec!["x"], vec![""]],
        );

        session.begin_filter(0);
        for ch in "=abc".chars() {
            session.push_filter_char(ch);
        }
        session.apply_filter().await?;
        assert_eq!(session.state().row_order, vec![0, 1]);

        // `*` keeps only rows whose cell is not blank.
        session.clear_filter(0).await?;
        session.begin_filter(0);
        session.push_filter_char('*');
        session.apply_filter().await?;
        assert_eq!(session.state().row_order, vec![0, 1, 2]);
        Ok(())
    }

    #[tokio::test]
    async fn sorting_and_filtering_compose_into_visible_order() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_test_cells(
            &session,
            vec![
                vec!["10", "x"],
                vec!["2", "y"],
                vec!["7", "x"],
                vec!["", "x"],
            ],
        );

        session.cycle_sort(0).await;
        session.begin_filter(1);
        for ch in "x".chars() {
            session.push_filter_char(ch);
        }
        session.apply_filter().await?;

        let state = session.state();
        // Sorted ascending (2, 7, 10, blank) and then filtered to rows whose column B has "x".
        assert_eq!(state.row_order, vec![2, 0, 3]);
        assert_eq!(state.displayed_cell(0, 0), "7");
        assert_eq!(state.displayed_cell(0, 1), "10");
        assert_eq!(state.displayed_cell(0, 2), "");
        assert_eq!(state.column_heading(0), "A · text ▲");
        assert_eq!(state.column_heading(1), "B · text ▽");
        // The active view stores both the sort and the filter.
        let view = state.views.first().expect("active view");
        assert_eq!(view.spec.sorts, vec![(1, SortOrder::Ascending)]);
        assert_eq!(
            view.spec.filters,
            vec![ViewFilter {
                field: 2,
                predicate: Predicate::Contains("x".to_string()),
            }]
        );
        Ok(())
    }

    #[tokio::test]
    async fn clearing_a_filter_restores_every_row() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        set_test_cells(
            &session,
            vec![vec!["10"], vec!["2"], vec![""], vec!["item10"]],
        );
        let id = session.state().table_id.expect("opened table");

        session.begin_filter(0);
        session.push_filter_char('1');
        session.apply_filter().await?;
        assert_eq!(session.state().row_order, vec![0, 3]);

        session.clear_filter(0).await?;
        let state = session.state();
        assert!(state.filters.is_empty());
        assert_eq!(state.row_order, vec![0, 1, 2, 3]);
        assert_eq!(state.column_heading(0), "A · text");

        // The stored definition no longer carries the filter.
        let stored = store.read().await.list_views(id).await?;
        assert_eq!(stored.len(), 1);
        assert!(stored[0].spec.filters.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn applying_a_filter_persists_the_active_view_definition() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        set_test_cells(&session, vec![vec!["10"], vec!["2"]]);
        let id = session.state().table_id.expect("opened table");

        session.set_filter_draft(0, "=10");
        session.apply_filter().await?;
        let state = session.state();
        assert_eq!(state.row_order, vec![0]);
        assert_eq!(state.status, "saved");

        let stored = store.read().await.list_views(id).await?;
        assert_eq!(stored.len(), 1);
        assert_eq!(
            stored[0].spec.filters,
            vec![ViewFilter {
                field: 1,
                predicate: Predicate::Equals("10".to_string()),
            }]
        );

        // An empty draft clears the stored filter instead of resurrecting it on the next load.
        session.set_filter_draft(0, "");
        session.apply_filter().await?;
        let stored = store.read().await.list_views(id).await?;
        assert!(stored[0].spec.filters.is_empty());
        assert_eq!(session.state().row_order, vec![0, 1]);
        Ok(())
    }

    #[tokio::test]
    async fn filter_draft_helpers_edit_then_apply_or_cancel() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;

        // Opening a filter for a missing column is a no-op.
        session.begin_filter(99);
        assert!(session.state().filter_draft.is_none());

        session.begin_filter(1);
        let draft = session.state().filter_draft.clone().expect("filter draft");
        assert_eq!(draft.column, 1);
        assert_eq!(draft.text, "");

        session.push_filter_char('!');
        session.push_filter_char('x');
        session.pop_filter_char();
        assert_eq!(
            session
                .state()
                .filter_draft
                .clone()
                .expect("filter draft")
                .text,
            "!"
        );

        session.cancel_filter();
        assert!(session.state().filter_draft.is_none());

        // Re-opening seeds the draft with the column's current filter text.
        session.set_filter_draft(0, "*");
        session.apply_filter().await?;
        session.begin_filter(0);
        assert_eq!(
            session
                .state()
                .filter_draft
                .clone()
                .expect("filter draft")
                .text,
            "*"
        );
        session.cancel_filter();

        // An error status clears when the draft opens.
        session.set_status("error: stale");
        session.begin_filter(0);
        assert_eq!(session.state().status, "ready");
        session.cancel_filter();
        Ok(())
    }

    #[tokio::test]
    async fn selection_moves_within_the_visible_rows() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        set_test_cells(
            &session,
            vec![vec!["10"], vec!["2"], vec![""], vec!["item10"]],
        );

        session.begin_filter(0);
        session.push_filter_char('1');
        session.apply_filter().await?;
        assert_eq!(session.state().row_order, vec![0, 3]);

        session.select_cell(0, 0);
        session.move_selection(0, 5);
        assert_eq!(session.state().selected_row(), 1);
        session.move_selection(0, -5);
        assert_eq!(session.state().selected_row(), 0);
        Ok(())
    }

    #[tokio::test]
    async fn filtered_edits_write_the_stored_row_and_clamp_the_selection() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let values: Values = ["ab", "a", "c", "d"]
            .into_iter()
            .map(|value| Box::new(value.to_string()) as Box<dyn Value>)
            .collect();
        store
            .write()
            .await
            .set_data(
                id,
                &Pos {
                    column: Index::new(0),
                    row: Index::new(0),
                },
                Values2D::new(Index::new(1), Index::new(4), values)?,
            )
            .await?;
        session.open().await?;

        session.begin_filter(0);
        session.push_filter_char('a');
        session.apply_filter().await?;
        let state = session.state();
        // Rows "ab" and "a" pass the "a" filter; display row 1 is stored row 1.
        assert_eq!(state.row_order, vec![0, 1]);
        assert_eq!(state.displayed_cell(0, 1), "a");

        // Edit display row 1 until it no longer matches; the edit still writes stored row 1.
        session.select_cell(0, 1);
        session.start_edit();
        session.pop_edit_char();
        session.push_edit_char('z');
        session.commit_edit().await?;

        let snapshot = store.read().await.snapshot(&id).await?;
        assert_eq!(snapshot[1][0], "z");
        assert_eq!(snapshot[0][0], "ab");
        // The edited row is now hidden; the selection clamps to the last visible row.
        let state = session.state();
        assert_eq!(state.row_order, vec![0]);
        assert_eq!(state.selected_row(), 0);
        assert_eq!(state.current_cell(), "ab");
        Ok(())
    }

    #[tokio::test]
    async fn a_stored_filter_for_a_missing_column_is_ignored_on_load() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        let mut view = ViewDefinition::implicit(id);
        view.spec.filters = vec![
            ViewFilter {
                field: 99,
                predicate: Predicate::NonBlank,
            },
            ViewFilter {
                field: 1,
                predicate: Predicate::Contains("0".to_string()),
            },
        ];
        store.write().await.set_view(&view).await?;

        session.open().await?;
        let state = session.state();
        // Every seeded cell is "0", so the surviving filter keeps all rows visible.
        assert_eq!(
            state.filters,
            vec![ColumnFilter {
                column: 0,
                field_id: 1,
                predicate: Predicate::Contains("0".to_string()),
            }]
        );
        assert_eq!(state.row_order, vec![0, 1, 2, 3]);
        // The definition is still listed untouched; only the restored filter is skipped.
        let loaded = state.views.first().expect("stored view");
        assert_eq!(loaded.spec.filters.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn view_filters_survive_a_full_restart() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-view-filter-restart-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: "view-filter-restart".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        session.start_edit();
        session.set_edit_draft("2");
        session.commit_edit().await?;
        session.select_cell(0, 1);
        session.start_edit();
        session.set_edit_draft("10");
        session.commit_edit().await?;

        session.begin_filter(0);
        session.push_filter_char('1');
        session.apply_filter().await?;
        let state = session.state();
        // The cells are "2", "10", "0", "0"; only "10" contains "1".
        assert_eq!(state.row_order, vec![1]);
        assert_eq!(state.displayed_cell(0, 0), "10");

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.row_order, vec![1]);
        assert_eq!(state.filters.len(), 1);
        assert_eq!(state.displayed_cell(0, 0), "10");
        assert!(state.column_heading(0).ends_with("▽"));
        let view = state.views.first().expect("restored view");
        assert_eq!(
            view.spec.filters,
            vec![ViewFilter {
                field: 1,
                predicate: Predicate::Contains("1".to_string()),
            }]
        );
        std::fs::remove_file(path).ok();
        Ok(())
    }

    /// A unique temp directory holding a CSV file with a short, known stem (the table name comes
    /// from the file stem, so fixture names must stay stable across runs). The guard removes the
    /// directory when the test ends.
    fn csv_temp_file(name: &str, text: &str) -> (PathBuf, TempCsvDir) {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "sheetah-session-csv-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("create csv fixture directory");
        let path = directory.join(name);
        if !text.is_empty() {
            std::fs::write(&path, text).expect("write csv fixture");
        }
        (path, TempCsvDir(directory))
    }

    struct TempCsvDir(PathBuf);

    impl Drop for TempCsvDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn sqlite_session(name: &str) -> Result<(SpreadsheetSession, PathBuf)> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-session-csv-{name}-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: format!("{name}-sqlite"),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        Ok((session, path))
    }

    #[tokio::test]
    async fn import_csv_infers_column_kinds_and_selects_the_table() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let (path, _file) = csv_temp_file(
            "kinds.csv",
            "Widget,3,true,2026-01-02,b,false,3.5,1\r\nGadget,4,false,2026-02-03,c,true,2.5,x\r\n",
        );

        session.import_csv(&path).await?;
        let state = session.state();
        assert_eq!(state.status, "saved");
        assert_eq!(state.active_table_name(), "kinds");
        assert_eq!(state.table_id, Some(TableId::new(2)));
        assert_eq!(state.cells.len(), 2);
        assert_eq!(state.cells[0].len(), 8);
        assert_eq!(
            state.cells[0],
            [
                "Widget",
                "3",
                "true",
                "2026-01-02",
                "b",
                "false",
                "3.5",
                "1"
            ]
        );
        let kinds: Vec<(ColumnKind, SchemaSource)> = state
            .column_schemas
            .iter()
            .map(|schema| (schema.kind, schema.source))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (ColumnKind::Text, SchemaSource::Inferred),
                (ColumnKind::Number(NumberKind::I128), SchemaSource::Inferred),
                (ColumnKind::Bool, SchemaSource::Inferred),
                (ColumnKind::Date, SchemaSource::Inferred),
                (ColumnKind::Text, SchemaSource::Inferred),
                (ColumnKind::Bool, SchemaSource::Inferred),
                (ColumnKind::Number(NumberKind::F64), SchemaSource::Inferred),
                // A mixed family column falls back to text.
                (ColumnKind::Text, SchemaSource::Inferred),
            ]
        );
        Ok(())
    }

    #[tokio::test]
    async fn export_then_import_round_trips_quoted_commas_newlines_and_crlf() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let (path, _file) = csv_temp_file(
            "source.csv",
            "\"a,b\",\"say \"\"hi\"\"\",\"l\r\nine\",plain,2026-01-02\r\n\"c\r\nd\",\"\",x,also,2026-03-04\r\n",
        );
        session.import_csv(&path).await?;
        let imported = session.state();
        let first_id = imported.table_id;
        let expected_cells = imported.cells.clone();
        let expected_schemas = imported.column_schemas.clone();

        let (export_path, _export) = csv_temp_file("round-trip.csv", "");
        session.export_csv(&export_path).await?;
        assert_eq!(session.state().status, "saved");
        // The writer quotes only when a field requires it and ends each record with CRLF.
        assert_eq!(
            std::fs::read_to_string(&export_path).expect("exported csv"),
            "\"a,b\",\"say \"\"hi\"\"\",\"l\r\nine\",plain,2026-01-02\r\n\"c\r\nd\",,x,also,2026-03-04\r\n"
        );

        session.import_csv(&export_path).await?;
        let state = session.state();
        assert_eq!(state.active_table_name(), "round-trip");
        assert_ne!(state.table_id, first_id);
        assert_eq!(state.cells, expected_cells);
        assert_eq!(state.column_schemas, expected_schemas);
        Ok(())
    }

    #[tokio::test]
    async fn a_malformed_csv_reports_an_error_and_changes_nothing() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let before = session.state();

        let (path, _file) = csv_temp_file("broken.csv", "a,b\r\n1\r\n");
        session.import_csv(&path).await?;
        let state = session.state();
        assert_eq!(
            state.status,
            "error: CSV error: record 2 has 1 field; expected 2"
        );
        assert_eq!(state.tables, before.tables);
        assert_eq!(state.table_id, before.table_id);
        assert_eq!(state.cells, before.cells);

        let (missing, _absent) = csv_temp_file("missing.csv", "");
        session.import_csv(&missing).await?;
        let status = session.state().status.clone();
        assert!(
            status.starts_with(&format!(
                "error: CSV error: cannot read {}",
                missing.display()
            )),
            "unexpected status {status}"
        );
        assert_eq!(session.state().tables, before.tables);
        Ok(())
    }

    #[tokio::test]
    async fn import_csv_de_duplicates_table_names() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.begin_rename();
        session.set_rename_draft("data");
        session.commit_rename().await?;

        let (path, _file) = csv_temp_file("data.csv", "1\r\n2\r\n");
        session.import_csv(&path).await?;
        assert_eq!(session.state().active_table_name(), "data 2");

        session.import_csv(&path).await?;
        assert_eq!(session.state().active_table_name(), "data 3");

        let names: Vec<String> = session
            .state()
            .tables
            .iter()
            .map(|table| table.name.clone())
            .collect();
        assert_eq!(names, vec!["data", "data 2", "data 3"]);
        Ok(())
    }

    #[tokio::test]
    async fn imported_tables_survive_a_full_restart() -> Result<()> {
        let (path, _file) =
            csv_temp_file("restart.csv", "1,true,2026-01-02\r\n2,false,2026-02-03\r\n");
        let (session, database) = sqlite_session("import").await?;
        session.import_csv(&path).await?;
        let state = session.state();
        assert_eq!(state.active_table_name(), "restart");
        let expected_cells: Vec<Vec<String>> = vec![
            vec![
                "1".to_string(),
                "true".to_string(),
                "2026-01-02".to_string(),
            ],
            vec![
                "2".to_string(),
                "false".to_string(),
                "2026-02-03".to_string(),
            ],
        ];
        assert_eq!(state.cells, expected_cells);
        let expected_schemas = state.column_schemas.clone();

        let options = BackendOptions {
            name: "import-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: database.clone(),
        };
        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.status, "ready");
        assert_eq!(state.active_table_name(), "restart");
        assert_eq!(state.cells, expected_cells);
        assert_eq!(state.column_schemas, expected_schemas);
        std::fs::remove_file(database).ok();
        Ok(())
    }

    #[tokio::test]
    async fn path_prompt_round_trips_import_and_export() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let (path, _file) = csv_temp_file("prompt.csv", "x,y\r\n1,2\r\n");

        session.begin_import_csv();
        assert_eq!(session.state().input_mode(), InputMode::PathPrompt);
        for character in path.to_string_lossy().chars() {
            session.push_path_char(character);
        }
        assert_eq!(session.state().path_draft, path.to_string_lossy());
        session.commit_path_prompt().await?;
        let state = session.state();
        assert_eq!(state.status, "saved");
        assert_eq!(state.active_table_name(), "prompt");
        assert_eq!(state.path_prompt, None);
        assert_eq!(state.input_mode(), InputMode::Grid);

        // A blank path reports an error and keeps the prompt open for correction.
        session.begin_export_csv();
        session.commit_path_prompt().await?;
        let state = session.state();
        assert_eq!(state.status, "error: enter a file path");
        assert_eq!(state.input_mode(), InputMode::PathPrompt);

        session.cancel_path_prompt();
        let state = session.state();
        assert_eq!(state.input_mode(), InputMode::Grid);
        assert_eq!(state.status, "ready");

        let (export, _out) = csv_temp_file("prompt-out.csv", "");
        session.begin_export_csv();
        for character in export.to_string_lossy().chars() {
            session.push_path_char(character);
        }
        session.commit_path_prompt().await?;
        let state = session.state();
        assert_eq!(state.status, "saved");
        assert_eq!(state.path_prompt, None);
        assert_eq!(
            std::fs::read_to_string(&export).expect("exported csv"),
            "x,y\r\n1,2\r\n"
        );
        Ok(())
    }

    #[tokio::test]
    async fn switch_backend_preserves_each_backends_tables() -> Result<()> {
        let mut workspace = Workspace::new();
        for name in ["alpha", "beta"] {
            workspace
                .create_backend(
                    "In Memory (volatile)".to_string(),
                    BackendOptions {
                        name: name.to_string(),
                        version: "0".to_string(),
                        relative_path: PathBuf::from(name),
                    },
                )
                .await?;
        }
        let workspace = Arc::new(RwLock::new(workspace));
        let session =
            SpreadsheetSession::opened(workspace.read().await.get_backend("alpha")?).await?;
        session.attach_workspace(Arc::clone(&workspace), None, None);

        session.create_table().await?;
        assert_eq!(session.state().tables.len(), 2);
        assert_eq!(session.active_backend_name().as_deref(), Some("alpha"));

        session.switch_backend("beta").await?;
        let state = session.state();
        assert_eq!(state.tables.len(), 1, "beta seeds its own Sheet1");
        assert_eq!(state.backends.len(), 2);
        assert_eq!(session.active_backend_name().as_deref(), Some("beta"));

        session.switch_backend("alpha").await?;
        assert_eq!(session.state().tables.len(), 2, "alpha tables survive");

        // Unknown names and unattached sessions error without switching.
        assert!(session.switch_backend("missing").await.is_err());
        assert_eq!(session.active_backend_name().as_deref(), Some("alpha"));
        let unattached = SpreadsheetSession::opened(backend()).await?;
        assert!(unattached.switch_backend("beta").await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn switch_workspace_swaps_to_each_directorys_backends() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let dir_a = std::env::temp_dir().join(format!("sheetah-switch-a-{unique}"));
        let dir_b = std::env::temp_dir().join(format!("sheetah-switch-b-{unique}"));
        std::fs::create_dir_all(&dir_a).expect("create workspace a");
        std::fs::create_dir_all(&dir_b).expect("create workspace b");

        let session = SpreadsheetSession::opened(backend()).await?;
        session.switch_workspace(&dir_a).await?;
        assert_eq!(session.state().tables.len(), 1);
        assert_eq!(session.active_backend_name().as_deref(), Some("local"));
        assert_eq!(session.state().workspace_dir, Some(dir_a.clone()));
        assert_eq!(
            session.state().notes_vault_path,
            Some(dir_a.join("notes")),
            "the vault resolves inside the workspace"
        );
        assert_eq!(
            session.state().recent_workspaces.first(),
            Some(&dir_a),
            "the switched-to workspace becomes the newest recent"
        );
        session.create_table().await?;
        assert_eq!(session.state().tables.len(), 2);

        session.switch_workspace(&dir_b).await?;
        assert_eq!(
            session.state().tables.len(),
            1,
            "a fresh workspace seeds its own Sheet1"
        );

        session.switch_workspace(&dir_a).await?;
        assert_eq!(
            session.state().tables.len(),
            2,
            "the first workspace persisted its tables"
        );

        std::fs::remove_dir_all(&dir_a).ok();
        std::fs::remove_dir_all(&dir_b).ok();
        Ok(())
    }

    #[tokio::test]
    async fn workspace_switch_multi_step_flow_creates_new_workspace() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let dir_a = std::env::temp_dir().join(format!("sheetah-flow-a-{unique}"));
        let dir_b = std::env::temp_dir().join(format!("sheetah-flow-b-{unique}"));
        std::fs::create_dir_all(&dir_a).expect("create workspace a");
        std::fs::create_dir_all(&dir_b).expect("create workspace b");

        let session = SpreadsheetSession::opened(backend()).await?;
        session.switch_workspace(&dir_a).await?;
        session.create_table().await?;
        assert_eq!(session.state().tables.len(), 2);

        session
            .dispatch(Command::BeginMultiStep("workspace.switch"))
            .await?;
        let step = session
            .state()
            .command_step
            .clone()
            .expect("workspace switch step open");
        let new_ix = step
            .options
            .iter()
            .position(|option| option.value == "\u{1}new")
            .expect("new workspace option");
        session
            .dispatch(Command::RunCommandStepOptionAt(new_ix))
            .await?;

        let step = session.state().command_step.clone().expect("path step");
        assert!(step.free_text);
        assert_eq!(step.prompt, "Workspace directory");
        session.set_command_step_draft(dir_b.to_string_lossy().into_owned());
        session.dispatch(Command::Commit).await?;

        assert_eq!(session.state().workspace_dir, Some(dir_b.clone()));
        assert_eq!(session.state().tables.len(), 1, "fresh workspace seeded");
        assert!(
            session
                .state()
                .recent_workspaces
                .iter()
                .any(|dir| dir == &dir_b),
            "switched workspace recorded in recents"
        );

        std::fs::remove_dir_all(&dir_a).ok();
        std::fs::remove_dir_all(&dir_b).ok();
        Ok(())
    }

    #[tokio::test]
    async fn persist_workspace_config_writes_backend_list() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("sheetah-ws-config-{unique}"));
        std::fs::create_dir_all(&dir).expect("workspace dir");

        let mut workspace = Workspace::new();
        workspace
            .create_backend(
                "In Memory (volatile)".to_string(),
                BackendOptions {
                    name: "alpha".to_string(),
                    version: "0".to_string(),
                    relative_path: PathBuf::from("alpha.db"),
                },
            )
            .await?;
        let workspace = Arc::new(RwLock::new(workspace));
        let session =
            SpreadsheetSession::opened(workspace.read().await.get_backend("alpha")?).await?;
        session.attach_workspace(workspace, Some(dir.clone()), None);

        session.persist_workspace_config().await?;
        let written = crate::settings::WorkspaceConfig::load_from(
            &dir.join(crate::settings::WORKSPACE_CONFIG_FILE),
        )?;
        assert_eq!(written.backends.len(), 1);
        assert_eq!(written.backends[0].name, "alpha");
        assert_eq!(written.backends[0].kind, "memory");
        std::fs::remove_dir_all(&dir).expect("remove workspace dir");
        Ok(())
    }

    /// Select a cell, open the editor, and commit `text` as the draft.
    async fn commit_cell(
        session: &SpreadsheetSession,
        column: u32,
        row: u32,
        text: &str,
    ) -> Result<()> {
        session.select_cell(column, row);
        session.start_edit();
        session.set_edit_draft(text);
        session.commit_edit().await
    }

    #[tokio::test]
    async fn formula_edits_evaluate_show_the_result_and_edit_their_text() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        commit_cell(&session, 0, 0, "=1+2*3").await?;

        let state = session.state();
        assert_eq!(state.cells[0][0], "7");
        assert_eq!(state.status, "saved");
        assert_eq!(
            state.formulas.get(&(0, 0)).map(String::as_str),
            Some("=1+2*3")
        );
        assert!(!state.editing);
        assert!(state.draft.is_empty());

        // Not editing: the cached result is displayed. Editing: the raw formula text is.
        assert_eq!(state.displayed_cell(0, 0), "7");
        session.select_cell(0, 0);
        session.start_edit();
        let state = session.state();
        assert_eq!(state.draft, "=1+2*3");
        assert_eq!(state.displayed_cell(0, 0), "=1+2*3");
        session.cancel_edit();
        assert_eq!(session.state().displayed_cell(0, 0), "7");
        Ok(())
    }

    #[tokio::test]
    async fn editing_an_input_recalculates_every_dependent() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        commit_cell(&session, 0, 0, "5").await?;
        // B1 doubles A1, C1 reads both, D1 aggregates the column, and D2 counts its values.
        commit_cell(&session, 1, 0, "=A1*2").await?;
        commit_cell(&session, 2, 0, "=B1+A1").await?;
        commit_cell(&session, 3, 0, "=SUM(A1:A4)").await?;
        commit_cell(&session, 3, 1, "=COUNT(A1:A4)").await?;
        let state = session.state();
        assert_eq!(state.cells[0][1], "10");
        assert_eq!(state.cells[0][2], "15");
        assert_eq!(state.cells[0][3], "5");
        assert_eq!(state.cells[1][3], "4");

        // Editing the input recalculates the whole chain at once.
        commit_cell(&session, 0, 0, "7").await?;
        let state = session.state();
        assert_eq!(state.cells[0][1], "14");
        assert_eq!(state.cells[0][2], "21");
        assert_eq!(state.cells[0][3], "7");
        assert_eq!(state.status, "saved");

        // A blank input reads as zero in arithmetic and is ignored by aggregates.
        commit_cell(&session, 0, 1, "").await?;
        let state = session.state();
        assert_eq!(state.cells[0][3], "7");
        assert_eq!(state.cells[1][3], "3");
        Ok(())
    }

    #[tokio::test]
    async fn an_input_change_that_breaks_a_formula_marks_only_the_dependent() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        commit_cell(&session, 0, 0, "5").await?;
        commit_cell(&session, 1, 0, "=10/A1").await?;
        assert_eq!(session.state().cells[0][1], "2");

        // The input edit itself is saved; the dependent shows and reports its error.
        commit_cell(&session, 0, 0, "0").await?;
        let state = session.state();
        assert_eq!(state.cells[0][0], "0");
        assert_eq!(state.cells[0][1], "error: division by zero");
        assert_eq!(state.status, "error: division by zero");
        assert_eq!(
            state.formulas.get(&(1, 0)).map(String::as_str),
            Some("=10/A1")
        );

        // Fixing the input restores the dependent.
        commit_cell(&session, 0, 0, "2").await?;
        let state = session.state();
        assert_eq!(state.cells[0][1], "5");
        assert_eq!(state.status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn unparseable_or_failing_formula_drafts_keep_the_draft_open() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        // An unparseable draft is rejected before column-kind validation.
        commit_cell(&session, 0, 0, "=1+").await?;
        let state = session.state();
        assert_eq!(
            state.status,
            "error: invalid formula: unexpected end of input"
        );
        assert!(state.editing);
        assert_eq!(state.draft, "=1+");
        assert_eq!(state.cells[0][0], "0");
        assert!(state.formulas.is_empty());

        // Correcting the same draft commits.
        session.set_edit_draft("=1+2");
        session.commit_edit().await?;
        let state = session.state();
        assert_eq!(state.cells[0][0], "3");
        assert_eq!(state.status, "saved");

        // Evaluation failures reject the edit the same way; cancel restores the saved value.
        commit_cell(&session, 1, 0, "=1/0").await?;
        let state = session.state();
        assert_eq!(state.status, "error: division by zero");
        assert!(state.editing);
        assert_eq!(state.draft, "=1/0");
        assert_eq!(state.cells[0][1], "0");
        session.cancel_edit();
        let state = session.state();
        assert_eq!(state.status, "ready");
        assert_eq!(state.displayed_cell(1, 0), "0");
        Ok(())
    }

    #[tokio::test]
    async fn formula_results_are_validated_under_the_column_kind() -> Result<()> {
        // A manual i32 column rejects a fractional result and keeps the draft open.
        let session = SpreadsheetSession::opened(backend()).await?;
        session
            .set_column_schema(0, ColumnSchema::manual(ColumnKind::Number(NumberKind::I32)))
            .await?;
        commit_cell(&session, 0, 0, "=1.5").await?;
        let state = session.state();
        assert!(state.status.starts_with("error:"));
        assert!(state.editing);
        assert_eq!(state.draft, "=1.5");
        assert_eq!(state.cells[0][0], "0");

        // A whole result commits under the same manual kind.
        commit_cell(&session, 0, 0, "=3").await?;
        assert_eq!(session.state().cells[0][0], "3");

        // An inferred numeric column widens for a fractional result exactly like a normal
        // value; the column kind itself reflects input cells only, so it stays integer.
        let session = SpreadsheetSession::opened(backend()).await?;
        commit_cell(&session, 0, 0, "=1.5").await?;
        let state = session.state();
        assert_eq!(state.cells[0][0], "1.5");
        assert_eq!(
            state.column_schemas[0].kind,
            ColumnKind::Number(NumberKind::I32)
        );

        // A text column stores the formula and displays its result as text.
        let session = SpreadsheetSession::opened(backend()).await?;
        session
            .set_column_schema(1, ColumnSchema::manual(ColumnKind::Text))
            .await?;
        commit_cell(&session, 1, 0, "=2*3").await?;
        let state = session.state();
        assert_eq!(state.cells[0][1], "6");
        assert_eq!(
            state.formulas.get(&(1, 0)).map(String::as_str),
            Some("=2*3")
        );
        Ok(())
    }

    #[tokio::test]
    async fn cycles_report_the_error_and_stay_correctable() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        commit_cell(&session, 0, 0, "=B1").await?;
        assert_eq!(session.state().cells[0][0], "0"); // B1 is still a plain zero

        // Closing the loop marks every cell in the cycle and reports the error.
        commit_cell(&session, 1, 0, "=A1").await?;
        let state = session.state();
        assert_eq!(state.cells[0][0], "error: circular reference");
        assert_eq!(state.cells[0][1], "error: circular reference");
        assert_eq!(state.status, "error: circular reference");

        // Both cells stay correctable: reopening the edit shows the stored formula text.
        session.select_cell(1, 0);
        session.start_edit();
        assert_eq!(session.state().draft, "=A1");
        session.set_edit_draft("5");
        session.commit_edit().await?;
        let state = session.state();
        assert_eq!(state.cells[0][1], "5");
        assert_eq!(state.cells[0][0], "5"); // A1 = B1 = 5
        assert_eq!(state.status, "saved");

        // A self-reference is a cycle of one.
        commit_cell(&session, 2, 0, "=C1").await?;
        let state = session.state();
        assert_eq!(state.cells[0][2], "error: circular reference");
        assert_eq!(state.status, "error: circular reference");
        Ok(())
    }

    #[tokio::test]
    async fn growth_keeps_formulas_and_extends_range_reads() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        commit_cell(&session, 0, 0, "1").await?;
        commit_cell(&session, 3, 0, "=SUM(A1:A9)").await?;
        assert_eq!(session.state().cells[0][3], "1");

        // The range clamps to the grid extent, so a blank appended row changes nothing.
        session.add_row().await?;
        let state = session.state();
        assert_eq!(state.cells.len(), 5);
        assert_eq!(state.cells[0][3], "1");
        assert_eq!(
            state.formulas.get(&(3, 0)).map(String::as_str),
            Some("=SUM(A1:A9)")
        );

        // A value committed inside the grown range is picked up.
        commit_cell(&session, 0, 4, "4").await?;
        assert_eq!(session.state().cells[0][3], "5");
        Ok(())
    }

    #[tokio::test]
    async fn formulas_persist_as_text_and_recalculate_on_load() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-formula-restart-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: "formula-restart".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        commit_cell(&session, 0, 0, "2").await?;
        commit_cell(&session, 1, 0, "=A1*3").await?;
        assert_eq!(session.state().cells[0][1], "6");

        // The stored cell content is the formula text; a fresh session recomputes the cache.
        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.status, "ready");
        assert_eq!(state.cells[0][0], "2");
        assert_eq!(state.cells[0][1], "6");
        assert_eq!(
            state.formulas.get(&(1, 0)).map(String::as_str),
            Some("=A1*3")
        );

        // Recalculation keeps working after the restart: editing the input updates the
        // dependent, and reopening the edit shows the formula text.
        commit_cell(&reopened, 0, 0, "5").await?;
        let state = reopened.state();
        assert_eq!(state.cells[0][1], "15");
        assert_eq!(state.status, "saved");
        reopened.select_cell(1, 0);
        reopened.start_edit();
        assert_eq!(reopened.state().draft, "=A1*3");
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn non_formula_equals_leading_text_reloads_as_ordinary_text() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-equals-text-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: "equals-text".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        // Seed a `=`-leading cell that is not a formula, the way an older build would have.
        let store = Arc::new(RwLock::new(SqliteBackend::new(options.clone())));
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        {
            let mut guard = store.write().await;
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
                        vec![Box::new("=1+".to_string())],
                    )?,
                )
                .await?;
            guard.flush().await?;
        }

        // It reloads as ordinary text, never as a broken formula cell.
        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.cells[0][0], "=1+");
        assert!(state.formulas.is_empty());
        assert_eq!(state.status, "ready");
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn delete_row_shifts_stored_rows_while_the_sort_tracks_content() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        seed_column_texts(&store, &session, 0, &["3", "1", "2"]).await?;
        let id = session.state().table_id.expect("opened table");

        session.cycle_sort(0).await;
        // Ascending display order: row 3 ("0"), row 1 ("1"), row 2 ("2"), row 0 ("3").
        assert_eq!(session.state().row_order, vec![3, 1, 2, 0]);

        session.select_cell(0, 1);
        session.delete_row().await?;

        let state = session.state();
        assert_eq!(state.status, "saved");
        assert_eq!(state.cells.len(), 3);
        // Stored rows shifted up; the deleted content is gone.
        assert_eq!(state.cells[0][0], "3");
        assert_eq!(state.cells[1][0], "2");
        assert_eq!(state.cells[2][0], "0");
        // The active sort still tracks the same content at its display positions.
        assert_eq!(state.sort.as_ref().map(|sort| sort.column), Some(0));
        assert_eq!(state.row_order, vec![2, 1, 0]);
        assert_eq!(state.stored_row(0), 2);
        assert_eq!(state.displayed_cell(0, 0), "0");
        assert_eq!(state.displayed_cell(0, 1), "2");
        // The selection keeps its display position, clamped to the smaller grid.
        assert_eq!(state.selected_row(), 1);

        // Row identity: the deleted row's stored id is gone, the others are untouched.
        let guard = store.read().await;
        let table = guard.get(&id).await?;
        assert_eq!(table.shape.rows.order(), &[1, 3, 4]);
        Ok(())
    }

    #[tokio::test]
    async fn delete_row_clamps_the_selection_and_drains_gracefully() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;

        session.select_cell(0, 3);
        session.delete_row().await?;
        let state = session.state();
        assert_eq!(state.cells.len(), 3);
        assert_eq!(state.selected_row(), 2);

        for _ in 0..4 {
            session.delete_row().await?;
        }
        let state = session.state();
        assert!(state.cells.is_empty());
        assert_eq!(state.selected_row(), 0);
        assert_eq!(state.status, "saved");

        // Deleting from an empty grid is a no-op, not an error.
        session.delete_row().await?;
        let state = session.state();
        assert!(state.cells.is_empty());
        assert_eq!(state.status, "saved");
        Ok(())
    }

    #[tokio::test]
    async fn requesting_and_cancelling_a_column_delete_changes_nothing() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        session.request_delete();
        assert_eq!(session.state().input_mode(), InputMode::ConfirmDelete);

        session.select_cell(1, 0);
        session.request_delete_column();

        // One confirmation at a time: the column request replaces the table request.
        let state = session.state();
        assert_eq!(state.pending_delete, None);
        assert_eq!(state.pending_column_delete, Some(2));
        assert_eq!(state.input_mode(), InputMode::ConfirmColumnDelete);
        assert_eq!(state.cells.len(), 4);
        assert_eq!(state.column_field_ids, vec![1, 2, 3, 4]);

        session.cancel_delete_column();
        let state = session.state();
        assert_eq!(state.pending_column_delete, None);
        assert_eq!(state.input_mode(), InputMode::Grid);
        assert_eq!(state.cells.len(), 4);
        assert_eq!(state.column_names.len(), 4);
        Ok(())
    }

    #[tokio::test]
    async fn confirming_a_column_delete_removes_the_field_and_its_view_sorts() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");

        // Sort column 1 so the stored view and the display sort reference its field.
        session.cycle_sort(1).await;
        assert_eq!(
            session.state().views[0].spec.sorts,
            vec![(2, SortOrder::Ascending)]
        );

        session.select_cell(1, 0);
        session.request_delete_column();
        session.confirm_delete_column().await?;

        let state = session.state();
        assert_eq!(state.status, "saved");
        assert_eq!(state.pending_column_delete, None);
        // The heading, schema, and cells for the column are gone.
        assert!(state.cells.iter().all(|cells| cells.len() == 3));
        assert_eq!(state.column_field_ids, vec![1, 3, 4]);
        // Unnamed columns keep positional labels, so the survivors relabel exactly as a reload
        // would.
        assert_eq!(state.column_names, vec!["A", "B", "C"]);
        // The deleted field's id is not reused for later growth.
        assert_eq!(state.next_field_id, 5);
        // The display sort and the stored view no longer reference the removed field.
        assert_eq!(state.sort, None);
        assert!(state.views[0].spec.sorts.is_empty());
        // The selection clamps to the remaining columns.
        assert_eq!(state.selected_column(), 1);

        let guard = store.read().await;
        let table = guard.get(&id).await?;
        assert_eq!(table.shape.columns.order(), &[1, 3, 4]);
        assert!(table.shape.field(2).is_none());
        assert!(
            store
                .read()
                .await
                .list_views(id)
                .await?
                .first()
                .expect("implicit view")
                .spec
                .sorts
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn insert_row_at_inserts_at_the_selection_in_stored_order() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        seed_column_texts(&store, &session, 0, &["10", "20", "30", "40"]).await?;
        let id = session.state().table_id.expect("opened table");

        session.select_cell(0, 1);
        session.insert_row_at().await?;

        let state = session.state();
        assert_eq!(state.status, "saved");
        assert_eq!(state.cells.len(), 5);
        assert_eq!(state.cells[1][0], "");
        assert_eq!(state.cells[2][0], "20");
        // The selection keeps its display position, which now shows the new blank row.
        assert_eq!(state.selected_row(), 1);
        assert_eq!(state.displayed_cell(0, 1), "");
        assert_eq!(state.row_order, vec![0, 1, 2, 3, 4]);

        // The new row id was inserted at the stored position, not appended.
        let guard = store.read().await;
        let table = guard.get(&id).await?;
        assert_eq!(table.shape.rows.order(), &[1, 5, 2, 3, 4]);
        Ok(())
    }

    #[tokio::test]
    async fn insert_row_at_under_a_sort_targets_the_selected_stored_row() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        seed_column_texts(&store, &session, 0, &["10", "20", "30", "40"]).await?;

        session.cycle_sort(0).await;
        session.cycle_sort(0).await;
        // Descending display order: 40, 30, 20, 10 over stored rows [3, 2, 1, 0].
        assert_eq!(session.state().row_order, vec![3, 2, 1, 0]);

        session.select_cell(0, 2);
        session.insert_row_at().await?;

        let state = session.state();
        // The blank row landed at the selected stored position, shifting that content down.
        assert_eq!(state.cells[1][0], "");
        assert_eq!(state.cells[2][0], "20");
        // Blanks sort last, so every other display position still shows the same content.
        assert_eq!(state.row_order, vec![4, 3, 2, 0, 1]);
        assert_eq!(state.displayed_cell(0, 0), "40");
        assert_eq!(state.displayed_cell(0, 2), "20");
        assert_eq!(state.displayed_cell(0, 4), "");
        Ok(())
    }

    #[tokio::test]
    async fn insert_column_at_shifts_columns_and_the_display_sort() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");

        // Sort column 0 so the display sort must follow the field to its new position.
        session.cycle_sort(0).await;
        assert_eq!(
            session
                .state()
                .sort
                .as_ref()
                .expect("sort on column 0")
                .column,
            0
        );

        session.select_cell(0, 0);
        session.insert_column_at().await?;

        let state = session.state();
        assert_eq!(state.status, "saved");
        assert!(state.cells.iter().all(|cells| cells.len() == 5));
        assert!(state.cells.iter().all(|cells| cells[0].is_empty()));
        assert_eq!(state.column_field_ids, vec![5, 1, 2, 3, 4]);
        // Unnamed columns keep positional labels, exactly as a reload assigns them.
        assert_eq!(state.column_names, vec!["A", "B", "C", "D", "E"]);
        assert_eq!(state.selected_column(), 0);
        let sort = state.sort.as_ref().expect("sort keeps its field");
        assert_eq!(sort.field_id, 1);
        assert_eq!(sort.column, 1);

        let guard = store.read().await;
        let table = guard.get(&id).await?;
        assert_eq!(table.shape.columns.order(), &[5, 1, 2, 3, 4]);
        Ok(())
    }

    #[tokio::test]
    async fn move_column_reorders_cells_and_keeps_field_ids_stable() -> Result<()> {
        let store = backend();
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");
        // Give column 0 a stored name and a value so the move is observable end to end.
        session.begin_column_editor(0);
        session.set_column_editor_name("Amount");
        session.commit_column_editor().await?;
        session.start_edit();
        session.set_edit_draft("10");
        session.commit_edit().await?;
        session.cycle_sort(0).await;

        session.move_column(0, 2).await?;

        let state = session.state();
        assert_eq!(state.status, "saved");
        assert_eq!(state.column_field_ids, vec![2, 3, 1, 4]);
        assert_eq!(state.column_names, vec!["A", "B", "Amount", "D"]);
        assert_eq!(state.cells[0][0], "0");
        assert_eq!(state.cells[0][2], "10");
        // The selection follows the moved column.
        assert_eq!(state.selected_column(), 2);
        // The display sort tracks the same field at its new position.
        let sort = state.sort.as_ref().expect("sort keeps its field");
        assert_eq!(sort.field_id, 1);
        assert_eq!(sort.column, 2);
        assert!(state.column_heading(2).contains("Amount"));
        assert!(state.column_heading(2).contains('▲'));

        // Field ids are never rekeyed: only the stored order changed.
        {
            let guard = store.read().await;
            let table = guard.get(&id).await?;
            assert_eq!(table.shape.columns.order(), &[2, 3, 1, 4]);
            assert_eq!(
                table.shape.field(1).expect("moved field").stored_name(),
                Some("Amount")
            );
        }

        // A move beyond the grid is an error status, not a panic or a silent clamp.
        session.move_column(0, 9).await?;
        assert!(session.state().status.starts_with("error:"));
        Ok(())
    }

    #[tokio::test]
    async fn row_deletion_survives_a_restart() -> Result<()> {
        let path = sqlite_path("row-delete");
        let options = BackendOptions {
            name: "row-delete-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        type_column_texts(&session, ["3", "1", "2", "5"]).await?;

        session.select_cell(0, 1);
        session.delete_row().await?;

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.cells.len(), 3);
        assert_eq!(state.cells[0][0], "3");
        assert_eq!(state.cells[1][0], "2");
        assert_eq!(state.cells[2][0], "5");
        assert_eq!(state.status, "ready");
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn column_delete_survives_a_restart() -> Result<()> {
        let path = sqlite_path("column-delete");
        let options = BackendOptions {
            name: "column-delete-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        // Give column 0 a stored name so the reload can prove the surviving field kept its id.
        session.begin_column_editor(0);
        session.set_column_editor_name("Amount");
        session.commit_column_editor().await?;
        let deleted = session.state().column_field_ids[1];

        session.select_cell(1, 0);
        session.request_delete_column();
        session.confirm_delete_column().await?;

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert!(state.cells.iter().all(|cells| cells.len() == 3));
        assert_eq!(state.column_names, vec!["Amount", "B", "C"]);
        assert_eq!(state.column_field_ids, vec![1, 3, 4]);
        assert!(state.sort.is_none());
        let table_id = state.table_id.expect("reopened table");
        let reloaded = reopened_backend_table(&path, table_id).await;
        assert!(reloaded.shape.field(deleted).is_none());
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn column_reorder_survives_a_restart() -> Result<()> {
        let path = sqlite_path("column-reorder");
        let options = BackendOptions {
            name: "column-reorder-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        session.begin_column_editor(0);
        session.set_column_editor_name("Amount");
        session.commit_column_editor().await?;
        session.start_edit();
        session.set_edit_draft("10");
        session.commit_edit().await?;

        session.move_column(0, 2).await?;

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.column_field_ids, vec![2, 3, 1, 4]);
        assert_eq!(state.column_names, vec!["A", "B", "Amount", "D"]);
        assert_eq!(state.cells[0][2], "10");
        assert_eq!(state.cells[0][0], "0");
        assert_eq!(state.status, "ready");
        std::fs::remove_file(path).ok();
        Ok(())
    }

    /// A fresh `SqliteBackend` over an existing file, returning the stored table for direct
    /// metadata assertions.
    async fn reopened_backend_table(path: &std::path::Path, id: TableId) -> Table {
        let mut reloaded = SqliteBackend::new(BackendOptions {
            name: "reopened-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.to_path_buf(),
        });
        reloaded.setup().await.expect("reopen sqlite database");
        reloaded.get(&id).await.expect("reopened table").clone()
    }
    #[tokio::test]
    async fn sqlite_reload_matches_the_live_mirror_after_each_command() -> Result<()> {
        let path = sqlite_path("mirror-check");
        let options = BackendOptions {
            name: "mirror-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let store: Arc<RwLock<SqliteBackend>> =
            Arc::new(RwLock::new(SqliteBackend::new(options.clone())));
        let session = SpreadsheetSession::opened(store.clone()).await?;
        let id = session.state().table_id.expect("opened table");

        // The flushed file must always agree with the live in-memory mirror.
        async fn assert_mirror(
            store: &Arc<RwLock<SqliteBackend>>,
            options: &BackendOptions,
            id: TableId,
        ) -> Result<()> {
            let mut reloaded = SqliteBackend::new(options.clone());
            reloaded.setup().await?;
            let live = store.read().await;
            assert_eq!(
                live.snapshot(&id).await?,
                reloaded.snapshot(&id).await?,
                "cells disagree with the persisted file"
            );
            assert_eq!(
                *live.get(&id).await?,
                *reloaded.get(&id).await?,
                "table metadata disagrees with the persisted file"
            );
            assert_eq!(
                live.list_views(id).await?,
                reloaded.list_views(id).await?,
                "views disagree with the persisted file"
            );
            Ok(())
        }

        session.select_cell(0, 1);
        session.insert_row_at().await?;
        assert_mirror(&store, &options, id).await?;

        session.select_cell(2, 0);
        session.insert_column_at().await?;
        assert_mirror(&store, &options, id).await?;

        session.move_column(2, 0).await?;
        assert_mirror(&store, &options, id).await?;

        session.select_cell(1, 3);
        session.delete_row().await?;
        assert_mirror(&store, &options, id).await?;

        session.select_cell(1, 0);
        session.request_delete_column();
        session.confirm_delete_column().await?;
        assert_mirror(&store, &options, id).await?;

        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn structural_commands_agree_across_backends() -> Result<()> {
        let memory = SpreadsheetSession::opened(backend()).await?;
        let path = sqlite_path("cross-backend");
        let sqlite =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
                name: "cross-backend-sqlite".to_string(),
                version: "1".to_string(),
                relative_path: path.clone(),
            }))))
            .await?;

        async fn run_structural_sequence(session: &SpreadsheetSession) -> Result<()> {
            session.select_cell(0, 1);
            session.insert_row_at().await?;
            session.select_cell(2, 0);
            session.insert_column_at().await?;
            session.move_column(2, 0).await?;
            session.select_cell(3, 2);
            session.delete_row().await?;
            session.select_cell(1, 0);
            session.request_delete_column();
            session.confirm_delete_column().await?;
            Ok(())
        }

        run_structural_sequence(&memory).await?;
        run_structural_sequence(&sqlite).await?;

        let memory = memory.state();
        let sqlite = sqlite.state();
        assert_eq!(memory.cells, sqlite.cells);
        assert_eq!(memory.column_field_ids, sqlite.column_field_ids);
        assert_eq!(memory.column_names, sqlite.column_names);
        assert_eq!(memory.column_schemas, sqlite.column_schemas);
        assert_eq!(memory.row_order, sqlite.row_order);
        assert_eq!(memory.sort, sqlite.sort);
        assert_eq!(memory.selected_column(), sqlite.selected_column());
        assert_eq!(memory.selected_row(), sqlite.selected_row());
        assert_eq!(memory.status, sqlite.status);
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn snapshot_table_reads_without_switching_the_active_table() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let first = session.state().table_id.expect("first table");
        session.create_table().await?;
        let second = session.state().table_id.expect("second table");
        assert_ne!(first, second);

        let snapshot = session.snapshot_table(first).await?;
        assert_eq!(snapshot, vec![vec!["0".to_string(); 4]; 4]);
        assert_eq!(
            session.state().table_id,
            Some(second),
            "reading another table must not switch the active one"
        );
        Ok(())
    }

    async fn dispatch_edit_cell(session: &SpreadsheetSession, row: u32, text: &str) -> Result<()> {
        session.select_cell(0, row);
        session.dispatch(Command::StartEdit).await?;
        for _ in 0..16 {
            session.dispatch(Command::Backspace).await?;
        }
        session
            .dispatch(Command::InsertText(text.to_string()))
            .await?;
        session.dispatch(Command::Commit).await?;
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_undo_and_redo_persist_on_disk() -> Result<()> {
        let path = sqlite_path("undo-edit");
        let options = BackendOptions {
            name: "undo-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        dispatch_edit_cell(&session, 0, "42").await?;
        assert_eq!(session.state().cells[0][0], "42");

        session.dispatch(Command::Undo).await?;
        assert_eq!(session.state().cells[0][0], "0");
        assert_eq!(session.state().status, "undone");

        session.dispatch(Command::Redo).await?;
        assert_eq!(session.state().cells[0][0], "42");

        session.dispatch(Command::Undo).await?;
        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(
            state.cells[0][0], "0",
            "undo flushed the restored value to disk"
        );
        assert!(
            !state.can_undo,
            "history is per-session and is not persisted across restarts"
        );
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_undo_delete_table_restores_views_and_tags_on_disk() -> Result<()> {
        let path = sqlite_path("undo-delete");
        let options = BackendOptions {
            name: "undo-delete-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        let deleted = session.state().table_id.expect("seeded table");
        // A second table keeps the delete from reseeding a fresh `Sheet1`
        // in the deleted table's place (which would reuse its id).
        session.create_table().await?;
        session.select_table(deleted).await?;
        dispatch_edit_cell(&session, 0, "42").await?;
        session
            .set_table_tags(deleted, vec!["sales".to_string()])
            .await?;
        session.create_view("Q3").await?;

        session.dispatch(Command::RequestDelete).await?;
        session.dispatch(Command::ConfirmDelete).await?;
        assert!(
            session
                .state()
                .tables
                .iter()
                .all(|table| table.id != deleted)
        );

        session.dispatch(Command::Undo).await?;
        let state = session.state();
        assert_eq!(state.table_id, Some(deleted));
        assert_eq!(state.cells[0][0], "42");
        assert_eq!(state.selected_table_tags, vec!["sales".to_string()]);
        assert_eq!(state.active_view_name(), "Q3");

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        let state = reopened.state();
        assert_eq!(state.table_id, Some(deleted));
        assert_eq!(state.cells[0][0], "42", "restored cells survive a restart");
        assert_eq!(
            state.selected_table_tags,
            vec!["sales".to_string()],
            "restored tags survive a restart"
        );
        let view_names: Vec<&str> = state.views.iter().map(|view| view.name.as_str()).collect();
        assert!(
            view_names.contains(&"default") && view_names.contains(&"Q3"),
            "restored views survive a restart: {view_names:?}"
        );
        assert_eq!(state.active_view_name(), "Q3");
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_undo_add_row_persists_the_restored_shape() -> Result<()> {
        let path = sqlite_path("undo-add-row");
        let options = BackendOptions {
            name: "undo-add-row-sqlite".to_string(),
            version: "1".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        let rows = session.state().cells.len();

        session.dispatch(Command::AddRow).await?;
        assert_eq!(session.state().cells.len(), rows + 1);
        session.dispatch(Command::Undo).await?;
        assert_eq!(session.state().cells.len(), rows);

        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        assert_eq!(reopened.state().cells.len(), rows);
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn spreadsheet_history_is_bounded() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;
        let rows = session.state().cells.len();
        for _ in 0..(HISTORY_LIMIT + 5) {
            session.dispatch(Command::AddRow).await?;
        }
        assert_eq!(session.state().cells.len(), rows + HISTORY_LIMIT + 5);

        for _ in 0..HISTORY_LIMIT {
            session.dispatch(Command::Undo).await?;
        }
        assert_eq!(
            session.state().cells.len(),
            rows + 5,
            "only the newest HISTORY_LIMIT entries survive"
        );
        session.dispatch(Command::Undo).await?;
        assert_eq!(session.state().status, "nothing to undo");
        assert_eq!(session.state().cells.len(), rows + 5);
        Ok(())
    }

    /// An in-memory backend whose `add_row` pauses at a gate, so a test can
    /// supersede a dispatched command while it is in flight.
    struct GatedBackend {
        inner: InMemoryBackend,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }

    impl std::fmt::Debug for GatedBackend {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("GatedBackend")
        }
    }

    #[async_trait]
    impl Backend for GatedBackend {
        fn name(&self) -> &str {
            self.inner.name()
        }

        fn kind(&self) -> &str {
            self.inner.kind()
        }

        fn supported_features(&self) -> &'static [crate::backend::BackendFeature] {
            self.inner.supported_features()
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

        async fn list_tags(&self) -> Result<Vec<crate::tags::TagSummary>> {
            self.inner.list_tags().await
        }

        async fn tags_for(&self, item: TaggedItem) -> Result<Vec<String>> {
            self.inner.tags_for(item).await
        }

        async fn set_tags(&mut self, item: TaggedItem, tags: Vec<String>) -> Result<()> {
            self.inner.set_tags(item, tags).await
        }

        async fn items_with_tag(&self, tag: &str) -> Result<Vec<TaggedItem>> {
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

        async fn set_active_view(
            &mut self,
            table_id: TableId,
            view_id: Option<ViewId>,
        ) -> Result<()> {
            self.inner.set_active_view(table_id, view_id).await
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

        async fn get_data<'a>(&'a self, view: &View) -> Result<crate::value::Values2DRef<'a>> {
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
            self.entered.notify_one();
            self.release.notified().await;
            self.inner.add_row(table, field_id, row_index, row).await
        }

        async fn add_column<'a>(
            &'a mut self,
            table: TableId,
            field_id: FieldId,
            column_index: Index,
            column: Values,
        ) -> Result<()> {
            self.inner
                .add_column(table, field_id, column_index, column)
                .await
        }

        async fn remove_row<'a>(&'a mut self, table: TableId, row_index: Index) -> Result<()> {
            self.inner.remove_row(table, row_index).await
        }

        async fn remove_column<'a>(&'a mut self, table: TableId, field_id: FieldId) -> Result<()> {
            self.inner.remove_column(table, field_id).await
        }

        async fn move_column<'a>(
            &'a mut self,
            table: TableId,
            from: Index,
            to: Index,
        ) -> Result<()> {
            self.inner.move_column(table, from, to).await
        }

        async fn setup(&mut self) -> Result<()> {
            self.inner.setup().await
        }

        async fn flush(&mut self) -> Result<()> {
            self.inner.flush().await
        }

        async fn destroy(&mut self) -> Result<()> {
            self.inner.destroy().await
        }
    }

    #[tokio::test]
    async fn stale_dispatched_command_does_not_record_history() -> Result<()> {
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let gated = GatedBackend {
            inner: InMemoryBackend::new(BackendOptions {
                name: "gated-test".to_string(),
                version: "1".to_string(),
                relative_path: PathBuf::from("memory"),
            }),
            entered: Arc::clone(&entered),
            release: Arc::clone(&release),
        };
        let store: Arc<RwLock<dyn Backend>> = Arc::new(RwLock::new(gated));
        let session = SpreadsheetSession::opened(store).await?;
        let rows = session.state().cells.len();

        let worker_session = session.clone();
        let worker = tokio::spawn(async move { worker_session.dispatch(Command::AddRow).await });
        // The command has captured its restore point and bumped the data
        // epoch by the time the backend gate is entered.
        entered.notified().await;
        session.epochs.lock().expect("session epoch lock").data += 1;
        release.notify_one();
        worker.await.expect("add-row task")?;

        let state = session.state();
        assert_eq!(state.cells.len(), rows, "the stale completion is discarded");
        assert!(!state.can_undo, "a stale command records no history");

        session.dispatch(Command::Undo).await?;
        assert_eq!(session.state().status, "nothing to undo");
        Ok(())
    }

    #[tokio::test]
    async fn sqlite_persists_note_references() -> Result<()> {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "sheetah-note-ref-{}-{unique}.sqlite",
            std::process::id()
        ));
        let options = BackendOptions {
            name: "note-ref".to_string(),
            version: "0".to_string(),
            relative_path: path.clone(),
        };
        let session =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options.clone()))))
                .await?;
        let id = session.state().table_id.expect("table");
        let field = session.state().column_field_ids[0];
        let backend = session.backend().await;
        let seeded = crate::note::NoteUid::from_u128(7);
        {
            let mut guard = backend.write().await;
            guard
                .set_column_schema(id, field, ColumnSchema::manual(ColumnKind::Note))
                .await?;
            // Every existing cell must be a valid note reference before flushing under Note.
            let values: Vec<Box<dyn Value>> = (0..16)
                .map(|_| Box::new(crate::reference::NoteRef::new(seeded)) as Box<dyn Value>)
                .collect();
            guard
                .set_data(
                    id,
                    &Pos::default(),
                    Values2D::new(Index::new(4), Index::new(4), values)?,
                )
                .await?;
            guard.flush().await?;
        }
        let reopened =
            SpreadsheetSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await?;
        assert_eq!(reopened.state().cells[0][0], seeded.to_string());
        assert_eq!(reopened.state().column_schemas[0].kind, ColumnKind::Note);
        std::fs::remove_file(path).ok();
        Ok(())
    }

    #[tokio::test]
    async fn reserved_notes_table_stays_hidden_from_the_session() -> Result<()> {
        use crate::note_store::{BackendNoteStore, NoteStore, RESERVED_NOTES_TABLE};

        let handle: Arc<RwLock<dyn Backend>> =
            Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
                name: "reserved-notes".to_string(),
                version: "0".to_string(),
                relative_path: "reserved.sqlite".into(),
            })));
        {
            let mut notes = BackendNoteStore::new(Arc::clone(&handle));
            notes
                .create_note("Hidden Owner", "Stored, not shown.".to_owned())
                .await?;
        }

        // The backend has the reserved table and nothing else: the session
        // must not select it, list it, or skip seeding a first user table.
        let listed = handle.read().await.list_tables().await?;
        assert!(
            listed
                .iter()
                .any(|table| table.name == RESERVED_NOTES_TABLE),
            "the store created its table"
        );
        let session = SpreadsheetSession::opened(Arc::clone(&handle)).await?;
        let state = session.state();
        assert!(
            !state
                .tables
                .iter()
                .any(|table| table.name == RESERVED_NOTES_TABLE),
            "the reserved table is hidden from the session list"
        );
        assert_eq!(state.tables.len(), 1, "a user table is still seeded");
        assert_eq!(state.tables[0].name, "Sheet1");
        assert_eq!(
            state.workspace_tables.len(),
            1,
            "the workspace tree list is filtered too"
        );
        assert_eq!(state.workspace_tables[0].name, "Sheet1");
        Ok(())
    }

    #[tokio::test]
    async fn reserved_table_names_are_rejected_for_create_and_rename() -> Result<()> {
        let session = SpreadsheetSession::opened(backend()).await?;

        session.create_table_named("_sheetah_notes").await?;
        assert_eq!(
            session.state().status,
            "error: that name is reserved",
            "create refuses to shadow the notes table"
        );
        assert!(
            !session
                .state()
                .tables
                .iter()
                .any(|table| table.name == "_sheetah_notes")
        );

        session.begin_rename();
        session.set_rename_draft("_sheetah_links");
        session.commit_rename().await?;
        assert_eq!(
            session.state().status,
            "error: that name is reserved",
            "rename refuses reserved names too"
        );
        assert_eq!(
            session.state().tables[0].name,
            "Sheet1",
            "the active table kept its name"
        );
        Ok(())
    }
}
