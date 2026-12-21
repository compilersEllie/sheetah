//! Shared spreadsheet session used by every frontend.
//!
//! Frontends own input mapping and rendering only. Table lifecycle, cell editing, growth,
//! persistence, and the resulting UI state live here so the GPUI shell and TUI cannot drift.

mod history;
use history::{
    HISTORY_LIMIT, HistoryEntry, HistoryKind, HistoryPlan, HistoryTarget, ReloadedTable,
    ReplayAction, RestoreData, RestorePoint, epoch_delta_matches,
};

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
    /// Open command palette, if any. A Grid sub-mode: Enter runs the highlighted entry, Escape
    /// closes it.
    pub command_palette: Option<crate::command::CommandPalette>,
    /// Open multi-step command flow, if any: Enter answers the current step,
    /// Escape abandons the flow.
    pub command_step: Option<crate::command::CommandStep>,
    /// Theme stem chosen through the `appearance.theme` flow, awaiting
    /// pickup by the frontend (see `SpreadsheetSession::take_theme_request`):
    /// the palette is shell-global rendering state, so the session records
    /// the choice and the shell applies + persists it after dispatch.
    pub theme_request: Option<String>,
    /// Notes migration requested by the `notes.migrate` command flow.
    /// Frontend takes it and runs the migration on the notes session.
    pub notes_migrate_request: Option<(
        crate::note_store::MigrationMode,
        crate::settings::NoteStoreKind,
    )>,
    /// Notes vault path/URI requested by the `notes.choose_vault` flow.
    /// Frontend takes it, persists config, and reloads the notes store.
    pub notes_vault_request: Option<String>,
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
    /// Manual column widths in character units for the active view, aligned to columns.
    /// `None` means auto (content-based).
    pub column_widths: Vec<Option<u16>>,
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
    /// Show advanced/debug-only commands in palettes.
    pub show_advanced_commands: bool,
    /// Active specialised replace session, if open.
    pub replace: Option<ReplaceSession>,
}

/// One table in one workspace backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkspaceTable {
    pub backend: String,
    pub table_id: TableId,
    pub name: String,
}

/// State for the specialised find/replace UI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplaceSession {
    pub query: String,
    pub replacement: String,
    pub scope: crate::command::ReplaceScope,
    pub mode: crate::command::ReplaceMode,
    pub regex_capture_groups: bool,
    pub current: Option<CellHit>,
    pub match_count: usize,
    pub status: String,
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
    CommandPalette,
    CommandStep,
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
    /// active sort and `⊂` when the column's filter hides rows from this view.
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
            " ⊂"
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

    /// Auto-sized width in characters for a column, based on heading and displayed values.
    pub fn auto_column_width(&self, column: u32) -> usize {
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

    /// Effective width in characters for a column: the manual per-view width when set, otherwise
    /// the auto-sized width.
    pub fn desired_column_width(&self, column: u32) -> usize {
        if let Some(width) = self.column_widths.get(column as usize).copied().flatten() {
            return (width as usize).clamp(4, 120);
        }
        self.auto_column_width(column)
    }

    /// Desired widths for every column in one scan of the displayed cells.
    pub fn desired_column_widths(&self) -> Vec<usize> {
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
                if let Some(width) = self.column_widths.get(column).copied().flatten() {
                    return (width as usize).clamp(4, 120);
                }
                let heading = capped_char_count(&self.column_heading(column as u32));
                (heading.max(value) + 2).clamp(10, 32)
            })
            .collect()
    }

    pub fn input_mode(&self) -> InputMode {
        if self.command_palette.is_some() {
            InputMode::CommandPalette
        } else if self.command_step.is_some() {
            InputMode::CommandStep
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
pub(super) struct LoadedTable {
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
pub(super) struct Epochs {
    pub(super) table: u64,
    pub(super) data: u64,
    pub(super) rename: u64,
}

/// Which counter a command's completion must match before it may update the UI state.
#[derive(Clone, Copy, Debug)]
pub(super) enum Guard {
    All,
    Data,
    Rename,
}

fn replace_row_allowed(
    state: &SpreadsheetState,
    scope: crate::command::ReplaceScope,
    row: u32,
) -> bool {
    match scope {
        crate::command::ReplaceScope::View => {
            state.row_order.binary_search(&row).is_ok() || state.row_order.contains(&row)
        }
        _ => true,
    }
}

fn count_replace_matches_in_state(state: &SpreadsheetState, replace: &ReplaceSession) -> usize {
    use crate::search_index::{parse_search_query, replace_matches};
    if replace.query.is_empty() {
        return 0;
    }
    let query = parse_search_query(&replace.query);
    let mut count = 0usize;
    for (row, row_cells) in state.cells.iter().enumerate() {
        if !replace_row_allowed(state, replace.scope, row as u32) {
            continue;
        }
        for (column, text) in row_cells.iter().enumerate() {
            let is_formula = state.formulas.contains_key(&(column as u32, row as u32));
            let include = match replace.mode {
                crate::command::ReplaceMode::Values => !is_formula,
                crate::command::ReplaceMode::Formulas => is_formula,
                crate::command::ReplaceMode::Both => true,
            };
            if !include {
                continue;
            }
            let source = if is_formula {
                state
                    .formulas
                    .get(&(column as u32, row as u32))
                    .cloned()
                    .unwrap_or_else(|| text.clone())
            } else {
                text.clone()
            };
            if let Ok((_new, n)) = replace_matches(&query, &source, "", false)
                && n > 0
            {
                count += 1;
            }
        }
    }
    count
}

fn find_next_replace_match(
    state: &SpreadsheetState,
    replace: &ReplaceSession,
    start: Option<(u32, u32)>,
    wrap: bool,
) -> Option<CellHit> {
    use crate::search_index::{parse_search_query, replace_matches};
    if replace.query.is_empty() {
        return None;
    }
    let query = parse_search_query(&replace.query);
    let mut positions: Vec<(u32, u32, String)> = Vec::new();
    for (row, row_cells) in state.cells.iter().enumerate() {
        if !replace_row_allowed(state, replace.scope, row as u32) {
            continue;
        }
        for (column, text) in row_cells.iter().enumerate() {
            let is_formula = state.formulas.contains_key(&(column as u32, row as u32));
            let include = match replace.mode {
                crate::command::ReplaceMode::Values => !is_formula,
                crate::command::ReplaceMode::Formulas => is_formula,
                crate::command::ReplaceMode::Both => true,
            };
            if !include {
                continue;
            }
            let source = if is_formula {
                state
                    .formulas
                    .get(&(column as u32, row as u32))
                    .cloned()
                    .unwrap_or_else(|| text.clone())
            } else {
                text.clone()
            };
            if let Ok((_new, n)) = replace_matches(&query, &source, "", false)
                && n > 0
            {
                positions.push((column as u32, row as u32, source));
            }
        }
    }
    if positions.is_empty() {
        return None;
    }
    let start_index = if let Some((c, r)) = start {
        positions
            .iter()
            .position(|(cc, rr, _)| *cc == c && *rr == r)
            .map(|i| i + 1)
            .unwrap_or(0)
    } else {
        0
    };
    if start_index < positions.len() {
        let (column, row, text) = positions[start_index].clone();
        return Some(CellHit { column, row, text });
    }
    if wrap {
        let (column, row, text) = positions[0].clone();
        return Some(CellHit { column, row, text });
    }
    None
}

fn select_replace_hit(state: &mut SpreadsheetState, hit: &CellHit) {
    if let Some(display_row) = state.row_order.iter().position(|row| *row == hit.row) {
        state.selected = Pos {
            column: Index::new(hit.column),
            row: Index::new(display_row as u32),
        };
        state.editing = false;
        state.draft.clear();
    }
}

/// A workspace attached to a session for backend switching and management:
/// the shared multi-backend workspace plus its directory (where the
/// workspace config file persists, when the frontend has one).
struct WorkspaceAttachment {
    workspace: Arc<RwLock<Workspace>>,
    dir: Option<PathBuf>,
}

/// A cloneable handle to one spreadsheet session. The state is shared so async commands can be
/// spawned by a frontend while the UI keeps rendering the latest snapshot.
pub struct SpreadsheetSession {
    /// The active backend handle. Indirected so `switch_backend` can swap in
    /// another workspace backend (see `attach_workspace`) without rebuilding
    /// the session frontends hold.
    backend_handle: Arc<RwLock<Arc<RwLock<dyn Backend>>>>,
    state: Arc<Mutex<SpreadsheetState>>,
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
    /// The active backend handle (follows workspace backend switches).
    pub async fn backend_handle(&self) -> Arc<RwLock<dyn Backend>> {
        self.backend_handle.read().await.clone()
    }

    /// Construct a session before the backend is opened. Frontends can render the loading state
    /// immediately and call [`SpreadsheetSession::open`] from an async task.
    pub fn new(backend: Arc<RwLock<dyn Backend>>) -> Self {
        Self {
            backend_handle: Arc::new(RwLock::new(backend)),
            state: Arc::new(Mutex::new(SpreadsheetState {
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
                command_palette: None,
                command_step: None,
                theme_request: None,
                notes_migrate_request: None,
                notes_vault_request: None,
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
                column_widths: vec![None; 4],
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
                show_advanced_commands: false,
                replace: None,
            })),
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

    /// The currently active backend handle, for shells that need another view
    /// over the same backend (for example a `BackendNoteStore` sharing the
    /// spreadsheet database).
    pub async fn active_backend(&self) -> Arc<RwLock<dyn Backend>> {
        self.backend().await
    }

    /// Synchronous active backend handle (safe when no other task holds the
    /// session lock, e.g. right after construction).
    pub fn active_backend_sync(&self) -> Arc<RwLock<dyn Backend>> {
        self.backend_handle
            .try_read()
            .expect("backend handle lock")
            .clone()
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
            let mut state = self.state.lock().expect("session state lock");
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
        self.state
            .lock()
            .expect("session state lock")
            .selected_backend
            .clone()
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
            let mut state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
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
                .state
                .lock()
                .expect("session state lock")
                .selected_backend
                .clone()
                .unwrap_or_default();
            let backend = self.backend().await;
            let tables = user_tables(backend.read().await.list_tables().await.unwrap_or_default());
            let mut state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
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
                    connection: None,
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
                .state
                .lock()
                .expect("session state lock")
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
        self.state.lock().expect("session state lock").status = "saved".to_string();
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

    /// Take a snapshot of the state for rendering or input handling.
    pub fn state(&self) -> SpreadsheetState {
        self.state.lock().expect("session state lock").clone()
    }

    /// Borrow the state briefly without cloning it. The closure runs under
    /// the state lock: it must return small owned values (or a decision),
    /// must not call back into the session (the lock is not re-entrant),
    /// and must not be held across an `await`.
    pub fn with_state<R>(&self, read: impl FnOnce(&SpreadsheetState) -> R) -> R {
        read(&self.state.lock().expect("session state lock"))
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
        let max_column = state
            .cells
            .first()
            .map_or(0, |row| row.len().saturating_sub(1)) as u32;
        let max_row = state.cells.len().saturating_sub(1) as u32;
        state.selected = Pos {
            column: Index::new(column.min(max_column)),
            row: Index::new(row.min(max_row)),
        };
        state.editing = false;
        state.draft.clear();
    }

    /// Cycle this view's sort for `column`: unsorted -> ascending -> descending -> unsorted, then
    /// store the active view's updated spec so the order survives a reload. Sorting stays
    /// display-only: the stored row order and cell values are never rewritten.
    pub async fn cycle_sort(&self, column: u32) {
        let view = {
            let mut state = self.state.lock().expect("session state lock");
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

    /// Set (or clear) the manual width for a column, persist it in the active view, and report
    /// the result. `None` restores auto-sizing.
    pub async fn set_column_width(&self, column: u32, width: Option<u16>) {
        let view = {
            let mut state = self.state.lock().expect("session state lock");
            if state.table_id.is_none() {
                return;
            }
            if state.column_field_ids.get(column as usize).is_none() {
                return;
            }
            if state.column_widths.len() != state.column_field_ids.len() {
                state.column_widths = vec![None; state.column_field_ids.len()];
            }
            if let Some(slot) = state.column_widths.get_mut(column as usize) {
                *slot = width.map(|value| value.clamp(4, 120));
            }
            let column_widths = state
                .column_field_ids
                .iter()
                .zip(state.column_widths.iter())
                .filter_map(|(field_id, width)| width.map(|width| (*field_id, width)))
                .collect::<Vec<_>>();
            let active_view = state.active_view;
            if let Some(view) = state.views.iter_mut().find(|view| view.id == active_view) {
                view.spec.column_widths = column_widths;
                view.clone()
            } else {
                let id = state.table_id.expect("active table id");
                let mut implicit = crate::view::ViewDefinition::implicit(id);
                implicit.spec.column_widths = column_widths;
                state.active_view = implicit.id;
                state.views.push(implicit.clone());
                implicit
            }
        };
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
        let mut state = self.state.lock().expect("session state lock");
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
        if let Some(draft) = self
            .state
            .lock()
            .expect("session state lock")
            .filter_draft
            .as_mut()
        {
            draft.text.push(character);
        }
    }

    pub fn set_filter_draft(&self, text: impl Into<String>) {
        if let Some(draft) = self
            .state
            .lock()
            .expect("session state lock")
            .filter_draft
            .as_mut()
        {
            draft.text = text.into();
        }
    }

    pub fn pop_filter_char(&self) {
        if let Some(draft) = self
            .state
            .lock()
            .expect("session state lock")
            .filter_draft
            .as_mut()
        {
            draft.text.pop();
        }
    }

    pub fn cancel_filter(&self) {
        let mut state = self.state.lock().expect("session state lock");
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
            let mut state = self.state.lock().expect("session state lock");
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
            let mut state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
            if state.table_id.is_none() {
                return Ok(());
            }
        }
        let expected = self.bump(Guard::All);
        self.set_status("loading");
        if requested_name.is_some_and(is_reserved_table_name) {
            let mut state = self.state.lock().expect("session state lock");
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
            let mut state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let mut state = self.state.lock().expect("session state lock");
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
            let mut state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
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
        self.state
            .lock()
            .expect("session state lock")
            .view_rename_draft
            .push(character);
    }

    pub fn pop_view_rename_char(&self) {
        self.state
            .lock()
            .expect("session state lock")
            .view_rename_draft
            .pop();
    }

    pub fn cancel_view_rename(&self) {
        self.bump(Guard::Rename);
        let mut state = self.state.lock().expect("session state lock");
        state.renaming_view = false;
        state.view_rename_draft.clear();
        state.status = "ready".to_string();
    }

    /// Commit the view rename draft. Invalid input stays in the draft with an error status so
    /// it can be corrected or cancelled, mirroring `commit_rename`.
    pub async fn commit_view_rename(&self) -> Result<()> {
        let (table_id, view) = {
            let mut state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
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

    pub fn begin_tag_filter(&self) {
        let mut state = self.state.lock().expect("session state lock");
        state.tag_filter_editing = true;
        state.status = "ready".to_string();
    }

    pub fn push_tag_filter_char(&self, ch: char) {
        let mut state = self.state.lock().expect("session state lock");
        state.tag_filter_editing = true;
        state.tag_filter_draft.push(ch);
    }

    pub fn set_tag_filter_draft(&self, text: impl Into<String>) {
        let mut state = self.state.lock().expect("session state lock");
        state.tag_filter_editing = true;
        state.tag_filter_draft = text.into();
    }
    pub fn pop_tag_filter_char(&self) {
        let mut state = self.state.lock().expect("session state lock");
        state.tag_filter_draft.pop();
    }

    pub fn cancel_tag_filter(&self) {
        let mut state = self.state.lock().expect("session state lock");
        state.tag_filter_editing = false;
        state.tag_filter_draft.clear();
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
            let mut state = self.state.lock().expect("session state lock");
            if state.table_id.is_none() || state.column_field_ids.get(column as usize).is_none() {
                return;
            }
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

    /// Replace the cell edit draft wholesale. For shells whose native text
    /// field syncs whole strings (IME-backed fields) instead of driving the
    /// char-level edit API keystroke by keystroke; call `start_edit` first
    /// when the editor should open on the selected cell.
    pub fn set_edit_draft(&self, text: impl Into<String>) {
        self.state.lock().expect("session state lock").draft = text.into();
    }

    /// Replace the table rename draft wholesale (whole-string field sync, as
    /// with `set_edit_draft`); call `begin_rename` first.
    pub fn set_rename_draft(&self, text: impl Into<String>) {
        self.state.lock().expect("session state lock").rename_draft = text.into();
    }

    /// Replace the view rename draft wholesale (whole-string field sync); call
    /// `begin_view_rename` first.
    pub fn set_view_rename_draft(&self, text: impl Into<String>) {
        self.state
            .lock()
            .expect("session state lock")
            .view_rename_draft = text.into();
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
        let (editor, name, id, field_id, rows) = {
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

    /// Delete the active table immediately. No confirmation: dispatch records
    /// the deletion, so undo restores the table (views and tags included).
    pub async fn delete_table(&self) -> Result<()> {
        let (id, active_id) = {
            let state = self.state.lock().expect("session state lock");
            let Some(active_id) = state.table_id else {
                return Ok(());
            };
            (active_id, active_id)
        };
        let expected = self.bump(Guard::All);
        self.set_status("loading");

        let result = async {
            let backend = self.backend().await;
            let mut guard = backend.write().await;
            let name = guard
                .list_tables()
                .await?
                .into_iter()
                .find(|t| t.id == id)
                .map(|t| t.name)
                .unwrap_or_else(|| format!("Table{}", id.raw()));
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            crate::backend::trash_table(&mut *guard, id, &name, ms).await?;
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

    /// List soft-deleted (trashed) tables.
    pub async fn list_table_trash(&self) -> Result<Vec<crate::backend::TrashedTable>> {
        let backend = self.backend().await;
        let guard = backend.read().await;
        crate::backend::list_trashed_tables(&*guard).await
    }

    /// Restore a trashed table by its trash name.
    pub async fn restore_table_trash(&self, trash_name: &str) -> Result<()> {
        let expected = self.bump(Guard::All);
        let backend = self.backend().await;
        let mut guard = backend.write().await;
        let trashed = crate::backend::list_trashed_tables(&*guard).await?;
        let Some(trash) = trashed.into_iter().find(|t| t.trash_name == trash_name) else {
            return Err(SheetahError::BackendError(format!(
                "trashed table not found: {trash_name}"
            )));
        };
        let restored_id = crate::backend::restore_trashed_table(&mut *guard, &trash).await?;
        let tables = user_tables(guard.list_tables().await?);
        guard.set_active_table(Some(restored_id)).await?;
        let loaded = load_table(&mut *guard, restored_id).await?;
        guard.flush().await?;
        drop(guard);
        self.try_apply(Guard::All, expected, |state| {
            apply_loaded(state, tables, loaded, "restored");
        });
        Ok(())
    }

    /// Permanently delete trashed tables. `None` purges all.
    pub async fn purge_table_trash(&self, trash_name: Option<&str>) -> Result<usize> {
        let backend = self.backend().await;
        let mut guard = backend.write().await;
        let trashed = crate::backend::list_trashed_tables(&*guard).await?;
        let mut removed = 0usize;
        if let Some(name) = trash_name {
            if let Some(trash) = trashed.into_iter().find(|t| t.trash_name == name) {
                crate::backend::purge_trashed_table(&mut *guard, &trash).await?;
                removed = 1;
            }
        } else {
            for trash in trashed {
                crate::backend::purge_trashed_table(&mut *guard, &trash).await?;
                removed += 1;
            }
        }
        if removed > 0 {
            guard.flush().await?;
        }
        Ok(removed)
    }

    pub fn start_edit(&self) {
        let mut state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let mut state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let mut state = self.state.lock().expect("session state lock");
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
                let width_index = target.min(state.column_widths.len());
                state.column_widths.insert(width_index, None);
                remap_sort_column(state);
                state.status = "saved".to_string();
            }),
            Err(error) => self.apply_error(Guard::Data, expected, error),
        }
        Ok(())
    }

    /// Delete the selected column immediately; undo restores it.
    pub async fn delete_column(&self) -> Result<()> {
        let field_id = {
            let state = self.state.lock().expect("session state lock");
            state
                .column_field_ids
                .get(state.selected.column.raw() as usize)
                .copied()
        };
        match field_id {
            Some(field_id) => self.delete_column_by_field(field_id).await,
            None => Ok(()),
        }
    }

    /// Delete one column by its stored field id: its grid column, field metadata and schema,
    /// dimension entry, and any stored view sort entries referencing it. A field the state no
    /// longer knows about (for example after a switch to another table) is silently dismissed.
    /// Undo/redo replay addresses the column by field id, independent of the selection.
    async fn delete_column_by_field(&self, field_id: FieldId) -> Result<()> {
        let (id, field_id, position) = {
            let state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok(());
            };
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
                    // sort, filters, and widths are restored from the refreshed views like a load would.
                    state.views = views;
                    state.sort = state
                        .active_view_definition()
                        .and_then(|view| restored_sort(view, &state.column_field_ids));
                    state.filters = state
                        .active_view_definition()
                        .map(|view| restored_filters(view, &state.column_field_ids))
                        .unwrap_or_default();
                    state.column_widths = state
                        .active_view_definition()
                        .map(|view| restored_column_widths(view, &state.column_field_ids))
                        .unwrap_or_else(|| vec![None; state.column_field_ids.len()]);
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
            let state = self.state.lock().expect("session state lock");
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
                    if source < state.column_widths.len() && target < state.column_widths.len() {
                        let moved = state.column_widths.remove(source);
                        state.column_widths.insert(target, moved);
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
        let draft = self
            .state
            .lock()
            .expect("session state lock")
            .tag_filter_draft
            .clone();
        let Some(tag) = parse_tag_query(&draft) else {
            let mut state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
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
                let mut state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
        if state.table_id.is_none() {
            return;
        }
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
        self.state
            .lock()
            .expect("session state lock")
            .path_draft
            .push(character);
    }

    pub fn pop_path_char(&self) {
        self.state
            .lock()
            .expect("session state lock")
            .path_draft
            .pop();
    }

    /// Replace the path draft wholesale (native file dialogs sync back this
    /// way, mirroring `set_command_step_draft`).
    pub fn set_path_draft(&self, text: impl Into<String>) {
        self.state.lock().expect("session state lock").path_draft = text.into();
    }

    pub fn cancel_path_prompt(&self) {
        let mut state = self.state.lock().expect("session state lock");
        state.path_prompt = None;
        state.path_draft.clear();
        state.status = "ready".to_string();
    }

    /// Run the open path prompt: import or export the CSV file at the typed path. A blank path
    /// reports an error and keeps the prompt open for correction, like a blank rename.
    pub async fn commit_path_prompt(&self) -> Result<()> {
        let (kind, path) = {
            let mut state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
        if state.input_mode() != InputMode::Grid {
            return;
        }
        state.command_palette = Some(crate::command::CommandPalette::open(&state));
    }

    pub fn push_palette_char(&self, character: char) {
        let mut state = self.state.lock().expect("session state lock");
        let Some(palette) = state.command_palette.as_mut() else {
            return;
        };
        palette.query.push(character);
        refresh_command_palette(&mut state);
    }

    pub fn pop_palette_char(&self) {
        let mut state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
        if let Some(palette) = state.command_palette.as_mut() {
            palette.query = text;
        }
        refresh_command_palette(&mut state);
    }

    pub fn move_palette_selection(&self, delta: i32) {
        if let Some(palette) = self
            .state
            .lock()
            .expect("session state lock")
            .command_palette
            .as_mut()
        {
            palette.move_selection(delta);
        }
    }

    /// Highlight one palette row, ignoring out-of-range clicks.
    pub fn select_palette_entry(&self, index: usize) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(palette) = state.command_palette.as_mut()
            && index < palette.entries.len()
        {
            palette.selected = index;
        }
    }

    pub fn cancel_command_palette(&self) {
        self.state
            .lock()
            .expect("session state lock")
            .command_palette = None;
    }

    /// Start the multi-step flow registered under `id` in Grid mode (the mode
    /// a palette selection runs in, and the only mode that owns no draft).
    /// Unknown ids and flows with nothing to choose are no-ops.
    pub fn begin_multi_step(&self, id: &'static str) {
        let mut state = self.state.lock().expect("session state lock");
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
        let mut state = self.state.lock().expect("session state lock");
        if let Some(step) = state.command_step.as_mut() {
            step.draft.push(character);
            step.selected = 0;
        }
    }

    pub fn pop_command_step_char(&self) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(step) = state.command_step.as_mut() {
            step.draft.pop();
            step.selected = 0;
        }
    }

    /// Replace the step draft wholesale (touch frontends sync a text field
    /// this way, mirroring `push_palette_char` syncing).
    pub fn set_command_step_draft(&self, text: impl Into<String>) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(step) = state.command_step.as_mut() {
            step.draft = text.into();
            step.selected = 0;
        }
    }

    pub fn move_command_step_selection(&self, delta: i32) {
        if let Some(step) = self
            .state
            .lock()
            .expect("session state lock")
            .command_step
            .as_mut()
        {
            step.move_selection(delta);
        }
    }

    /// Highlight one filtered step option, ignoring out-of-range taps. Touch
    /// frontends pair this with a `Commit` dispatch to answer the step.
    pub fn select_command_step_option(&self, index: usize) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(step) = state.command_step.as_mut()
            && index < step.filtered_options().len()
        {
            step.selected = index;
        }
    }

    pub fn cancel_command_step(&self) {
        let mut state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
            let Some(step) = state.command_step.clone() else {
                return Ok(());
            };
            (step, state.clone())
        };
        let Some(answer) = step.answer() else {
            if step.free_text {
                self.state.lock().expect("session state lock").status =
                    "error: enter a value".to_string();
            }
            return Ok(());
        };
        if let Some(next) = crate::command::next_command_step(&step, answer.clone(), &snapshot) {
            self.state.lock().expect("session state lock").command_step = Some(next);
            return Ok(());
        }
        self.state.lock().expect("session state lock").command_step = None;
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
            "keybindings.lookup" => {
                let settings = crate::settings::Settings::load().unwrap_or_default();
                let mut state = self.state.lock().expect("session state lock");
                if answers.first().map(String::as_str) == Some("by_command") {
                    let scope = answers.get(1).map(String::as_str).unwrap_or("");
                    let action = answers.get(2).map(String::as_str).unwrap_or("");
                    let chord = settings
                        .keybindings
                        .entries()
                        .into_iter()
                        .find(|e| e.scope == scope && e.action == action)
                        .map(|e| e.chord.to_string());
                    state.status = match chord {
                        Some(chord) => format!("{scope}.{action} = {chord}"),
                        None => format!("error: unknown keybinding {scope}.{action}"),
                    };
                } else {
                    let scope = answers.get(1).map(String::as_str).unwrap_or("");
                    let chord_text = answers.get(2).map(String::as_str).unwrap_or("");
                    match chord_text.parse::<crate::settings::KeyChord>() {
                        Ok(chord) => {
                            let actions = settings.keybindings.actions_for_chord(scope, &chord);
                            state.status = if actions.is_empty() {
                                format!("{scope} {chord}: (unbound)")
                            } else {
                                format!("{scope} {chord} -> {}", actions.join(", "))
                            };
                        }
                        Err(err) => state.status = format!("error: {err}"),
                    }
                }
                Ok(())
            }
            "keybindings.set" => {
                let scope = answers.first().cloned().unwrap_or_default();
                let action = answers.get(1).cloned().unwrap_or_default();
                let chord_text = answers.get(2).cloned().unwrap_or_default();
                let target = answers.get(3).cloned().unwrap_or_default();
                let chord = match chord_text.parse::<crate::settings::KeyChord>() {
                    Ok(chord) => chord,
                    Err(err) => {
                        self.state.lock().expect("session state lock").status =
                            format!("error: {err}");
                        return Ok(());
                    }
                };
                let mut settings = crate::settings::Settings::load().unwrap_or_default();
                if let Err(err) = settings
                    .keybindings
                    .set_binding(&scope, &action, chord.clone())
                {
                    self.state.lock().expect("session state lock").status = format!("error: {err}");
                    return Ok(());
                }
                let conflicts = settings.keybindings.conflicts();
                let conflict_note = conflicts
                    .iter()
                    .find(|c| c.scope == scope && c.chord == chord.to_string())
                    .map(|c| format!(" (conflicts: {})", c.actions.join(", ")))
                    .unwrap_or_default();
                let workspace_dir = self
                    .state
                    .lock()
                    .expect("session state lock")
                    .workspace_dir
                    .clone();
                let save_result = if target == "workspace" {
                    if let Some(dir) = workspace_dir {
                        crate::settings::WorkspaceConfig::update_at(&dir, |s| {
                            let _ = s.keybindings.set_binding(&scope, &action, chord.clone());
                        })
                    } else {
                        Err(crate::error::SheetahError::SettingsError(
                            "no workspace directory".to_string(),
                        ))
                    }
                } else {
                    crate::settings::Settings::update_global(|s| {
                        let _ = s.keybindings.set_binding(&scope, &action, chord.clone());
                    });
                    Ok(())
                };
                let mut state = self.state.lock().expect("session state lock");
                state.status = match save_result {
                    Ok(()) => {
                        format!("keybinding {scope}.{action} = {chord} ({target}){conflict_note}")
                    }
                    Err(err) => format!("error: {err}"),
                };
                Ok(())
            }
            "appearance.theme" => {
                // The palette is shell-global rendering state, not session
                // state: record the chosen stem for the frontend to pick up
                // with `take_theme_request` (apply + persist there).
                match crate::theme::ThemePalette::embedded_for_name(&answers[0]) {
                    Some(theme) => {
                        let mut state = self.state.lock().expect("session state lock");
                        state.theme_request = Some(answers[0].clone());
                        state.status = format!("theme: {}", theme.name);
                        Ok(())
                    }
                    None => {
                        self.state.lock().expect("session state lock").status =
                            format!("error: unknown theme '{}'", answers[0]);
                        Ok(())
                    }
                }
            }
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
            "notes.migrate" => {
                let mode = match answers.first().map(String::as_str) {
                    Some("move") => crate::note_store::MigrationMode::Move,
                    _ => crate::note_store::MigrationMode::Copy,
                };
                let target = match answers.get(1).map(String::as_str) {
                    Some("backend") => crate::settings::NoteStoreKind::Backend,
                    _ => crate::settings::NoteStoreKind::File,
                };
                let mut state = self.state.lock().expect("session state lock");
                state.notes_migrate_request = Some((mode, target));
                state.status = "notes migration requested".to_string();
                Ok(())
            }
            "notes.choose_vault" => {
                let value = answers
                    .first()
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let mut state = self.state.lock().expect("session state lock");
                if value.is_empty() {
                    state.status = "notes vault unchanged".to_string();
                } else {
                    state.notes_vault_request = Some(value);
                    state.status = "notes vault requested".to_string();
                }
                Ok(())
            }
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.state.lock().expect("session state lock").status = error_status(&error);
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
            let state = self.state.lock().expect("session state lock");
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

        let mut state = self.state.lock().expect("session state lock");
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

    fn begin_replace(&self) {
        let mut state = self.state.lock().expect("session state lock");
        state.replace = Some(ReplaceSession {
            query: String::new(),
            replacement: String::new(),
            scope: crate::command::ReplaceScope::Next,
            mode: crate::command::ReplaceMode::Values,
            regex_capture_groups: true,
            current: None,
            match_count: 0,
            status: "replace: ready".to_string(),
        });
    }

    fn close_replace(&self) {
        self.state.lock().expect("session state lock").replace = None;
    }

    fn set_replace_query(&self, text: String) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(replace) = state.replace.as_mut() {
            replace.query = text;
            replace.current = None;
        }
        let count = state
            .replace
            .as_ref()
            .map(|r| count_replace_matches_in_state(&state, r))
            .unwrap_or(0);
        if let Some(r) = state.replace.as_mut() {
            r.match_count = count;
            r.status = format!("replace: {count} match(es)");
        }
    }

    fn set_replace_replacement(&self, text: String) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(replace) = state.replace.as_mut() {
            replace.replacement = text;
        }
    }

    fn set_replace_scope(&self, scope: crate::command::ReplaceScope) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(replace) = state.replace.as_mut() {
            replace.scope = scope;
        }
        let count = state
            .replace
            .as_ref()
            .map(|r| count_replace_matches_in_state(&state, r))
            .unwrap_or(0);
        if let Some(r) = state.replace.as_mut() {
            r.match_count = count;
            r.status = format!("replace: {count} match(es)");
        }
    }

    fn set_replace_mode(&self, mode: crate::command::ReplaceMode) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(replace) = state.replace.as_mut() {
            replace.mode = mode;
            replace.current = None;
        }
        let count = state
            .replace
            .as_ref()
            .map(|r| count_replace_matches_in_state(&state, r))
            .unwrap_or(0);
        if let Some(r) = state.replace.as_mut() {
            r.match_count = count;
            r.status = format!("replace: {count} match(es)");
        }
    }

    fn toggle_replace_capture_groups(&self) {
        let mut state = self.state.lock().expect("session state lock");
        if let Some(replace) = state.replace.as_mut() {
            replace.regex_capture_groups = !replace.regex_capture_groups;
        }
    }

    fn replace_find_next(&self) {
        let mut state = self.state.lock().expect("session state lock");
        let Some(replace) = state.replace.clone() else {
            return;
        };
        let start = replace.current.as_ref().map(|hit| (hit.column, hit.row));
        let found = find_next_replace_match(&state, &replace, start, true);
        if let Some(hit) = found {
            select_replace_hit(&mut state, &hit);
            if let Some(r) = state.replace.as_mut() {
                r.current = Some(hit);
                r.status = "replace: match selected".to_string();
            }
        } else if let Some(r) = state.replace.as_mut() {
            r.current = None;
            r.status = "replace: no matches".to_string();
        }
    }

    fn replace_skip(&self) {
        let mut state = self.state.lock().expect("session state lock");
        let Some(replace) = state.replace.clone() else {
            return;
        };
        let start = replace.current.as_ref().map(|hit| (hit.column, hit.row));
        let found = find_next_replace_match(&state, &replace, start, true);
        if let Some(hit) = found {
            select_replace_hit(&mut state, &hit);
            if let Some(r) = state.replace.as_mut() {
                r.current = Some(hit);
            }
        } else if let Some(r) = state.replace.as_mut() {
            r.current = None;
            r.status = "replace: no more matches".to_string();
        }
    }

    async fn replace_current(&self) -> Result<()> {
        let (replace, hit) = {
            let state = self.state.lock().expect("session state lock");
            let Some(replace) = state.replace.clone() else {
                return Ok(());
            };
            let Some(hit) = replace.current.clone() else {
                return Ok(());
            };
            (replace, hit)
        };
        self.replace_one_hit(&replace, &hit).await?;
        self.replace_find_next();
        Ok(())
    }

    async fn replace_all(&self) -> Result<()> {
        let replace = {
            let state = self.state.lock().expect("session state lock");
            let Some(replace) = state.replace.clone() else {
                return Ok(());
            };
            replace
        };
        let status = match replace.scope {
            crate::command::ReplaceScope::Workspace => {
                self.replace_all_in_workspace_active_backend(&replace)
                    .await?
            }
            crate::command::ReplaceScope::Next
            | crate::command::ReplaceScope::Table
            | crate::command::ReplaceScope::View => {
                self.replace_all_in_active_table(&replace).await?
            }
        };
        let mut state = self.state.lock().expect("session state lock");
        let count = state
            .replace
            .as_ref()
            .map(|r| count_replace_matches_in_state(&state, r))
            .unwrap_or(0);
        if let Some(r) = state.replace.as_mut() {
            r.current = None;
            r.match_count = count;
            r.status = status;
        }
        Ok(())
    }

    async fn replace_one_hit(&self, replace: &ReplaceSession, hit: &CellHit) -> Result<()> {
        let (id, rows, new_text) = {
            let state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok(());
            };
            let rows = state.cells.len() as u32;
            let Some(text) = state
                .cells
                .get(hit.row as usize)
                .and_then(|r| r.get(hit.column as usize))
            else {
                return Ok(());
            };
            let query = crate::search_index::parse_search_query(&replace.query);
            let (new_text, n) = crate::search_index::replace_matches(
                &query,
                text,
                &replace.replacement,
                replace.regex_capture_groups,
            )
            .map_err(SheetahError::BackendError)?;
            if n == 0 || new_text == *text {
                return Ok(());
            }
            (id, rows, new_text)
        };
        let expected = self.bump(Guard::Data);
        let backend = self.backend().await;
        let mut guard = backend.write().await;
        let schemas = current_column_schemas(&*guard, id).await?;
        let schema = schemas
            .get(hit.column as usize)
            .copied()
            .ok_or_else(|| SheetahError::BackendError("missing schema".to_string()))?;
        let is_formula = new_text.starts_with('=');
        let needs_column = is_formula
            || (!new_text.is_empty()
                && schema.source == crate::schema::SchemaSource::Inferred
                && matches!(
                    schema.kind,
                    crate::schema::ColumnKind::Text | crate::schema::ColumnKind::Number(_)
                ));
        let column_values_vec: Vec<Box<dyn Value>> = if needs_column {
            column_values(&*guard, id, hit.column, rows).await?
        } else {
            Vec::new()
        };
        let value = if is_formula {
            formula_for_edit(&*guard, id, schema, &new_text, &column_values_vec).await?
        } else {
            value_for_edit(schema, &new_text, &column_values_vec)?
        };
        let pos = Pos {
            column: Index::new(hit.column),
            row: Index::new(hit.row),
        };
        guard.set_cell(id, &pos, value).await?;
        let _report = recalculate(&mut *guard, id).await?;
        guard.flush().await?;
        let loaded = load_table(&mut *guard, id).await?;
        drop(guard);
        self.try_apply(Guard::Data, expected, |state| {
            if state.table_id != Some(id) {
                return;
            }
            let selected_stored = state.stored_row(state.selected.row.raw());
            let selected_column = state.selected.column;
            state.cells = loaded.cells;
            state.cells_version += 1;
            state.cell_search_hits.clear();
            state.formulas = loaded.formulas;
            state.column_field_ids = loaded.column_field_ids;
            state.column_names = loaded.column_names;
            state.column_schemas = loaded.column_schemas;
            state.views = loaded.views;
            state.active_view = loaded.active_view;
            state.next_field_id = loaded.next_field_id;
            state.sort = state
                .active_view_definition()
                .and_then(|view| restored_sort(view, &state.column_field_ids));
            state.filters = state
                .active_view_definition()
                .map(|view| restored_filters(view, &state.column_field_ids))
                .unwrap_or_default();
            state.row_order = (0..state.cells.len() as u32).collect();
            recompute_row_order(state);
            let cols = state.cells.first().map_or(0, Vec::len) as u32;
            let rows = state.row_order.len() as u32;
            let display_row = state
                .row_order
                .iter()
                .position(|row| *row == selected_stored)
                .unwrap_or(0) as u32;
            state.selected = Pos {
                column: Index::new(selected_column.raw().min(cols.saturating_sub(1))),
                row: Index::new(display_row.min(rows.saturating_sub(1))),
            };
            state.editing = false;
            state.draft.clear();
        });
        Ok(())
    }

    async fn replace_all_in_workspace_active_backend(
        &self,
        replace: &ReplaceSession,
    ) -> Result<String> {
        let query = crate::search_index::parse_search_query(&replace.query);
        let expected = self.bump(Guard::Data);
        let backend = self.backend().await;
        let mut guard = backend.write().await;
        let tables = guard.list_tables().await?;
        if tables.is_empty() {
            return Ok("replace: no tables in active backend".to_string());
        }
        let active_id = { self.state.lock().expect("session state lock").table_id };
        let mut total_cells = 0usize;
        let mut total_occ = 0usize;
        let mut total_skipped = 0usize;
        let mut touched_tables = 0usize;
        let mut first_error: Option<String> = None;
        for summary in &tables {
            let id = summary.id;
            let loaded = load_table(&mut *guard, id).await?;
            let rows = loaded.cells.len() as u32;
            let mut candidates: Vec<(u32, u32, String, usize)> = Vec::new();
            for (row, row_cells) in loaded.cells.iter().enumerate() {
                for (column, text) in row_cells.iter().enumerate() {
                    let is_formula = loaded.formulas.contains_key(&(column as u32, row as u32));
                    let include = match replace.mode {
                        crate::command::ReplaceMode::Values => !is_formula,
                        crate::command::ReplaceMode::Formulas => is_formula,
                        crate::command::ReplaceMode::Both => true,
                    };
                    if !include {
                        continue;
                    }
                    let source = if is_formula {
                        loaded
                            .formulas
                            .get(&(column as u32, row as u32))
                            .cloned()
                            .unwrap_or_else(|| text.clone())
                    } else {
                        text.clone()
                    };
                    match crate::search_index::replace_matches(
                        &query,
                        &source,
                        &replace.replacement,
                        replace.regex_capture_groups,
                    ) {
                        Ok((new_text, n)) if n > 0 && new_text != source => {
                            candidates.push((column as u32, row as u32, new_text, n));
                        }
                        Ok(_) => {}
                        Err(e) => return Ok(format!("error: invalid regex: {e}")),
                    }
                }
            }
            if candidates.is_empty() {
                continue;
            }
            let schemas = current_column_schemas(&*guard, id).await?;
            let mut column_cache: std::collections::HashMap<u32, Vec<Box<dyn Value>>> =
                std::collections::HashMap::new();
            let mut table_changed = false;
            for (column, row, new_text, n) in &candidates {
                let Some(schema) = schemas.get(*column as usize).copied() else {
                    total_skipped += 1;
                    continue;
                };
                let is_formula_text = new_text.starts_with('=');
                let needs_column = is_formula_text
                    || (!new_text.is_empty()
                        && schema.source == crate::schema::SchemaSource::Inferred
                        && matches!(
                            schema.kind,
                            crate::schema::ColumnKind::Text | crate::schema::ColumnKind::Number(_)
                        ));
                if needs_column && !column_cache.contains_key(column) {
                    column_cache.insert(*column, column_values(&*guard, id, *column, rows).await?);
                }
                let column_values_vec: &[Box<dyn Value>] =
                    column_cache.get(column).map(Vec::as_slice).unwrap_or(&[]);
                let value_result = if is_formula_text {
                    formula_for_edit(&*guard, id, schema, new_text, column_values_vec).await
                } else {
                    value_for_edit(schema, new_text, column_values_vec)
                };
                match value_result {
                    Ok(value) => {
                        guard
                            .set_cell(
                                id,
                                &Pos {
                                    column: Index::new(*column),
                                    row: Index::new(*row),
                                },
                                value,
                            )
                            .await?;
                        total_cells += 1;
                        total_occ += n;
                        table_changed = true;
                    }
                    Err(err) => {
                        total_skipped += 1;
                        if first_error.is_none() {
                            first_error = Some(error_status(&err));
                        }
                    }
                }
            }
            if table_changed {
                let _report = recalculate(&mut *guard, id).await?;
                touched_tables += 1;
            }
        }
        guard.flush().await?;
        let active_loaded = if let Some(id) = active_id {
            Some((id, load_table(&mut *guard, id).await?))
        } else {
            None
        };
        drop(guard);
        if let Some((id, loaded)) = active_loaded {
            self.try_apply(Guard::Data, expected, |state| {
                if state.table_id != Some(id) {
                    return;
                }
                let selected_stored = state.stored_row(state.selected.row.raw());
                let selected_column = state.selected.column;
                state.cells = loaded.cells;
                state.cells_version += 1;
                state.cell_search_hits.clear();
                state.formulas = loaded.formulas;
                state.column_field_ids = loaded.column_field_ids;
                state.column_names = loaded.column_names;
                state.column_schemas = loaded.column_schemas;
                state.views = loaded.views;
                state.active_view = loaded.active_view;
                state.next_field_id = loaded.next_field_id;
                state.sort = state
                    .active_view_definition()
                    .and_then(|view| restored_sort(view, &state.column_field_ids));
                state.filters = state
                    .active_view_definition()
                    .map(|view| restored_filters(view, &state.column_field_ids))
                    .unwrap_or_default();
                state.row_order = (0..state.cells.len() as u32).collect();
                recompute_row_order(state);
                let cols = state.cells.first().map_or(0, Vec::len) as u32;
                let rows_len = state.row_order.len() as u32;
                let display_row = state
                    .row_order
                    .iter()
                    .position(|row| *row == selected_stored)
                    .unwrap_or(0) as u32;
                state.selected = Pos {
                    column: Index::new(selected_column.raw().min(cols.saturating_sub(1))),
                    row: Index::new(display_row.min(rows_len.saturating_sub(1))),
                };
            });
        }
        if total_cells == 0 && total_skipped == 0 {
            return Ok("replace: no matches in active backend tables".to_string());
        }
        let mut msg = if total_skipped == 0 {
            format!(
                "replaced {total_occ} occurrence(s) in {total_cells} cell(s) across {touched_tables} table(s) in active backend"
            )
        } else {
            format!(
                "replaced {total_occ} occurrence(s) in {total_cells} cell(s) across {touched_tables} table(s) in active backend, skipped {total_skipped}: {}",
                first_error.unwrap_or_else(|| "validation error".to_string())
            )
        };
        msg.push_str(" (workspace scope; not undoable)");
        Ok(msg)
    }

    async fn replace_all_in_active_table(&self, replace: &ReplaceSession) -> Result<String> {
        let query = crate::search_index::parse_search_query(&replace.query);
        let (id, rows, candidates) = {
            let state = self.state.lock().expect("session state lock");
            let Some(id) = state.table_id else {
                return Ok("replace: no table".to_string());
            };
            let rows = state.cells.len() as u32;
            let mut out = Vec::new();
            for (row, row_cells) in state.cells.iter().enumerate() {
                if !replace_row_allowed(&state, replace.scope, row as u32) {
                    continue;
                }
                for (column, text) in row_cells.iter().enumerate() {
                    let is_formula = state.formulas.contains_key(&(column as u32, row as u32));
                    let include = match replace.mode {
                        crate::command::ReplaceMode::Values => !is_formula,
                        crate::command::ReplaceMode::Formulas => is_formula,
                        crate::command::ReplaceMode::Both => true,
                    };
                    if !include {
                        continue;
                    }
                    let source = if is_formula {
                        state
                            .formulas
                            .get(&(column as u32, row as u32))
                            .cloned()
                            .unwrap_or_else(|| text.clone())
                    } else {
                        text.clone()
                    };
                    match crate::search_index::replace_matches(
                        &query,
                        &source,
                        &replace.replacement,
                        replace.regex_capture_groups,
                    ) {
                        Ok((new_text, n)) if n > 0 && new_text != source => {
                            out.push((column as u32, row as u32, is_formula, new_text, n))
                        }
                        Ok(_) => {}
                        Err(e) => return Ok(format!("error: invalid regex: {e}")),
                    }
                }
            }
            (id, rows, out)
        };
        if candidates.is_empty() {
            return Ok("replace: no matches".to_string());
        }
        let expected = self.bump(Guard::Data);
        let backend = self.backend().await;
        let mut guard = backend.write().await;
        let schemas = current_column_schemas(&*guard, id).await?;
        let mut replaced_cells = 0usize;
        let mut replaced_occurrences = 0usize;
        let mut skipped = 0usize;
        let mut first_error: Option<String> = None;
        let mut column_cache: std::collections::HashMap<u32, Vec<Box<dyn Value>>> =
            std::collections::HashMap::new();
        for (column, row, _is_formula, new_text, n) in &candidates {
            let Some(schema) = schemas.get(*column as usize).copied() else {
                skipped += 1;
                continue;
            };
            let is_formula_text = new_text.starts_with('=');
            let needs_column = is_formula_text
                || (!new_text.is_empty()
                    && schema.source == crate::schema::SchemaSource::Inferred
                    && matches!(
                        schema.kind,
                        crate::schema::ColumnKind::Text | crate::schema::ColumnKind::Number(_)
                    ));
            if needs_column && !column_cache.contains_key(column) {
                column_cache.insert(*column, column_values(&*guard, id, *column, rows).await?);
            }
            let column_values_vec: &[Box<dyn Value>] =
                column_cache.get(column).map(Vec::as_slice).unwrap_or(&[]);
            let value_result = if is_formula_text {
                formula_for_edit(&*guard, id, schema, new_text, column_values_vec).await
            } else {
                value_for_edit(schema, new_text, column_values_vec)
            };
            match value_result {
                Ok(value) => {
                    guard
                        .set_cell(
                            id,
                            &Pos {
                                column: Index::new(*column),
                                row: Index::new(*row),
                            },
                            value,
                        )
                        .await?;
                    replaced_cells += 1;
                    replaced_occurrences += n;
                }
                Err(err) => {
                    skipped += 1;
                    if first_error.is_none() {
                        first_error = Some(error_status(&err));
                    }
                }
            }
        }
        let _report = recalculate(&mut *guard, id).await?;
        guard.flush().await?;
        let loaded = load_table(&mut *guard, id).await?;
        drop(guard);
        self.try_apply(Guard::Data, expected, |state| {
            if state.table_id != Some(id) {
                return;
            }
            let selected_stored = state.stored_row(state.selected.row.raw());
            let selected_column = state.selected.column;
            state.cells = loaded.cells;
            state.cells_version += 1;
            state.cell_search_hits.clear();
            state.formulas = loaded.formulas;
            state.column_field_ids = loaded.column_field_ids;
            state.column_names = loaded.column_names;
            state.column_schemas = loaded.column_schemas;
            state.views = loaded.views;
            state.active_view = loaded.active_view;
            state.next_field_id = loaded.next_field_id;
            state.sort = state
                .active_view_definition()
                .and_then(|view| restored_sort(view, &state.column_field_ids));
            state.filters = state
                .active_view_definition()
                .map(|view| restored_filters(view, &state.column_field_ids))
                .unwrap_or_default();
            state.column_widths = state
                .active_view_definition()
                .map(|view| restored_column_widths(view, &state.column_field_ids))
                .unwrap_or_else(|| vec![None; state.column_field_ids.len()]);
            state.row_order = (0..state.cells.len() as u32).collect();
            recompute_row_order(state);
            let cols = state.cells.first().map_or(0, Vec::len) as u32;
            let rows_len = state.row_order.len() as u32;
            let display_row = state
                .row_order
                .iter()
                .position(|row| *row == selected_stored)
                .unwrap_or(0) as u32;
            state.selected = Pos {
                column: Index::new(selected_column.raw().min(cols.saturating_sub(1))),
                row: Index::new(display_row.min(rows_len.saturating_sub(1))),
            };
        });
        Ok(if skipped == 0 {
            format!("replaced {replaced_occurrences} occurrence(s) in {replaced_cells} cell(s)")
        } else {
            format!(
                "replaced {replaced_occurrences} occurrence(s) in {replaced_cells} cell(s), skipped {skipped}: {}",
                first_error.unwrap_or_else(|| "validation error".to_string())
            )
        })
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

    /// Mirror stack emptiness into the render snapshot's `can_undo` /
    /// `can_redo` flags so palette contexts can gate on them.
    fn refresh_history_flags(&self) {
        let can_undo = !self.undo_stack.lock().expect("undo lock").is_empty();
        let can_redo = !self.redo_stack.lock().expect("redo lock").is_empty();
        let mut state = self.state.lock().expect("session state lock");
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
        let state = self.state.lock().expect("session state lock");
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
                    let values: Vec<Box<dyn Value>> =
                        point.values.iter().map(|value| value.cloned()).collect();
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
            HistoryTarget::Existing(id) => match self.capture_restore_point(id).await {
                Some(point) => (RestoreData::Existing(Box::new(point)), Some(id)),
                None => {
                    self.push_redo_entry(entry);
                    self.set_status("error: cannot redo: table no longer exists");
                    return Ok(());
                }
            },
            HistoryTarget::Created => {
                let active_before = self.state.lock().expect("session state lock").table_id;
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
            && self.state.lock().expect("session state lock").table_id != Some(id)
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
                    None if matches!(entry.replay, ReplayAction::DeleteTable { .. }) => {
                        Some(RestoreData::Existing(before))
                    }
                    _ => None,
                }
            }
            (RestoreData::Created { active_before, .. }, Ok(())) => {
                let state = self.state.lock().expect("session state lock");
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
                    RestoreData::Created { .. } => HistoryTarget::Created,
                };
                let (backend_name, workspace_dir) = {
                    let state = self.state.lock().expect("session state lock");
                    (state.selected_backend.clone(), state.workspace_dir.clone())
                };
                self.push_undo_entry(HistoryEntry {
                    command: entry.command.clone(),
                    replay: entry.replay.clone(),
                    target,
                    restore: Some(restore),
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
                let status = self
                    .state
                    .lock()
                    .expect("session state lock")
                    .status
                    .clone();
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
                    let state = self.state.lock().expect("session state lock");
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
            ReplayAction::DeleteTable { table_id } => {
                if self.state.lock().expect("session state lock").table_id != Some(*table_id) {
                    self.select_table(*table_id).await?;
                }
                self.delete_table().await
            }
            ReplayAction::DeleteColumn { field_id } => self.delete_column_by_field(*field_id).await,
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
                    let state = self.state.lock().expect("session state lock");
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
                self.state.lock().expect("session state lock").draft = text.clone();
                self.commit_edit().await
            }
            ReplayAction::RenameTable { table_id, name } => {
                if self.state.lock().expect("session state lock").table_id != Some(*table_id) {
                    self.select_table(*table_id).await?;
                }
                self.begin_rename();
                self.state.lock().expect("session state lock").rename_draft = name.clone();
                self.commit_rename().await
            }
            ReplayAction::RenameView { name } => {
                self.begin_view_rename();
                self.state
                    .lock()
                    .expect("session state lock")
                    .view_rename_draft = name.clone();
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
                if let Some(editor) = self
                    .state
                    .lock()
                    .expect("session state lock")
                    .column_editor
                    .as_mut()
                {
                    editor.name = name.clone();
                    editor.kind_index = *kind_index;
                }
                self.commit_column_editor().await
            }
            ReplayAction::ApplyFilter { column, text } => {
                self.begin_filter(*column);
                if let Some(draft) = self
                    .state
                    .lock()
                    .expect("session state lock")
                    .filter_draft
                    .as_mut()
                {
                    draft.text = text.clone();
                }
                self.apply_filter().await
            }
            ReplayAction::ReplaceCells {
                query,
                replacement,
                scope,
                mode,
                regex_capture_groups,
            } => {
                let session = ReplaceSession {
                    query: query.clone(),
                    replacement: replacement.clone(),
                    scope: *scope,
                    mode: *mode,
                    regex_capture_groups: *regex_capture_groups,
                    current: None,
                    match_count: 0,
                    status: String::new(),
                };
                self.replace_all_in_active_table(&session).await.map(|_| ())
            }
            ReplayAction::ReplaceCurrentCell {
                query,
                replacement,
                mode,
                regex_capture_groups,
                column,
                row,
            } => {
                let session = ReplaceSession {
                    query: query.clone(),
                    replacement: replacement.clone(),
                    scope: crate::command::ReplaceScope::Next,
                    mode: *mode,
                    regex_capture_groups: *regex_capture_groups,
                    current: None,
                    match_count: 0,
                    status: String::new(),
                };
                let hit = CellHit {
                    column: *column,
                    row: *row,
                    text: String::new(),
                };
                self.replace_one_hit(&session, &hit).await
            }
            ReplayAction::SetColumnWidth { column, width } => {
                self.set_column_width(*column, *width).await;
                Ok(())
            }
            ReplayAction::ReplaceCurrent {
                query,
                replacement,
                mode,
                regex_capture_groups,
                row,
                column,
            } => {
                let replace = ReplaceSession {
                    query: query.clone(),
                    replacement: replacement.clone(),
                    scope: crate::command::ReplaceScope::Next,
                    mode: *mode,
                    regex_capture_groups: *regex_capture_groups,
                    current: Some(CellHit {
                        column: *column,
                        row: *row,
                        text: String::new(),
                    }),
                    match_count: 0,
                    status: String::new(),
                };
                self.replace_one_hit(
                    &replace,
                    &CellHit {
                        column: *column,
                        row: *row,
                        text: String::new(),
                    },
                )
                .await
            }
            ReplayAction::ReplaceAll {
                query,
                replacement,
                scope,
                mode,
                regex_capture_groups,
            } => {
                {
                    let mut state = self.state.lock().expect("session state lock");
                    state.replace = Some(ReplaceSession {
                        query: query.clone(),
                        replacement: replacement.clone(),
                        scope: *scope,
                        mode: *mode,
                        regex_capture_groups: *regex_capture_groups,
                        current: None,
                        match_count: 0,
                        status: String::new(),
                    });
                }
                self.replace_all().await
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
            let state = self.state.lock().expect("session state lock");
            history_plan(&command, &state)
        };
        let Some(plan) = plan else {
            return self.dispatch_one(command).await;
        };
        let epochs_before = *self.epochs.lock().expect("session epoch lock");
        let (backend_name, workspace_dir) = {
            let state = self.state.lock().expect("session state lock");
            (state.selected_backend.clone(), state.workspace_dir.clone())
        };
        let restore_before = match &plan.kind {
            HistoryKind::Existing(id) => match self.capture_restore_point(*id).await {
                Some(point) => Some(RestoreData::Existing(Box::new(point))),
                // Unreadable table: run the command unrecorded, as before
                // history existed, rather than failing it here.
                None => return self.dispatch_one(command).await,
            },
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
                    None if matches!(plan.replay, ReplayAction::DeleteTable { .. }) => {
                        Some(RestoreData::Existing(before))
                    }
                    _ => None,
                }
            }
            (HistoryKind::Created { active_before }, _) => {
                let state = self.state.lock().expect("session state lock");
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
            self.record_history(HistoryEntry {
                command,
                replay: plan.replay.clone(),
                target: plan.kind.target(),
                restore: Some(restore),
                backend_name,
                workspace_dir,
            });
        }
        Ok(follow_up)
    }

    /// Take a theme stem recorded by the `appearance.theme` flow, if the
    /// frontend has not applied it yet. Frontends call this after dispatch
    /// completes a flow, then swap their palette and persist the choice.
    pub fn take_theme_request(&self) -> Option<String> {
        self.state
            .lock()
            .expect("session state lock")
            .theme_request
            .take()
    }

    /// Take a pending notes migration requested by the `notes.migrate` flow.
    pub fn take_notes_migrate_request(
        &self,
    ) -> Option<(
        crate::note_store::MigrationMode,
        crate::settings::NoteStoreKind,
    )> {
        self.state
            .lock()
            .expect("session state lock")
            .notes_migrate_request
            .take()
    }

    /// Take a pending notes vault path/URI requested by `notes.choose_vault`.
    pub fn take_notes_vault_request(&self) -> Option<String> {
        self.state
            .lock()
            .expect("session state lock")
            .notes_vault_request
            .take()
    }

    /// Set the configured notes vault path (used when a frontend picks a vault).
    pub fn set_notes_vault_path(&self, path: Option<std::path::PathBuf>) {
        self.state
            .lock()
            .expect("session state lock")
            .notes_vault_path = path;
    }

    /// Close the palette and return the highlighted command, if any.
    fn take_palette_command(&self) -> Option<Command> {
        let mut state = self.state.lock().expect("session state lock");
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
            let state = self.state.lock().expect("session state lock");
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
            Command::SetDraftText(text) => match mode {
                InputMode::Editing => self.set_edit_draft(text),
                InputMode::Renaming => self.set_rename_draft(text),
                InputMode::RenamingView => self.set_view_rename_draft(text),
                InputMode::ColumnEditor => self.set_column_editor_name(text),
                InputMode::PathPrompt => self.set_path_draft(text),
                InputMode::CommandPalette => self.set_palette_query(text),
                InputMode::CommandStep => self.set_command_step_draft(text),
                InputMode::Grid if filter_open => self.set_filter_draft(text),
                InputMode::Grid if tag_filter_open => self.set_tag_filter_draft(text),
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
            // Spreadsheet drafts are end-only today (no cursor), so forward delete is a no-op.
            // The command still exists so the Delete key is handled consistently across shells.
            Command::DeleteForward => {}
            Command::Commit => match mode {
                InputMode::CommandPalette => return Ok(self.take_palette_command()),
                InputMode::CommandStep => self.commit_command_step().await?,
                InputMode::ColumnEditor => self.commit_column_editor().await?,
                InputMode::Renaming => self.commit_rename().await?,
                InputMode::RenamingView => self.commit_view_rename().await?,
                InputMode::PathPrompt => self.commit_path_prompt().await?,
                InputMode::Editing => self.commit_edit().await?,
                InputMode::Grid if filter_open => self.apply_filter().await?,
                InputMode::Grid if tag_filter_open => self.apply_tag_filter().await?,
                _ => {}
            },
            Command::Cancel => match mode {
                InputMode::CommandPalette => self.cancel_command_palette(),
                InputMode::CommandStep => self.cancel_command_step(),
                InputMode::ColumnEditor => self.cancel_column_editor(),
                InputMode::Renaming => self.cancel_rename(),
                InputMode::RenamingView => self.cancel_view_rename(),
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
            Command::DeleteColumn => self.delete_column().await?,
            Command::MoveColumn(delta) => {
                let (from, columns) = {
                    let state = self.state.lock().expect("session state lock");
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
            Command::WidenColumn => {
                let (column, current) = {
                    let state = self.state.lock().expect("session state lock");
                    let column = state.selected_column();
                    let current = state
                        .column_widths
                        .get(column as usize)
                        .copied()
                        .flatten()
                        .unwrap_or_else(|| state.auto_column_width(column) as u16);
                    (column, current)
                };
                self.set_column_width(column, Some(current.saturating_add(2)))
                    .await;
            }
            Command::NarrowColumn => {
                let (column, current) = {
                    let state = self.state.lock().expect("session state lock");
                    let column = state.selected_column();
                    let current = state
                        .column_widths
                        .get(column as usize)
                        .copied()
                        .flatten()
                        .unwrap_or_else(|| state.auto_column_width(column) as u16);
                    (column, current)
                };
                self.set_column_width(column, Some(current.max(6).saturating_sub(2)))
                    .await;
            }
            Command::ResetColumnWidth => {
                let column = self
                    .state
                    .lock()
                    .expect("session state lock")
                    .selected_column();
                self.set_column_width(column, None).await;
            }
            Command::SetColumnWidth { column, width } => {
                self.set_column_width(column, width).await;
            }
            Command::StartEdit => self.start_edit(),
            Command::BeginColumnEditor => {
                let column = self
                    .state
                    .lock()
                    .expect("session state lock")
                    .selected_column();
                self.begin_column_editor(column);
            }
            Command::BeginColumnEditorAt(column) => {
                self.begin_column_editor(column);
            }
            Command::CycleSort => {
                let column = self
                    .state
                    .lock()
                    .expect("session state lock")
                    .selected_column();
                self.cycle_sort(column).await;
            }
            Command::CycleSortAt(column) => self.cycle_sort(column).await,
            Command::BeginFilter => {
                let column = self
                    .state
                    .lock()
                    .expect("session state lock")
                    .selected_column();
                self.begin_filter(column);
            }
            Command::BeginFilterAt(column) => self.begin_filter(column),
            Command::BeginTagFilter => self.begin_tag_filter(),
            Command::ClearTagFilter => self.clear_tag_filter().await?,
            Command::ShowKeybindingConflicts => {
                let settings = crate::settings::Settings::load().unwrap_or_default();
                let conflicts = settings.keybindings.conflicts();
                let mut state = self.state.lock().expect("session state lock");
                state.status = if conflicts.is_empty() {
                    "no keybinding conflicts".to_string()
                } else {
                    let parts: Vec<String> = conflicts
                        .iter()
                        .map(|c| format!("{}:{} -> {}", c.scope, c.chord, c.actions.join(",")))
                        .collect();
                    format!("conflicts: {}", parts.join("; "))
                };
            }
            Command::OpenKeybindingsPanel => {
                // Frontend-owned panel; no session state change.
            }
            Command::CreateTable => self.create_table().await?,
            Command::BeginRename => self.begin_rename(),
            Command::BeginImportCsv => self.begin_import_csv(),
            Command::BeginExportCsv => self.begin_export_csv(),
            Command::DeleteTable => self.delete_table().await?,
            Command::AddRow => self.add_row().await?,
            Command::AddColumn => self.add_column().await?,
            Command::Undo => self.undo().await?,
            Command::Redo => self.redo().await?,
            Command::Save => self.save().await?,
            Command::BeginCommandPalette => self.begin_command_palette(),
            Command::MovePaletteSelection(delta) => self.move_palette_selection(delta),
            Command::RunPaletteEntryAt(index) => {
                let valid = {
                    let state = self.state.lock().expect("session state lock");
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
                    let state = self.state.lock().expect("session state lock");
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
            Command::BeginReplace => self.begin_replace(),
            Command::ReplaceClose => self.close_replace(),
            Command::ReplaceSetQuery(text) => self.set_replace_query(text),
            Command::ReplaceSetReplacement(text) => self.set_replace_replacement(text),
            Command::ReplaceSetScope(scope) => self.set_replace_scope(scope),
            Command::ReplaceSetMode(mode) => self.set_replace_mode(mode),
            Command::ReplaceToggleCaptureGroups => self.toggle_replace_capture_groups(),
            Command::ReplaceFindNext => self.replace_find_next(),
            Command::ReplaceCurrent => self.replace_current().await?,
            Command::ReplaceSkip => self.replace_skip(),
            Command::ReplaceAll => self.replace_all().await?,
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
    fn set_filter_draft_for_column(&self, column: u32, text: impl Into<String>) {
        let mut state = self.state.lock().expect("session state lock");
        state.filter_draft = Some(ColumnFilterDraft {
            column,
            text: text.into(),
        });
    }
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
/// and table deletion, filter application,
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
        Command::DeleteColumn => {
            let field_id = state
                .column_field_ids
                .get(state.selected.column.raw() as usize)
                .copied()?;
            existing(ReplayAction::DeleteColumn { field_id }, Guard::Data, 1)
        }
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
        Command::DeleteTable => existing(ReplayAction::DeleteTable { table_id }, Guard::All, 1),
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
        Command::WidenColumn => {
            let column = state.selected.column.raw();
            let current = state
                .column_widths
                .get(column as usize)
                .copied()
                .flatten()
                .unwrap_or_else(|| state.auto_column_width(column) as u16);
            existing(
                ReplayAction::SetColumnWidth {
                    column,
                    width: Some(current.saturating_add(2)),
                },
                Guard::Data,
                0,
            )
        }
        Command::NarrowColumn => {
            let column = state.selected.column.raw();
            let current = state
                .column_widths
                .get(column as usize)
                .copied()
                .flatten()
                .unwrap_or_else(|| state.auto_column_width(column) as u16);
            existing(
                ReplayAction::SetColumnWidth {
                    column,
                    width: Some(current.max(6).saturating_sub(2)),
                },
                Guard::Data,
                0,
            )
        }
        Command::ResetColumnWidth => {
            let column = state.selected.column.raw();
            existing(
                ReplayAction::SetColumnWidth {
                    column,
                    width: None,
                },
                Guard::Data,
                0,
            )
        }
        Command::SetColumnWidth { column, width } => existing(
            ReplayAction::SetColumnWidth {
                column: *column,
                width: *width,
            },
            Guard::Data,
            0,
        ),
        Command::ReplaceCurrent => {
            let replace = state.replace.as_ref()?;
            let hit = replace.current.as_ref()?;
            existing(
                ReplayAction::ReplaceCurrent {
                    query: replace.query.clone(),
                    replacement: replace.replacement.clone(),
                    mode: replace.mode,
                    regex_capture_groups: replace.regex_capture_groups,
                    row: hit.row,
                    column: hit.column,
                },
                Guard::Data,
                1,
            )
        }
        Command::ReplaceAll => {
            let replace = state.replace.as_ref()?;
            // Workspace scope touches multiple tables; single-table restore can't undo it safely.
            if matches!(replace.scope, crate::command::ReplaceScope::Workspace) {
                return None;
            }
            existing(
                ReplayAction::ReplaceAll {
                    query: replace.query.clone(),
                    replacement: replace.replacement.clone(),
                    scope: replace.scope,
                    mode: replace.mode,
                    regex_capture_groups: replace.regex_capture_groups,
                },
                Guard::Data,
                1,
            )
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
        Command::ReplaceAll => {
            let replace = state.replace.as_ref()?;
            if replace.query.is_empty() {
                return None;
            }
            if matches!(replace.scope, crate::command::ReplaceScope::Workspace) {
                // Workspace replace can touch multiple tables; the single-table
                // snapshot history cannot restore them atomically.
                return None;
            }
            existing(
                ReplayAction::ReplaceCells {
                    query: replace.query.clone(),
                    replacement: replace.replacement.clone(),
                    scope: replace.scope,
                    mode: replace.mode,
                    regex_capture_groups: replace.regex_capture_groups,
                },
                Guard::Data,
                1,
            )
        }
        Command::ReplaceCurrent => {
            let replace = state.replace.as_ref()?;
            if replace.query.is_empty() {
                return None;
            }
            let hit = replace.current.as_ref()?;
            existing(
                ReplayAction::ReplaceCurrentCell {
                    query: replace.query.clone(),
                    replacement: replace.replacement.clone(),
                    mode: replace.mode,
                    regex_capture_groups: replace.regex_capture_groups,
                    column: hit.column,
                    row: hit.row,
                },
                Guard::Data,
                1,
            )
        }
        Command::Commit => match state.input_mode() {
            InputMode::Editing => existing(
                ReplayAction::CommitEdit {
                    column: state.selected.column.raw(),
                    stored_row: state.stored_row(state.selected.row.raw()),
                    text: state.draft.clone(),
                },
                Guard::Data,
                1,
            ),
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
    // Restore the active view's sort, filters, and widths through the loaded table's field ids;
    // keys for fields the table no longer has are ignored so a stored view can never fail a load.
    // The row order is recomputed from the restored sort and filters.
    state.sort = state
        .active_view_definition()
        .and_then(|view| restored_sort(view, &state.column_field_ids));
    state.filters = state
        .active_view_definition()
        .map(|view| restored_filters(view, &state.column_field_ids))
        .unwrap_or_default();
    state.column_widths = state
        .active_view_definition()
        .map(|view| restored_column_widths(view, &state.column_field_ids))
        .unwrap_or_else(|| vec![None; state.column_field_ids.len()]);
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
    state.command_palette = None;
    state.selected_table_tags.clear();
    state.status = status.to_string();
}

fn take_field_id(state: &mut SpreadsheetState) -> FieldId {
    let id = state.next_field_id;
    state.next_field_id += 1;
    id
}

/// Apply the active view's stored spec to the display state: restore its sort, filters, and
/// column widths, then recompute the row order from it, keeping the selection on the same
/// underlying row across the reorder, like `cycle_sort` does.
fn apply_view_spec(state: &mut SpreadsheetState) {
    let selected_stored = state.stored_row(state.selected.row.raw());
    state.sort = state
        .active_view_definition()
        .and_then(|view| restored_sort(view, &state.column_field_ids));
    state.filters = state
        .active_view_definition()
        .map(|view| restored_filters(view, &state.column_field_ids))
        .unwrap_or_default();
    state.column_widths = state
        .active_view_definition()
        .map(|view| restored_column_widths(view, &state.column_field_ids))
        .unwrap_or_else(|| vec![None; state.column_field_ids.len()]);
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

/// Manual column widths for the current columns, restored from the view spec by field id.
fn restored_column_widths(
    view: &crate::view::ViewDefinition,
    column_field_ids: &[FieldId],
) -> Vec<Option<u16>> {
    column_field_ids
        .iter()
        .map(|field_id| {
            view.spec
                .column_widths
                .iter()
                .rev()
                .find(|(id, _)| id == field_id)
                .map(|(_, width)| *width)
        })
        .collect()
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

#[cfg(all(test, feature = "backend-sqlite"))]
#[path = "../session_test.rs"]
mod tests;
