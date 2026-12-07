use crate::cursor::{Cursor, CursorMovement};
use crate::error::Result;
use crate::note::{FrontmatterKey, LinkKind, NoteId, NoteSummary, ParsedNote};
use crate::note_store::{FileNoteStore, InMemoryNoteStore, NoteStore};
use crate::notes_session::{NotesInputMode, NotesSearchMode, NotesSession};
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
                aliases: Vec::new(),
            },
            NoteSummary {
                id: NoteId::new("Trip").unwrap(),
                title: "Trip".to_owned(),
                tags: Vec::new(),
                aliases: Vec::new(),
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
                aliases: Vec::new(),
            },
            NoteSummary {
                id: NoteId::new("Trip").unwrap(),
                title: "Trip".to_owned(),
                tags: Vec::new(),
                aliases: Vec::new(),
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
    assert_eq!(
        state.selected,
        Some(NoteId::new("Weekend Packing").unwrap())
    );
    let expected = "---\ntitle: Weekend Packing\n---\n\nSee [[Trip]].\n";
    assert_eq!(state.source, expected);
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
        expected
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

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        self.inner.resolve_link(target).await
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

#[tokio::test]
async fn exposes_parsed_links_of_selected_note() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            NoteId::new("Packing").unwrap(),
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
async fn input_mode_reflects_pending_delete_tag_filter_and_editing() {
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

    session.request_delete();
    assert_eq!(session.state().input_mode(), NotesInputMode::ConfirmDelete);
    session.cancel_delete();
    assert_eq!(session.state().input_mode(), NotesInputMode::List);
}

#[tokio::test]
async fn delete_requires_confirmation_and_cancels_cleanly() {
    let store = store_with_trip_and_packing().await;
    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    let packing = NoteId::new("Packing").unwrap();

    session.request_delete();
    assert_eq!(session.state().pending_delete, Some(packing.clone()));

    session.cancel_delete();
    assert_eq!(session.state().pending_delete, None);
    assert!(store.read().await.get_note(&packing).await.is_ok());

    session.request_delete();
    session.confirm_delete().await.expect("delete confirms");
    let state = session.state();
    assert_eq!(state.pending_delete, None);
    assert_eq!(state.selected, Some(NoteId::new("Trip").unwrap()));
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
                    NoteId::new(name).unwrap(),
                    format!("---\ntitle: {name}\ntags: [{tags}]\n---\n\nBody.\n"),
                )
                .await
                .unwrap();
        }
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    assert_eq!(
        session.state().selected,
        Some(NoteId::new("Alpha").unwrap())
    );

    session.select_adjacent_note(1).await.expect("moves down");
    assert_eq!(session.state().selected, Some(NoteId::new("Beta").unwrap()));

    session.select_adjacent_note(1).await.expect("moves down");
    assert_eq!(
        session.state().selected,
        Some(NoteId::new("Gamma").unwrap())
    );

    session
        .select_adjacent_note(1)
        .await
        .expect("wraps to the first note");
    assert_eq!(
        session.state().selected,
        Some(NoteId::new("Alpha").unwrap())
    );

    session
        .select_adjacent_note(-1)
        .await
        .expect("wraps backwards");
    assert_eq!(
        session.state().selected,
        Some(NoteId::new("Gamma").unwrap())
    );

    session.set_tag_filter_draft("#topic-a");
    session.apply_tag_filter().await.expect("filter applies");
    session
        .select_adjacent_note(1)
        .await
        .expect("out-of-filter selection moves to the first visible note");
    assert_eq!(
        session.state().selected,
        Some(NoteId::new("Alpha").unwrap())
    );

    session
        .select_adjacent_note(1)
        .await
        .expect("moves within filtered notes");
    assert_eq!(session.state().selected, Some(NoteId::new("Beta").unwrap()));

    session
        .select_adjacent_note(1)
        .await
        .expect("wraps within filtered notes");
    assert_eq!(
        session.state().selected,
        Some(NoteId::new("Alpha").unwrap())
    );
}

#[tokio::test]
async fn exposes_rendered_body_without_frontmatter() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            NoteId::new("Trip").unwrap(),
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
            NoteId::new("Weekend Away").unwrap(),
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

    assert_eq!(
        session.state().selected,
        Some(NoteId::new("Weekend Away").unwrap())
    );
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
    assert_eq!(state.selected, Some(NoteId::new("Map Ideas").unwrap()));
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
                NoteId::new("Weekend Away").unwrap(),
                "---\ntitle: Weekend Away\naliases: [Trip]\n---\n\nBody.\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                NoteId::new("Packing").unwrap(),
                "---\ntitle: Packing\n---\n\nSee [[Trip]].\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session
        .select_note(NoteId::new("Weekend Away").unwrap())
        .await
        .expect("selects by id");

    assert_eq!(
        session.state().backlinks,
        vec![NoteSummary {
            id: NoteId::new("Packing").unwrap(),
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
                NoteId::new("Trip").unwrap(),
                "---\ntitle: Trip\n---\n\nThe plan.\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                NoteId::new("Packing").unwrap(),
                "---\ntitle: Packing\n---\n\nSee [[Trip|the trip]], [[trip.md]], ![[Trip]] and [budget](Trip.md).\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(Arc::clone(&store))
        .await
        .expect("session opens");
    session
        .select_note(NoteId::new("Trip").unwrap())
        .await
        .expect("selects trip");
    session
        .rename_note("Journey")
        .await
        .expect("note should rename");

    let state = session.state();
    assert_eq!(state.selected, Some(NoteId::new("Journey").unwrap()));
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
        .get_note(&NoteId::new("Packing").unwrap())
        .await
        .unwrap();
    assert_eq!(
        packing.source,
        "---\ntitle: Packing\n---\n\nSee [[Journey|the trip]], [[Journey.md]], ![[Journey]] and [budget](Journey.md).\n"
    );

    session
        .select_note(NoteId::new("Journey").unwrap())
        .await
        .expect("selects renamed note");
    assert_eq!(
        session.state().backlinks,
        vec![NoteSummary {
            id: NoteId::new("Packing").unwrap(),
            title: "Packing".to_owned(),
            tags: Vec::new(),
            aliases: Vec::new(),
        }]
    );
    assert!(
        store
            .read()
            .await
            .get_note(&NoteId::new("Trip").unwrap())
            .await
            .is_err()
    );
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
    session.undo();
    session.start_edit();
    // A fresh edit session discards the previous undo history.
    session.redo();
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

    session.undo();
    assert_eq!(
        session.state().draft,
        "---\ntitle: Packing\n---\n\nSee [[Trip]].\n"
    );
    session.undo();
    // The empty history is a no-op.
    session.undo();

    session.redo();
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

    session.undo();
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
                NoteId::new("spring-trip").unwrap(),
                "---\ntitle: Spring Trip\naliases: [Falls]\n---\n\nTent and sleeping bag.\n"
                    .to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                NoteId::new("packing").unwrap(),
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
    assert_eq!(
        session.state().search_mode,
        Some(NotesSearchMode::QuickSwitch)
    );

    session.set_search_query("falls");
    session.run_search().await.expect("search runs");
    let state = session.state();
    assert_eq!(state.search_results.len(), 1);
    assert_eq!(
        state.search_results[0].id,
        NoteId::new("spring-trip").unwrap()
    );

    session
        .open_selected_search_result()
        .await
        .expect("result opens");
    let state = session.state();
    assert_eq!(state.search_mode, None);
    assert_eq!(state.search_query, "");
    assert_eq!(state.selected, Some(NoteId::new("spring-trip").unwrap()));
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
    assert_eq!(session.state().search_mode, Some(NotesSearchMode::FullText));
    session.set_search_query("SLEEPING");
    session.run_search().await.expect("search runs");

    let state = session.state();
    assert_eq!(state.search_results.len(), 1);
    let hit = &state.search_results[0];
    assert_eq!(hit.id, NoteId::new("spring-trip").unwrap());
    assert_eq!(hit.line, 1);
    assert!(hit.detail.contains("sleeping"));

    session
        .open_selected_search_result()
        .await
        .expect("result opens");
    assert_eq!(
        session.state().selected,
        Some(NoteId::new("spring-trip").unwrap())
    );
}

#[tokio::test]
async fn full_text_search_is_empty_until_a_query_is_typed_and_cancels_cleanly() {
    let store = store_for_search().await;
    let session = NotesSession::opened(store).await.expect("session opens");

    session.begin_full_text_search();
    session.run_search().await.expect("search runs");
    assert!(session.state().search_results.is_empty());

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
    session
        .create_note(NoteId::new("History").unwrap(), String::new())
        .await?;
    session.start_edit();
    for _ in 0..101 {
        session.insert_text("x");
    }
    for _ in 0..100 {
        assert!(session.undo());
    }
    assert_eq!(session.state().draft, "x");
    assert!(!session.undo());
    Ok(())
}

#[tokio::test]
async fn inserting_text_splits_only_at_utf8_boundaries() -> Result<()> {
    let session = NotesSession::opened(Arc::new(RwLock::new(InMemoryNoteStore::new()))).await?;
    session
        .create_note(NoteId::new("Unicode").unwrap(), "aéx".to_owned())
        .await?;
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
            NoteId::new("Trip").unwrap(),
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
                NoteId::new("Trip").unwrap(),
                "---\ntitle: Trip\n---\n\nBefore\n\n![[Packing]]\n\n![[Getaway]]\n\n![[map.png]]\n"
                    .to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                NoteId::new("Packing").unwrap(),
                "---\ntitle: Packing\n---\n\nSocks and stove.\n".to_owned(),
            )
            .await
            .unwrap();
        notes
            .put_note(
                NoteId::new("Weekend Away").unwrap(),
                "---\ntitle: Weekend Away\naliases: [Getaway]\n---\n\nBring tea.\n".to_owned(),
            )
            .await
            .unwrap();
    }

    let session = NotesSession::opened(store).await.expect("session opens");
    session
        .select_note(NoteId::new("Trip").unwrap())
        .await
        .expect("trip loads");

    let state = session.state();
    assert_eq!(state.transclusions.len(), 2);
    assert_eq!(state.transclusions["packing"].title, "Packing");
    assert_eq!(state.transclusions["packing"].body, "Socks and stove.\n");
    assert_eq!(state.transclusions["weekend-away"].title, "Weekend Away");
    assert_eq!(state.transclusions["weekend-away"].body, "Bring tea.\n");
}

#[tokio::test]
async fn edits_a_frontmatter_property_from_the_panel() {
    let store = Arc::new(RwLock::new(InMemoryNoteStore::new()));
    store
        .write()
        .await
        .put_note(
            NoteId::new("Trip").unwrap(),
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
        .get_note(&NoteId::new("Trip").unwrap())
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
            NoteId::new("Trip").unwrap(),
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
        .get_note(&NoteId::new("Trip").unwrap())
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
            NoteId::new("Trip").unwrap(),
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

    assert!(!session.undo());
    assert!(!session.redo());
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

    session.confirm_delete().await.expect("nothing pending");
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
        .create_note(NoteId::new("Empty").unwrap(), String::new())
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

    assert!(
        session
            .select_note(NoteId::new("Missing").unwrap())
            .await
            .is_err()
    );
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
