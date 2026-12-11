//! Coordinates the spreadsheet, notes and workspace-tree sessions.
//!
//! Frontends dispatch one [`Command`] vocabulary here. Tree commands mutate the shared tree and
//! queue their [`TreeDelta`]s for the UI; everything else is delegated to
//! [`SpreadsheetSession`]. Notes commands are not unified yet, so the notes session is exposed
//! directly until its keymap moves into the model.

#![allow(dead_code)] // WorkspaceSession is in place ahead of the shell migration slices.
use crate::command::{Command, CommandOutcome};
use crate::error::Result;
use crate::note_store::NoteStore;
use crate::notes_session::NotesSession;
use crate::session::SpreadsheetSession;
use crate::tree::{TreeDelta, WorkspaceTree};

pub struct WorkspaceSession<N: NoteStore> {
    spreadsheet: SpreadsheetSession,
    notes: NotesSession<N>,
    tree: WorkspaceTree,
    pending_tree_deltas: Vec<TreeDelta>,
}

impl<N: NoteStore> WorkspaceSession<N> {
    pub fn new(spreadsheet: SpreadsheetSession, notes: NotesSession<N>) -> Self {
        Self {
            spreadsheet,
            notes,
            tree: WorkspaceTree::new(),
            pending_tree_deltas: Vec::new(),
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

    /// Tree deltas produced since the last call, oldest first. A UI drains these and applies
    /// them to its cached view.
    pub fn take_tree_deltas(&mut self) -> Vec<TreeDelta> {
        std::mem::take(&mut self.pending_tree_deltas)
    }

    /// Run one command: tree commands against the tree, everything else against the
    /// spreadsheet session.
    pub async fn dispatch(&mut self, command: Command) -> Result<CommandOutcome> {
        match command {
            Command::Tree(tree_command) => {
                self.pending_tree_deltas
                    .push(tree_command.apply(&mut self.tree)?);
                Ok(CommandOutcome::Continue)
            }
            other => self.spreadsheet.dispatch(other).await,
        }
    }
}
