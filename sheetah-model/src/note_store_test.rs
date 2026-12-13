use crate::note::{NoteId, NoteSummary, NoteUid, parse_note};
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

/// Deterministic identity for fixtures: the same name always yields the same uid, so seeded
/// notes and assertions about them construct equal ids.
fn note_id(name: &str) -> NoteId {
    let mut hash: u128 = 0xcbf2_9ce4_8422_2325;
    let slug = name.trim().to_lowercase();

    let slug = slug.strip_suffix(".md").unwrap_or(&slug).replace(' ', "-");

    for byte in slug.bytes() {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    NoteId::new(NoteUid::from_u128(hash | 1), name).expect("test note name should be valid")
}

#[tokio::test]
async fn stores_and_lists_notes_by_normalized_id() {
    let mut store = InMemoryNoteStore::new();
    let source = "---\ntitle: Meeting Notes\n---\n\nHello.\n";

    let saved = store
        .put_note(&note_id("Meeting Notes"), source.to_owned())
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
        .get_note(&note_id("MEETING-NOTES").uid)
        .await
        .expect("note should be found");
    assert_eq!(loaded.body, "Hello.\n");
}

#[tokio::test]
async fn file_store_round_trips_markdown_and_backlinks() {
    let root = temp_dir("notes");
    let trip = note_id("Trip");
    let packing = note_id("Packing");
    let mut store = FileNoteStore::new(root.clone());

    store
        .put_note(&trip, "---\ntitle: Trip\n---\n\nPacking list.\n".to_owned())
        .await
        .expect("trip should be stored");
    store
        .put_note(
            &packing,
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
    assert_eq!(
        store.get_note(&trip.uid).await.unwrap().body,
        "Packing list.\n"
    );
    assert_eq!(
        store.backlinks(&trip.uid).await.unwrap(),
        vec![NoteSummary {
            id: packing,
            title: "Packing".to_owned(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }]
    );

    store
        .remove_note(&trip.uid)
        .await
        .expect("trip should remove");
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
            &note_id("Weekend Away"),
            "---\ntitle: Weekend Away\naliases: [Trip, Getaway]\n---\n\nBody.\n".to_owned(),
        )
        .await
        .unwrap();

    assert_eq!(
        store.resolve_link("weekend-away").await.unwrap(),
        Some(note_id("Weekend Away"))
    );
    assert_eq!(
        store.resolve_link("trip").await.unwrap(),
        Some(note_id("Weekend Away"))
    );
    assert_eq!(
        store.resolve_link("getaway").await.unwrap(),
        Some(note_id("Weekend Away"))
    );
    assert_eq!(store.resolve_link("missing").await.unwrap(), None);

    store
        .put_note(
            &note_id("Packing"),
            "---\ntitle: Packing\n---\n\nSee [[Trip]].\n".to_owned(),
        )
        .await
        .unwrap();
    assert_eq!(
        store.backlinks(&note_id("Weekend Away").uid).await.unwrap(),
        vec![NoteSummary {
            id: note_id("Packing"),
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
    let id = note_id("Cached");

    store
        .put_note(&id, "---\ntitle: Before\n---\n\nbody".to_owned())
        .await
        .unwrap();
    let first = store.list_notes().await.unwrap();
    assert_eq!(first[0].title, "Before");

    store
        .put_note(&id, "---\ntitle: After\n---\n\nbody".to_owned())
        .await
        .unwrap();
    let second = store.list_notes().await.unwrap();
    assert_eq!(second[0].title, "After");

    store.remove_note(&id.uid).await.unwrap();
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
    let uid = note_id("Target").uid;
    tokio::fs::write(
        &target,
        format!("---\nuid: {uid}\ntitle: Target\n---\n\nbody"),
    )
    .await
    .unwrap();
    tokio::fs::write(root.join("unrelated.md"), "---\ntitle: [\n---\n")
        .await
        .unwrap();

    let store = FileNoteStore::new(root.clone());
    let note = store
        .get_note(&uid)
        .await
        .expect("unrelated invalid note should not matter");
    assert_eq!(note.summary().title, "Target");

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn file_store_adopts_a_missing_uid_on_first_scan() {
    let root = temp_dir("uid-adoption");
    let _ = tokio::fs::remove_dir_all(&root).await;
    tokio::fs::create_dir_all(&root).await.unwrap();
    let path = root.join("legacy.md");
    tokio::fs::write(&path, "---\ntitle: Legacy\n---\n\nOld note.\n")
        .await
        .unwrap();

    let store = FileNoteStore::new(root.clone());
    let first = store.list_notes().await.unwrap();
    assert_eq!(first.len(), 1);
    let adopted = first[0].id.uid;

    // The uid is written back to the file's frontmatter...
    let on_disk = tokio::fs::read_to_string(&path).await.unwrap();
    assert!(on_disk.contains(&format!("uid: {adopted}")));
    assert_eq!(
        parse_note("legacy", &on_disk).unwrap().frontmatter.uid,
        Some(adopted)
    );

    // ...and is stable across scans and loads.
    assert_eq!(store.list_notes().await.unwrap()[0].id.uid, adopted);
    assert_eq!(store.get_note(&adopted).await.unwrap().id.uid, adopted);

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn file_store_reassigns_duplicate_uids_keeping_the_earliest_created_file() {
    let root = temp_dir("uid-duplicates");
    let _ = tokio::fs::remove_dir_all(&root).await;
    tokio::fs::create_dir_all(&root).await.unwrap();
    let shared = NoteUid::parse("11111111-2222-3333-4444-555555555555").unwrap();
    // Alpha is created first (the original); beta is a later copy carrying the same uid.
    tokio::fs::write(
        root.join("alpha.md"),
        format!("---\nuid: {shared}\ntitle: Alpha\n---\n\nOriginal.\n"),
    )
    .await
    .unwrap();
    tokio::fs::write(
        root.join("beta.md"),
        format!("---\nuid: {shared}\ntitle: Beta\n---\n\nCopy.\n"),
    )
    .await
    .unwrap();

    let store = FileNoteStore::new(root.clone());
    let notes = store.list_notes().await.unwrap();
    let by_name = |name: &str| {
        notes
            .iter()
            .find(|note| note.id.as_str() == name)
            .map(|note| note.id.clone())
            .expect("note should list")
    };

    assert_eq!(
        by_name("alpha").uid,
        shared,
        "earliest-created file keeps the uid"
    );
    let copy_uid = by_name("beta").uid;
    assert_ne!(copy_uid, shared, "the copy receives a fresh uid");

    let beta_on_disk = tokio::fs::read_to_string(root.join("beta.md"))
        .await
        .unwrap();
    assert!(beta_on_disk.contains(&format!("uid: {copy_uid}")));
    let alpha_on_disk = tokio::fs::read_to_string(root.join("alpha.md"))
        .await
        .unwrap();
    assert!(alpha_on_disk.contains(&format!("uid: {shared}")));

    let report = store.identity_report();
    assert!(
        report
            .iter()
            .any(|line| line.contains("duplicate") && line.contains("beta")),
        "scan should report the duplicate, got: {report:?}"
    );

    // Both notes stay addressable by their (now distinct) uids.
    assert_eq!(store.get_note(&shared).await.unwrap().id.as_str(), "alpha");
    assert_eq!(store.get_note(&copy_uid).await.unwrap().id.as_str(), "beta");

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn resolve_link_prefers_a_uid_string_then_names_and_aliases() {
    let mut store = InMemoryNoteStore::new();
    let created = store
        .create_note(
            "Weekend Away",
            "---\ntitle: Weekend Away\naliases: [Trip]\n---\n\nBody.\n".to_owned(),
        )
        .await
        .unwrap();
    let uid = created.id.uid;

    assert_eq!(
        store.resolve_link(&uid.to_string()).await.unwrap(),
        Some(created.id.clone())
    );
    assert_eq!(
        store.resolve_link("trip").await.unwrap(),
        Some(created.id.clone())
    );
    assert_eq!(
        store
            .resolve_link("weekend-away")
            .await
            .unwrap()
            .unwrap()
            .uid,
        uid
    );
    assert_eq!(store.resolve_link("missing").await.unwrap(), None);
    assert_eq!(store.get_note(&uid).await.unwrap().id, created.id);
}

#[tokio::test]
async fn create_note_by_name_keeps_the_existing_uid() {
    let mut store = InMemoryNoteStore::new();
    let first = store
        .create_note("Trip", "---\ntitle: Trip\n---\n\nPlan.\n".to_owned())
        .await
        .unwrap();
    let uid = first.id.uid;

    let second = store
        .create_note(
            "trip",
            "---\ntitle: Trip\n---\n\nPlan.\nSecond version.\n".to_owned(),
        )
        .await
        .unwrap();

    assert_eq!(second.id.uid, uid, "the existing note's uid is kept");
    assert_eq!(
        store.get_note(&uid).await.unwrap().source,
        "---\ntitle: Trip\n---\n\nPlan.\nSecond version.\n"
    );
    assert_eq!(store.list_notes().await.unwrap().len(), 1);

    // A genuinely new name still gets a fresh uid.
    let third = store
        .create_note("Journey", "Body.\n".to_owned())
        .await
        .unwrap();
    assert_ne!(third.id.uid, uid);
}

#[tokio::test]
async fn file_store_create_note_by_name_keeps_the_existing_uid() {
    let root = temp_dir("create-by-name-uid");
    let _ = tokio::fs::remove_dir_all(&root).await;
    tokio::fs::create_dir_all(&root).await.unwrap();
    let mut store = FileNoteStore::new(root.clone());
    store
        .create_note("Trip", "---\ntitle: Trip\n---\n\nPlan.\n".to_owned())
        .await
        .unwrap();
    let uid = store.list_notes().await.unwrap()[0].id.uid;

    store
        .create_note(
            "trip",
            "---\ntitle: Trip\n---\n\nPlan.\nSecond version.\n".to_owned(),
        )
        .await
        .unwrap();

    assert_eq!(store.list_notes().await.unwrap().len(), 1);
    let note = store.get_note(&uid).await.unwrap();
    assert_eq!(note.id.uid, uid);
    assert!(note.source.contains("Second version."));
    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn file_store_own_writes_update_the_cache_in_place() {
    let root = temp_dir("own-write-cache");
    let _ = tokio::fs::remove_dir_all(&root).await;
    tokio::fs::create_dir_all(&root).await.unwrap();
    let mut store = FileNoteStore::new(root.clone());

    let alpha = note_id("Alpha");
    let beta = note_id("Beta");
    store
        .put_note(&alpha, "---\ntitle: Alpha\n---\n\nFirst.\n".to_owned())
        .await
        .unwrap();
    store
        .put_note(&beta, "---\ntitle: Beta\n---\n\nOther.\n".to_owned())
        .await
        .unwrap();
    // Populate the cache, then write through the store again: listings and
    // lookups must reflect the new content without a rescan.
    assert_eq!(store.list_notes().await.unwrap().len(), 2);

    store
        .put_note(&alpha, "---\ntitle: Alpha\n---\n\nUpdated.\n".to_owned())
        .await
        .unwrap();
    let loaded = store.get_note(&alpha.uid).await.unwrap();
    assert!(loaded.source.contains("Updated."));
    assert_eq!(
        store.resolve_link("alpha").await.unwrap().map(|id| id.uid),
        Some(alpha.uid)
    );

    // Renaming moves the file; the old name stops resolving.
    let renamed = NoteId::new(alpha.uid, "Alpha Renamed").unwrap();
    store
        .put_note(&renamed, "---\ntitle: Alpha\n---\n\nUpdated.\n".to_owned())
        .await
        .unwrap();
    assert!(!root.join("alpha.md").exists());
    assert!(root.join("alpha-renamed.md").exists());
    assert_eq!(store.resolve_link("alpha").await.unwrap(), None);
    assert_eq!(
        store
            .resolve_link("alpha-renamed")
            .await
            .unwrap()
            .map(|id| id.uid),
        Some(alpha.uid)
    );

    // Removal evicts the cache entry too.
    store.remove_note(&beta.uid).await.unwrap();
    let titles: Vec<String> = store
        .list_notes()
        .await
        .unwrap()
        .into_iter()
        .map(|summary| summary.title)
        .collect();
    assert_eq!(titles, ["Alpha"]);
    assert!(store.get_note(&beta.uid).await.is_err());
    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn file_store_put_under_taken_name_evicts_overwritten_note() {
    let root = temp_dir("own-write-takeover");
    let _ = tokio::fs::remove_dir_all(&root).await;
    tokio::fs::create_dir_all(&root).await.unwrap();
    let mut store = FileNoteStore::new(root.clone());

    let alpha = note_id("Same");
    let beta = note_id("Other");
    store
        .put_note(&alpha, "---\ntitle: Same\n---\n\nAlpha.\n".to_owned())
        .await
        .unwrap();
    store
        .put_note(&beta, "---\ntitle: Other\n---\n\nBeta.\n".to_owned())
        .await
        .unwrap();
    assert_eq!(store.list_notes().await.unwrap().len(), 2);

    // Beta saved under Alpha's name overwrites alpha's file: the cache must
    // not keep serving the overwritten note.
    let beta_named = NoteId::new(beta.uid, "Same").unwrap();
    store
        .put_note(
            &beta_named,
            "---\ntitle: Same\n---\n\nBeta wins.\n".to_owned(),
        )
        .await
        .unwrap();

    let listed = store.list_notes().await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id.uid, beta.uid);
    assert!(
        store
            .get_note(&beta.uid)
            .await
            .unwrap()
            .source
            .contains("Beta wins.")
    );
    assert!(store.get_note(&alpha.uid).await.is_err());
    let _ = tokio::fs::remove_dir_all(root).await;
}
