//! Tests for command dispatch across the workspace tree and spreadsheet sessions.

use crate::backend::{Backend, BackendOptions};
use crate::backends::in_memory::InMemoryBackend;
use crate::command::{Command, CommandOutcome};
use crate::note_store::InMemoryNoteStore;
use crate::notes_session::NotesSession;
use crate::session::SpreadsheetSession;
use crate::tree::{NodeId, TreeCommand};
use crate::workspace_session::WorkspaceSession;
use std::sync::Arc;
use tokio::sync::RwLock;

async fn workspace() -> WorkspaceSession<InMemoryNoteStore> {
    let backend = Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
        name: "test".to_string(),
        version: "0".to_string(),
        relative_path: "memory".into(),
        connection: None,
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

#[tokio::test]
async fn tree_structure_persists_across_a_relaunch() {
    let handle: Arc<RwLock<dyn Backend>> =
        Arc::new(RwLock::new(InMemoryBackend::new(BackendOptions {
            name: "persisted".to_string(),
            version: "0".to_string(),
            relative_path: "memory".into(),
            connection: None,
        })));
    let notes = || NotesSession::new(Arc::new(RwLock::new(InMemoryNoteStore::new())));

    let directory_id;
    {
        let spreadsheet = SpreadsheetSession::opened(Arc::clone(&handle))
            .await
            .expect("open spreadsheet");
        let mut session = WorkspaceSession::persisted(spreadsheet, notes(), Arc::clone(&handle));
        assert!(
            session.open_tree().await.expect("open tree").is_empty(),
            "a fresh backend has no rows"
        );
        session
            .dispatch(Command::Tree(TreeCommand::AddBackend {
                name: "Finance".to_string(),
            }))
            .await
            .expect("add backend");
        session
            .dispatch(Command::Tree(TreeCommand::CreateDirectory {
                parent: NodeId::Backend("Finance".to_string()),
                name: "2026".to_string(),
            }))
            .await
            .expect("create directory");
        let _ = session.take_tree_deltas();
        directory_id = session
            .tree()
            .roots()
            .first()
            .and_then(|root| session.tree().children(root).first().cloned())
            .expect("directory under the backend root");
    }

    // A relaunch: same backend, brand-new session.
    let spreadsheet = SpreadsheetSession::opened(Arc::clone(&handle))
        .await
        .expect("reopen spreadsheet");
    let mut relaunched = WorkspaceSession::persisted(spreadsheet, notes(), Arc::clone(&handle));
    assert!(
        relaunched.open_tree().await.expect("open tree").is_empty(),
        "the directory and its root are restored silently; there is nothing dangling"
    );
    let root = relaunched
        .tree()
        .roots()
        .into_iter()
        .find(|node| matches!(node, NodeId::Backend(name) if name == "Finance"))
        .expect("backend root restored");
    let restored = relaunched.tree().children(&root).first().cloned();
    assert_eq!(
        restored.as_ref(),
        Some(&directory_id),
        "ids keep their meaning"
    );
    assert_eq!(
        relaunched
            .tree()
            .node(&directory_id)
            .map(|node| node.name.as_str()),
        Some("2026")
    );
}

#[tokio::test]
async fn sync_tables_and_notes_queue_deltas() {
    let mut session = workspace().await;
    session
        .notes()
        .create_note("Inbox", "# Inbox\n")
        .await
        .expect("create note");
    session.sync_notes("vault").expect("sync notes");
    let deltas = session.take_tree_deltas();
    assert_eq!(deltas.len(), 1);
    assert!(
        session
            .tree()
            .roots()
            .iter()
            .any(|n| matches!(n, NodeId::Vault(v) if v == "vault"))
    );

    let tables = session.spreadsheet().state().tables.clone();
    session.sync_tables("local", &tables).expect("sync tables");
    let deltas = session.take_tree_deltas();
    assert_eq!(deltas.len(), 1);
    assert!(
        session
            .tree()
            .roots()
            .iter()
            .any(|n| matches!(n, NodeId::Backend(v) if v == "local"))
    );
}

#[tokio::test]
async fn dispatch_note_routes_through_workspace_session() {
    let session = workspace().await;
    session
        .dispatch_note(crate::notes_command::NotesCommand::NewNote)
        .await
        .expect("dispatch note");
    assert_eq!(session.notes().state().notes.len(), 1);
}

#[tokio::test]
async fn rebind_notes_replaces_store_and_resets_tree() {
    let mut session = workspace().await;
    session
        .dispatch(Command::Tree(TreeCommand::AddBackend {
            name: "Finance".to_string(),
        }))
        .await
        .expect("dispatch tree command");
    assert!(!session.tree().roots().is_empty());
    session.rebind_notes(NotesSession::new(Arc::new(RwLock::new(
        InMemoryNoteStore::new(),
    ))));
    assert!(session.tree().roots().is_empty());
    assert!(session.notes().state().notes.is_empty());
}

#[tokio::test]
async fn random_file_command_sets_pending_tree_selection() {
    let mut session = workspace().await;
    session
        .dispatch(Command::Tree(TreeCommand::AddBackend {
            name: "local".to_string(),
        }))
        .await
        .expect("add backend");
    let backend = NodeId::Backend("local".to_string());
    session
        .dispatch(Command::Tree(TreeCommand::AttachFile {
            parent: backend.clone(),
            name: "a.csv".to_string(),
            kind: crate::tree::FileKind::Csv,
            content: crate::tree::ContentRef::File("a.csv".into()),
        }))
        .await
        .expect("attach file");
    let files = session.tree().file_node_candidates();
    assert_eq!(files.len(), 1);
    let only = files[0].clone();

    session
        .dispatch(Command::RandomFile {
            exclude: vec![only.clone()],
        })
        .await
        .expect("random file excluded");
    assert_eq!(session.take_pending_tree_selection(), None);

    session
        .dispatch(Command::RandomFile {
            exclude: Vec::new(),
        })
        .await
        .expect("random file");
    assert_eq!(session.take_pending_tree_selection(), Some(only.clone()));
    assert_eq!(session.take_pending_tree_selection(), None);
}
