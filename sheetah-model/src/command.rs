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

/// A semantic command every frontend can invoke. Commands name the user's intent, not a key or a
/// platform event, so a click, a key press, and a CLI call can all run the same one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Command {
    /// Insert typed text into the active draft.
    InsertText(String),
    /// Delete the last character of the active draft.
    Backspace,
    /// Apply the active draft: save an editor, run a path prompt, or run the palette selection.
    Commit,
    /// Discard the active draft or open editor.
    Cancel,
    /// Move the grid selection by a delta, clamped by the session.
    MoveSelection {
        columns: i32,
        rows: i32,
    },
    /// Move the column-type dropdown by a delta, wrapping.
    CycleColumnKind(i32),
    /// Switch to the next or previous table, wrapping.
    SelectAdjacentTable(i32),
    StartEdit,
    BeginColumnEditor,
    CycleSort,
    BeginFilter,
    BeginTagFilter,
    CreateTable,
    BeginRename,
    BeginImportCsv,
    BeginExportCsv,
    RequestDelete,
    ConfirmDelete,
    AddRow,
    AddColumn,
    Save,
    /// Open the command palette.
    BeginCommandPalette,
    /// Move the palette highlight by a delta, wrapping.
    MovePaletteSelection(i32),
    /// Ask the frontend to exit. GUI frontends may ignore this.
    Quit,
}

/// What a dispatched command asks the frontend to do next.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CommandOutcome {
    #[default]
    Continue,
    /// The frontend should exit; the TUI uses this for `q`.
    Quit,
}

/// One command offered by the command palette.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaletteEntry {
    /// Stable identifier for tests and future user keybindings.
    pub id: &'static str,
    /// Human-readable name shown in the palette.
    pub label: &'static str,
    /// The command run when the entry is chosen.
    pub command: Command,
}

/// Every command the palette offers for the current state, in display order. Entries that need an
/// active table are left out when there is none, so the palette never offers a no-op.
pub fn palette_entries(state: &SpreadsheetState) -> Vec<PaletteEntry> {
    let has_table = state.table_id.is_some();
    let mut entries = vec![PaletteEntry {
        id: "table.new",
        label: "New table",
        command: Command::CreateTable,
    }];
    if has_table {
        entries.extend([
            PaletteEntry {
                id: "table.rename",
                label: "Rename table",
                command: Command::BeginRename,
            },
            PaletteEntry {
                id: "table.delete",
                label: "Delete table",
                command: Command::RequestDelete,
            },
            PaletteEntry {
                id: "table.import-csv",
                label: "Import CSV",
                command: Command::BeginImportCsv,
            },
            PaletteEntry {
                id: "table.export-csv",
                label: "Export CSV",
                command: Command::BeginExportCsv,
            },
            PaletteEntry {
                id: "table.save",
                label: "Save",
                command: Command::Save,
            },
            PaletteEntry {
                id: "row.add",
                label: "Add row",
                command: Command::AddRow,
            },
            PaletteEntry {
                id: "column.add",
                label: "Add column",
                command: Command::AddColumn,
            },
            PaletteEntry {
                id: "column.edit",
                label: "Edit column",
                command: Command::BeginColumnEditor,
            },
            PaletteEntry {
                id: "column.sort",
                label: "Cycle sort",
                command: Command::CycleSort,
            },
            PaletteEntry {
                id: "column.filter",
                label: "Filter column",
                command: Command::BeginFilter,
            },
            PaletteEntry {
                id: "cell.edit",
                label: "Edit cell",
                command: Command::StartEdit,
            },
        ]);
    }
    if !state.tables.is_empty() {
        entries.extend([
            PaletteEntry {
                id: "table.next",
                label: "Next table",
                command: Command::SelectAdjacentTable(1),
            },
            PaletteEntry {
                id: "table.previous",
                label: "Previous table",
                command: Command::SelectAdjacentTable(-1),
            },
        ]);
    }
    entries.push(PaletteEntry {
        id: "tag.filter",
        label: "Filter by tag",
        command: Command::BeginTagFilter,
    });
    entries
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

/// Open command palette: the query, the matching entries, and the highlighted row.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CommandPalette {
    pub query: String,
    pub entries: Vec<PaletteEntry>,
    pub selected: usize,
}

impl CommandPalette {
    /// Open with every entry available in `state` and nothing typed.
    pub fn open(state: &SpreadsheetState) -> Self {
        Self {
            query: String::new(),
            entries: palette_entries(state),
            selected: 0,
        }
    }

    /// Replace the query and re-rank entries, resetting the highlight to the best match.
    pub fn set_query(&mut self, query: String, state: &SpreadsheetState) {
        self.query = query;
        self.entries = matching_palette_entries(&self.query, state);
        self.selected = 0;
    }

    /// Move the highlight by `delta`, wrapping around the results.
    pub fn move_selection(&mut self, delta: i32) {
        if self.entries.is_empty() {
            self.selected = 0;
            return;
        }
        let length = self.entries.len() as i32;
        self.selected = (self.selected as i32 + delta).rem_euclid(length) as usize;
    }

    pub fn selected_entry(&self) -> Option<&PaletteEntry> {
        self.entries.get(self.selected)
    }
}

/// The default keymap: what a platform-neutral key means in the session's current mode. `None`
/// means the key does nothing.
pub fn command_for_key(state: &SpreadsheetState, key: &Key) -> Option<Command> {
    use crate::session::InputMode;
    match state.input_mode() {
        InputMode::ConfirmDelete => match key {
            Key::Enter => Some(Command::ConfirmDelete),
            Key::Escape => Some(Command::Cancel),
            Key::Text(text) if text.eq_ignore_ascii_case("y") => Some(Command::ConfirmDelete),
            Key::Text(text) if text.eq_ignore_ascii_case("n") => Some(Command::Cancel),
            Key::Text(text) if text == "q" => Some(Command::Quit),
            _ => None,
        },
        InputMode::CommandPalette => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
            Key::Up => Some(Command::MovePaletteSelection(-1)),
            Key::Down => Some(Command::MovePaletteSelection(1)),
            Key::Text(text) => Some(Command::InsertText(text.clone())),
            _ => None,
        },
        InputMode::ColumnEditor => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
            Key::Up => Some(Command::CycleColumnKind(-1)),
            Key::Down => Some(Command::CycleColumnKind(1)),
            Key::Text(text) => Some(Command::InsertText(text.clone())),
            _ => None,
        },
        InputMode::Renaming | InputMode::PathPrompt | InputMode::Editing => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
            Key::Text(text) => Some(Command::InsertText(text.clone())),
            _ => None,
        },
        InputMode::Grid if state.filter_draft.is_some() || state.tag_filter_editing => match key {
            Key::Enter => Some(Command::Commit),
            Key::Escape => Some(Command::Cancel),
            Key::Backspace => Some(Command::Backspace),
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
                "d" => Some(Command::RequestDelete),
                "a" => Some(Command::AddRow),
                "c" => Some(Command::AddColumn),
                "s" => Some(Command::Save),
                "[" => Some(Command::SelectAdjacentTable(-1)),
                "]" => Some(Command::SelectAdjacentTable(1)),
                ":" => Some(Command::BeginCommandPalette),
                "q" => Some(Command::Quit),
                _ => None,
            },
            _ => None,
        },
    }
}
