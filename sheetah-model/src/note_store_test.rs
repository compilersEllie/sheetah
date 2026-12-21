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

// ---------------------------------------------------------------------------
// BackendNoteStore: notes in a reserved table through the Backend trait
// (spec: docs/cross_surface_notes_tables.md §6.1).

mod backend_note_store {
    use crate::backend::{BackendOptions, TableSummary, user_tables};
    use crate::backends::in_memory::InMemoryBackend;
    use crate::note::{NoteId, NoteUid};
    use crate::note_store::{BackendNoteStore, NoteStore, RESERVED_NOTES_TABLE};

    use super::{note_id, temp_dir};
    use std::sync::Arc;
    use tokio::sync::RwLock;

    async fn memory_backend() -> Arc<RwLock<dyn crate::backend::Backend>> {
        let backend = InMemoryBackend::new(BackendOptions {
            name: "notes-test".to_string(),
            version: "0".to_string(),
            relative_path: "notes.sqlite".into(),
            connection: None,
        });
        let handle: Arc<RwLock<dyn crate::backend::Backend>> = Arc::new(RwLock::new(backend));
        handle.write().await.setup().await.expect("backend setup");
        handle
    }

    #[tokio::test]
    async fn migrate_copy_keeps_source_and_preserves_uids() {
        use crate::note_store::{AnyNoteStore, InMemoryNoteStore, MigrationMode, migrate_notes};
        let backend = memory_backend().await;
        let mut source = AnyNoteStore::Memory(InMemoryNoteStore::new());
        source
            .create_note("Inbox", "---\ntitle: Inbox\n---\n\nHello.\n".to_owned())
            .await
            .expect("create");
        let source_id = source.list_notes().await.expect("list")[0].id.clone();
        let mut target = AnyNoteStore::Backend(BackendNoteStore::new(Arc::clone(&backend)));
        let report = migrate_notes(&mut source, &mut target, MigrationMode::Copy)
            .await
            .expect("migrate");
        assert_eq!(report.migrated, 1);
        assert_eq!(report.removed, 0);
        assert_eq!(source.list_notes().await.expect("src").len(), 1);
        let tgt = target.list_notes().await.expect("tgt");
        assert_eq!(tgt.len(), 1);
        assert_eq!(tgt[0].id.uid, source_id.uid);
    }

    #[tokio::test]
    async fn migrate_move_removes_source() {
        use crate::note_store::{AnyNoteStore, InMemoryNoteStore, MigrationMode, migrate_notes};
        let backend = memory_backend().await;
        let mut source = AnyNoteStore::Memory(InMemoryNoteStore::new());
        source
            .create_note("Inbox", "---\ntitle: Inbox\n---\n\nHello.\n".to_owned())
            .await
            .expect("create");
        let mut target = AnyNoteStore::Backend(BackendNoteStore::new(Arc::clone(&backend)));
        let report = migrate_notes(&mut source, &mut target, MigrationMode::Move)
            .await
            .expect("migrate");
        assert_eq!(report.migrated, 1);
        assert_eq!(report.removed, 1);
        assert!(source.list_notes().await.expect("src").is_empty());
        assert_eq!(target.list_notes().await.expect("tgt").len(), 1);
    }

    #[tokio::test]
    async fn any_note_store_backend_round_trips() {
        use crate::note_store::AnyNoteStore;
        let backend = memory_backend().await;
        let mut store = AnyNoteStore::Backend(BackendNoteStore::new(Arc::clone(&backend)));
        let created = store
            .create_note("Inbox", "---\ntitle: Inbox\n---\n\nHello.\n".to_owned())
            .await
            .expect("create");
        let loaded = store.get_note(&created.id.uid).await.expect("get");
        assert_eq!(loaded.body, "Hello.\n");
        assert_eq!(store.list_notes().await.expect("list").len(), 1);
    }

    #[tokio::test]
    async fn round_trips_notes_through_the_reserved_table() {
        let backend = memory_backend().await;
        let mut store = BackendNoteStore::new(Arc::clone(&backend));

        let created = store
            .create_note(
                "Meeting Notes",
                "---\ntitle: Meeting\n---\n\nHello.\n".to_owned(),
            )
            .await
            .expect("note should be created");
        assert_eq!(created.id.as_str(), "meeting-notes");

        let loaded = store.get_note(&created.id.uid).await.expect("note loads");
        assert_eq!(loaded.id, created.id);
        assert_eq!(loaded.body, "Hello.\n");
        assert_eq!(loaded.frontmatter.title.as_deref(), Some("Meeting"));

        let listed = store.list_notes().await.expect("lists");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, created.id);
        assert_eq!(listed[0].title, "Meeting");

        // The store resolves its own table by name, not a remembered id.
        let reopened = BackendNoteStore::new(Arc::clone(&backend));
        assert_eq!(
            reopened.list_notes().await.expect("lists").len(),
            1,
            "a fresh store over the same backend sees the note"
        );
    }

    #[tokio::test]
    async fn put_note_renames_by_uid_and_replaces_a_taken_name() {
        let backend = memory_backend().await;
        let mut store = BackendNoteStore::new(Arc::clone(&backend));

        let alpha = store
            .create_note("Idea", "First.".to_owned())
            .await
            .expect("alpha created");
        // Same uid under a new name: a rename, not a new note.
        let renamed = store
            .put_note(
                &NoteId::new(alpha.id.uid, "Better Idea").expect("valid name"),
                "First, better.".to_owned(),
            )
            .await
            .expect("rename saves");
        assert_eq!(renamed.id.uid, alpha.id.uid);
        assert_eq!(renamed.id.as_str(), "better-idea");
        assert_eq!(store.list_notes().await.expect("lists").len(), 1);

        // A different uid under a name another note holds replaces that note,
        // matching the file and in-memory stores' identity rules. (create_note
        // on an existing name intentionally keeps the existing identity — the
        // trait documents it — so replacement is exercised through put_note.)
        let beta = NoteId::new(NoteUid::new(), "Better Idea").expect("valid name");
        let beta = store
            .put_note(&beta, "Beta wins.".to_owned())
            .await
            .expect("beta takes the name");
        assert_ne!(beta.id.uid, alpha.id.uid);
        let listed = store.list_notes().await.expect("lists");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id.uid, beta.id.uid);
        assert!(store.get_note(&alpha.id.uid).await.is_err());
    }

    #[tokio::test]
    async fn remove_deletes_and_missing_lookups_error() {
        let backend = memory_backend().await;
        let mut store = BackendNoteStore::new(Arc::clone(&backend));
        let created = store
            .create_note("Gone", "Bye.".to_owned())
            .await
            .expect("created");

        store.remove_note(&created.id.uid).await.expect("removed");
        assert!(store.get_note(&created.id.uid).await.is_err());
        assert!(store.list_notes().await.expect("lists").is_empty());
        assert!(store.remove_note(&created.id.uid).await.is_err());

        let unknown = crate::note::NoteUid::new();
        assert!(store.get_note(&unknown).await.is_err());
    }

    #[tokio::test]
    async fn resolves_uid_name_and_alias_links_and_lists_backlinks() {
        let backend = memory_backend().await;
        let mut store = BackendNoteStore::new(Arc::clone(&backend));

        let first = store
            .create_note("First", "See [[Second Note|the follow-up]].\n".to_owned())
            .await
            .expect("first created");
        let second = store
            .create_note(
                "Second Note",
                "---\naliases: [two]\n---\n\nDone.\n".to_owned(),
            )
            .await
            .expect("second created");

        // Resolution order: a parseable uid string first, then names/aliases.
        let by_uid = store
            .resolve_link(&second.id.uid.to_string())
            .await
            .expect("resolves")
            .expect("found by uid");
        assert_eq!(by_uid, second.id);
        let by_name = store
            .resolve_link("second note")
            .await
            .expect("resolves")
            .expect("found by name");
        assert_eq!(by_uid, by_name);
        let by_alias = store
            .resolve_link("two")
            .await
            .expect("resolves")
            .expect("found by alias");
        assert_eq!(by_alias, second.id);
        assert!(
            store
                .resolve_link("nope")
                .await
                .expect("resolves")
                .is_none()
        );

        let backlinks = store.backlinks(&second.id.uid).await.expect("backlinks");
        assert_eq!(backlinks.len(), 1);
        assert_eq!(backlinks[0].id, first.id);
    }

    #[tokio::test]
    async fn keeps_multiline_and_formula_like_source_verbatim() {
        let backend = memory_backend().await;
        let mut store = BackendNoteStore::new(Arc::clone(&backend));
        let source = "---\ntitle: Sheet\n---\n\nA table formula:\n\n=SUM(A1:A4)\n\n- one\n- two\n";
        // A leading `=` must stay stored text: the notes table is raw storage,
        // not a spreadsheet view, so nothing may evaluate it.
        let created = store
            .create_note("Sheet", source.to_owned())
            .await
            .expect("created");
        let loaded = store.get_note(&created.id.uid).await.expect("loads");
        assert_eq!(loaded.source, source);
    }

    #[tokio::test]
    async fn bodies_for_reads_the_requested_uids() {
        let backend = memory_backend().await;
        let mut store = BackendNoteStore::new(Arc::clone(&backend));
        let one = store
            .create_note("One", "One body.".to_owned())
            .await
            .expect("created");
        let two = store
            .create_note("Two", "Two body.".to_owned())
            .await
            .expect("created");

        let bodies = store.bodies_for(&[two.id.uid, one.id.uid]).await;
        assert_eq!(
            bodies,
            vec![
                (two.id.uid, "Two body.".to_owned()),
                (one.id.uid, "One body.".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn the_reserved_table_is_hidden_from_user_table_lists() {
        let backend = memory_backend().await;
        let mut store = BackendNoteStore::new(Arc::clone(&backend));
        store
            .create_note("Hidden Owner", "Text.".to_owned())
            .await
            .expect("created");

        let listed = backend.read().await.list_tables().await.expect("lists");
        assert!(
            listed
                .iter()
                .any(|table| table.name == RESERVED_NOTES_TABLE),
            "the store's table exists in the backend"
        );
        let visible: Vec<String> = user_tables(listed)
            .iter()
            .map(|table: &TableSummary| table.name.clone())
            .collect();
        assert!(
            !visible.iter().any(|name| name == RESERVED_NOTES_TABLE),
            "the session's user list excludes the reserved table"
        );
    }

    // The deterministic fixture helper is used by the identity assertions.
    #[test]
    fn deterministic_fixtures_still_work() {
        assert_eq!(note_id("Meeting Notes").as_str(), "meeting-notes");
        assert_ne!(note_id("A").uid, NoteUid::new());
    }

    #[cfg(all(test, feature = "backend-sqlite"))]
    mod sqlite {
        use super::*;
        use crate::backends::sqlite::SqliteBackend;

        async fn sqlite_backend(
            path: std::path::PathBuf,
        ) -> Arc<RwLock<dyn crate::backend::Backend>> {
            let handle: Arc<RwLock<dyn crate::backend::Backend>> =
                Arc::new(RwLock::new(SqliteBackend::new(BackendOptions {
                    name: "notes-sqlite".to_string(),
                    version: "0".to_string(),
                    relative_path: path,
                    connection: None,
                })));
            handle.write().await.setup().await.expect("sqlite setup");
            handle
        }

        #[tokio::test]
        async fn notes_persist_across_store_instances_in_sqlite() {
            let root = temp_dir("backend-note-store-sqlite");
            std::fs::create_dir_all(&root).expect("temp dir");
            let path = root.join("notes.sqlite");

            let backend = sqlite_backend(path.clone()).await;
            let mut store = BackendNoteStore::new(Arc::clone(&backend));
            let source = "---\ntitle: Kept\n---\n\nAcross launches.\n\nA formula-looking line:\n\n=SUM(A1:A4)\n";
            let created = store
                .create_note("Persisted", source.to_owned())
                .await
                .expect("created");
            store
                .create_note("Linked", "See [[Persisted]].\n".to_owned())
                .await
                .expect("second created");
            drop(store);

            // A brand-new backend over the same file, as a relaunch would build it.
            let reopened_backend = sqlite_backend(path).await;
            let reopened = BackendNoteStore::new(Arc::clone(&reopened_backend));
            let listed = reopened.list_notes().await.expect("lists");
            assert_eq!(listed.len(), 2);
            let loaded = reopened
                .get_note(&created.id.uid)
                .await
                .expect("persisted note loads");
            assert_eq!(loaded.frontmatter.title.as_deref(), Some("Kept"));
            assert_eq!(
                loaded.source, source,
                "stored text survives sqlite verbatim, formula-looking lines included"
            );
            assert_eq!(
                reopened
                    .backlinks(&created.id.uid)
                    .await
                    .expect("backlinks")
                    .len(),
                1,
                "links resolve after a reload"
            );
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

#[tokio::test]
async fn file_store_soft_deletes_to_trash_and_can_restore_and_purge() {
    let root = temp_dir("notes-trash");
    let mut store = FileNoteStore::new(root.clone());
    let id = note_id("Trip");
    store
        .put_note(&id, "---\ntitle: Trip\n---\n\nBody.\n".to_owned())
        .await
        .expect("note should be stored");

    let trashed = store
        .remove_note(&id.uid)
        .await
        .expect("note should trash")
        .expect("file store returns trash entry");

    assert!(store.list_notes().await.unwrap().is_empty());
    assert!(!root.join("trip.md").exists());
    let trash = store.list_trash().await.unwrap();
    assert_eq!(trash.len(), 1);
    let entry = &trash[0];
    assert_eq!(entry.note_name.as_deref(), Some("trip"));
    assert_eq!(entry.title.as_deref(), Some("Trip"));
    assert_eq!(entry.uid, Some(id.uid));
    assert_eq!(entry.trash_name, trashed.trash_name);
    assert!(root.join(".sheetah-trash").join(&entry.trash_name).exists());

    let restored = store
        .restore_trashed(&entry.trash_name)
        .await
        .expect("restore should work");
    assert_eq!(restored.id.uid, id.uid);
    assert_eq!(restored.id.as_str(), "trip");
    let notes = store.list_notes().await.unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].id.uid, id.uid);
    assert!(store.list_trash().await.unwrap().is_empty());

    store.remove_note(&id.uid).await.unwrap();
    let trash = store.list_trash().await.unwrap();
    assert_eq!(trash.len(), 1);
    let removed = store.purge_trash(Some(&trash[0].trash_name)).await.unwrap();
    assert_eq!(removed, 1);
    assert!(store.list_trash().await.unwrap().is_empty());

    let removed = store.purge_trash(None).await.unwrap();
    assert_eq!(removed, 0);

    let _ = tokio::fs::remove_dir_all(&root).await;
}

#[tokio::test]
async fn file_store_purge_all_trash() {
    let root = temp_dir("notes-trash-purge");
    let mut store = FileNoteStore::new(root.clone());
    for name in ["A", "B"] {
        let id = note_id(name);
        store
            .put_note(&id, format!("---\ntitle: {name}\n---\n\nx\n"))
            .await
            .unwrap();
        store.remove_note(&id.uid).await.unwrap();
    }
    assert_eq!(store.list_trash().await.unwrap().len(), 2);
    let removed = store.purge_trash(None).await.unwrap();
    assert_eq!(removed, 2);
    assert!(store.list_trash().await.unwrap().is_empty());
    let _ = tokio::fs::remove_dir_all(&root).await;
}

#[tokio::test]
async fn unlinked_mentions_find_plain_text_references() {
    let mut store = InMemoryNoteStore::new();
    let target = store
        .create_note(
            "Project Alpha",
            "---\ntitle: Project Alpha\naliases: [Alpha]\n---\n\nDetails.\n".to_owned(),
        )
        .await
        .expect("target");
    let _linker = store
        .create_note("Linked", "See [[Project Alpha]].\n".to_owned())
        .await
        .expect("linker");
    let _mentioner = store
        .create_note(
            "Mentioner",
            "We should revisit Project Alpha soon.\n".to_owned(),
        )
        .await
        .expect("mentioner");
    let _alias_mentioner = store
        .create_note("Alias", "Alpha is important.\n".to_owned())
        .await
        .expect("alias mentioner");
    let _other = store
        .create_note("Other", "Nothing to see here.\n".to_owned())
        .await
        .expect("other");
    let _partial = store
        .create_note("Partial", "Alphabet soup is not a mention.\n".to_owned())
        .await
        .expect("partial");

    let mentions = store
        .unlinked_mentions(&target.id.uid)
        .await
        .expect("mentions");
    let names: Vec<String> = mentions
        .into_iter()
        .map(|n| n.id.as_str().to_owned())
        .collect();
    assert_eq!(names, vec!["alias", "mentioner"]);
}
