use crate::note::{NoteId, NoteSummary};
use crate::note_store::{FileNoteStore, InMemoryNoteStore, NoteStore};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock should be after epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("sheetah-{name}-{}-{nanos}", std::process::id()))
}

#[tokio::test]
async fn stores_and_lists_notes_by_normalized_id() {
    let mut store = InMemoryNoteStore::new();
    let source = "---\ntitle: Meeting Notes\n---\n\nHello.\n";

    let saved = store
        .put_note(NoteId::new("Meeting Notes").unwrap(), source.to_owned())
        .await
        .expect("note should be stored");

    assert_eq!(saved.id.as_str(), "meeting-notes");
    assert_eq!(
        store.list_notes().await.unwrap(),
        vec![NoteSummary {
            id: saved.id.clone(),
            title: "Meeting Notes".to_owned(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }]
    );

    let loaded = store
        .get_note(&NoteId::new("MEETING-NOTES").unwrap())
        .await
        .expect("note should be found");
    assert_eq!(loaded.body, "Hello.\n");
}

#[tokio::test]
async fn file_store_round_trips_markdown_and_backlinks() {
    let root = temp_dir("notes");
    let trip = NoteId::new("Trip").unwrap();
    let packing = NoteId::new("Packing").unwrap();
    let mut store = FileNoteStore::new(root.clone());

    store
        .put_note(
            trip.clone(),
            "---\ntitle: Trip\n---\n\nPacking list.\n".to_owned(),
        )
        .await
        .expect("trip should be stored");
    store
        .put_note(
            packing.clone(),
            "---\ntitle: Packing\n---\n\nSee [[Trip]] and ![[map.png]].\n".to_owned(),
        )
        .await
        .expect("packing should be stored");

    assert!(root.join("trip.md").exists());
    assert_eq!(
        store.list_notes().await.unwrap(),
        vec![
            NoteSummary {
                id: packing.clone(),
                title: "Packing".to_owned(),
                tags: Vec::new(),
                aliases: Vec::new(),
            },
            NoteSummary {
                id: trip.clone(),
                title: "Trip".to_owned(),
                tags: Vec::new(),
                aliases: Vec::new(),
            },
        ]
    );
    assert_eq!(store.get_note(&trip).await.unwrap().body, "Packing list.\n");
    assert_eq!(
        store.backlinks(&trip).await.unwrap(),
        vec![NoteSummary {
            id: packing,
            title: "Packing".to_owned(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }]
    );

    store.remove_note(&trip).await.expect("trip should remove");
    assert!(!root.join("trip.md").exists());

    tokio::fs::remove_dir_all(root)
        .await
        .expect("temp directory should clean up");
}

#[tokio::test]
async fn file_store_resolves_ids_and_aliases() {
    let root = temp_dir("notes-resolve");
    let mut store = FileNoteStore::new(root.clone());
    store
        .put_note(
            NoteId::new("Weekend Away").unwrap(),
            "---\ntitle: Weekend Away\naliases: [Trip, Getaway]\n---\n\nBody.\n".to_owned(),
        )
        .await
        .unwrap();

    assert_eq!(
        store.resolve_link("weekend-away").await.unwrap(),
        Some(NoteId::new("Weekend Away").unwrap())
    );
    assert_eq!(
        store.resolve_link("trip").await.unwrap(),
        Some(NoteId::new("Weekend Away").unwrap())
    );
    assert_eq!(
        store.resolve_link("getaway").await.unwrap(),
        Some(NoteId::new("Weekend Away").unwrap())
    );
    assert_eq!(store.resolve_link("missing").await.unwrap(), None);

    store
        .put_note(
            NoteId::new("Packing").unwrap(),
            "---\ntitle: Packing\n---\n\nSee [[Trip]].\n".to_owned(),
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .backlinks(&NoteId::new("Weekend Away").unwrap())
            .await
            .unwrap(),
        vec![NoteSummary {
            id: NoteId::new("Packing").unwrap(),
            title: "Packing".to_owned(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }]
    );

    tokio::fs::remove_dir_all(root)
        .await
        .expect("temp directory should clean up");
}

#[tokio::test]
async fn media_root_is_the_file_store_root_only() {
    let root = PathBuf::from("vault");
    assert_eq!(FileNoteStore::new(root.clone()).media_root(), Some(root));
    assert_eq!(InMemoryNoteStore::new().media_root(), None);
}

#[tokio::test]
async fn session_writes_invalidate_cached_parsed_notes() {
    let root = temp_dir("session-cache-invalidation");
    let _ = tokio::fs::remove_dir_all(&root).await;
    let mut store = FileNoteStore::new(root.clone());
    let id = NoteId::new("Cached").unwrap();

    store
        .put_note(id.clone(), "---\ntitle: Before\n---\n\nbody".to_owned())
        .await
        .unwrap();
    let first = store.list_notes().await.unwrap();
    assert_eq!(first[0].title, "Before");

    store
        .put_note(id.clone(), "---\ntitle: After\n---\n\nbody".to_owned())
        .await
        .unwrap();
    let second = store.list_notes().await.unwrap();
    assert_eq!(second[0].title, "After");

    store.remove_note(&id).await.unwrap();
    assert!(store.list_notes().await.unwrap().is_empty());

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn cached_notes_reload_when_markdown_files_change_outside_the_store() {
    let root = temp_dir("external-cache-invalidation");
    let _ = tokio::fs::remove_dir_all(&root).await;
    tokio::fs::create_dir_all(&root).await.unwrap();
    let path = root.join("external.md");
    tokio::fs::write(&path, "---\ntitle: AlphaX\n---\n\nbody")
        .await
        .unwrap();

    let store = FileNoteStore::new(root.clone());
    let first = store.list_notes().await.unwrap();
    assert_eq!(first[0].title, "AlphaX");

    tokio::fs::write(&path, "---\ntitle: BravoX\n---\n\nbody")
        .await
        .unwrap();
    let second = store.list_notes().await.unwrap();
    assert_eq!(second[0].title, "BravoX");

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn get_note_does_not_fail_on_an_invalid_unrelated_markdown_file() {
    let root = temp_dir("get-note-unrelated-invalid");
    let _ = tokio::fs::remove_dir_all(&root).await;
    tokio::fs::create_dir_all(&root).await.unwrap();
    let target = root.join("target.md");
    tokio::fs::write(&target, "---\ntitle: Target\n---\n\nbody")
        .await
        .unwrap();
    tokio::fs::write(root.join("unrelated.md"), "---\ntitle: [\n---\n")
        .await
        .unwrap();

    let store = FileNoteStore::new(root.clone());
    let note = store
        .get_note(&NoteId::new("Target").unwrap())
        .await
        .expect("unrelated invalid note should not matter");
    assert_eq!(note.summary().title, "Target");

    let _ = tokio::fs::remove_dir_all(root).await;
}

