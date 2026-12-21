use super::{Epochs, Guard, LoadedTable, TableId, TableSummary};
use crate::command::Command;
use crate::editor::Index;
use crate::shape::FieldId;
use crate::table::Table;
use crate::value::Value;
use crate::view::ViewId;
use std::path::PathBuf;

/// Maximum spreadsheet undo/redo history entries kept per session, mirroring
/// the notes editor's cap in `notes_session.rs`: long sessions cannot grow
/// history without bound, and the oldest entries are discarded first. The
/// history is per-session only and is never persisted across restarts.
pub(super) const HISTORY_LIMIT: usize = 100;

/// The full state of one table, captured before a mutating command runs so
/// undo can restore it wholesale: table metadata (`Backend::get`), typed cell
/// values (`Backend::get_data` over the full rect), stored views
/// (`Backend::list_views` plus the active view), the table's tags, and the
/// backend's active table id at capture time.
#[derive(Debug)]
pub(super) struct RestorePoint {
    pub(super) table_id: TableId,
    pub(super) table: Table,
    pub(super) columns: Index,
    pub(super) rows: Index,
    /// Typed cell values in row-major order over the full `columns` x `rows`
    /// rect, cloned from the backend so later edits cannot mutate them.
    pub(super) values: Vec<Box<dyn Value>>,
    pub(super) views: Vec<crate::view::ViewDefinition>,
    pub(super) active_view: Option<ViewId>,
    pub(super) tags: Vec<String>,
    pub(super) active_table: Option<TableId>,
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
    pub(super) fn same_table_content(&self, other: &Self) -> bool {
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
#[derive(Clone, Debug)]
pub(super) enum RestoreData {
    /// A table that existed before the command: undo re-inserts this capture.
    Existing(Box<RestorePoint>),
    /// A command that created a table (new/imported): undo removes the
    /// created table and reactivates `active_before`. `created_id` is only
    /// known once the command has succeeded, hence the option.
    Created {
        created_id: Option<TableId>,
        active_before: Option<TableId>,
    },
}

/// The table a history entry is about, independent of the restore data a
/// redo entry still has to capture fresh.
#[derive(Clone, Copy, Debug)]
pub(super) enum HistoryTarget {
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
pub(super) enum ReplayAction {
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
    DeleteTable {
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
    SetColumnWidth {
        column: u32,
        width: Option<u16>,
    },
    /// Replace the current selected match in the replace session.
    ReplaceCurrent {
        query: String,
        replacement: String,
        mode: crate::command::ReplaceMode,
        regex_capture_groups: bool,
        row: u32,
        column: u32,
    },
    /// Replace all matches in scope with one history entry.
    ReplaceAll {
        query: String,
        replacement: String,
        scope: crate::command::ReplaceScope,
        mode: crate::command::ReplaceMode,
        regex_capture_groups: bool,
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
pub(super) struct HistoryEntry {
    pub(super) command: Command,
    pub(super) replay: ReplayAction,
    pub(super) target: HistoryTarget,
    pub(super) restore: Option<RestoreData>,
    pub(super) backend_name: Option<String>,
    pub(super) workspace_dir: Option<PathBuf>,
}

/// Reloaded table state handed from a restore back into the session state.
pub(super) struct ReloadedTable {
    pub(super) tables: Vec<TableSummary>,
    pub(super) loaded: LoadedTable,
    pub(super) selected_table_tags: Vec<String>,
    pub(super) available_tags: Vec<String>,
}

/// How a dispatchable command will be recorded, decided from the command and
/// the state before it runs.
pub(super) struct HistoryPlan {
    pub(super) replay: ReplayAction,
    pub(super) kind: HistoryKind,
    /// The epoch guard the command's method bumps; history is recorded only
    /// when that counter advances by exactly `epoch_delta`.
    pub(super) guard: Guard,
    pub(super) epoch_delta: u64,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum HistoryKind {
    /// The command mutates the active table captured as the restore point.
    Existing(TableId),
    /// The command creates a new active table; undo removes it instead.
    Created { active_before: Option<TableId> },
}

impl HistoryKind {
    pub(super) fn target(&self) -> HistoryTarget {
        match self {
            Self::Existing(id) => HistoryTarget::Existing(*id),
            Self::Created { .. } => HistoryTarget::Created,
        }
    }
}

/// Whether the epoch counters advanced by exactly `delta` for `guard`
/// between the snapshots taken before and after a command. A delta past the
/// expected bump means a newer command superseded this one while it ran, so
/// its completion is stale and must never record history; no advance means
/// the command declined to run (validation, no active table).
pub(super) fn epoch_delta_matches(
    guard: Guard,
    delta: u64,
    before: &Epochs,
    after: &Epochs,
) -> bool {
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
