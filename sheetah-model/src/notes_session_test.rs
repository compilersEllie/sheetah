use crate::cursor::{Cursor, CursorMovement};
use crate::error::Result;
use crate::note::{FrontmatterKey, LinkKind, NoteId, NoteSummary, NoteUid, ParsedNote};
use crate::note_store::{FileNoteStore, InMemoryNoteStore, NoteStore};
use crate::notes_session::{NotesInputMode, NotesSearchMode, NotesSession};
use async_trait::async_trait;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Notify, RwLock};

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

const TRIP: &str = "---\ntitle: Trip\n---\n\nPacking list.\n";
const PACKING: &str = "---\ntitle: Packing\n---\n\nSee [[Trip]].\n";

async fn store_with_trip_and_packing() -> Arc<RwLock<InMemoryNoteStore>> {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(&note_id("Trip"), TRIP.to_owned())
            .await
            .unwrap();
        notes
            .put_note(&note_id("Packing"), PACKING.to_owned())
            .await
            .unwrap();
    }
    store
}

#[tokio::test]
async fn opens_list_and_loads_first_note() {
    let store = store_with_trip_and_packing().await;

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    let state = session.state();

    assert_eq!(
        state.notes,
        vec![
            NoteSummary {
                id: note_id("Packing"),
                title: "Packing".to_owned(),
                tags: Vec::new(),
                aliases: Vec::new(),
            },
            NoteSummary {
                id: note_id("Trip"),
                title: "Trip".to_owned(),
                tags: Vec::new(),
                aliases: Vec::new(),
            },
        ]
    );
    assert_eq!(state.selected, Some(note_id("Packing")));
    assert_eq!(state.source, PACKING);
    assert!(state.backlinks.is_empty());
    assert_eq!(state.status, "ready");
}

#[tokio::test]
async fn cheap_accessors_agree_with_the_state_snapshot() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    let state = session.state();

    assert_eq!(
        session.selected_uid(),
        state.selected.as_ref().map(|id| id.uid)
    );
    assert_eq!(session.selected_note(), state.selected);
    assert_eq!(session.input_mode(), state.input_mode());
    assert_eq!(session.body_line_offset(), state.body_line_offset());
    assert_eq!(session.visible_note_count(), state.visible_notes().len());
    assert_eq!(
        session.visible_note_id_at(0),
        state.visible_notes().first().map(|note| note.id.clone())
    );
    assert_eq!(session.visible_note_id_at(99), None);
    assert_eq!(session.note_summaries(), state.notes);
    assert_eq!(
        session.next_note_name(),
        crate::presentation::next_note_name(&state.notes)
    );
    // Packing (selected) links to [[Trip]]; targets are stored as slugs.
    assert_eq!(session.first_note_link_target().as_deref(), Some("trip"));
    assert_eq!(session.with_state(|s| s.selected.clone()), state.selected);
    assert_eq!(
        session.draft_line(0),
        state.draft.split('\n').next().unwrap_or("")
    );
    assert_eq!(session.draft_line(99), "");
}

#[tokio::test]
async fn note_source_loads_a_note_without_changing_the_selection() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    let selected_before = session.state().selected;

    let source = session
        .note_source(&note_id("Trip"))
        .await
        .expect("load trip source");
    assert_eq!(source, TRIP);
    assert_eq!(session.state().selected, selected_before);
}

#[tokio::test]
async fn restore_by_uid_selects_the_persisted_note() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    // open() selects the first note (Packing); restoring Trip's uid wins.
    assert_eq!(session.state().selected, Some(note_id("Packing")));

    let restored = session
        .restore_by_uid(&note_id("Trip").uid.to_string())
        .await
        .expect("restore runs");
    assert!(restored);
    assert_eq!(session.state().selected, Some(note_id("Trip")));
    assert_eq!(session.state().source, TRIP);

    // Unknown and unparseable uids leave the selection untouched.
    assert!(
        !session
            .restore_by_uid(&NoteUid::new().to_string())
            .await
            .expect("unknown uid restores nothing")
    );
    assert!(
        !session
            .restore_by_uid("not-a-uid")
            .await
            .expect("invalid uid restores nothing")
    );
    assert_eq!(session.state().selected, Some(note_id("Trip")));
}

#[tokio::test]
async fn restore_then_select_adjacent_with_file_store() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock should be after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "sheetah-notes-restore-{}-{nanos}",
        std::process::id()
    ));
    tokio::fs::create_dir_all(&root).await.unwrap();
    tokio::fs::write(
        root.join("inbox.md"),
        "---\nuid: 11111111-1111-1111-1111-111111111111\ntitle: Inbox\n---\n\n# Inbox\n",
    )
    .await
    .unwrap();
    tokio::fs::write(
        root.join("guide.md"),
        "---\nuid: 22222222-2222-2222-2222-222222222222\ntitle: Guide\n---\n\n# Guide\n",
    )
    .await
    .unwrap();

    let store = Arc::new(RwLock::new(FileNoteStore::new(root.clone())));
    let session = NotesSession::opened(store).await.expect("session opens");
    assert!(
        session
            .restore_by_uid("22222222-2222-2222-2222-222222222222")
            .await
            .expect("restore runs")
    );
    assert_eq!(
        session.state().selected.as_ref().map(|id| id.as_str()),
        Some("guide")
    );

    session
        .select_adjacent_note(1)
        .await
        .expect("adjacent select runs");
    let state = session.state();
    assert_eq!(state.notes.len(), 2, "both notes remain listed");
    assert_eq!(state.selected.as_ref().map(|id| id.as_str()), Some("inbox"));

    tokio::fs::remove_dir_all(root)
        .await
        .expect("temp directory should clean up");
}

#[tokio::test]
async fn selects_note_and_refreshes_backlinks() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session
        .select_note(note_id("TRIP"))
        .await
        .expect("trip should load");

    let state = session.state();
    assert_eq!(state.selected, Some(note_id("Trip")));
    assert_eq!(state.source, TRIP);
    assert_eq!(
        state.backlinks,
        vec![NoteSummary {
            id: note_id("Packing"),
            title: "Packing".to_owned(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }]
    );
    assert_eq!(state.status, "ready");
}

#[tokio::test]
async fn follows_internal_note_link() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session
        .follow_link("Trip.md")
        .await
        .expect("note link should follow");

    let state = session.state();
    assert_eq!(state.selected, Some(note_id("Trip")));
    assert_eq!(state.source, TRIP);
}

#[tokio::test]
async fn saves_draft_and_refreshes_title() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    let updated = "---\ntitle: Packing List\n---\n\nSee [[Trip]] and [[Map]].\n";

    session.start_edit();
    session.set_draft(updated);
    assert_eq!(session.state().displayed_source(), updated);
    session.commit_edit().await.expect("edit should save");

    let state = session.state();
    assert_eq!(state.source, updated);
    assert_eq!(state.draft, updated);
    assert!(!state.editing);
    assert_eq!(state.status, "saved");
    assert_eq!(
        state.notes,
        vec![
            NoteSummary {
                id: note_id("Packing"),
                title: "Packing List".to_owned(),
                tags: Vec::new(),
                aliases: Vec::new(),
            },
            NoteSummary {
                id: note_id("Trip"),
                title: "Trip".to_owned(),
                tags: Vec::new(),
                aliases: Vec::new(),
            },
        ]
    );

    let stored = store
        .read()
        .await
        .get_note(&note_id("Packing").uid)
        .await
        .unwrap();
    assert_eq!(stored.source, updated);
}

#[tokio::test]
async fn creates_note_and_selects_it() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session
        .create_note("Packing List", "---\ntitle: Packing List\n---\n\nTent.\n")
        .await
        .expect("note should be created");

    let state = session.state();
    assert_eq!(
        state.selected.as_ref().map(|id| id.as_str()),
        Some("packing-list")
    );
    assert_eq!(state.source, "---\ntitle: Packing List\n---\n\nTent.\n");
    assert_eq!(state.status, "saved");
    assert_eq!(state.notes.len(), 3);
}

#[tokio::test]
async fn deletes_selected_note_and_selects_next() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.delete_note().await.expect("note should delete");

    let state = session.state();
    assert_eq!(state.selected, Some(note_id("Trip")));
    assert_eq!(state.source, TRIP);
    assert_eq!(state.notes.len(), 1);
    assert_eq!(state.status, "saved");
    assert!(
        store
            .read()
            .await
            .get_note(&note_id("Packing").uid)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn renames_note_and_retitles() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session
        .rename_note("Weekend Packing")
        .await
        .expect("note should rename");

    let state = session.state();
    // Rename keeps the uid: the selected id is Packing's identity with the new label.
    assert_eq!(
        state.selected.as_ref().map(|id| id.uid),
        Some(note_id("Packing").uid)
    );
    assert_eq!(
        state.selected.as_ref().map(|id| id.as_str()),
        Some("weekend-packing")
    );
    let expected = "---\ntitle: Weekend Packing\n---\n\nSee [[Trip]].\n";
    assert_eq!(state.source, expected);
    assert_eq!(state.status, "saved");
    // Packing's uid now loads the renamed note; the old name no longer resolves.
    assert_eq!(
        store
            .read()
            .await
            .get_note(&note_id("Packing").uid)
            .await
            .unwrap()
            .source,
        expected
    );
    assert_eq!(
        store.read().await.resolve_link("packing").await.unwrap(),
        None
    );
}

#[derive(Debug)]
struct GatedStore {
    inner: InMemoryNoteStore,
    blocked: NoteUid,
    enabled: AtomicBool,
    entered: Arc<Notify>,
    gate: Arc<Notify>,
}

impl GatedStore {
    fn new(inner: InMemoryNoteStore, blocked: NoteUid) -> Self {
        Self {
            inner,
            blocked,
            enabled: AtomicBool::new(false),
            entered: Arc::new(Notify::new()),
            gate: Arc::new(Notify::new()),
        }
    }

    fn block(&self) {
        self.enabled.store(true, Ordering::SeqCst);
    }
}

#[async_trait]
impl NoteStore for GatedStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        self.inner.list_notes().await
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        if self.enabled.load(Ordering::SeqCst) && *uid == self.blocked {
            self.entered.notify_one();
            self.gate.notified().await;
        }
        self.inner.get_note(uid).await
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        self.inner.put_note(id, source).await
    }

    async fn remove_note(
        &mut self,
        uid: &NoteUid,
    ) -> Result<Option<crate::note_store::TrashedNote>> {
        self.inner.remove_note(uid).await
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        self.inner.backlinks(uid).await
    }

    async fn unlinked_mentions(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        self.inner.unlinked_mentions(uid).await
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        self.inner.resolve_link(target).await
    }
}

/// Counts `get_note` loads so the search-cache test can prove repeated
/// keystrokes do not re-read every body from the store.
#[derive(Debug)]
struct CountingStore {
    inner: InMemoryNoteStore,
    loads: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl NoteStore for CountingStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        self.inner.list_notes().await
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.get_note(uid).await
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        self.inner.put_note(id, source).await
    }

    async fn remove_note(
        &mut self,
        uid: &NoteUid,
    ) -> Result<Option<crate::note_store::TrashedNote>> {
        self.inner.remove_note(uid).await
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        self.inner.backlinks(uid).await
    }

    async fn unlinked_mentions(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        self.inner.unlinked_mentions(uid).await
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        self.inner.resolve_link(target).await
    }
}

#[tokio::test]
async fn unified_search_caches_the_index_and_invalidates_on_save() {
    use std::sync::atomic::Ordering;

    let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut inner = InMemoryNoteStore::new();
    inner
        .put_note(&note_id("Trip"), TRIP.to_owned())
        .await
        .unwrap();
    inner
        .put_note(&note_id("Packing"), PACKING.to_owned())
        .await
        .unwrap();
    let store = Arc::new(RwLock::new(CountingStore {
        inner,
        loads: Arc::clone(&loads),
    }));
    let session = NotesSession::opened(store).await.expect("session opens");

    session.begin_search();
    session.set_search_query("trip");
    session.run_search().await.expect("first search runs");
    let titles: Vec<String> = session
        .state()
        .search_results
        .iter()
        .map(|hit| hit.title.clone())
        .collect();
    assert_eq!(
        titles,
        ["Trip", "Packing"],
        "fuzzy hit first, body hit after"
    );
    assert!(
        loads.load(Ordering::SeqCst) > 0,
        "first search builds the index"
    );

    // Second keystroke over the same corpus: no store loads at all.
    loads.store(0, Ordering::SeqCst);
    session.set_search_query("pack");
    session.run_search().await.expect("cached search runs");
    assert_eq!(
        loads.load(Ordering::SeqCst),
        0,
        "cached search reads nothing"
    );

    // Editing+saving invalidates: the new body text is findable.
    session.cancel_search();
    session.select_note(note_id("Trip")).await.unwrap();
    session.start_edit();
    session.move_cursor(CursorMovement::DocumentEnd, false);
    session.insert_text(" glacier");
    session.commit_edit().await.unwrap();
    session.begin_search();
    session.set_search_query("glacier");
    session.run_search().await.expect("search after save runs");
    let state = session.state();
    assert_eq!(state.search_results.len(), 1);
    assert_eq!(state.search_results[0].title, "Trip");
    assert!(state.search_results[0].detail.contains("glacier"));
}

#[tokio::test]
async fn stale_selection_does_not_override_newer_selection() {
    let blocked = note_id("Trip");
    let store = Arc::new(RwLock::new(GatedStore::new(
        InMemoryNoteStore::new(),
        blocked.uid,
    )));
    {
        let mut notes = store.write().await;
        notes.put_note(&blocked, TRIP.to_owned()).await.unwrap();
        notes
            .put_note(&note_id("Packing"), PACKING.to_owned())
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("Map"),
                "---\ntitle: Map\n---\n\nRoute.\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    assert_eq!(session.state().selected, Some(note_id("Map")));

    store.write().await.block();
    let entered = Arc::clone(&store.read().await.entered);
    let gate = Arc::clone(&store.read().await.gate);
    let slow_session = session.clone();
    let slow = tokio::spawn(async move { slow_session.select_note(note_id("Trip")).await });

    entered.notified().await;
    session
        .select_note(note_id("Packing"))
        .await
        .expect("newer selection should load");
    gate.notify_one();
    slow.await
        .expect("slow task should finish")
        .expect("slow select should load");

    let state = session.state();
    assert_eq!(state.selected, Some(note_id("Packing")));
    assert_eq!(state.source, PACKING);
}

#[tokio::test]
async fn filters_notes_by_frontmatter_tags() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(
                &note_id("Trip"),
                "---\ntitle: Trip\ntags: [travel, photo]\n---\n\nPacking list.\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("Packing"),
                "---\ntitle: Packing\ntags: [travel]\n---\n\nSee [[Trip]].\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("Recipe"),
                "---\ntitle: Recipe\ntags: [food]\n---\n\nSoup.\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    assert_eq!(
        session.state().available_tags,
        vec!["food".to_owned(), "photo".to_owned(), "travel".to_owned()]
    );

    session.begin_tag_filter();
    session.set_tag_filter_draft("#travel");
    session.apply_tag_filter().await.expect("filter applies");

    let state = session.state();
    assert_eq!(state.tag_filter.as_deref(), Some("travel"));
    assert_eq!(
        state
            .visible_notes()
            .iter()
            .map(|note| note.id.as_str().to_owned())
            .collect::<Vec<_>>(),
        vec!["packing".to_owned(), "trip".to_owned()]
    );

    session.begin_tag_filter();
    session.set_tag_filter_draft("#photo");
    session.apply_tag_filter().await.expect("filter applies");
    assert_eq!(session.state().visible_notes().len(), 1);

    session.clear_tag_filter().await.expect("filter clears");
    assert_eq!(session.state().visible_notes().len(), 3);
}

#[tokio::test]
async fn invalid_tag_filter_keeps_existing_filter() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.begin_tag_filter();
    session.push_tag_filter_char('x');
    session
        .apply_tag_filter()
        .await
        .expect("query handles error");

    let state = session.state();
    assert_eq!(state.tag_filter, None);
    assert!(state.status.starts_with("error:"));
}

#[tokio::test]
async fn creating_note_refreshes_available_tags() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session
        .create_note("Recipe", "---\ntitle: Recipe\ntags: [food]\n---\n\nSoup.\n")
        .await
        .expect("note should be created");

    assert_eq!(session.state().available_tags, vec!["food".to_owned()]);
}

#[tokio::test]
async fn exposes_parsed_links_of_selected_note() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            &note_id("Packing"),
            "---\ntitle: Packing\n---\n\nSee [[Trip|the trip]] and ![[map.png]].\n".to_owned(),
        )
        .await
        .unwrap();

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    let state = session.state();

    assert_eq!(state.links.len(), 2);
    assert_eq!(state.links[0].kind, LinkKind::Note);
    assert_eq!(state.links[0].target, "trip");
    assert_eq!(state.links[0].label.as_deref(), Some("the trip"));
    assert!(!state.links[0].embed);
    assert_eq!(state.links[1].kind, LinkKind::Media);
    assert_eq!(state.links[1].target, "map.png");
    assert!(state.links[1].embed);
}

#[tokio::test]
async fn input_mode_reflects_search_tag_filter_and_editing() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    assert_eq!(session.state().input_mode(), NotesInputMode::List);

    session.begin_quick_switch();
    assert_eq!(session.state().input_mode(), NotesInputMode::Search);
    session.cancel_search();
    assert_eq!(session.state().input_mode(), NotesInputMode::List);

    session.begin_tag_filter();
    assert_eq!(session.state().input_mode(), NotesInputMode::TagFilter);
    session.cancel_tag_filter();

    session.start_edit();
    assert_eq!(session.state().input_mode(), NotesInputMode::Editing);
    session.cancel_edit();
    assert_eq!(session.state().input_mode(), NotesInputMode::List);
}

#[tokio::test]
async fn delete_is_immediate_and_undo_restores_the_note() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    let packing = note_id("Packing");

    session
        .delete_note()
        .await
        .expect("delete runs immediately");
    let state = session.state();
    assert_eq!(state.selected, Some(note_id("Trip")));
    assert!(store.read().await.get_note(&packing.uid).await.is_err());

    // Undo restores the note under its original uid and selects it.
    assert!(session.undo().await);
    let state = session.state();
    assert_eq!(state.selected, Some(packing.clone()));
    assert_eq!(state.status, "restored");
    assert!(store.read().await.get_note(&packing.uid).await.is_ok());

    // Redo deletes it again, and a second undo restores it again.
    assert!(session.redo().await);
    assert!(store.read().await.get_note(&packing.uid).await.is_err());
    assert!(session.undo().await);
    assert!(store.read().await.get_note(&packing.uid).await.is_ok());
}

#[tokio::test]
async fn moves_selection_through_visible_notes_wrapping_around() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        for (name, tags) in [
            ("Alpha", "topic-a"),
            ("Beta", "topic-a"),
            ("Gamma", "topic-b"),
        ] {
            notes
                .put_note(
                    &note_id(name),
                    format!("---\ntitle: {name}\ntags: [{tags}]\n---\n\nBody.\n"),
                )
                .await
                .unwrap();
        }
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    assert_eq!(session.state().selected, Some(note_id("Alpha")));

    session.select_adjacent_note(1).await.expect("moves down");
    assert_eq!(session.state().selected, Some(note_id("Beta")));

    session.select_adjacent_note(1).await.expect("moves down");
    assert_eq!(session.state().selected, Some(note_id("Gamma")));

    session
        .select_adjacent_note(1)
        .await
        .expect("wraps to the first note");
    assert_eq!(session.state().selected, Some(note_id("Alpha")));

    session
        .select_adjacent_note(-1)
        .await
        .expect("wraps backwards");
    assert_eq!(session.state().selected, Some(note_id("Gamma")));

    session.set_tag_filter_draft("#topic-a");
    session.apply_tag_filter().await.expect("filter applies");
    session
        .select_adjacent_note(1)
        .await
        .expect("out-of-filter selection moves to the first visible note");
    assert_eq!(session.state().selected, Some(note_id("Alpha")));

    session
        .select_adjacent_note(1)
        .await
        .expect("moves within filtered notes");
    assert_eq!(session.state().selected, Some(note_id("Beta")));

    session
        .select_adjacent_note(1)
        .await
        .expect("wraps within filtered notes");
    assert_eq!(session.state().selected, Some(note_id("Alpha")));
}

#[tokio::test]
async fn exposes_rendered_body_without_frontmatter() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            &note_id("Trip"),
            "---\ntitle: Trip\n---\n\nSee **the falls**.\n".to_owned(),
        )
        .await
        .unwrap();

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    let state = session.state();

    assert_eq!(
        state.source,
        "---\ntitle: Trip\n---\n\nSee **the falls**.\n"
    );
    assert_eq!(state.body, "See **the falls**.\n");
}

#[tokio::test]
async fn follows_links_through_aliases() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            &note_id("Weekend Away"),
            "---\ntitle: Weekend Away\naliases: [Trip]\n---\n\nBody.\n".to_owned(),
        )
        .await
        .unwrap();

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session
        .follow_link("Trip")
        .await
        .expect("alias link should follow");

    assert_eq!(session.state().selected, Some(note_id("Weekend Away")));
}

#[tokio::test]
async fn following_a_missing_link_creates_the_note() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session
        .follow_link("Map Ideas")
        .await
        .expect("missing link should create the note");

    let state = session.state();
    assert_eq!(
        state.selected.as_ref().map(|id| id.as_str()),
        Some("map-ideas")
    );
    assert_eq!(state.source, "---\ntitle: Map Ideas\n---\n\n");
    assert_eq!(state.status, "saved");
    assert_eq!(state.notes.len(), 3);
}

#[tokio::test]
async fn backlinks_match_note_aliases() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(
                &note_id("Weekend Away"),
                "---\ntitle: Weekend Away\naliases: [Trip]\n---\n\nBody.\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("Packing"),
                "---\ntitle: Packing\n---\n\nSee [[Trip]].\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session
        .select_note(note_id("Weekend Away"))
        .await
        .expect("selects by id");

    assert_eq!(
        session.state().backlinks,
        vec![NoteSummary {
            id: note_id("Packing"),
            title: "Packing".to_owned(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }]
    );
}

#[tokio::test]
async fn renaming_rewrites_inbound_links_and_title() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(
                &note_id("Trip"),
                "---\ntitle: Trip\n---\n\nThe plan.\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("Packing"),
                "---\ntitle: Packing\n---\n\nSee [[Trip|the trip]], [[trip.md]], ![[Trip]] and [budget](Trip.md).\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session
        .select_note(note_id("Trip"))
        .await
        .expect("selects trip");
    session
        .rename_note("Journey")
        .await
        .expect("note should rename");

    let state = session.state();
    // The uid is Trip's; only the cached label changed.
    assert_eq!(
        state.selected.as_ref().map(|id| id.uid),
        Some(note_id("Trip").uid)
    );
    assert_eq!(
        state.selected.as_ref().map(|id| id.as_str()),
        Some("journey")
    );
    assert_eq!(state.source, "---\ntitle: Journey\n---\n\nThe plan.\n");
    assert_eq!(
        session
            .state()
            .notes
            .iter()
            .map(|note| note.title.clone())
            .collect::<Vec<_>>(),
        vec!["Journey".to_owned(), "Packing".to_owned()]
    );

    let packing = store
        .read()
        .await
        .get_note(&note_id("Packing").uid)
        .await
        .unwrap();
    assert_eq!(
        packing.source,
        "---\ntitle: Packing\n---\n\nSee [[Journey|the trip]], [[Journey.md]], ![[Journey]] and [budget](Journey.md).\n"
    );

    session
        .select_note_by_name("Journey")
        .await
        .expect("selects renamed note");
    assert_eq!(
        session.state().backlinks,
        vec![NoteSummary {
            id: note_id("Packing"),
            title: "Packing".to_owned(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }]
    );
    // The uid survives the rename: Trip's identity now loads the note under its new name,
    // while the old name no longer resolves.
    let renamed = store
        .read()
        .await
        .get_note(&note_id("Trip").uid)
        .await
        .expect("renamed note keeps its uid");
    assert_eq!(renamed.id.as_str(), "journey");
    assert_eq!(store.read().await.resolve_link("trip").await.unwrap(), None);
}

#[tokio::test]
async fn editing_starts_with_a_clean_cursor_and_clears_history() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    assert_eq!(session.state().cursor, Cursor::default());
    assert_eq!(session.state().selection_anchor, None);

    session.insert_text("Hello");
    session.undo().await;
    session.start_edit();
    // A fresh edit session discards the previous undo history.
    session.redo().await;
    assert_eq!(
        session.state().draft,
        "---\ntitle: Packing\n---\n\nSee [[Trip]].\n"
    );
}

#[tokio::test]
async fn typed_text_advances_the_cursor_and_undoes_and_redoes() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    session.move_cursor(CursorMovement::DocumentEnd, false);
    session.insert_text("\nline two");
    let state = session.state();
    // The document end sits on the empty line after the trailing newline, so the insert opens a
    // blank line before its text — exactly what an editor does there.
    assert_eq!(
        state.draft,
        "---\ntitle: Packing\n---\n\nSee [[Trip]].\n\nline two"
    );
    assert_eq!(state.cursor, Cursor { line: 6, column: 8 });
    assert!(state.is_dirty());

    session.undo().await;
    assert_eq!(
        session.state().draft,
        "---\ntitle: Packing\n---\n\nSee [[Trip]].\n"
    );
    session.undo().await;
    // The empty history is a no-op.
    session.undo().await;

    session.redo().await;
    assert_eq!(
        session.state().draft,
        "---\ntitle: Packing\n---\n\nSee [[Trip]].\n\nline two"
    );
    assert_eq!(session.state().cursor, Cursor { line: 6, column: 8 });
}

#[tokio::test]
async fn backspace_joins_lines_at_column_zero() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    session.set_draft("ab\ncd");
    session.move_cursor(CursorMovement::Right, false); // (0, 1)
    session.move_cursor(CursorMovement::Down, false); // (1, 0)... after clamping to column 1
    session.move_cursor(CursorMovement::LineStart, false);
    session.backspace();

    let state = session.state();
    assert_eq!(state.draft, "abcd");
    assert_eq!(state.cursor, Cursor { line: 0, column: 2 });
}

#[tokio::test]
async fn delete_forward_removes_char_and_joins_lines() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    session.set_draft("ab\ncd");
    // set_draft leaves the cursor at the end of the buffer; move to (0, 0).
    session.move_cursor(CursorMovement::Up, false);
    session.move_cursor(CursorMovement::LineStart, false);
    session.delete_forward();
    let state = session.state();
    assert_eq!(state.draft, "b\ncd");
    assert_eq!(state.cursor, Cursor { line: 0, column: 0 });

    // At end of line, forward delete joins the next line.
    session.move_cursor(CursorMovement::LineEnd, false);
    session.delete_forward();
    let state = session.state();
    assert_eq!(state.draft, "bcd");
    assert_eq!(state.cursor, Cursor { line: 0, column: 1 });

    // At end of buffer, forward delete is a no-op.
    session.move_cursor(CursorMovement::LineEnd, false);
    session.delete_forward();
    session.delete_forward();
    assert_eq!(session.state().draft, "bcd");
}

#[tokio::test]
async fn selection_extends_with_movement_and_delete_forward_removes_it() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    session.set_draft("hello world");
    session.move_cursor(CursorMovement::LineEnd, false);
    for _ in 0..5 {
        session.move_cursor(CursorMovement::Left, true);
    }

    session.delete_forward();
    let state = session.state();
    assert_eq!(state.draft, "hello ");
    assert_eq!(state.cursor, Cursor { line: 0, column: 6 });
    assert_eq!(state.selection_anchor, None);

    session.undo().await;
    assert_eq!(session.state().draft, "hello world");
}

#[tokio::test]
async fn selection_extends_with_movement_and_backspace_deletes_it() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    session.set_draft("hello world");
    session.move_cursor(CursorMovement::LineEnd, false);
    for _ in 0..5 {
        session.move_cursor(CursorMovement::Left, true);
    }
    assert_eq!(
        session.state().selection_anchor,
        Some(Cursor {
            line: 0,
            column: 11
        })
    );

    session.backspace();
    let state = session.state();
    assert_eq!(state.draft, "hello ");
    assert_eq!(state.cursor, Cursor { line: 0, column: 6 });
    assert_eq!(state.selection_anchor, None);

    session.undo().await;
    assert_eq!(session.state().draft, "hello world");
}

#[tokio::test]
async fn select_all_then_typing_replaces_the_note() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    session.select_all();
    assert_eq!(session.state().selection_anchor, Some(Cursor::default()));

    session.insert_text("replaced");
    assert_eq!(session.state().draft, "replaced");
}

#[tokio::test]
async fn clicking_a_line_moves_the_cursor_and_clears_selection() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    session.select_all();
    session.cursor_to_line(3);

    let state = session.state();
    assert_eq!(state.cursor.line, 3);
    assert_eq!(state.selection_anchor, None);
}

#[tokio::test]
async fn ensure_editing_preserves_cursor_and_enables_typing() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    // Live-preview entry: place the cursor without an edit session, then
    // ensure editing keeps the position (start_edit would reset it to 0).
    session.cursor_to_line(4);
    session.ensure_editing();
    let state = session.state();
    assert!(state.editing);
    assert_eq!(state.cursor.line, 4);
    assert!(state.draft.starts_with("---\ntitle:"));

    session.insert_text("!");
    assert!(
        session.state().draft.contains("!See [[Trip]]."),
        "{}",
        session.state().draft
    );
}

#[tokio::test]
async fn active_line_range_covers_cursor_and_selection() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.cursor_to_line(4);
    assert_eq!(session.state().active_line_range(), 4..5);

    session.start_edit();
    session.cursor_to_line(1);
    session.move_cursor(CursorMovement::Down, true);
    session.move_cursor(CursorMovement::Down, true);
    assert_eq!(session.state().active_line_range(), 1..4);

    // Clamped to the draft's lines (Packing source has 5 lines + trailing).
    session.cursor_to_line(999);
    let range = session.state().active_line_range();
    assert!(range.end <= session.state().draft.split('\n').count());
}

#[tokio::test]
async fn draft_body_and_offset_skip_frontmatter() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    let state = session.state();
    assert_eq!(state.body_line_offset(), 4);
    assert_eq!(state.draft_body(), "See [[Trip]].\n");
}

#[tokio::test]
async fn selecting_another_note_resets_the_cursor() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.cursor_to_line(3);
    assert_eq!(session.state().cursor.line, 3);
    let other = session
        .state()
        .notes
        .iter()
        .find(|note| note.id != session.state().selected.clone().expect("selected"))
        .expect("second note")
        .id
        .clone();
    session.select_note(other).await.expect("select other");
    assert_eq!(session.state().cursor.line, 0);
    assert_eq!(session.state().selection_anchor, None);
}

#[tokio::test]
async fn pasting_multiline_text_lands_after_itself() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.start_edit();
    session.set_draft("");
    session.insert_text("one\ntwo");
    let state = session.state();
    assert_eq!(state.draft, "one\ntwo");
    assert_eq!(state.cursor, Cursor { line: 1, column: 3 });
}

async fn store_for_search() -> Arc<RwLock<InMemoryNoteStore>> {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(
                &note_id("spring-trip"),
                "---\ntitle: Spring Trip\naliases: [Falls]\n---\n\nTent and sleeping bag.\n"
                    .to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("packing"),
                "---\ntitle: Packing\n---\n\nPacking list and boots.\n".to_owned(),
            )
            .await
            .unwrap();
    }
    store
}

#[tokio::test]
async fn quick_switch_matches_aliases_and_opens_the_highlighted_note() {
    let store = store_for_search().await;
    let session = NotesSession::opened(store).await.expect("session opens");

    session.begin_quick_switch();
    assert_eq!(session.state().search_mode, Some(NotesSearchMode::Search));

    session.set_search_query("falls");
    session.run_search().await.expect("search runs");
    let state = session.state();
    assert_eq!(state.search_results.len(), 1);
    assert_eq!(state.search_results[0].id, note_id("spring-trip"));

    session
        .open_selected_search_result()
        .await
        .expect("result opens");
    let state = session.state();
    assert_eq!(state.search_mode, None);
    assert_eq!(state.search_query, "");
    assert_eq!(state.selected, Some(note_id("spring-trip")));
}

#[tokio::test]
async fn quick_switch_empty_query_lists_every_note_and_wraps_selection() {
    let store = store_for_search().await;
    let session = NotesSession::opened(store).await.expect("session opens");

    session.begin_quick_switch();
    session.run_search().await.expect("search runs");
    let state = session.state();
    assert_eq!(state.search_results.len(), 2);
    assert_eq!(state.search_selected, 0);

    session.move_search_selection(-1);
    assert_eq!(session.state().search_selected, 1);
    session.move_search_selection(1);
    assert_eq!(session.state().search_selected, 0);
}

#[tokio::test]
async fn full_text_search_finds_body_text_with_a_snippet() {
    let store = store_for_search().await;
    let session = NotesSession::opened(store).await.expect("session opens");

    session.begin_full_text_search();
    assert_eq!(session.state().search_mode, Some(NotesSearchMode::Search));
    session.set_search_query("SLEEPING");
    session.run_search().await.expect("search runs");

    let state = session.state();
    assert_eq!(state.search_results.len(), 1);
    let hit = &state.search_results[0];
    assert_eq!(hit.id, note_id("spring-trip"));
    assert_eq!(hit.line, 1);
    assert!(hit.detail.contains("sleeping"));

    session
        .open_selected_search_result()
        .await
        .expect("result opens");
    assert_eq!(session.state().selected, Some(note_id("spring-trip")));
}

#[tokio::test]
async fn unified_search_empty_query_lists_every_note_and_cancels_cleanly() {
    let store = store_for_search().await;
    let session = NotesSession::opened(store).await.expect("session opens");

    session.begin_full_text_search();
    session.run_search().await.expect("search runs");
    // The unified search lists every note before typing (quick-switch style).
    assert_eq!(session.state().search_results.len(), 2);

    session.push_search_char('t');
    session.push_search_char('e');
    assert_eq!(session.state().search_query, "te");
    session.pop_search_char();
    assert_eq!(session.state().search_query, "t");

    session.cancel_search();
    let state = session.state();
    assert_eq!(state.search_mode, None);
    assert_eq!(state.search_query, "");
    assert!(state.search_results.is_empty());
    assert_eq!(state.search_selected, 0);
}

#[tokio::test]
async fn history_at_capacity_discards_oldest_snapshot() -> Result<()> {
    let session = NotesSession::opened(Arc::new(RwLock::new(InMemoryNoteStore::new()))).await?;
    session.create_note("History", String::new()).await?;
    session.start_edit();
    for _ in 0..101 {
        session.insert_text("x");
    }
    for _ in 0..100 {
        assert!(session.undo().await);
    }
    assert_eq!(session.state().draft, "x");
    assert!(!session.undo().await);
    Ok(())
}

#[tokio::test]
async fn inserting_text_splits_only_at_utf8_boundaries() -> Result<()> {
    let session = NotesSession::opened(Arc::new(RwLock::new(InMemoryNoteStore::new()))).await?;
    session.create_note("Unicode", "aéx".to_owned()).await?;
    session.start_edit();
    session.move_cursor(CursorMovement::DocumentStart, false);
    session.move_cursor(CursorMovement::Right, false);
    session.insert_text("🙂");
    assert_eq!(session.state().draft, "a🙂éx");
    session.backspace();
    assert_eq!(session.state().draft, "aéx");
    Ok(())
}

#[tokio::test]
async fn resolves_media_embeds_under_the_file_store_root() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock should be after epoch")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "sheetah-notes-media-{}-{nanos}",
        std::process::id()
    ));
    let mut store = FileNoteStore::new(root.clone());
    store
        .put_note(
            &note_id("Trip"),
            "---\ntitle: Trip\n---\n\n![[map.png]] ![photo](assets/photo.jpg)\n".to_owned(),
        )
        .await
        .expect("trip should be stored");

    let session = NotesSession::opened(Arc::new(RwLock::new(store)))
        .await
        .expect("session opens");
    let state = session.state();
    assert_eq!(state.media_root, Some(root.clone()));
    assert_eq!(state.media_path("map.png"), Some(root.join("map.png")));
    assert_eq!(
        state.media_path("./assets/photo.jpg"),
        Some(root.join("assets/photo.jpg"))
    );
    assert_eq!(state.media_path("../secret.png"), None);
    assert_eq!(state.media_path("/etc/passwd"), None);

    tokio::fs::remove_dir_all(root)
        .await
        .expect("temp directory should clean up");
}

#[tokio::test]
async fn transcludes_embedded_note_bodies_by_id_and_alias() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(
                &note_id("Trip"),
                "---\ntitle: Trip\n---\n\nBefore\n\n![[Packing]]\n\n![[Getaway]]\n\n![[map.png]]\n"
                    .to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("Packing"),
                "---\ntitle: Packing\n---\n\nSocks and stove.\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                &note_id("Weekend Away"),
                "---\ntitle: Weekend Away\naliases: [Getaway]\n---\n\nBring tea.\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(store).await.expect("session opens");
    session
        .select_note(note_id("Trip"))
        .await
        .expect("trip loads");

    let state = session.state();
    assert_eq!(state.transclusions.len(), 2);
    assert_eq!(
        state.transclusion_for_name("Packing").unwrap().title,
        "Packing"
    );
    assert_eq!(
        state.transclusion_for_name("Packing").unwrap().body,
        "Socks and stove.\n"
    );
    assert_eq!(
        state.transclusion_for_name("Weekend Away").unwrap().title,
        "Weekend Away"
    );
    assert_eq!(
        state.transclusion_for_name("Weekend Away").unwrap().body,
        "Bring tea.\n"
    );
}

#[tokio::test]
async fn edits_a_frontmatter_property_from_the_panel() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            &note_id("Trip"),
            "---\ntitle: Trip\ntags: [travel]\n---\n\nBody.\n".to_owned(),
        )
        .await
        .unwrap();
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session.begin_property_edit(FrontmatterKey::Title);
    let edit = session.state().property_edit.expect("property edit starts");
    assert_eq!(edit.key, FrontmatterKey::Title);
    assert_eq!(edit.draft, "Trip");
    assert_eq!(session.state().input_mode(), NotesInputMode::Property);

    session.set_property_draft("Spring");
    session.push_property_text(" Trip");
    session.pop_property_char();
    session.push_property_text("p");
    session
        .commit_property_edit()
        .await
        .expect("property saves");

    let state = session.state();
    assert_eq!(state.frontmatter.title.as_deref(), Some("Spring Trip"));
    assert!(state.property_edit.is_none());
    assert_eq!(state.status, "saved");
    let stored = store
        .read()
        .await
        .get_note(&note_id("Trip").uid)
        .await
        .unwrap();
    assert_eq!(stored.frontmatter.title.as_deref(), Some("Spring Trip"));
    assert_eq!(stored.frontmatter.tags, vec!["travel"]);
}

#[tokio::test]
async fn cancelling_a_property_edit_keeps_the_note_unchanged() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(store).await.expect("session opens");

    session.begin_property_edit(FrontmatterKey::Tags);
    session.push_property_text("new");
    session.cancel_property_edit();

    let state = session.state();
    assert!(state.property_edit.is_none());
    assert!(state.frontmatter.tags.is_empty());
}

#[tokio::test]
async fn toggling_a_task_writes_back_to_the_note_source() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            &note_id("Trip"),
            "---\ntitle: Trip\n---\n\n- [ ] tent\n- [x] stove\n".to_owned(),
        )
        .await
        .unwrap();

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session.toggle_task(1).await.expect("toggle saves");

    let state = session.state();
    assert!(state.source.contains("- [ ] stove"));
    assert!(state.draft.contains("- [ ] stove"));
    assert_eq!(state.status, "saved");
    let stored = store
        .read()
        .await
        .get_note(&note_id("Trip").uid)
        .await
        .unwrap();
    assert!(stored.source.contains("- [ ] stove"));

    session
        .toggle_task(99)
        .await
        .expect("out-of-range is a no-op");
}

#[tokio::test]
async fn skips_self_and_missing_transclusions() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            &note_id("Trip"),
            "---\ntitle: Trip\n---\n\n![[Trip]]\n\n![[Missing]]\n".to_owned(),
        )
        .await
        .unwrap();

    let session = NotesSession::opened(store).await.expect("session opens");

    let state = session.state();
    assert!(state.transclusions.is_empty());
}

#[tokio::test]
async fn guard_clauses_no_op_on_an_empty_session() {
    let session = NotesSession::opened(Arc::new(RwLock::new(InMemoryNoteStore::new())))
        .await
        .expect("session opens");
    assert_eq!(session.state().title(), "Untitled");

    session
        .select_adjacent_note(1)
        .await
        .expect("nothing to select");

    assert!(!session.undo().await);
    assert!(!session.redo().await);
    session.insert_text("x");
    session.backspace();
    session.move_cursor(CursorMovement::Right, false);
    session.select_all();
    session.cursor_to_line(0);
    session.cancel_edit();

    session.pop_tag_filter_char();
    session.cancel_tag_filter();
    session.clear_tag_filter().await.expect("no filter");

    session.push_search_char('a');
    session.pop_search_char();
    session.set_search_query("trip");
    session.move_search_selection(1);
    session.cancel_search();
    session.run_search().await.expect("no search");
    session
        .open_selected_search_result()
        .await
        .expect("no result");

    session.delete_note().await.expect("nothing selected");
    session.commit_edit().await.expect("not editing");
    session.toggle_task(0).await.expect("no note");
    session
        .commit_property_edit()
        .await
        .expect("no property edit");
    session.cancel_property_edit();
    session.pop_property_char();
}

#[tokio::test]
async fn backspace_at_the_start_of_an_empty_note_is_a_no_op() {
    let session = NotesSession::opened(Arc::new(RwLock::new(InMemoryNoteStore::new())))
        .await
        .expect("session opens");
    session
        .create_note("Empty", String::new())
        .await
        .expect("note created");
    session.start_edit();
    session.backspace();
    assert_eq!(session.state().draft, "");
}

#[tokio::test]
async fn selecting_a_missing_note_reports_an_error_and_keeps_the_selection() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(store).await.expect("session opens");
    let before = session.state().selected;

    assert!(session.select_note(note_id("Missing")).await.is_err());
    let state = session.state();
    assert_eq!(state.selected, before);
    assert!(state.status.starts_with("error:"));
}

#[tokio::test]
async fn search_without_matches_keeps_the_highlight_at_zero() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(store).await.expect("session opens");

    session.begin_full_text_search();
    session.set_search_query("zzz-no-match");
    session.run_search().await.expect("search runs");
    assert!(session.state().search_results.is_empty());

    session.move_search_selection(1);
    assert_eq!(session.state().search_selected, 0);
    session.cancel_search();
}

fn notes_temp_dir(name: &str) -> std::path::PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock should be after epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("sheetah-{name}-{}-{nanos}", std::process::id()))
}

#[tokio::test]
async fn rename_keeps_the_uid_and_the_old_name_stops_resolving() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session
        .select_note(note_id("Trip"))
        .await
        .expect("selects trip");
    let uid_before = session.state().selected.expect("trip selected").uid;

    session.rename_note("Journey").await.expect("rename");

    let state = session.state();
    let selected = state.selected.expect("renamed note stays selected");
    assert_eq!(selected.uid, uid_before);
    assert_eq!(selected.as_str(), "journey");
    // The store still loads the note by its original uid, under the new name.
    let loaded = store.read().await.get_note(&uid_before).await.unwrap();
    assert_eq!(loaded.id.as_str(), "journey");
    assert_eq!(loaded.frontmatter.uid, Some(uid_before));
    assert_eq!(store.read().await.resolve_link("trip").await.unwrap(), None);
    assert_eq!(
        store
            .read()
            .await
            .resolve_link("Journey")
            .await
            .unwrap()
            .unwrap()
            .uid,
        uid_before
    );
}

#[tokio::test]
async fn external_rename_refreshes_the_cached_label_on_refresh() {
    let root = notes_temp_dir("session-external-rename");
    let _ = tokio::fs::remove_dir_all(&root).await;
    let mut file_store = FileNoteStore::new(root.clone());
    let created = file_store
        .create_note("Trip", "---\ntitle: Trip\n---\n\nPlan.\n".to_owned())
        .await
        .unwrap();
    let uid = created.id.uid;
    let store = Arc::new(RwLock::new(file_store));
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    assert_eq!(
        session.state().selected.as_ref().map(|id| id.as_str()),
        Some("trip")
    );

    // Rename the file behind the session's back; the uid in frontmatter does not change.
    tokio::fs::rename(root.join("trip.md"), root.join("journey.md"))
        .await
        .unwrap();
    session.refresh().await.expect("refresh reloads");

    let state = session.state();
    let selected = state.selected.expect("selection survives by uid");
    assert_eq!(selected.uid, uid);
    assert_eq!(selected.as_str(), "journey", "label lazily refreshed");
    assert!(state.notes.iter().any(|note| note.id.as_str() == "journey"));

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn refresh_preserves_a_property_edit_and_only_updates_labels() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session
        .select_note(note_id("Trip"))
        .await
        .expect("selects trip");
    session.begin_property_edit(FrontmatterKey::Title);
    session.set_property_draft("My Draft Title");

    // The note changes behind the session's back.
    let trip_id = store
        .read()
        .await
        .resolve_link("trip")
        .await
        .unwrap()
        .unwrap();
    store
        .write()
        .await
        .put_note(
            &trip_id,
            "---\ntitle: External Title\n---\n\nChanged.\n".to_owned(),
        )
        .await
        .unwrap();
    session.refresh().await.expect("refresh");

    let state = session.state();
    let edit = state.property_edit.expect("property edit survives refresh");
    assert_eq!(edit.key, FrontmatterKey::Title);
    assert_eq!(edit.draft, "My Draft Title");
    // The saved frontmatter is untouched while editing; the list label moved on.
    assert_eq!(state.frontmatter.title.as_deref(), Some("Trip"));
    assert_eq!(
        state
            .notes
            .iter()
            .find(|note| note.id.uid == trip_id.uid)
            .map(|note| note.title.as_str()),
        Some("External Title")
    );
}

#[tokio::test]
async fn refresh_reruns_an_open_search() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session.begin_quick_switch();
    session.set_search_query("trip");
    session.run_search().await.expect("search runs");
    // Unified search: the fuzzy Trip title hit ranks first; Packing's body
    // mention of Trip follows as a body hit.
    assert_eq!(session.state().search_results.len(), 2);
    assert_eq!(session.state().search_results[0].title, "Trip");
    assert_eq!(session.state().search_results[1].title, "Packing");

    // Rename Trip to Journey behind the session's back.
    let mut store_lock = store.write().await;
    let trip_id = store_lock.resolve_link("trip").await.unwrap().unwrap();
    let journey_id = trip_id.with_name("Journey").unwrap();
    store_lock
        .put_note(
            &journey_id,
            "---\ntitle: Journey\n---\n\nPacking list.\n".to_owned(),
        )
        .await
        .unwrap();
    drop(store_lock);

    session.refresh().await.expect("refresh");

    let state = session.state();
    assert_eq!(state.search_mode, Some(NotesSearchMode::Search));
    assert_eq!(state.search_query, "trip");
    // "trip" no longer matches any title, so the stale Trip hit is gone;
    // Packing's body still references [[Trip]] and remains as a body hit.
    assert_eq!(state.search_results.len(), 1);
    assert_eq!(state.search_results[0].title, "Packing");
}

#[tokio::test]
async fn refresh_preserves_an_error_status() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session
        .select_note(note_id("Missing"))
        .await
        .expect_err("missing note errors");
    let error_status = session.state().status;
    assert!(error_status.starts_with("error:"), "status: {error_status}");

    session.refresh().await.expect("refresh succeeds");

    assert_eq!(session.state().status, error_status);
}

#[tokio::test]
async fn refresh_keeps_an_editing_draft_when_the_note_is_deleted_externally() {
    let root = notes_temp_dir("session-delete-while-editing");
    let _ = tokio::fs::remove_dir_all(&root).await;
    let mut file_store = FileNoteStore::new(root.clone());
    let created = file_store
        .create_note("Trip", "---\ntitle: Trip\n---\n\nPlan.\n".to_owned())
        .await
        .unwrap();
    let uid = created.id.uid;
    let store = Arc::new(RwLock::new(file_store));
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session.start_edit();
    session.set_draft("---\ntitle: Trip\n---\n\nEdited plan.\n");

    tokio::fs::remove_file(root.join("trip.md")).await.unwrap();
    session.refresh().await.expect("refresh");

    let state = session.state();
    assert!(state.editing);
    assert_eq!(state.draft, "---\ntitle: Trip\n---\n\nEdited plan.\n");
    assert_eq!(state.selected.as_ref().map(|id| id.uid), Some(uid));

    // Saving resurrects the file under the same uid.
    session.commit_edit().await.expect("save resurrects");
    assert!(root.join("trip.md").exists());
    assert_eq!(store.read().await.get_note(&uid).await.unwrap().id.uid, uid);

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn refresh_clears_the_selection_when_the_note_is_deleted_externally() {
    let root = notes_temp_dir("session-delete-not-editing");
    let _ = tokio::fs::remove_dir_all(&root).await;
    let mut file_store = FileNoteStore::new(root.clone());
    file_store
        .create_note("Trip", "---\ntitle: Trip\n---\n\nPlan.\n".to_owned())
        .await
        .unwrap();
    let store = Arc::new(RwLock::new(file_store));
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    assert!(session.state().selected.is_some());

    tokio::fs::remove_file(root.join("trip.md")).await.unwrap();
    session.refresh().await.expect("refresh");

    let state = session.state();
    assert_eq!(state.selected, None);
    assert!(state.source.is_empty());
    assert_eq!(state.title(), "Untitled");

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn duplicate_uid_report_surfaces_in_session_state() {
    let root = notes_temp_dir("session-duplicate-report");
    let _ = tokio::fs::remove_dir_all(&root).await;
    tokio::fs::create_dir_all(&root).await.unwrap();
    let shared = NoteUid::parse("11111111-2222-3333-4444-555555555555").unwrap();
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

    let store = Arc::new(RwLock::new(FileNoteStore::new(root.clone())));
    let session = NotesSession::opened(store).await.expect("session opens");

    let state = session.state();
    assert!(
        state
            .identity_report
            .iter()
            .any(|line| line.contains("duplicate") && line.contains("beta")),
        "report should name the copy, got: {:?}",
        state.identity_report
    );
    assert!(
        state.status.contains("duplicate"),
        "status: {}",
        state.status
    );
    // The original keeps the shared uid and stays selected (first by name).
    assert_eq!(state.selected.as_ref().map(|id| id.uid), Some(shared));

    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn select_note_loads_headings_and_unlinked_mentions() {
    let mut store = InMemoryNoteStore::new();
    let target = store
        .create_note("Target", "# Target\n\n## Details\n\nBody.\n".to_owned())
        .await
        .expect("target");
    store
        .create_note(
            "Mentioner",
            "This mentions Target in plain text.\n".to_owned(),
        )
        .await
        .expect("mentioner");
    store
        .create_note("Linked", "This links to [[Target]].\n".to_owned())
        .await
        .expect("linked");
    let store = Arc::new(RwLock::new(store));
    let session = NotesSession::new(store);
    session.open().await.expect("open");
    session
        .select_note(target.id.clone())
        .await
        .expect("select");

    let state = session.state();
    assert_eq!(state.headings.len(), 2);
    assert_eq!(state.headings[0].text, "Target");
    assert_eq!(state.headings[0].line, 0);
    assert_eq!(state.headings[1].text, "Details");
    assert_eq!(state.headings[1].line, 2);
    let mentions: Vec<String> = state
        .unlinked_mentions
        .iter()
        .map(|n| n.id.as_str().to_owned())
        .collect();
    assert_eq!(mentions, vec!["mentioner"]);
}

#[tokio::test]
async fn random_note_selects_a_visible_note() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    let session = NotesSession::opened(store).await.expect("session opens");
    session
        .create_note("alpha", "---\ntitle: Alpha\n---\n\nA")
        .await
        .unwrap();
    session
        .create_note("beta", "---\ntitle: Beta\n---\n\nB")
        .await
        .unwrap();
    session
        .create_note("gamma", "---\ntitle: Gamma\n---\n\nC")
        .await
        .unwrap();
    let before = session.state().selected.clone();
    session.random_note().await.unwrap();
    let state = session.state();
    let visible = state.visible_notes();
    assert!(
        visible
            .iter()
            .any(|note| Some(&note.id) == state.selected.as_ref())
    );
    assert_ne!(state.selected, before);
}

#[tokio::test]
async fn random_note_avoids_excluded_open_notes() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    let session = NotesSession::opened(store).await.expect("session opens");
    session
        .create_note("alpha", "---\ntitle: Alpha\n---\n\nA")
        .await
        .unwrap();
    session
        .create_note("beta", "---\ntitle: Beta\n---\n\nB")
        .await
        .unwrap();
    let state = session.state();
    let beta = state
        .notes
        .iter()
        .find(|n| n.title == "Beta")
        .unwrap()
        .id
        .uid;
    let alpha = state
        .notes
        .iter()
        .find(|n| n.title == "Alpha")
        .unwrap()
        .id
        .uid;
    // Exclude beta (open) and current selection may be beta; should pick alpha.
    session.random_note_excluding(&[beta]).await.unwrap();
    assert_eq!(
        session.state().selected.as_ref().map(|id| id.uid),
        Some(alpha)
    );
    // If all excluded, no-op.
    session.random_note_excluding(&[alpha, beta]).await.unwrap();
    assert_eq!(
        session.state().selected.as_ref().map(|id| id.uid),
        Some(alpha)
    );
}

#[tokio::test]
async fn toggle_bookmark_and_pin_are_user_state_not_file_changes() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    let session = NotesSession::opened(store).await.expect("session opens");
    session
        .create_note("alpha", "---\ntitle: Alpha\n---\n\nA")
        .await
        .unwrap();
    let uid = session.state().selected.as_ref().unwrap().uid;
    let source_before = session.state().source.clone();

    session.toggle_bookmark();
    let state = session.state();
    assert!(state.is_bookmarked(&uid));
    assert!(state.is_pinned(&uid), "bookmarked defaults to pinned");
    assert_eq!(state.source, source_before, "no note file change");

    session.toggle_pin();
    let state = session.state();
    assert!(state.is_bookmarked(&uid));
    assert!(!state.is_pinned(&uid), "explicit unpin keeps bookmark");
    assert_eq!(state.source, source_before);

    session.toggle_bookmark();
    let state = session.state();
    assert!(!state.is_bookmarked(&uid));
    assert!(!state.is_pinned(&uid));
}

#[tokio::test]
async fn open_daily_note_creates_then_selects_existing() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    let session = NotesSession::opened(store).await.expect("session opens");
    session.set_daily_note_config("[year]-[month]-[day]", None, None);
    session.open_daily_note().await.expect("open daily note");
    let first = session.state();
    let name = first
        .selected
        .as_ref()
        .expect("selected")
        .as_str()
        .to_owned();
    assert_eq!(name.len(), 10);
    assert!(name.chars().nth(4) == Some('-') && name.chars().nth(7) == Some('-'));
    assert_eq!(first.notes.len(), 1);

    session
        .open_daily_note()
        .await
        .expect("open daily note again");
    let second = session.state();
    assert_eq!(second.notes.len(), 1);
    assert_eq!(second.selected.as_ref().expect("selected").as_str(), name);
}

#[tokio::test]
async fn wikilink_autocomplete_suggests_and_accepts() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    let session = NotesSession::opened(store).await.expect("session opens");
    session
        .create_note("Trip Plan", "---\ntitle: Trip Plan\n---\n\n")
        .await
        .unwrap();
    session
        .create_note("Other", "---\ntitle: Other\n---\n\n")
        .await
        .unwrap();
    session.select_note_by_name("Other").await.unwrap();
    session.start_edit();
    session.set_draft("See [[Trip");
    let state = session.state();
    assert_eq!(state.wikilink_query.as_deref(), Some("Trip"));
    assert!(
        state
            .wikilink_suggestions
            .iter()
            .any(|n| n.title == "Trip Plan")
    );
    session.accept_wikilink_suggestion();
    let state = session.state();
    assert!(state.draft.contains("[[Trip Plan]]"));
}

#[tokio::test]
async fn open_daily_note_uses_template_path() {
    let dir = std::env::temp_dir().join(format!("sheetah-daily-{}", uuid_like()));
    std::fs::create_dir_all(&dir).expect("dir");
    let template = dir.join("daily.md");
    std::fs::write(
        &template,
        "---\ntitle: {{title}}\ndate: {{date}}\n---\n\n# {{title}}\n",
    )
    .expect("template");
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    let session = NotesSession::opened(store).await.expect("session opens");
    session.set_daily_note_config("[year]-[month]-[day]", Some(template), Some(dir.clone()));
    session.open_daily_note().await.expect("open daily note");
    let state = session.state();
    assert!(state.source.contains("date: "));
    assert!(state.source.contains("# "));
    let _ = std::fs::remove_dir_all(dir);
}

fn uuid_like() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{}-{nanos}", std::process::id())
}

#[tokio::test]
async fn random_note_and_bookmark_commands_dispatch() {
    use crate::notes_command::NotesCommand;
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    let session = NotesSession::opened(store).await.expect("session opens");
    session
        .create_note("alpha", "---\ntitle: Alpha\n---\n\nA")
        .await
        .unwrap();
    session
        .create_note("beta", "---\ntitle: Beta\n---\n\nB")
        .await
        .unwrap();

    session
        .dispatch(NotesCommand::ToggleBookmark)
        .await
        .unwrap();
    let uid = session.state().selected.as_ref().unwrap().uid;
    assert!(session.state().is_bookmarked(&uid));

    session.dispatch(NotesCommand::TogglePin).await.unwrap();
    assert!(!session.state().is_pinned(&uid));

    let before = session.state().selected.clone();
    session
        .dispatch(NotesCommand::RandomNote { exclude: vec![] })
        .await
        .unwrap();
    let after = session.state().selected.clone();
    assert!(after.is_some());
    assert_ne!(before, after);
}
