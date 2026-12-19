//! Coordinates the spreadsheet, notes and workspace-tree sessions.
//!
//! Frontends dispatch one [`Command`] vocabulary here. Tree commands mutate the shared tree and
//! queue their [`TreeDelta`]s for the UI; everything else is delegated to
//! [`SpreadsheetSession`]. Notes commands dispatch through [`Self::dispatch_note`].
use crate::backend::{Backend, TableSummary};
use crate::command::{Command, CommandOutcome};
use crate::error::Result;
use crate::note_store::NoteStore;
use crate::notes_command::NotesCommand;
use crate::notes_session::NotesSession;
use crate::session::SpreadsheetSession;
use crate::tree::{TreeDelta, TreePersistence, WorkspaceTree};
use crate::workspace::Workspace;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::RwLock;

pub struct WorkspaceSession<N: NoteStore> {
    spreadsheet: SpreadsheetSession,
    notes: NotesSession<N>,
    tree: WorkspaceTree,
    pending_tree_deltas: Vec<TreeDelta>,
    /// Reserved-table persistence for the tree, when the platform backs the
    /// workspace with a [`Backend`]. `None` keeps the tree in memory.
    tree_store: Option<TreePersistence>,
}

impl<N: NoteStore> WorkspaceSession<N> {
    pub fn new(spreadsheet: SpreadsheetSession, notes: NotesSession<N>) -> Self {
        Self {
            spreadsheet,
            notes,
            tree: WorkspaceTree::new(),
            pending_tree_deltas: Vec::new(),
            tree_store: None,
        }
    }

    /// A session whose tree structure (directories, files, links) persists in
    /// the given backend's reserved tables, surviving relaunches. The
    /// caller owns the backend handle, the same one the spreadsheet uses.
    pub fn persisted(
        spreadsheet: SpreadsheetSession,
        notes: NotesSession<N>,
        backend: Arc<RwLock<dyn Backend>>,
    ) -> Self {
        Self::new(spreadsheet, notes).with_persistence(backend)
    }

    /// Attach reserved-table persistence for the tree structure.
    pub fn with_persistence(mut self, backend: Arc<RwLock<dyn Backend>>) -> Self {
        self.tree_store = Some(TreePersistence::new(backend));
        self
    }

    /// Attach or replace reserved-table persistence for the tree structure.
    pub fn set_persistence(&mut self, backend: Arc<RwLock<dyn Backend>>) {
        self.tree_store = Some(TreePersistence::new(backend));
    }

    /// Load the persisted tree structure and resume id allocation above
    /// every persisted id. Rows whose parent or link endpoints are missing
    /// (a hand edit, or a table/note a not-yet-synced session will attach
    /// later) are skipped and returned as warnings; the tree still loads.
    pub async fn open_tree(&mut self) -> Result<Vec<String>> {
        match &self.tree_store {
            Some(store) => store.load(&mut self.tree).await,
            None => Ok(Vec::new()),
        }
    }

    pub fn spreadsheet(&self) -> &SpreadsheetSession {
        &self.spreadsheet
    }

    pub fn notes(&self) -> &NotesSession<N> {
        &self.notes
    }

    pub fn tree(&self) -> &WorkspaceTree {
        &self.tree
    }

    pub fn tree_mut(&mut self) -> &mut WorkspaceTree {
        &mut self.tree
    }

    pub fn replace_notes(&mut self, notes: NotesSession<N>) {
        self.notes = notes;
    }

    /// Replace the in-memory tree (used when switching workspace). Deltas are not queued.
    pub fn reset_tree(&mut self) {
        self.tree = WorkspaceTree::new();
        self.pending_tree_deltas.clear();
    }

    /// Tree deltas produced since the last call, oldest first. A UI drains these and applies
    /// them to its cached view.
    pub fn take_tree_deltas(&mut self) -> Vec<TreeDelta> {
        std::mem::take(&mut self.pending_tree_deltas)
    }

    /// Reconcile the local backend's tables into the tree and queue the delta for the UI.
    pub fn sync_tables(&mut self, backend: &str, tables: &[TableSummary]) -> Result<()> {
        let delta = self.tree.sync_tables(backend, tables)?;
        self.push_delta(delta);
        Ok(())
    }

    /// Reconcile one note vault into the tree and queue the delta for the UI.
    pub fn sync_notes(&mut self, vault: &str) -> Result<()> {
        let notes = self.notes.state().notes;
        let delta = self.tree.sync_note_summaries(vault, &notes)?;
        self.push_delta(delta);
        Ok(())
    }

    /// Reconcile all workspace backends/tables into the tree and queue the delta for the UI.
    pub async fn sync_workspace(&mut self, workspace: &Workspace) -> Result<()> {
        let delta = self.tree.sync_workspace(workspace).await?;
        self.push_delta(delta);
        Ok(())
    }

    fn push_delta(&mut self, delta: TreeDelta) {
        if !delta.events.is_empty() {
            self.pending_tree_deltas.push(delta);
        }
    }

    /// Run one command: tree commands against the tree, everything else against the
    /// spreadsheet session.
    pub async fn dispatch(&mut self, command: Command) -> Result<CommandOutcome> {
        match command {
            Command::Tree(tree_command) => {
                self.pending_tree_deltas
                    .push(tree_command.apply(&mut self.tree)?);
                // Write-through: storage and memory cannot drift apart.
                if let Some(store) = &self.tree_store {
                    store.save(&self.tree).await?;
                }
                Ok(CommandOutcome::Continue)
            }
            other => self.spreadsheet.dispatch(other).await,
        }
    }

    /// Run a notes command through the notes session.
    pub async fn dispatch_note(&self, command: NotesCommand) -> Result<()> {
        self.notes.dispatch(command).await
    }

    /// Switch to the workspace rooted at `dir`: switches the spreadsheet
    /// session (flushes the old backend, loads the new workspace config and
    /// opens its first backend), installs `notes` as the notes session for the
    /// new vault, and resets the in-memory tree (callers reload/sync it for the
    /// new backend). This is the single coordination point for a workspace
    /// switch; frontends handle only shell-local follow-up (watchers, settings
    /// persistence, UI refresh).
    pub async fn switch_workspace(&mut self, dir: &Path, notes: NotesSession<N>) -> Result<()> {
        self.spreadsheet.switch_workspace(dir).await?;
        self.rebind_notes(notes);
        Ok(())
    }

    /// Replace the notes session and reset the in-memory tree. Used when the
    /// spreadsheet session already switched workspace and the frontend needs to
    /// rebind the notes store and tree to the new workspace.
    pub fn rebind_notes(&mut self, notes: NotesSession<N>) {
        self.notes = notes;
        self.reset_tree();
    }
}
