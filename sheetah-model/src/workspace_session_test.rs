//! Tests for command dispatch across the workspace tree and spreadsheet sessions.

use crate::backend::BackendOptions;
use crate::backends::in_memory::InMemoryBackend;
use crate::command::{Command, CommandOutcome};
use crate::note_store::InMemoryNoteStore;
use crate::notes_session::NotesSession;
use crate::session::SpreadsheetSession;
use crate::tree::{NodeId, TreeCommand};
use crate::workspace_session::WorkspaceSession;
use std::sync::Arc;
use tokio::sync::RwLock;

async fn workspace() -> WorkspaceSession<InMemoryBackend, InMemoryNoteStore> {
    let backend = Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: "memory".into(),
    })));
    let spreadsheet = SpreadsheetSession::opened(backend)
        .await
        .expect("open spreadsheet session");
    let notes = NotesSession::new(Arc::new(RwLock::new(InMemoryNoteStore::new())));
    WorkspaceSession::new(spreadsheet, notes)
}

#[tokio::test]
async fn tree_commands_are_dispatched_and_queued() {
    let mut session = workspace().await;
    let outcome = session
        .dispatch(Command::Tree(TreeCommand::AddBackend {
            name: "Finance".to_string(),
        }))
        .await
        .expect("dispatch tree command");
    assert_eq!(outcome, CommandOutcome::Continue);
    assert_eq!(
        session.tree().roots(),
        vec![NodeId::Backend("Finance".to_string())]
    );

    let deltas = session.take_tree_deltas();
    assert_eq!(deltas.len(), 1);
    assert!(session.take_tree_deltas().is_empty());
}

#[tokio::test]
async fn other_commands_reach_the_spreadsheet_session() {
    let mut session = workspace().await;
    let rows = session.spreadsheet().state().cells.len();
    session.dispatch(Command::AddRow).await.expect("dispatch");
    assert_eq!(session.spreadsheet().state().cells.len(), rows + 1);
}

#[tokio::test]
async fn the_spreadsheet_session_rejects_tree_commands() {
    let session = workspace().await;
    let error = session
        .spreadsheet()
        .dispatch(Command::Tree(TreeCommand::AddBackend {
            name: "Other".to_string(),
        }))
        .await;
    assert!(error.is_err(), "tree commands belong to WorkspaceSession");
}
