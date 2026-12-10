//! Tests for the frontend contract facade.

use crate::frontend;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(label: &str) -> std::path::PathBuf {
    let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "sheetah-frontend-{label}-{}-{id}",
        std::process::id()
    ))
}

#[test]
#[cfg(feature = "backend-sqlite")]
fn local_session_starts_unopened() {
    let session = frontend::local();
    assert_eq!(session.state().status, "loading");
    assert!(session.state().tables.is_empty());
}

#[test]
fn local_notes_session_starts_empty() {
    let session = frontend::local_notes(temp_dir("notes"));
    let state = session.state();
    assert!(state.notes.is_empty());
    assert_eq!(state.status, "loading");
}

#[test]
fn memory_notes_session_starts_empty() {
    let session = frontend::memory_notes();
    let state = session.state();
    assert!(state.notes.is_empty());
    assert_eq!(state.status, "loading");
}

#[tokio::test]
#[cfg(feature = "backend-memory")]
async fn memory_session_opens_without_naming_a_backend() {
    let session = frontend::memory();
    session.open().await.expect("open memory session");
    let state = session.state();
    assert_eq!(state.tables.len(), 1);
    assert_eq!(state.active_table_name(), "Sheet1");
    assert_eq!(frontend::spreadsheet_column_name(0), "A");
    assert_eq!(frontend::spreadsheet_column_name(26), "AA");
}

#[tokio::test]
#[cfg(feature = "backend-sqlite")]
async fn opens_and_drives_a_local_database_at_a_path() {
    let directory = temp_dir("db");
    std::fs::create_dir_all(&directory).expect("create temp directory");
    let path = directory.join("sheetah.sqlite");

    let session = frontend::open_local_at(&path)
        .await
        .expect("open local session");
    let state = session.state();
    assert_eq!(state.tables.len(), 1);
    assert_eq!(state.active_table_name(), "Sheet1");
    assert_eq!(state.cells.len(), 4);

    session
        .dispatch(crate::command::Command::AddRow)
        .await
        .expect("dispatch through the local session alias");
    assert_eq!(session.state().cells.len(), 5);

    drop(session);
    std::fs::remove_dir_all(&directory).ok();
}
