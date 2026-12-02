use crate::error::Result;
use crate::note::{NoteId, NoteSummary, ParsedNote};
use crate::note_store::{InMemoryNoteStore, NoteStore};
use crate::notes_session::NotesSession;
use async_trait::async_trait;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Notify, RwLock};

const TRIP: &str = "---\ntitle: Trip\n---\n\nPacking list.\n";
const PACKING: &str = "---\ntitle: Packing\n---\n\nSee [[Trip]].\n";

async fn store_with_trip_and_packing() -> Arc<RwLock<InMemoryNoteStore>> {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(NoteId::new("Trip").unwrap(), TRIP.to_owned())
            .await
            .unwrap();
        notes
            .put_note(NoteId::new("Packing").unwrap(), PACKING.to_owned())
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
                id: NoteId::new("Packing").unwrap(),
                title: "Packing".to_owned(),
                tags: Vec::new(),
            },
            NoteSummary {
                id: NoteId::new("Trip").unwrap(),
                title: "Trip".to_owned(),
                tags: Vec::new(),
            },
        ]
    );
    assert_eq!(state.selected, Some(NoteId::new("Packing").unwrap()));
    assert_eq!(state.source, PACKING);
    assert!(state.backlinks.is_empty());
    assert_eq!(state.status, "ready");
}

#[tokio::test]
async fn selects_note_and_refreshes_backlinks() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session
        .select_note(NoteId::new("TRIP").unwrap())
        .await
        .expect("trip should load");

    let state = session.state();
    assert_eq!(state.selected, Some(NoteId::new("Trip").unwrap()));
    assert_eq!(state.source, TRIP);
    assert_eq!(
        state.backlinks,
        vec![NoteSummary {
            id: NoteId::new("Packing").unwrap(),
            title: "Packing".to_owned(),
            tags: Vec::new(),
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
    assert_eq!(state.selected, Some(NoteId::new("Trip").unwrap()));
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
                id: NoteId::new("Packing").unwrap(),
                title: "Packing List".to_owned(),
                tags: Vec::new(),
            },
            NoteSummary {
                id: NoteId::new("Trip").unwrap(),
                title: "Trip".to_owned(),
                tags: Vec::new(),
            },
        ]
    );

    let stored = store
        .read()
        .await
        .get_note(&NoteId::new("Packing").unwrap())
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
        .create_note(
            NoteId::new("Packing List").unwrap(),
            "---\ntitle: Packing List\n---\n\nTent.\n",
        )
        .await
        .expect("note should be created");

    let state = session.state();
    assert_eq!(state.selected, Some(NoteId::new("Packing List").unwrap()));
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
    assert_eq!(state.selected, Some(NoteId::new("Trip").unwrap()));
    assert_eq!(state.source, TRIP);
    assert_eq!(state.notes.len(), 1);
    assert_eq!(state.status, "saved");
    assert!(
        store
            .read()
            .await
            .get_note(&NoteId::new("Packing").unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn renames_note_and_keeps_source() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");

    session
        .rename_note(NoteId::new("Weekend Packing").unwrap())
        .await
        .expect("note should rename");

    let state = session.state();
    assert_eq!(
        state.selected,
        Some(NoteId::new("Weekend Packing").unwrap())
    );
    assert_eq!(state.source, PACKING);
    assert_eq!(state.status, "saved");
    assert!(
        store
            .read()
            .await
            .get_note(&NoteId::new("Packing").unwrap())
            .await
            .is_err()
    );
    assert_eq!(
        store
            .read()
            .await
            .get_note(&NoteId::new("Weekend Packing").unwrap())
            .await
            .unwrap()
            .source,
        PACKING
    );
}

#[derive(Debug)]
struct GatedStore {
    inner: InMemoryNoteStore,
    blocked: NoteId,
    enabled: AtomicBool,
    entered: Arc<Notify>,
    gate: Arc<Notify>,
}

impl GatedStore {
    fn new(inner: InMemoryNoteStore, blocked: NoteId) -> Self {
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

    async fn get_note(&self, id: &NoteId) -> Result<ParsedNote> {
        if self.enabled.load(Ordering::SeqCst) && id == &self.blocked {
            self.entered.notify_one();
            self.gate.notified().await;
        }
        self.inner.get_note(id).await
    }

    async fn put_note(&mut self, id: NoteId, source: String) -> Result<ParsedNote> {
        self.inner.put_note(id, source).await
    }

    async fn remove_note(&mut self, id: &NoteId) -> Result<()> {
        self.inner.remove_note(id).await
    }

    async fn backlinks(&self, id: &NoteId) -> Result<Vec<NoteSummary>> {
        self.inner.backlinks(id).await
    }
}

#[tokio::test]
async fn stale_selection_does_not_override_newer_selection() {
    let blocked = NoteId::new("Trip").unwrap();
    let store = Arc::new(RwLock::new(GatedStore::new(
        InMemoryNoteStore::new(),
        blocked.clone(),
    )));
    {
        let mut notes = store.write().await;
        notes
            .put_note(blocked.clone(), TRIP.to_owned())
            .await
            .unwrap();
        notes
            .put_note(NoteId::new("Packing").unwrap(), PACKING.to_owned())
            .await
            .unwrap();
        notes
            .put_note(
                NoteId::new("Map").unwrap(),
                "---\ntitle: Map\n---\n\nRoute.\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    assert_eq!(session.state().selected, Some(NoteId::new("Map").unwrap()));

    store.write().await.block();
    let entered = Arc::clone(&store.read().await.entered);
    let gate = Arc::clone(&store.read().await.gate);
    let slow_session = session.clone();
    let slow =
        tokio::spawn(async move { slow_session.select_note(NoteId::new("Trip").unwrap()).await });

    entered.notified().await;
    session
        .select_note(NoteId::new("Packing").unwrap())
        .await
        .expect("newer selection should load");
    gate.notify_one();
    slow.await
        .expect("slow task should finish")
        .expect("slow select should load");

    let state = session.state();
    assert_eq!(state.selected, Some(NoteId::new("Packing").unwrap()));
    assert_eq!(state.source, PACKING);
}

#[tokio::test]
async fn filters_notes_by_frontmatter_tags() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    {
        let mut notes = store.write().await;
        notes
            .put_note(
                NoteId::new("Trip").unwrap(),
                "---\ntitle: Trip\ntags: [travel, photo]\n---\n\nPacking list.\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                NoteId::new("Packing").unwrap(),
                "---\ntitle: Packing\ntags: [travel]\n---\n\nSee [[Trip]].\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                NoteId::new("Recipe").unwrap(),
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
        .create_note(
            NoteId::new("Recipe").unwrap(),
            "---\ntitle: Recipe\ntags: [food]\n---\n\nSoup.\n",
        )
        .await
        .expect("note should be created");

    assert_eq!(session.state().available_tags, vec!["food".to_owned()]);
}
