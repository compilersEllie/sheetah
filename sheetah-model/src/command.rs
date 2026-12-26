//! Platform-neutral commands shared by every frontend.
//!
//! A frontend translates its native input event into a [`Key`], the default keymap turns that key
//! into a [`Command`], and [`SpreadsheetSession::dispatch`] executes it. Mode arbitration lives in
//! this crate, so the GPUI shell, the TUI, and any future CLI invoke the same commands with the
//! same semantics.
//!
//! [`SpreadsheetSession::dispatch`]: crate::session::SpreadsheetSession::dispatch

use crate::note_search::fuzzy_score;
use crate::session::SpreadsheetState;
use crate::table::TableId;
use crate::tree::{NodeId, TreeCommand};
use crate::view::ViewId;

/// A platform-neutral key press. Frontends translate their native event into this so the keymap
/// never mentions crossterm or GPUI types.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Key {
    /// Printable text the key produced. May be several characters for keys that type more than
    /// one (or for a key char supplied by the platform).
    Text(String),
    Enter,
    Escape,
    Backspace,
    /// Forward delete (the "Delete" key), distinct from [`Backspace`].
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Tab,
}

impl Key {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    pub fn char(character: char) -> Self {
        Self::Text(character.to_string())
    }

    /// The text this key types, if it is a text key.
    pub fn typed(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// Scope for find/replace.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ReplaceScope {
    /// Step one match at a time (default).
    #[default]
    Next,
    /// Apply across visible rows in the active view.
    View,
    /// Apply across the active table.
    Table,
    /// Apply across all tables in all workspace backends.
    Workspace,
}

/// Which cell content find/replace targets.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ReplaceMode {
    /// Match/replace displayed/value cell text; formula cells are skipped.
    #[default]
    Values,
    /// Match/replace formula source text only.
    Formulas,
    /// Match either; formula matches edit formula source.
    Both,
}

/// A semantic command every frontend can invoke. Commands name the user's intent, not a key or a
/// platform event, so a click, a key press, and a CLI call can all run the same one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    /// Insert typed text into the active draft.
    InsertText(String),
    /// Replace the active draft wholesale (file pickers / programmatic draft sync).
    SetDraftText(String),
    /// Delete the last character of the active draft.
    Backspace,
    /// Delete the character ahead of the cursor in the active draft. In end-only spreadsheet
    /// drafts this is a no-op; in cursor-based editors (notes) it removes the next character.
    DeleteForward,
    /// Apply the active draft: save an editor, run a path prompt, or run the palette selection.
    Commit,
    /// Discard the active draft or open editor.
    Cancel,
    /// Move the grid selection by a delta, clamped by the session.
    MoveSelection {
        columns: i32,
        rows: i32,
    },
    /// Select an absolute grid cell: a tapped cell, a conversion jump, or an
    /// imported CSV cell. Clears any edit draft, like the session helper.
    SelectCell {
        column: u32,
        row: u32,
    },
    /// Move the column-type dropdown by a delta, wrapping.
    CycleColumnKind(i32),
    /// Switch to the next or previous table, wrapping.
    SelectAdjacentTable(i32),
    /// Switch to a table by its persisted id (a sidebar/tree click); the
    /// keyboard `SelectAdjacentTable` cycles instead.
    SelectTable(TableId),
    /// Switch to a random table, preferring one other than the active table.
    RandomTable {
        exclude: Vec<TableId>,
    },
    /// Switch to the next or previous view of the active table, wrapping.
    SelectAdjacentView(i32),
    /// Switch to a stored view of the active table by id (a view-list click).
    SelectView(ViewId),
    /// Create a named view on the active table and switch to it. The caller
    /// supplies the name (GPUI picks the next free `ViewN`); empty or
    /// duplicate names and deleting the last view are refused by the session
    /// without recording history.
    CreateView(String),
    /// Delete a stored view of the active table by id.
    DeleteView(ViewId),
    /// Open a rename draft for the active view; `Commit` applies it.
    BeginViewRename,
    /// Delete the selected row.
    DeleteRow,
    /// Insert a row at the selection.
    InsertRowAt,
    /// Insert a column at the selection.
    InsertColumnAt,
    /// Delete the selected column immediately; undo restores it.
    DeleteColumn,
    /// Move the selected column by a delta; moves past either edge are ignored.
    MoveColumn(i32),
    StartEdit,
    BeginColumnEditor,
    /// Open the column editor for an absolute column.
    BeginColumnEditorAt(u32),
    CycleSort,
    /// Cycle this view's sort for an absolute column (a clicked column
    /// heading), leaving the selection where it is. The keyboard `CycleSort`
    /// acts on the selected column instead.
    CycleSortAt(u32),
    BeginFilter,
    /// Open a filter draft for an absolute column; see [`Command::CycleSortAt`].
    BeginFilterAt(u32),
    BeginTagFilter,
    /// Clear the active table tag filter.
    ClearTagFilter,
    /// Show keybinding conflicts in the status line.
    ShowKeybindingConflicts,
    /// Reload notes/tables from disk and rebuild the search index.
    RefreshFromDisk,
    /// Open note search UI.
    BeginNoteSearch,
    /// Open file/folder move flow.
    BeginFileMove,
    /// Open new-folder flow.
    BeginNewFolder,
    /// Rename the selected file/folder/note.
    BeginFileRename,
    /// Duplicate the active note/file.
    DuplicateFile,
    /// Open delete-folder picker flow.
    BeginDeleteFolder,
    /// Collapse all directories in the file tree.
    CollapseAllDirs,
    CreateTable,
    BeginRename,
    BeginImportCsv,
    BeginExportCsv,
    /// Delete the active table immediately; undo restores it.
    DeleteTable,
    AddRow,
    AddColumn,
    Save,
    /// Open the command palette.
    BeginCommandPalette,
    /// Move the palette highlight by a delta, wrapping.
    MovePaletteSelection(i32),
    /// Run the palette entry at an absolute index (a clicked palette row):
    /// highlight it and run it in the same dispatch, so no second
    /// `Commit` dispatch can race the selection. Out-of-range taps and a
    /// closed palette are no-ops.
    RunPaletteEntryAt(usize),
    /// Open the keyboard-shortcut reference in the command palette.
    ShowShortcutReference,
    /// Start the multi-step command flow registered under this id (see
    /// [`multi_step_flow`]). Steps are answered with `Commit` until the flow
    /// finishes and runs its final action.
    BeginMultiStep(&'static str),
    /// Move the multi-step option highlight by a delta, wrapping.
    MoveCommandStepSelection(i32),
    /// Answer the current multi-step flow with the option at an absolute
    /// index (a tapped/clicked step row): select it and commit the step in
    /// the same dispatch. Out-of-range taps are no-ops.
    RunCommandStepOptionAt(usize),
    /// Select a column-editor kind by absolute dropdown index (a clicked
    /// dropdown row); the keyboard `CycleColumnKind` cycles by delta.
    /// Out-of-range taps are ignored.
    SelectColumnEditorKindAt(usize),
    /// Undo the last recorded spreadsheet mutation, restoring the table state
    /// captured before it ran. A no-op with a `nothing to undo` status when the
    /// session history is empty.
    Undo,
    /// Redo the last undone spreadsheet mutation by re-running it. A no-op
    /// with a `nothing to redo` status when there is nothing to redo.
    Redo,
    /// Open the specialised replace UI/session.
    BeginReplace,
    /// Close the replace session.
    ReplaceClose,
    /// Find/select the next match from the current replace session.
    ReplaceFindNext,
    /// Replace the current match and advance.
    ReplaceCurrent,
    /// Skip the current match and advance.
    ReplaceSkip,
    /// Replace all remaining matches in scope.
    ReplaceAll,
    /// Set the replace query draft.
    ReplaceSetQuery(String),
    /// Set the replace replacement draft.
    ReplaceSetReplacement(String),
    /// Set replace scope.
    ReplaceSetScope(ReplaceScope),
    /// Set replace target mode.
    ReplaceSetMode(ReplaceMode),
    /// Toggle regex capture-group expansion ($1/${name}).
    ReplaceToggleCaptureGroups,
    /// Open the keybindings panel (frontend-owned).
    OpenKeybindingsPanel,
    /// Ask the frontend to exit. GUI frontends may ignore this.
    Quit,
    /// Select a random file node in the workspace tree.
    RandomFile {
        exclude: Vec<NodeId>,
    },
    /// Run a workspace-tree action. `WorkspaceSession` dispatches these; the spreadsheet
    /// session rejects them.
    Tree(TreeCommand),
}

/// What a dispatched command asks the frontend to do next.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CommandOutcome {
    #[default]
    Continue,
    /// The frontend should exit; the TUI uses this for `q`.
    Quit,
}

/// Top-level command envelope: all command families go through one dispatch
/// surface. Routing/recording is per variant and scope (e.g. workspace settings
/// participate in workspace history/sync; global settings use a separate local
/// undo stack and user-device sync only).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AppCommand {
    Spreadsheet(Command),
    Notes(crate::notes_command::NotesCommand),
    Settings(crate::settings::SettingsCommand),
}

/// When a palette entry may be offered: the precondition on the session state
/// that makes its command meaningful. The palette only shows entries whose
/// context allows the current state, so it never offers a no-op.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CommandContext {
    /// Usable in every state.
    #[default]
    Always,
    /// An active table is selected.
    ActiveTable,
    /// An active table with a selected column: column and cell commands act on
    /// the selected column/cell, so they need one to exist.
    ActiveTableWithColumns,
    /// More than one table exists, so switching can actually switch.
    MultipleTables,
    /// At least one table exists (not necessarily the active one).
    AnyTable,
    /// More than one backend is configured, so switching/removing can act.
    MultipleBackends,
    /// A workspace with multiple backends is attached to the session.
    WorkspaceAttached,
    /// The session's undo history is non-empty.
    UndoAvailable,
    /// The session's redo history is non-empty.
    RedoAvailable,
    /// A table tag filter is active.
    TagFilterActive,
    /// Advanced/debug command: only shown when debug commands are enabled and
    /// an active table with columns is selected.
    DebugActiveTableWithColumns,
}

impl CommandContext {
    /// Whether an entry requiring this context is usable in `state`.
    pub fn allows(self, state: &SpreadsheetState) -> bool {
        match self {
            Self::Always => true,
            Self::ActiveTable => state.table_id.is_some(),
            Self::ActiveTableWithColumns => {
                state.table_id.is_some()
                    && (state.selected.column.raw() as usize) < state.column_names.len()
            }
            Self::MultipleTables => state.tables.len() > 1,
            Self::AnyTable => !state.tables.is_empty(),
            Self::MultipleBackends => state.backends.len() > 1,
            Self::WorkspaceAttached => state.workspace_attached,
            Self::UndoAvailable => state.can_undo,
            Self::RedoAvailable => state.can_redo,
            Self::TagFilterActive => state.tag_filter.is_some(),
            Self::DebugActiveTableWithColumns => {
                state.show_advanced_commands
                    && state.table_id.is_some()
                    && (state.selected.column.raw() as usize) < state.column_names.len()
            }
        }
    }
}

/// One command offered by the command palette.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaletteEntry {
    /// Stable identifier for tests and future user keybindings.
    pub id: &'static str,
    /// Human-readable name shown in the palette. Multi-step entries end in
    /// `…` to signal that choosing one asks follow-up questions.
    pub label: &'static str,
    /// The command run when the entry is chosen.
    pub command: Command,
    /// The precondition that must hold for the entry to be offered.
    pub context: CommandContext,
}

impl PaletteEntry {
    /// Whether this entry is usable (and should be shown) in `state`.
    pub fn is_available(&self, state: &SpreadsheetState) -> bool {
        self.context.allows(state)
    }
}

/// Every command the palette offers for the current state, in display order.
/// Entries are filtered by their [`CommandContext`], so the palette never
/// offers a command that cannot run now.
/// All command palette entries, regardless of current context.
pub fn all_palette_entries() -> Vec<PaletteEntry> {
    palette_entries_for_state(None)
}

pub fn palette_entries(state: &SpreadsheetState) -> Vec<PaletteEntry> {
    palette_entries_for_state(Some(state))
}

fn palette_entries_for_state(state: Option<&SpreadsheetState>) -> Vec<PaletteEntry> {
    use CommandContext::{
        ActiveTable, ActiveTableWithColumns, Always, AnyTable, MultipleBackends, MultipleTables,
        RedoAvailable, TagFilterActive, UndoAvailable, WorkspaceAttached,
    };
    let entries = vec![
        PaletteEntry {
            id: "table.new",
            label: "New table",
            command: Command::CreateTable,
            context: Always,
        },
        PaletteEntry {
            id: "table.new-named",
            label: "New named table…",
            command: Command::BeginMultiStep("table.new-named"),
            context: Always,
        },
        PaletteEntry {
            id: "table.rename",
            label: "Rename table",
            command: Command::BeginRename,
            context: ActiveTable,
        },
        PaletteEntry {
            id: "view.rename",
            label: "Rename view",
            command: Command::BeginViewRename,
            context: ActiveTable,
        },
        PaletteEntry {
            id: "table.delete",
            label: "Delete file",
            command: Command::DeleteTable,
            context: ActiveTable,
        },
        PaletteEntry {
            id: "table.import-csv",
            label: "Import CSV",
            command: Command::BeginImportCsv,
            context: ActiveTable,
        },
        PaletteEntry {
            id: "table.export-csv",
            label: "Export CSV",
            command: Command::BeginExportCsv,
            context: ActiveTable,
        },
        PaletteEntry {
            id: "table.export",
            label: "Export table to file…",
            command: Command::BeginMultiStep("table.export"),
            context: AnyTable,
        },
        PaletteEntry {
            id: "table.import-backend",
            label: "Import CSV into backend…",
            command: Command::BeginMultiStep("table.import"),
            context: MultipleBackends,
        },
        PaletteEntry {
            id: "table.save",
            label: "Save",
            command: Command::Save,
            context: ActiveTable,
        },
        PaletteEntry {
            id: "row.add",
            label: "Add row",
            command: Command::AddRow,
            context: ActiveTable,
        },
        PaletteEntry {
            id: "column.add",
            label: "Add column",
            command: Command::AddColumn,
            context: ActiveTable,
        },
        PaletteEntry {
            id: "column.edit",
            label: "Edit column",
            command: Command::BeginColumnEditor,
            context: ActiveTableWithColumns,
        },
        PaletteEntry {
            id: "column.sort",
            label: "Cycle sort",
            command: Command::CycleSort,
            context: ActiveTableWithColumns,
        },
        PaletteEntry {
            id: "column.filter",
            label: "Filter column",
            command: Command::BeginFilter,
            context: ActiveTableWithColumns,
        },
        PaletteEntry {
            id: "cell.edit",
            label: "Edit cell",
            command: Command::StartEdit,
            context: ActiveTableWithColumns,
        },
        PaletteEntry {
            id: "cell.search",
            label: "Search cells…",
            command: Command::BeginMultiStep("table.search"),
            context: ActiveTableWithColumns,
        },
        PaletteEntry {
            id: "cell.replace",
            label: "Find and replace…",
            command: Command::BeginReplace,
            context: ActiveTableWithColumns,
        },
        PaletteEntry {
            id: "table.next",
            label: "Next table",
            command: Command::SelectAdjacentTable(1),
            context: MultipleTables,
        },
        PaletteEntry {
            id: "table.previous",
            label: "Previous table",
            command: Command::SelectAdjacentTable(-1),
            context: MultipleTables,
        },
        PaletteEntry {
            id: "table.random",
            label: "Random table",
            command: Command::RandomTable {
                exclude: Vec::new(),
            },
            context: MultipleTables,
        },
        PaletteEntry {
            id: "table.switch",
            label: "Switch table…",
            command: Command::BeginMultiStep("table.switch"),
            context: MultipleTables,
        },
        PaletteEntry {
            id: "backend.switch",
            label: "Switch backend…",
            command: Command::BeginMultiStep("backend.switch"),
            context: MultipleBackends,
        },
        PaletteEntry {
            id: "backend.add",
            label: "Add backend…",
            command: Command::BeginMultiStep("backend.add"),
            context: WorkspaceAttached,
        },
        PaletteEntry {
            id: "backend.remove",
            label: "Remove backend…",
            command: Command::BeginMultiStep("backend.remove"),
            context: MultipleBackends,
        },
        PaletteEntry {
            id: "workspace.switch",
            label: "Switch workspace…",
            command: Command::BeginMultiStep("workspace.switch"),
            context: Always,
        },
        PaletteEntry {
            id: "workspace.create",
            label: "Create workspace…",
            command: Command::BeginMultiStep("workspace.create"),
            context: Always,
        },
        PaletteEntry {
            id: "theme.switch",
            label: "Switch theme…",
            command: Command::BeginMultiStep("appearance.theme"),
            context: Always,
        },
        PaletteEntry {
            id: "keybindings.lookup",
            label: "Look up keybinding…",
            command: Command::BeginMultiStep("keybindings.lookup"),
            context: Always,
        },
        PaletteEntry {
            id: "keybindings.set",
            label: "Set keybinding…",
            command: Command::BeginMultiStep("keybindings.set"),
            context: Always,
        },
        PaletteEntry {
            id: "keybindings.conflicts",
            label: "Show keybinding conflicts",
            command: Command::ShowKeybindingConflicts,
            context: Always,
        },
        PaletteEntry {
            id: "workspace.refresh",
            label: "Refresh from disk",
            command: Command::RefreshFromDisk,
            context: Always,
        },
        PaletteEntry {
            id: "notes.search",
            label: "Search notes",
            command: Command::BeginNoteSearch,
            context: Always,
        },
        PaletteEntry {
            id: "file.move",
            label: "Move file/folder",
            command: Command::BeginFileMove,
            context: Always,
        },
        PaletteEntry {
            id: "file.new_folder",
            label: "New folder",
            command: Command::BeginNewFolder,
            context: Always,
        },
        PaletteEntry {
            id: "file.rename",
            label: "Rename file/folder",
            command: Command::BeginFileRename,
            context: Always,
        },
        PaletteEntry {
            id: "file.duplicate",
            label: "Duplicate file/note",
            command: Command::DuplicateFile,
            context: Always,
        },
        PaletteEntry {
            id: "file.delete_folder",
            label: "Delete folder…",
            command: Command::BeginDeleteFolder,
            context: Always,
        },
        PaletteEntry {
            id: "file.collapse_all",
            label: "Collapse all folders",
            command: Command::CollapseAllDirs,
            context: Always,
        },
        PaletteEntry {
            id: "app.shortcuts",
            label: "Keyboard shortcuts",
            command: Command::ShowShortcutReference,
            context: Always,
        },
        PaletteEntry {
            id: "notes.migrate",
            label: "Migrate notes…",
            command: Command::BeginMultiStep("notes.migrate"),
            context: Always,
        },
        PaletteEntry {
            id: "notes.choose_vault",
            label: "Choose notes vault…",
            command: Command::BeginMultiStep("notes.choose_vault"),
            context: Always,
        },
        PaletteEntry {
            id: "file.random",
            label: "Random file",
            command: Command::RandomFile {
                exclude: Vec::new(),
            },
            context: Always,
        },
        PaletteEntry {
            id: "tag.filter",
            label: "Filter by tag",
            command: Command::BeginTagFilter,
            context: AnyTable,
        },
        PaletteEntry {
            id: "tag.clear-filter",
            label: "Clear tag filter",
            command: Command::ClearTagFilter,
            context: TagFilterActive,
        },
        PaletteEntry {
            id: "edit.undo",
            label: "Undo",
            command: Command::Undo,
            context: UndoAvailable,
        },
        PaletteEntry {
            id: "edit.redo",
            label: "Redo",
            command: Command::Redo,
            context: RedoAvailable,
        },
    ];
    entries
        .into_iter()
        .filter(|entry| state.is_none_or(|s| entry.is_available(s)))
        .collect()
}

/// Palette entries ranked for `query`: a case-insensitive fuzzy match over each label. An empty
/// query keeps the registry order.
pub fn matching_palette_entries(query: &str, state: &SpreadsheetState) -> Vec<PaletteEntry> {
    let query = query.trim();
    let mut scored: Vec<(i32, usize, PaletteEntry)> = palette_entries(state)
        .into_iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            fuzzy_score(query, entry.label).map(|score| (score, index, entry))
        })
        .collect();
    scored.sort_by(
        |(left_score, left_index, _), (right_score, right_index, _)| {
            right_score
                .cmp(left_score)
                .then_with(|| left_index.cmp(right_index))
        },
    );
    scored.into_iter().map(|(_, _, entry)| entry).collect()
}

/// What the command palette is showing.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PaletteView {
    #[default]
    Commands,
    Shortcuts,
}

/// Open command palette: the query, the matching entries, and the highlighted row.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommandPalette {
    pub view: PaletteView,
    pub query: String,
    pub entries: Vec<PaletteEntry>,
    pub shortcuts: Vec<ShortcutRef>,
    pub selected: usize,
}

impl CommandPalette {
    /// Open with every entry available in `state` and nothing typed.
    pub fn open(state: &SpreadsheetState) -> Self {
        Self {
            view: PaletteView::Commands,
            query: String::new(),
            entries: palette_entries(state),
            shortcuts: Vec::new(),
            selected: 0,
        }
    }

    /// Open the keyboard-shortcut reference inside the command palette so the
    /// palette query/selection UI can be reused for filtering.
    pub fn open_shortcuts(keybindings: &crate::settings::Keybindings) -> Self {
        Self {
            view: PaletteView::Shortcuts,
            query: String::new(),
            entries: Vec::new(),
            shortcuts: shortcut_reference(keybindings),
            selected: 0,
        }
    }

    /// Replace the query and re-rank entries/rows, resetting the highlight.
    pub fn set_query(&mut self, query: String, state: &SpreadsheetState) {
        self.query = query;
        match self.view {
            PaletteView::Commands => {
                self.entries = matching_palette_entries(&self.query, state);
            }
            PaletteView::Shortcuts => {
                let keybindings = crate::settings::Settings::load()
                    .unwrap_or_default()
                    .keybindings;
                let all = shortcut_reference(&keybindings);
                let q = self.query.trim();
                self.shortcuts = if q.is_empty() {
                    all
                } else {
                    all.into_iter()
                        .filter(|row| {
                            fuzzy_score(q, &row.action).is_some()
                                || fuzzy_score(q, row.scope).is_some()
                                || fuzzy_score(q, &row.chord).is_some()
                                || row
                                    .command_id
                                    .is_some_and(|id| fuzzy_score(q, id).is_some())
                        })
                        .collect()
                };
            }
        }
        self.selected = 0;
    }

    /// Move the highlight by `delta`, wrapping around the visible rows.
    pub fn move_selection(&mut self, delta: i32) {
        let len = self.visible_len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let length = len as i32;
        self.selected = (self.selected as i32 + delta).rem_euclid(length) as usize;
    }

    pub fn visible_len(&self) -> usize {
        match self.view {
            PaletteView::Commands => self.entries.len(),
            PaletteView::Shortcuts => self.shortcuts.len(),
        }
    }

    pub fn selected_entry(&self) -> Option<&PaletteEntry> {
        match self.view {
            PaletteView::Commands => self.entries.get(self.selected),
            PaletteView::Shortcuts => None,
        }
    }

    pub fn selected_shortcut(&self) -> Option<&ShortcutRef> {
        match self.view {
            PaletteView::Shortcuts => self.shortcuts.get(self.selected),
            PaletteView::Commands => None,
        }
    }
}

/// One choosable option in a multi-step command (see [`CommandStep`]).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepOption {
    /// Text shown to the user.
    pub label: String,
    /// Machine value recorded as the answer when chosen.
    pub value: String,
}

/// One question in a multi-step command. The session collects answers step by
/// step; when [`next_command_step`] returns `None` the flow is complete and
/// the session runs the flow's final action with every answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandStep {
    /// The flow this step belongs to (`table.export`, ...).
    pub flow_id: &'static str,
    /// Short heading shown above the prompt.
    pub title: &'static str,
    /// The current question.
    pub prompt: String,
    /// Typed text: the free-text answer, or the filter over `options`.
    pub draft: String,
    /// Answers collected by earlier steps of this flow.
    pub answers: Vec<String>,
    /// Choices for this step; empty for a free-text step.
    pub options: Vec<StepOption>,
    /// Highlight index into [`Self::filtered_options`].
    pub selected: usize,
    /// This step takes typed text instead of picking an option.
    pub free_text: bool,
    /// A blank free-text answer is accepted (recorded as an empty answer)
    /// instead of keeping the step open.
    pub allow_blank: bool,
}

impl CommandStep {
    /// Options matching the draft, ranked like the palette (fuzzy over the
    /// label, registry order for an empty draft).
    pub fn filtered_options(&self) -> Vec<StepOption> {
        let query = self.draft.trim();
        let mut scored: Vec<(i32, usize, StepOption)> = self
            .options
            .iter()
            .enumerate()
            .filter_map(|(index, option)| {
                fuzzy_score(query, &option.label).map(|score| (score, index, option.clone()))
            })
            .collect();
        scored.sort_by(
            |(left_score, left_index, _), (right_score, right_index, _)| {
                right_score
                    .cmp(left_score)
                    .then_with(|| left_index.cmp(right_index))
            },
        );
        scored.into_iter().map(|(_, _, option)| option).collect()
    }

    /// The current answer: the highlighted option on a choice step, or the
    /// trimmed draft on a free-text step. `None` means nothing to submit yet.
    pub fn answer(&self) -> Option<String> {
        if self.free_text {
            let answer = self.draft.trim();
            return (self.allow_blank || !answer.is_empty()).then(|| answer.to_string());
        }
        let filtered = self.filtered_options();
        filtered
            .get(self.selected.min(filtered.len().saturating_sub(1)))
            .map(|option| option.value.clone())
    }

    /// Move the option highlight by `delta`, wrapping around the matches.
    pub fn move_selection(&mut self, delta: i32) {
        let count = self.filtered_options().len();
        if count == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as i32 + delta).rem_euclid(count as i32) as usize;
    }
}

fn table_step_options(state: &SpreadsheetState) -> Vec<StepOption> {
    state
        .tables
        .iter()
        .map(|table| StepOption {
            label: table.name.clone(),
            value: table.id.raw().to_string(),
        })
        .collect()
}

/// The first step of the multi-step flow registered under `id`, if any.
/// Flows whose first step needs a choice return `None` when there is nothing
/// to choose.
pub fn multi_step_flow(id: &str, state: &SpreadsheetState) -> Option<CommandStep> {
    fn step(
        flow_id: &'static str,
        title: &'static str,
        prompt: &str,
        options: Vec<StepOption>,
        free_text: bool,
    ) -> CommandStep {
        CommandStep {
            flow_id,
            title,
            prompt: prompt.to_string(),
            draft: String::new(),
            answers: Vec::new(),
            options,
            selected: 0,
            free_text,
            allow_blank: false,
        }
    }
    match id {
        "table.new-named" => Some(step(
            "table.new-named",
            "New named table",
            "Table name",
            Vec::new(),
            true,
        )),
        "table.switch" => {
            let options = table_step_options(state);
            (!options.is_empty()).then(|| {
                step(
                    "table.switch",
                    "Switch table",
                    "Choose a table",
                    options,
                    false,
                )
            })
        }
        "table.export" => {
            let options = export_step_options(state);
            (!options.is_empty()).then(|| {
                step(
                    "table.export",
                    "Export table",
                    "Choose a table to export",
                    options,
                    false,
                )
            })
        }
        "table.search" => Some(step(
            "table.search",
            "Search cells",
            "Search (/regex/ supported)",
            Vec::new(),
            true,
        )),
        "backend.switch" => {
            let options = backend_step_options(state);
            (!options.is_empty()).then(|| {
                step(
                    "backend.switch",
                    "Switch backend",
                    "Choose a backend",
                    options,
                    false,
                )
            })
        }
        "backend.add" => {
            let options: Vec<StepOption> = state
                .backend_kinds
                .iter()
                .map(|kind| StepOption {
                    label: kind.clone(),
                    value: kind.clone(),
                })
                .collect();
            (!options.is_empty()).then(|| {
                step(
                    "backend.add",
                    "Add backend",
                    "Choose a backend kind",
                    options,
                    false,
                )
            })
        }
        "backend.remove" => {
            let options = backend_step_options(state);
            (!options.is_empty()).then(|| {
                step(
                    "backend.remove",
                    "Remove backend",
                    "Choose a backend to remove",
                    options,
                    false,
                )
            })
        }
        "table.import" => {
            let options = backend_step_options(state);
            (!options.is_empty()).then(|| {
                step(
                    "table.import",
                    "Import CSV into backend",
                    "Choose a backend",
                    options,
                    false,
                )
            })
        }
        "workspace.switch" => {
            let mut options: Vec<StepOption> = Vec::new();
            let mut paths: Vec<std::path::PathBuf> = Vec::new();
            if let Some(dir) = &state.workspace_dir {
                paths.push(dir.clone());
            }
            for dir in &state.recent_workspaces {
                if !paths.contains(dir) {
                    paths.push(dir.clone());
                }
            }
            for dir in paths {
                let current = state.workspace_dir.as_ref() == Some(&dir);
                options.push(StepOption {
                    label: if current {
                        format!("{} (current)", dir.display())
                    } else {
                        dir.display().to_string()
                    },
                    value: dir.to_string_lossy().into_owned(),
                });
            }
            options.push(StepOption {
                label: "New workspace…".to_string(),
                value: "\u{1}new".to_string(),
            });
            Some(step(
                "workspace.switch",
                "Switch workspace",
                "Choose a workspace",
                options,
                false,
            ))
        }
        "notes.migrate" => Some(step(
            "notes.migrate",
            "Migrate notes",
            "Copy or move notes?",
            vec![
                StepOption {
                    label: "Copy (keep source)".to_string(),
                    value: "copy".to_string(),
                },
                StepOption {
                    label: "Move (remove source)".to_string(),
                    value: "move".to_string(),
                },
            ],
            false,
        )),
        "notes.choose_vault" => Some(step(
            "notes.choose_vault",
            "Choose notes vault",
            "Vault path or content:// URI",
            Vec::new(),
            true,
        )),
        "appearance.theme" => {
            // The shipped (embedded) themes, in settings display order.
            // Directory-only custom themes are a frontend concern (the
            // session does not know the shell's theme directory), so they
            // are offered by the GPUI/Parallax settings pickers, not here.
            let options: Vec<StepOption> = crate::theme::ThemePalette::embedded_themes()
                .into_iter()
                .map(|(stem, theme)| StepOption {
                    label: format!("{} ({})", theme.name, theme.mode.label()),
                    value: stem,
                })
                .collect();
            (!options.is_empty()).then(|| {
                step(
                    "appearance.theme",
                    "Switch theme",
                    "Choose a theme",
                    options,
                    false,
                )
            })
        }
        "keybindings.lookup" => Some(step(
            "keybindings.lookup",
            "Look up keybinding",
            "Look up by",
            vec![
                StepOption {
                    label: "Command (show its hotkey)".to_string(),
                    value: "by_command".to_string(),
                },
                StepOption {
                    label: "Hotkey (show its command)".to_string(),
                    value: "by_hotkey".to_string(),
                },
            ],
            false,
        )),
        "keybindings.set" => Some(step(
            "keybindings.set",
            "Set keybinding",
            "Scope",
            vec![
                StepOption {
                    label: "Grid".to_string(),
                    value: "grid".to_string(),
                },
                StepOption {
                    label: "Notes".to_string(),
                    value: "notes".to_string(),
                },
            ],
            false,
        )),
        "workspace.create" => Some(CommandStep {
            flow_id: "workspace.create",
            title: "Create workspace",
            prompt: "Workspace directory".to_string(),
            draft: String::new(),
            answers: Vec::new(),
            options: Vec::new(),
            selected: 0,
            free_text: true,
            allow_blank: true,
        }),
        _ => None,
    }
}

fn backend_step_options(state: &SpreadsheetState) -> Vec<StepOption> {
    state
        .backends
        .iter()
        .map(|backend| StepOption {
            label: format!("{} ({})", backend.name, backend.kind),
            value: backend.name.clone(),
        })
        .collect()
}

/// Options for the export flow: every table in the workspace, labelled with
/// its owning backend when there are several. Values encode
/// `backend\u{1}table_id` so the final action can read from the owner.
fn export_step_options(state: &SpreadsheetState) -> Vec<StepOption> {
    if !state.workspace_tables.is_empty() {
        let multi = state.backends.len() > 1;
        return state
            .workspace_tables
            .iter()
            .map(|table| StepOption {
                label: if multi {
                    format!("{} · {}", table.backend, table.name)
                } else {
                    table.name.clone()
                },
                value: format!("{}\u{1}{}", table.backend, table.table_id.raw()),
            })
            .collect();
    }
    let backend = state.selected_backend.clone().unwrap_or_default();
    state
        .tables
        .iter()
        .map(|table| StepOption {
            label: table.name.clone(),
            value: format!("{backend}\u{1}{}", table.id.raw()),
        })
        .collect()
}

fn keybinding_action_options(scope: &str) -> Vec<StepOption> {
    let names: &[&str] = match scope {
        "grid" => &[
            "quit",
            "save",
            "edit_cell",
            "column_editor",
            "cycle_sort",
            "filter",
            "tag_filter",
            "import_csv",
            "export_csv",
            "new_table",
            "rename_table",
            "delete_table",
            "add_row",
            "add_column",
            "next_table",
            "previous_table",
            "next_view",
            "delete_row",
            "delete_column",
            "insert_row",
            "insert_column",
            "move_column_left",
            "move_column_right",
            "command_palette",
            "undo",
            "redo",
        ],
        "notes" => &["save", "quick_switch", "full_text_search", "new_note"],
        _ => &[],
    };
    names
        .iter()
        .map(|name| StepOption {
            label: (*name).to_string(),
            value: (*name).to_string(),
        })
        .collect()
}

/// The step after `current` once `answer` is recorded, or `None` when the
/// flow is complete and its final action should run with all answers.
pub fn next_command_step(
    current: &CommandStep,
    answer: String,
    _state: &SpreadsheetState,
) -> Option<CommandStep> {
    fn follow(
        flow_id: &'static str,
        title: &'static str,
        prompt: &str,
        answers: Vec<String>,
        options: Vec<StepOption>,
        free_text: bool,
        allow_blank: bool,
    ) -> CommandStep {
        CommandStep {
            flow_id,
            title,
            prompt: prompt.to_string(),
            draft: String::new(),
            answers,
            options,
            selected: 0,
            free_text,
            allow_blank,
        }
    }
    let mut answers = current.answers.clone();
    answers.push(answer);
    match current.flow_id {
        "table.export" if answers.len() == 1 => Some(follow(
            "table.export",
            "Export table",
            "Export path",
            answers,
            Vec::new(),
            true,
            false,
        )),
        "table.import" if answers.len() == 1 => Some(follow(
            "table.import",
            "Import CSV into backend",
            "Import path",
            answers,
            Vec::new(),
            true,
            false,
        )),
        "backend.add" if answers.len() == 1 => Some(follow(
            "backend.add",
            "Add backend",
            "Backend name",
            answers,
            Vec::new(),
            true,
            false,
        )),
        // Memory backends need no path; file backends ask for one (blank ok).
        "backend.add" if answers.len() == 2 && !answers[0].contains("Memory") => Some(follow(
            "backend.add",
            "Add backend",
            "Backend path (blank for default)",
            answers,
            Vec::new(),
            true,
            true,
        )),
        "workspace.switch" if answers.len() == 1 && answers[0] == "\u{1}new" => Some(follow(
            "workspace.switch",
            "Switch workspace",
            "Workspace directory",
            answers,
            Vec::new(),
            true,
            false,
        )),
        "notes.migrate" if answers.len() == 1 => Some(follow(
            "notes.migrate",
            "Migrate notes",
            "Target store",
            answers,
            vec![
                StepOption {
                    label: "File vault".to_string(),
                    value: "file".to_string(),
                },
                StepOption {
                    label: "Database (backend)".to_string(),
                    value: "backend".to_string(),
                },
            ],
            false,
            false,
        )),
        "keybindings.lookup" if answers.len() == 1 && answers[0] == "by_command" => Some(follow(
            "keybindings.lookup",
            "Look up keybinding",
            "Scope",
            answers,
            vec![
                StepOption {
                    label: "Grid".to_string(),
                    value: "grid".to_string(),
                },
                StepOption {
                    label: "Notes".to_string(),
                    value: "notes".to_string(),
                },
            ],
            false,
            false,
        )),
        "keybindings.lookup" if answers.len() == 1 && answers[0] == "by_hotkey" => Some(follow(
            "keybindings.lookup",
            "Look up keybinding",
            "Scope",
            answers,
            vec![
                StepOption {
                    label: "Grid".to_string(),
                    value: "grid".to_string(),
                },
                StepOption {
                    label: "Notes".to_string(),
                    value: "notes".to_string(),
                },
            ],
            false,
            false,
        )),
        "keybindings.lookup" if answers.len() == 2 && answers[0] == "by_command" => Some(follow(
            "keybindings.lookup",
            "Look up keybinding",
            "Command/action",
            answers.clone(),
            keybinding_action_options(&answers[1]),
            false,
            false,
        )),
        "keybindings.lookup" if answers.len() == 2 && answers[0] == "by_hotkey" => Some(follow(
            "keybindings.lookup",
            "Look up keybinding",
            "Hotkey (e.g. ctrl+s, enter, :)",
            answers,
            Vec::new(),
            true,
            false,
        )),
        "keybindings.set" if answers.len() == 1 => Some(follow(
            "keybindings.set",
            "Set keybinding",
            "Command/action",
            answers.clone(),
            keybinding_action_options(&answers[0]),
            false,
            false,
        )),
        "keybindings.set" if answers.len() == 2 => Some(follow(
            "keybindings.set",
            "Set keybinding",
            "New hotkey (e.g. ctrl+s, enter, :)",
            answers,
            Vec::new(),
            true,
            false,
        )),
        "keybindings.set" if answers.len() == 3 => Some(follow(
            "keybindings.set",
            "Set keybinding",
            "Save to",
            answers,
            vec![
                StepOption {
                    label: "Device settings (global)".to_string(),
                    value: "global".to_string(),
                },
                StepOption {
                    label: "Workspace settings".to_string(),
                    value: "workspace".to_string(),
                },
            ],
            false,
            false,
        )),
        "backend.remove" if answers.len() == 1 => Some(follow(
            "backend.remove",
            "Remove backend",
            "Remove this backend?",
            answers,
            vec![
                StepOption {
                    label: "Remove, keep its data".to_string(),
                    value: "keep".to_string(),
                },
                StepOption {
                    label: "Remove and delete its data".to_string(),
                    value: "destroy".to_string(),
                },
            ],
            false,
            false,
        )),
        _ => None,
    }
}

/// One row in the keyboard-shortcut reference, generated from the command
/// registry and the active keymap.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ShortcutRef {
    /// Where the shortcut applies (`grid`, `notes`, or a shared mode name).
    pub scope: &'static str,
    /// Human-readable action name.
    pub action: String,
    /// The active key chord as configured (for remappable bindings) or the
    /// fixed key name.
    pub chord: String,
    /// Command-registry id when this row corresponds to a palette entry.
    pub command_id: Option<&'static str>,
}

/// Generate a keyboard-shortcut reference from the active keymap and the
/// command registry.
///
/// Remappable grid/notes bindings reflect the active [`Keybindings`]; fixed
/// navigation/editing keys are listed explicitly so the reference documents the
/// full built-in map. Palette command ids are attached where a binding runs a
/// registered command.
pub fn shortcut_reference(keybindings: &crate::settings::Keybindings) -> Vec<ShortcutRef> {
    let mut rows = Vec::new();

    let mut push =
        |scope: &'static str, action: &str, chord: String, command_id: Option<&'static str>| {
            rows.push(ShortcutRef {
                scope,
                action: action.to_string(),
                chord,
                command_id,
            });
        };

    // Remappable grid bindings (active keymap).
    let grid = &keybindings.grid;
    let grid_bindings: [(&str, &crate::settings::KeyChord, &str, Option<&'static str>); 25] = [
        ("Quit", &grid.quit, "Quit", Some("app.quit")),
        ("Save", &grid.save, "Save", Some("file.save")),
        (
            "Edit cell",
            &grid.edit_cell,
            "Start cell edit",
            Some("cell.edit"),
        ),
        (
            "Column editor",
            &grid.column_editor,
            "Open column editor",
            Some("column.edit"),
        ),
        (
            "Cycle sort",
            &grid.cycle_sort,
            "Cycle sort",
            Some("column.sort"),
        ),
        (
            "Filter",
            &grid.filter,
            "Filter column",
            Some("column.filter"),
        ),
        ("Tag filter", &grid.tag_filter, "Filter by tag", None),
        (
            "Import CSV",
            &grid.import_csv,
            "Import CSV",
            Some("file.import_csv"),
        ),
        (
            "Export CSV",
            &grid.export_csv,
            "Export CSV",
            Some("file.export_csv"),
        ),
        ("New table", &grid.new_table, "New table", Some("table.new")),
        (
            "Rename table",
            &grid.rename_table,
            "Rename table",
            Some("table.rename"),
        ),
        (
            "Delete file",
            &grid.delete_table,
            "Delete file",
            Some("table.delete"),
        ),
        ("Add row", &grid.add_row, "Add row", Some("row.add")),
        (
            "Add column",
            &grid.add_column,
            "Add column",
            Some("column.add"),
        ),
        (
            "Next table",
            &grid.next_table,
            "Next table",
            Some("table.next"),
        ),
        (
            "Previous table",
            &grid.previous_table,
            "Previous table",
            Some("table.previous"),
        ),
        ("Next view", &grid.next_view, "Next view", Some("view.next")),
        (
            "Delete row",
            &grid.delete_row,
            "Delete row",
            Some("row.delete"),
        ),
        (
            "Delete column",
            &grid.delete_column,
            "Delete column",
            Some("column.delete"),
        ),
        (
            "Insert row",
            &grid.insert_row,
            "Insert row at selection",
            Some("row.insert"),
        ),
        (
            "Insert column",
            &grid.insert_column,
            "Insert column at selection",
            Some("column.insert"),
        ),
        (
            "Move column left",
            &grid.move_column_left,
            "Move column left",
            Some("column.move_left"),
        ),
        (
            "Move column right",
            &grid.move_column_right,
            "Move column right",
            Some("column.move_right"),
        ),
        (
            "Command palette",
            &grid.command_palette,
            "Open command palette",
            Some("app.command_palette"),
        ),
        (
            "Keyboard shortcuts",
            &grid.show_shortcuts,
            "Open keyboard shortcuts",
            Some("app.shortcuts"),
        ),
    ];
    // undo/redo are remappable too but listed separately to keep the array simple.
    for (action, chord, _label, command_id) in grid_bindings {
        push("grid", action, chord.to_string(), command_id);
    }
    push("grid", "Undo", grid.undo.to_string(), Some("edit.undo"));
    push("grid", "Redo", grid.redo.to_string(), Some("edit.redo"));

    // Remappable notes bindings (active keymap).
    let notes = &keybindings.notes;
    push(
        "notes",
        "Save note",
        notes.save.to_string(),
        Some("notes.save"),
    );
    push(
        "notes",
        "Quick switch",
        notes.quick_switch.to_string(),
        Some("notes.quick_switch"),
    );
    push(
        "notes",
        "Full-text search",
        notes.full_text_search.to_string(),
        Some("notes.search"),
    );
    push(
        "notes",
        "New note",
        notes.new_note.to_string(),
        Some("notes.new"),
    );

    // Draft/prompt editing keys shared by modes.
    for (action, chord) in [
        ("Confirm draft / run selection", "enter"),
        ("Cancel draft / close", "escape"),
        ("Delete previous character", "backspace"),
        ("Delete next character", "delete"),
    ] {
        push("editing", action, chord.to_string(), None);
    }

    // Unbound command-registry actions (discoverable in palette, no direct keybinding).
    let mut seen_ids = std::collections::HashSet::new();
    for row in &rows {
        if let Some(id) = row.command_id {
            seen_ids.insert(id);
        }
    }
    // Some commands are represented by remappable bindings but not a single palette id.
    let mut unbound: Vec<ShortcutRef> = Vec::new();
    for entry in all_palette_entries() {
        if seen_ids.contains(entry.id) {
            continue;
        }
        unbound.push(ShortcutRef {
            scope: "command",
            action: entry.label.to_string(),
            chord: "(palette)".to_string(),
            command_id: Some(entry.id),
        });
        seen_ids.insert(entry.id);
    }
    unbound.sort_by_key(|a| a.action.to_lowercase());
    rows.extend(unbound);

    rows
}

/// The default keymap: what a platform-neutral key means in the session's current mode. `None`
/// means the key does nothing.
pub fn command_for_key(state: &SpreadsheetState, key: &Key) -> Option<Command> {
    use crate::session::InputMode;
    match state.input_mode() {
        InputMode::CommandPalette => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
            Key::Delete => Some(Command::DeleteForward),
            Key::Up => Some(Command::MovePaletteSelection(-1)),
            Key::Down => Some(Command::MovePaletteSelection(1)),
            Key::Text(text) => Some(Command::InsertText(text.clone())),
            _ => None,
        },
        InputMode::CommandStep => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
            Key::Delete => Some(Command::DeleteForward),
            Key::Up => Some(Command::MoveCommandStepSelection(-1)),
            Key::Down => Some(Command::MoveCommandStepSelection(1)),
            Key::Text(text) => Some(Command::InsertText(text.clone())),
            _ => None,
        },
        InputMode::ColumnEditor => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
            Key::Delete => Some(Command::DeleteForward),
            Key::Up => Some(Command::CycleColumnKind(-1)),
            Key::Down => Some(Command::CycleColumnKind(1)),
            Key::Text(text) => Some(Command::InsertText(text.clone())),
            _ => None,
        },
        InputMode::Renaming
        | InputMode::RenamingView
        | InputMode::PathPrompt
        | InputMode::Editing => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
            Key::Delete => Some(Command::DeleteForward),
            Key::Text(text) => Some(Command::InsertText(text.clone())),
            _ => None,
        },
        InputMode::Grid if state.filter_draft.is_some() || state.tag_filter_editing => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
            Key::Delete => Some(Command::DeleteForward),
            Key::Text(text) => Some(Command::InsertText(text.clone())),
            _ => None,
        },
        InputMode::Grid => match key {
            Key::Enter => Some(Command::StartEdit),
            Key::Up => Some(Command::MoveSelection {
                columns: 0,
                rows: -1,
            }),
            Key::Down => Some(Command::MoveSelection {
                columns: 0,
                rows: 1,
            }),
            Key::Left => Some(Command::MoveSelection {
                columns: -1,
                rows: 0,
            }),
            Key::Right => Some(Command::MoveSelection {
                columns: 1,
                rows: 0,
            }),
            Key::Text(text) => match text.as_str() {
                "e" => Some(Command::BeginColumnEditor),
                "o" => Some(Command::CycleSort),
                "/" => Some(Command::BeginFilter),
                "t" => Some(Command::BeginTagFilter),
                "n" => Some(Command::CreateTable),
                "r" => Some(Command::BeginRename),
                "i" => Some(Command::BeginImportCsv),
                "w" => Some(Command::BeginExportCsv),
                "d" => Some(Command::DeleteTable),
                "a" => Some(Command::AddRow),
                "c" => Some(Command::AddColumn),
                "s" => Some(Command::Save),
                "[" => Some(Command::SelectAdjacentTable(-1)),
                "]" => Some(Command::SelectAdjacentTable(1)),
                "v" => Some(Command::SelectAdjacentView(1)),
                "x" => Some(Command::DeleteRow),
                "X" => Some(Command::DeleteColumn),
                "A" => Some(Command::InsertRowAt),
                "C" => Some(Command::InsertColumnAt),
                "<" => Some(Command::MoveColumn(-1)),
                ">" => Some(Command::MoveColumn(1)),
                ":" => Some(Command::BeginCommandPalette),
                "q" => Some(Command::Quit),
                _ => None,
            },
            _ => None,
        },
    }
}
