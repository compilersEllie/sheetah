//! The contract every frontend builds against.
//!
//! Frontends (`sheetah-gpui`, `sheetah-tui`, `sheetah-parallax`, and the headless CLI inside it)
//! import shared behaviour from this module only. They translate native input into [`Key`],
//! render the state this module exposes, and dispatch [`Command`]s; they never open a backend by
//! name, decide what a key means in a mode, or re-derive domain rules. See
//! `docs/frontend_contract.md` for the shipped contract and
//! `docs/frontend_backend_traits.md` for the proposed capability traits.
//!
//! The module is a deliberate re-export wall: adding a frontend import here is a contract change
//! that must be justified in that document, while `SqliteBackend` and `BackendOptions` stay
//! private so shells cannot grow their own storage setup.

#[cfg(any(feature = "backend-sqlite", feature = "backend-memory"))]
use crate::error::Result;
use std::path::PathBuf;

// State and presentation helpers ------------------------------------------------------------

pub use crate::backend::{
    TableSummary, TrashedTable, backend_kind_by_id_or_name, default_backend_path,
};
pub use crate::presentation::{
    close_tab, column_editor_heading, column_type_dropdown_label, command_step_signature,
    csv_file_name_for_table, filter_draft_line, filtered_options, frontmatter_panel_value,
    next_note_name, note_counts, note_link_label, note_title, notes_status_line,
    open_or_activate_tab, ordered_entry_indexes, record_recent, resolve_table_id,
    search_empty_message, search_hit_detail, search_placeholder, selected_cell_address,
    spreadsheet_status_line, table_title, toggle_pin,
};
pub mod csv {
    //! CSV codec re-exported for frontends.
    pub use crate::csv::*;
}

// Commands and input ------------------------------------------------------------------------

pub use crate::command::{
    Command, CommandContext, CommandOutcome, CommandPalette, CommandStep, Key, PaletteEntry,
    ReplaceMode, ReplaceScope, StepOption, command_for_key, matching_palette_entries,
    multi_step_flow, palette_entries,
};

// Executors ---------------------------------------------------------------------------------

pub use crate::executor::{ComputeHandle, ComputePool, SessionWorker};

// Cross-surface references -------------------------------------------------------------------

pub use crate::reference::{
    NoteRef, TableEmbedOptions, TableReference, parse_table_embed_options, parse_table_references,
};

// Spreadsheet state -------------------------------------------------------------------------

pub use crate::editor::{Index, Pos, Rect, View};
pub use crate::schema::{ColumnKind, ColumnSchema, NumberKind, parse_for};
pub use crate::search_index::{SearchQuery, TextSearchIndex, parse_search_query};
pub use crate::session::{
    CellHit, ColumnEditor, ColumnFilter, ColumnFilterDraft, InputMode, PathPrompt,
    SpreadsheetSession, SpreadsheetState, WorkspaceTable, error_status, next_view_name,
    spreadsheet_column_name,
};
pub use crate::shape::SortOrder;
pub use crate::table::TableId;
pub use crate::tree::{
    ContentRef, FileKind, NodeId, NodeKind, NodeLink, NodeLinkKind, RESERVED_LINKS_TABLE,
    RESERVED_TREE_TABLE, TreeCommand, TreeDelta, TreeEvent, TreePersistence, TreeView, VisibleNode,
    WorkspaceTree,
};
pub use crate::view::{Predicate, ViewDefinition, ViewId, ViewSpec};
pub use crate::workspace::Workspace;
pub use crate::workspace_session::WorkspaceSession;

// Settings ----------------------------------------------------------------------------------

pub use crate::settings::{
    AppearanceSettings, BackendConfig, ColorMode, FilePickerMode, FilesSettings, I18nSettings,
    KeyChord, KeyModifiers, KeybindingConflict, KeybindingEntry, Keybindings, LocalePreference,
    NoteStoreKind, NotesSettings, Settings, WORKSPACE_CONFIG_FILE, WorkspaceConfig,
};

pub use crate::i18n;

// Theme -----------------------------------------------------------------------------------

pub use crate::theme::{ThemePalette, parse_hex_color};

// Notes -------------------------------------------------------------------------------------

pub use crate::cursor::{Cursor, CursorMovement, byte_offset, selection_range};
pub use crate::markdown::{
    ColumnAlignment, InlineStyle, MarkdownLine, MarkdownLineKind, MarkdownSpan, MarkdownTableRow,
    TaskMarker, TaskState, looks_like_markdown, render_markdown, render_markdown_cached,
    rendered_source_lines, strip_task_marker, task_indent,
};
pub use crate::note::{
    Frontmatter, FrontmatterKey, LinkKind, NoteHeading, NoteId, NoteLink, NoteSummary, NoteUid,
    normalize_note_id,
};
pub use crate::note_search::SearchHit;
pub use crate::note_store::{
    AnyNoteStore, BackendNoteStore, FileNoteStore, InMemoryNoteStore, MigrationMode,
    MigrationReport, NoteStore, RESERVED_NOTES_TABLE, TrashedNote, is_markdown_path, migrate_notes,
};
pub use crate::notes_session::{
    NoteTransclusion, NotesInputMode, NotesSearchMode, NotesSession, NotesState, PropertyEdit,
};
pub use crate::saf_note_store::SafOps;
pub use crate::saf_note_store::{SafDoc, SafNoteStore};

/// The spreadsheet session every shipped frontend drives.
#[cfg(feature = "backend-sqlite")]
pub type LocalSession = crate::session::SpreadsheetSession;

/// A spreadsheet session backed by memory instead of disk. The Parallax Android shell uses it
/// until Sheetah's storage runs on Android; every other frontend uses [`LocalSession`].
#[cfg(feature = "backend-memory")]
pub type MemorySession = crate::session::SpreadsheetSession;

/// The file-backed notes session the desktop shell drives.
pub type LocalNotesSession = NotesSession<FileNoteStore>;

/// A notes session backed by memory instead of disk. The Parallax Android shell uses it
/// until Sheetah's storage runs on Android; every other frontend uses [`LocalNotesSession`].
pub type MemoryNotesSession = NotesSession<crate::note_store::InMemoryNoteStore>;

/// A notes session whose store is selected at runtime (file vault or backend).
pub type SharedNotesSession = NotesSession<crate::note_store::AnyNoteStore>;

/// Build the local spreadsheet session before its backend is opened, so a frontend can render the
/// loading state immediately and call [`LocalSession::open`] from an async task.
#[cfg(feature = "backend-sqlite")]
pub fn local() -> LocalSession {
    use crate::backend::BackendOptions;
    use crate::backends::sqlite::SqliteBackend;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    LocalSession::new(Arc::new(RwLock::new(SqliteBackend::new(
        BackendOptions::local_sqlite(),
    ))))
}

/// Build a local spreadsheet session at `path` before its backend is opened.
#[cfg(feature = "backend-sqlite")]
pub fn local_at(path: impl Into<PathBuf>) -> LocalSession {
    use crate::backend::BackendOptions;
    use crate::backends::sqlite::SqliteBackend;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    let options = BackendOptions {
        relative_path: path.into(),
        ..BackendOptions::local_sqlite()
    };
    LocalSession::new(Arc::new(RwLock::new(SqliteBackend::new(options))))
}

/// Open the local spreadsheet database (`sheetah.sqlite` in the working directory).
#[cfg(feature = "backend-sqlite")]
pub async fn open_local() -> Result<LocalSession> {
    let session = local();
    session.open().await?;
    Ok(session)
}

/// Open a spreadsheet database at `path`. Frontend tests use this to get an isolated store
/// without naming a backend; production shells use [`open_local`].
#[cfg(feature = "backend-sqlite")]
pub async fn open_local_at(path: impl Into<PathBuf>) -> Result<LocalSession> {
    let session = local_at(path);
    session.open().await?;
    Ok(session)
}

/// Build an in-memory spreadsheet session before it is opened, for shells that have no storage
/// path yet (currently the Parallax Android shell). It seeds `Sheet1` on [`MemorySession::open`].
#[cfg(feature = "backend-memory")]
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
            connection: None,
        },
    ))))
}

/// Open the workspace rooted at `dir` (its `sheetah.workspace.json`, or the
/// local default when the file does not exist yet) and build a session on
/// its first configured backend, with the workspace attached so the session
/// can switch between backends. Relative backend paths resolve against
/// `dir`. The returned session is already opened.
#[cfg(any(feature = "backend-sqlite", feature = "backend-memory"))]
pub async fn local_workspace_at(
    dir: impl AsRef<std::path::Path>,
) -> Result<crate::session::SpreadsheetSession> {
    use crate::settings::WorkspaceConfig;
    use crate::workspace::Workspace;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    let dir = dir.as_ref().to_path_buf();
    let config_path = dir.join(crate::settings::WORKSPACE_CONFIG_FILE);
    let mut config = WorkspaceConfig::load_or_default(&config_path)?;
    if config.backends.is_empty() {
        config
            .backends
            .push(crate::settings::BackendConfig::local_default());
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
    let workspace = Workspace::open_config(&config).await?;
    let first = config.backends[0].name.clone();
    let workspace = Arc::new(RwLock::new(workspace));
    let handle = workspace.read().await.get_backend(&first)?;
    let session = crate::session::SpreadsheetSession::new(handle);
    session.attach_workspace(Arc::clone(&workspace), Some(dir), Some(vault));
    session.open().await?;
    Ok(session)
}

/// Attach the workspace rooted at `dir` to an existing session, without
/// switching its active backend: loads the workspace config when the file
/// exists, otherwise opens a single-backend workspace from `first` (the
/// shell's configured local backend). Backend add/remove then persist back
/// to `dir`'s config file. Shells that construct their session from
/// settings use this; shells with no settings use [`local_workspace_at`].
#[cfg(any(feature = "backend-sqlite", feature = "backend-memory"))]
pub async fn attach_local_workspace(
    session: &crate::session::SpreadsheetSession,
    dir: impl AsRef<std::path::Path>,
    first: BackendConfig,
) -> Result<()> {
    use crate::workspace::Workspace;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    let dir = dir.as_ref().to_path_buf();
    let config_path = dir.join(crate::settings::WORKSPACE_CONFIG_FILE);
    let mut config = crate::settings::WorkspaceConfig::load_or_default(&config_path)?;
    if !config_path.exists() {
        config.backends = vec![first.clone()];
    }
    if config.backends.is_empty() {
        config.backends.push(first);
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
    let workspace = Workspace::open_config(&config).await?;
    session.attach_workspace(Arc::new(RwLock::new(workspace)), Some(dir), Some(vault));
    session.refresh_backend_state().await;
    Ok(())
}

/// Switch an open session to the workspace rooted at `dir` (see
/// [`SpreadsheetSession::switch_workspace`]): the previous backend is
/// flushed, the new workspace's first configured backend becomes active, and
/// state is reopened from it.
#[cfg(any(feature = "backend-sqlite", feature = "backend-memory"))]
pub async fn switch_workspace_at(
    session: &crate::session::SpreadsheetSession,
    dir: impl AsRef<std::path::Path>,
) -> Result<()> {
    session.switch_workspace(dir.as_ref()).await
}

/// Open an in-memory workspace with a single volatile backend and build a
/// session on it (workspace attached, no directory: backend changes are not
/// persisted). For shells without storage yet.
#[cfg(feature = "backend-memory")]
pub async fn memory_workspace() -> Result<MemorySession> {
    use crate::settings::{BackendConfig, WorkspaceConfig};
    use crate::workspace::Workspace;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    let config = WorkspaceConfig {
        backends: vec![BackendConfig {
            name: "memory".to_string(),
            kind: "In Memory (volatile)".to_string(),
            version: "0".to_string(),
            relative_path: PathBuf::from("memory"),
            connection: None,
            sync: None,
            cache: None,
        }],
        ..WorkspaceConfig::default()
    };
    let workspace = Workspace::open_config(&config).await?;
    let workspace = Arc::new(RwLock::new(workspace));
    let handle = workspace.read().await.get_backend("memory")?;
    let session = MemorySession::new(handle);
    session.attach_workspace(workspace, None, None);
    session.open().await?;
    Ok(session)
}

/// Build an in-memory notes session, for shells that have no storage path yet (currently the
/// Parallax Android shell).
pub fn memory_notes() -> MemoryNotesSession {
    use crate::note_store::InMemoryNoteStore;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    MemoryNotesSession::new(Arc::new(RwLock::new(InMemoryNoteStore::new())))
}

/// Build a runtime-selected note store. `Backend` follows the active backend
/// handle (so backend switches are visible); `File` reads the vault directory.
pub fn note_store_for(
    kind: NoteStoreKind,
    vault: impl Into<PathBuf>,
    backend: std::sync::Arc<tokio::sync::RwLock<dyn crate::backend::Backend>>,
) -> AnyNoteStore {
    match kind {
        NoteStoreKind::Backend => AnyNoteStore::Backend(BackendNoteStore::new(backend)),
        NoteStoreKind::File => AnyNoteStore::File(FileNoteStore::new(vault.into())),
    }
}

/// Build a notes session whose store kind is selected at runtime.
pub fn notes_for(
    kind: NoteStoreKind,
    vault: impl Into<PathBuf>,
    backend: std::sync::Arc<tokio::sync::RwLock<dyn crate::backend::Backend>>,
) -> SharedNotesSession {
    use std::sync::Arc;
    use tokio::sync::RwLock;

    NotesSession::new(Arc::new(RwLock::new(note_store_for(kind, vault, backend))))
}

/// Build the file-backed notes session rooted at `root` (the vault directory).
pub fn local_notes(root: impl Into<PathBuf>) -> LocalNotesSession {
    use std::sync::Arc;
    use tokio::sync::RwLock;

    LocalNotesSession::new(Arc::new(RwLock::new(FileNoteStore::new(root))))
}

/// Build a backend-backed notes session that stores notes in the active
/// backend's reserved table (shared with the spreadsheet database).
pub fn backend_notes(
    backend: std::sync::Arc<tokio::sync::RwLock<dyn crate::backend::Backend>>,
) -> SharedNotesSession {
    use std::sync::Arc;
    use tokio::sync::RwLock;
    SharedNotesSession::new(Arc::new(RwLock::new(
        crate::note_store::AnyNoteStore::Backend(crate::note_store::BackendNoteStore::new(backend)),
    )))
}

/// Build a file-backed notes session as a runtime-selected store.
pub fn shared_local_notes(root: impl Into<PathBuf>) -> SharedNotesSession {
    use std::sync::Arc;
    use tokio::sync::RwLock;
    SharedNotesSession::new(Arc::new(RwLock::new(
        crate::note_store::AnyNoteStore::File(FileNoteStore::new(root)),
    )))
}

/// Build an in-memory notes session as a runtime-selected store.
pub fn shared_memory_notes() -> SharedNotesSession {
    use std::sync::Arc;
    use tokio::sync::RwLock;
    SharedNotesSession::new(Arc::new(RwLock::new(
        crate::note_store::AnyNoteStore::Memory(crate::note_store::InMemoryNoteStore::new()),
    )))
}

// Capability groups --------------------------------------------------------------------------

/// A capability group a frontend shell may declare (see
/// `docs/frontend_backend_traits.md` sections 7.3 and 8.1). A group is
/// supported only when every function in it is implemented. The [`Frontend`]
/// trait below consumes this roster; ids and labels mirror the frontend
/// capability matrix in `docs/feature_status.md` and are cross-checked
/// against it by the contract doc tests.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum FrontendFeature {
    Grid,
    CellEditing,
    TableManagement,
    ColumnSchema,
    ColumnEditor,
    Views,
    TableTags,
    Csv,
    CommandPalette,
    NotesBrowse,
    NotesEdit,
    NotesSearch,
    Clipboard,
    FileDialog,
    TaskSpawn,
    Quit,
    /// Render and expand the workspace node tree.
    WorkspaceTree,
    /// Create, rename, move and delete workspace nodes.
    NodeCrud,
    /// Show and edit links between nodes.
    NodeLinks,
    /// Render image/PDF file attachments.
    AttachmentPreview,
}

impl FrontendFeature {
    /// Stable id used by docs, probes and panic messages.
    pub fn id(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::CellEditing => "cell-editing",
            Self::TableManagement => "table-management",
            Self::ColumnSchema => "column-schema",
            Self::ColumnEditor => "column-editor",
            Self::Views => "views",
            Self::TableTags => "table-tags",
            Self::Csv => "csv",
            Self::CommandPalette => "command-palette",
            Self::NotesBrowse => "notes-browse",
            Self::NotesEdit => "notes-edit",
            Self::NotesSearch => "notes-search",
            Self::Clipboard => "clipboard",
            Self::FileDialog => "file-dialog",
            Self::TaskSpawn => "task-spawn",
            Self::Quit => "quit",
            Self::WorkspaceTree => "workspace-tree",
            Self::NodeCrud => "node-crud",
            Self::NodeLinks => "node-links",
            Self::AttachmentPreview => "attachment-preview",
        }
    }

    /// Human label matching the feature-status frontend capability matrix row.
    pub fn label(self) -> &'static str {
        match self {
            Self::Grid => "Grid rendering and selection",
            Self::CellEditing => "Cell editing, validation, commit/cancel",
            Self::TableManagement => "Multi-table list/create/rename/delete",
            Self::ColumnSchema => "Column schema inference and manual override",
            Self::ColumnEditor => "Column editor (rename + type)",
            Self::Views => "Display sort and filters",
            Self::TableTags => "Table tag filter",
            Self::Csv => "CSV import/export",
            Self::CommandPalette => "Command palette",
            Self::NotesBrowse => "Notes browsing, links and backlinks",
            Self::NotesEdit => "Notes editing and Markdown rendering",
            Self::NotesSearch => "Notes quick switch and full-text search",
            Self::Clipboard => "Clipboard",
            Self::FileDialog => "Native file dialog",
            Self::TaskSpawn => "Async task spawning",
            Self::Quit => "Quit",
            Self::WorkspaceTree => "Workspace file tree",
            Self::NodeCrud => "Node create/rename/delete/move",
            Self::NodeLinks => "Node links and backlinks",
            Self::AttachmentPreview => "Attachment preview (image/PDF)",
        }
    }

    /// Every variant, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Grid,
        Self::CellEditing,
        Self::TableManagement,
        Self::ColumnSchema,
        Self::ColumnEditor,
        Self::Views,
        Self::TableTags,
        Self::Csv,
        Self::CommandPalette,
        Self::NotesBrowse,
        Self::NotesEdit,
        Self::NotesSearch,
        Self::Clipboard,
        Self::FileDialog,
        Self::TaskSpawn,
        Self::Quit,
        Self::WorkspaceTree,
        Self::NodeCrud,
        Self::NodeLinks,
        Self::AttachmentPreview,
    ];
}

/// Capability declaration for a frontend shell (contract D3, D8, D13).
///
/// This trait is deliberately declaration-only in Phase 1b: shells own their
/// event loops and rendering, and the trait states what a shell can do so
/// shared helpers, tests, and the Phase 2 probe harness can check parity.
/// The per-group render/spawn/dialog methods sketched in
/// `docs/frontend_backend_traits.md` section 7.3 are deferred until a real
/// sync seam exists in at least two shells; groups are declared through
/// [`Frontend::supported_features`] in the meantime (see
/// `docs/contract_plan.md` Phase 1b).
pub trait Frontend {
    /// Stable shell name used in panic messages (e.g. `"cli"`).
    fn name(&self) -> &'static str;

    /// Capability groups this shell implements. Exact, not aspirational;
    /// cross-checked against the frontend capability matrix in
    /// `docs/feature_status.md`.
    fn supported_features(&self) -> &'static [FrontendFeature];

    /// Whether this shell lists `feature` in
    /// [`Frontend::supported_features`].
    fn supports(&self, feature: FrontendFeature) -> bool {
        self.supported_features().contains(&feature)
    }

    /// Panics with the standard `todo!` message when `feature` is not
    /// supported by this shell. For shared helpers that cannot proceed
    /// without the capability; callers should normally gate on
    /// [`Frontend::supports`] first.
    fn require(&self, feature: FrontendFeature) {
        if !self.supports(feature) {
            todo!("feat: {} not implemented for {}", feature.id(), self.name());
        }
    }
}
