//! The contract every frontend builds against.
//!
//! Frontends (`sheetah-gpui`, `sheetah-tui`, `sheetah-parallax`, and the headless CLI inside it)
//! import shared behaviour from this module only. They translate native input into [`Key`],
//! render the state this module exposes, and dispatch [`Command`]s; they never open a backend by
//! name, decide what a key means in a mode, or re-derive domain rules. See
//! `docs/frontend_backend_traits.md`.
//!
//! The module is a deliberate re-export wall: adding a frontend import here is a contract change
//! that must be justified in that document, while `SqliteBackend` and `BackendOptions` stay
//! private so shells cannot grow their own storage setup.

use crate::error::Result;
use std::path::PathBuf;

// State and presentation helpers ------------------------------------------------------------

pub use crate::backend::TableSummary;
pub use crate::csv;

// Commands and input ------------------------------------------------------------------------

pub use crate::command::{
    Command, CommandOutcome, CommandPalette, Key, PaletteEntry, command_for_key,
    matching_palette_entries, palette_entries,
};

// Spreadsheet state -------------------------------------------------------------------------

pub use crate::editor::{Index, Pos};
pub use crate::schema::{ColumnKind, ColumnSchema};
pub use crate::session::{
    ColumnEditor, ColumnFilter, ColumnFilterDraft, InputMode, PathPrompt, SpreadsheetState,
    error_status, spreadsheet_column_name,
};
pub use crate::shape::SortOrder;
pub use crate::table::TableId;
pub use crate::view::Predicate;

// Notes -------------------------------------------------------------------------------------

pub use crate::cursor::{CursorMovement, selection_range};
pub use crate::markdown::{
    InlineStyle, MarkdownLineKind, looks_like_markdown, render_markdown, render_markdown_cached,
};
pub use crate::note::{LinkKind, NoteId, NoteLink, NoteSummary};
pub use crate::note_store::FileNoteStore;
pub use crate::notes_session::{NotesInputMode, NotesSearchMode, NotesSession, NotesState};

/// The spreadsheet session every shipped frontend drives.
pub type LocalSession = crate::session::SpreadsheetSession<crate::backends::sqlite::SqliteBackend>;

/// A spreadsheet session backed by memory instead of disk. The Parallax Android shell uses it
/// until Sheetah's storage runs on Android; every other frontend uses [`LocalSession`].
pub type MemorySession =
    crate::session::SpreadsheetSession<crate::backends::in_memory::InMemoryBackend>;

/// The file-backed notes session the desktop shell drives.
pub type LocalNotesSession = NotesSession<FileNoteStore>;

/// A notes session backed by memory instead of disk. The Parallax Android shell uses it
/// until Sheetah's storage runs on Android; every other frontend uses [`LocalNotesSession`].
pub type MemoryNotesSession = NotesSession<crate::note_store::InMemoryNoteStore>;

/// Build the local spreadsheet session before its backend is opened, so a frontend can render the
/// loading state immediately and call [`LocalSession::open`] from an async task.
pub fn local() -> LocalSession {
    use crate::backend::BackendOptions;
    use crate::backends::sqlite::SqliteBackend;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    LocalSession::new(Arc::new(RwLock::new(SqliteBackend::new(
        BackendOptions::local_sqlite(),
    ))))
}

/// Open the local spreadsheet database (`sheetah.sqlite` in the working directory).
pub async fn open_local() -> Result<LocalSession> {
    let session = local();
    session.open().await?;
    Ok(session)
}

/// Open a spreadsheet database at `path`. Frontend tests use this to get an isolated store
/// without naming a backend; production shells use [`open_local`].
pub async fn open_local_at(path: impl Into<PathBuf>) -> Result<LocalSession> {
    use crate::backend::BackendOptions;
    use crate::backends::sqlite::SqliteBackend;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    let options = BackendOptions {
        relative_path: path.into(),
        ..BackendOptions::local_sqlite()
    };
    LocalSession::opened(Arc::new(RwLock::new(SqliteBackend::new(options)))).await
}

/// Build an in-memory spreadsheet session before it is opened, for shells that have no storage
/// path yet (currently the Parallax Android shell). It seeds `Sheet1` on [`MemorySession::open`].
pub fn memory() -> MemorySession {
    use crate::backend::BackendOptions;
    use crate::backends::in_memory::InMemoryBackend;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    MemorySession::new(Arc::new(RwLock::new(InMemoryBackend::new(
        BackendOptions {
            name: "memory".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from("memory"),
        },
    ))))
}

/// Build an in-memory notes session, for shells that have no storage path yet (currently the
/// Parallax Android shell).
pub fn memory_notes() -> MemoryNotesSession {
    use crate::note_store::InMemoryNoteStore;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    MemoryNotesSession::new(Arc::new(RwLock::new(InMemoryNoteStore::new())))
}

/// Build the file-backed notes session rooted at `root` (the vault directory).
pub fn local_notes(root: impl Into<PathBuf>) -> LocalNotesSession {
    use std::sync::Arc;
    use tokio::sync::RwLock;

    LocalNotesSession::new(Arc::new(RwLock::new(FileNoteStore::new(root))))
}
