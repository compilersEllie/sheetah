//! Shared notes session used by every frontend.
//!
//! Frontends own input mapping and rendering only. Opening notes, selecting, editing, saving,
//! deleting, and backlink lookup live here so the GPUI shell and TUI cannot drift.

use crate::error::{Result, SheetahError};
use crate::note::{NoteId, NoteLink, NoteSummary, ParsedNote, retitle_source, rewrite_note_links};
use crate::note_store::NoteStore;
use crate::session::error_status;
use crate::tags::parse_tag_query;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

/// Which input mode a notes frontend is in. Both frontends use this instead of re-deriving mode
/// priority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotesInputMode {
    ConfirmDelete,
    TagFilter,
    Editing,
    List,
}

/// All state a frontend needs in order to render the notes view.
#[derive(Clone, Debug, Default)]
pub struct NotesState {
    pub notes: Vec<NoteSummary>,
    pub selected: Option<NoteId>,
    /// Last saved source of the selected note.
    pub source: String,
    /// Rendered-document text of the selected note, excluding frontmatter.
    pub body: String,
    /// In-progress editor buffer; equals `source` when not editing.
    pub draft: String,
    pub editing: bool,
    pub backlinks: Vec<NoteSummary>,
    /// Internal links and embeds parsed from the selected note's body.
    pub links: Vec<NoteLink>,
    /// Every tag used by a note, sorted and deduplicated.
    pub available_tags: Vec<String>,
    pub tag_filter: Option<String>,
    pub tag_filter_draft: String,
    pub tag_filter_editing: bool,
    pub pending_delete: Option<NoteId>,
    /// User-visible command result: `loading`, `ready`, `saved`, or `error: ...`.
    pub status: String,
}

impl NotesState {
    /// The text a frontend should display: the draft while editing, otherwise the saved source.
    pub fn displayed_source(&self) -> &str {
        if self.editing {
            &self.draft
        } else {
            &self.source
        }
    }

    pub fn title(&self) -> &str {
        self.selected
            .as_ref()
            .and_then(|id| {
                self.notes
                    .iter()
                    .find(|note| &note.id == id)
                    .map(|note| note.title.as_str())
            })
            .unwrap_or("Untitled")
    }

    /// Notes matching the active tag filter, in list order.
    pub fn visible_notes(&self) -> Vec<NoteSummary> {
        match &self.tag_filter {
            Some(tag) => self
                .notes
                .iter()
                .filter(|note| note.tags.iter().any(|candidate| candidate == tag))
                .cloned()
                .collect(),
            None => self.notes.clone(),
        }
    }

    pub fn input_mode(&self) -> NotesInputMode {
        if self.pending_delete.is_some() {
            NotesInputMode::ConfirmDelete
        } else if self.tag_filter_editing {
            NotesInputMode::TagFilter
        } else if self.editing {
            NotesInputMode::Editing
        } else {
            NotesInputMode::List
        }
    }

    fn replace_notes(&mut self, notes: Vec<NoteSummary>) {
        let mut tags = BTreeSet::new();
        for note in &notes {
            tags.extend(note.tags.iter().cloned());
        }
        self.available_tags = tags.into_iter().collect();
        self.notes = notes;
    }

    /// Show a freshly loaded note: selection, saved source, draft, body, and parsed links.
    fn load_note(&mut self, note: &ParsedNote) {
        self.selected = Some(note.id.clone());
        self.source.clone_from(&note.source);
        self.body.clone_from(&note.body);
        self.draft.clone_from(&note.source);
        self.links = note.links.clone();
        self.editing = false;
    }

    /// Clear the selection when the last note is gone.
    fn clear_note(&mut self) {
        self.selected = None;
        self.source.clear();
        self.body.clear();
        self.draft.clear();
        self.links.clear();
        self.editing = false;
    }
}

/// A cloneable handle to one notes session. State is shared so async commands can run while the
/// UI keeps rendering the latest snapshot.
pub struct NotesSession<S: NoteStore> {
    store: Arc<RwLock<S>>,
    state: Arc<Mutex<NotesState>>,
    version: Arc<Mutex<u64>>,
}

impl<S: NoteStore> Clone for NotesSession<S> {
    fn clone(&self) -> Self {
        Self {
            store: Arc::clone(&self.store),
            state: Arc::clone(&self.state),
            version: Arc::clone(&self.version),
        }
    }
}

impl<S: NoteStore> NotesSession<S> {
    /// Construct a session before the store is read. Frontends can render the loading state
    /// immediately and call [`NotesSession::open`] from an async task.
    pub fn new(store: Arc<RwLock<S>>) -> Self {
        Self {
            store,
            state: Arc::new(Mutex::new(NotesState {
                status: "loading".to_owned(),
                ..NotesState::default()
            })),
            version: Arc::new(Mutex::new(0)),
        }
    }

    /// Convenience constructor that also loads the note list.
    pub async fn opened(store: Arc<RwLock<S>>) -> Result<Self> {
        let session = Self::new(store);
        session.open().await?;
        Ok(session)
    }

    /// Load the note list and select the first note, if any.
    pub async fn open(&self) -> Result<()> {
        let expected = self.bump();
        let store = Arc::clone(&self.store);

        let result = async move {
            let store = store.read().await;
            let notes = store.list_notes().await?;
            let Some(first) = notes.first().map(|note| note.id.clone()) else {
                return Ok::<_, SheetahError>((notes, None, Vec::new()));
            };
            let note = store.get_note(&first).await?;
            let backlinks = store.backlinks(&first).await?;
            Ok((notes, Some(note), backlinks))
        }
        .await;

        match result {
            Ok((notes, note, backlinks)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    match &note {
                        Some(note) => state.load_note(note),
                        None => state.clear_note(),
                    }
                    state.backlinks = backlinks;
                    state.tag_filter = None;
                    state.tag_filter_editing = false;
                    state.tag_filter_draft.clear();
                    state.status = "ready".to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Take a snapshot of the state for rendering or input handling.
    pub fn state(&self) -> NotesState {
        self.state.lock().expect("notes state lock").clone()
    }

    /// Load one note and its backlinks, replacing the current selection.
    pub async fn select_note(&self, id: NoteId) -> Result<()> {
        if self
            .state
            .lock()
            .expect("notes state lock")
            .selected
            .as_ref()
            == Some(&id)
        {
            return Ok(());
        }
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let selected = id.clone();

        let result = async move {
            let store = store.read().await;
            let note = store.get_note(&selected).await?;
            let backlinks = store.backlinks(&selected).await?;
            Ok::<_, SheetahError>((note, backlinks))
        }
        .await;

        match result {
            Ok((note, backlinks)) => {
                self.try_apply(expected, |state| {
                    state.load_note(&note);
                    state.backlinks = backlinks;
                    state.status = "ready".to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Follow an internal link target such as `Trip` or `Trip.md`. Frontmatter aliases resolve
    /// to their note; a target no note answers to creates a new note titled after the link.
    pub async fn follow_link(&self, target: &str) -> Result<()> {
        let id = NoteId::new(target)?;
        let store = Arc::clone(&self.store);
        let wanted = id.clone();

        let resolved = async move {
            let store = store.read().await;
            store.resolve_link(wanted.as_str()).await
        }
        .await?;

        match resolved {
            Some(resolved) => self.select_note(resolved).await,
            None => {
                let title = link_display_name(target);
                self.create_note(id, format!("---\ntitle: {title}\n---\n\n"))
                    .await
            }
        }
    }

    /// Move to the next or previous visible note, wrapping around. Note navigation is shared
    /// domain behavior so frontends do not implement different ordering rules.
    pub async fn select_adjacent_note(&self, direction: i32) -> Result<()> {
        let next = {
            let state = self.state.lock().expect("notes state lock");
            let visible = state.visible_notes();
            if visible.is_empty() {
                return Ok(());
            }
            let current = state
                .selected
                .as_ref()
                .and_then(|id| visible.iter().position(|note| &note.id == id));
            let index = match current {
                Some(current) => {
                    (current as i32 + direction).rem_euclid(visible.len() as i32) as usize
                }
                None => 0,
            };
            visible[index].id.clone()
        };
        self.select_note(next).await
    }

    /// Begin editing the selected note with the saved source as the initial draft.
    pub fn start_edit(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        if state.selected.is_none() {
            return;
        }
        state.editing = true;
        state.draft = state.source.clone();
        if state.status.starts_with("error:") {
            state.status = "ready".to_owned();
        }
    }

    /// Replace the whole editor draft, used by single-line widgets and paste handlers.
    pub fn set_draft(&self, text: impl Into<String>) {
        let mut state = self.state.lock().expect("notes state lock");
        state.editing = true;
        state.draft = text.into();
    }

    pub fn push_edit_char(&self, character: char) {
        self.state
            .lock()
            .expect("notes state lock")
            .draft
            .push(character);
    }

    pub fn pop_edit_char(&self) {
        self.state.lock().expect("notes state lock").draft.pop();
    }

    /// Discard the draft and invalidate any in-flight save.
    pub fn cancel_edit(&self) {
        if !self.state.lock().expect("notes state lock").editing {
            return;
        }
        self.bump();
        let mut state = self.state.lock().expect("notes state lock");
        state.editing = false;
        state.draft = state.source.clone();
        if state.status.starts_with("error:") {
            state.status = "ready".to_owned();
        }
    }

    /// Open the tag search input, seeding it with the active filter.
    pub fn begin_tag_filter(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        state.tag_filter_editing = true;
        state.tag_filter_draft = draft_for(state.tag_filter.as_deref());
        if state.status.starts_with("error:") {
            state.status = "ready".to_owned();
        }
    }

    pub fn push_tag_filter_char(&self, character: char) {
        let mut state = self.state.lock().expect("notes state lock");
        state.tag_filter_editing = true;
        state.tag_filter_draft.push(character);
    }

    /// Replace the whole tag query, used by single-line widgets and paste handlers.
    pub fn set_tag_filter_draft(&self, text: impl Into<String>) {
        let mut state = self.state.lock().expect("notes state lock");
        state.tag_filter_editing = true;
        state.tag_filter_draft = text.into();
    }

    pub fn pop_tag_filter_char(&self) {
        self.state
            .lock()
            .expect("notes state lock")
            .tag_filter_draft
            .pop();
    }

    pub fn cancel_tag_filter(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        state.tag_filter_editing = false;
        state.tag_filter_draft = draft_for(state.tag_filter.as_deref());
        if state.status.starts_with("error:") {
            state.status = "ready".to_owned();
        }
    }

    /// Apply the typed `#tag` query to the visible note list.
    pub async fn apply_tag_filter(&self) -> Result<()> {
        let draft = self
            .state
            .lock()
            .expect("notes state lock")
            .tag_filter_draft
            .clone();
        let Some(tag) = parse_tag_query(&draft) else {
            self.state.lock().expect("notes state lock").status =
                "error: enter a tag like #travel".to_owned();
            return Ok(());
        };
        let mut state = self.state.lock().expect("notes state lock");
        state.tag_filter_draft = format!("#{tag}");
        state.tag_filter = Some(tag);
        state.tag_filter_editing = false;
        state.status = "ready".to_owned();
        Ok(())
    }

    pub async fn clear_tag_filter(&self) -> Result<()> {
        let mut state = self.state.lock().expect("notes state lock");
        state.tag_filter = None;
        state.tag_filter_editing = false;
        state.tag_filter_draft.clear();
        state.status = "ready".to_owned();
        Ok(())
    }

    /// Ask for confirmation before deleting the selected note.
    pub fn request_delete(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        state.pending_delete = state.selected.clone();
    }

    pub fn cancel_delete(&self) {
        self.state.lock().expect("notes state lock").pending_delete = None;
    }

    /// Delete the note confirmed by [`NotesSession::request_delete`].
    pub async fn confirm_delete(&self) -> Result<()> {
        {
            let mut state = self.state.lock().expect("notes state lock");
            let Some(pending) = state.pending_delete.clone() else {
                return Ok(());
            };
            state.pending_delete = None;
            if state.selected.as_ref() != Some(&pending) {
                return Ok(());
            }
        }
        self.delete_note().await
    }

    /// Persist the editor draft and refresh the list title and backlinks.
    pub async fn commit_edit(&self) -> Result<()> {
        let (id, source) = {
            let state = self.state.lock().expect("notes state lock");
            let Some(id) = state.selected.clone() else {
                return Ok(());
            };
            (id, state.draft.clone())
        };
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let note_id = id.clone();

        let result = async move {
            let mut store = store.write().await;
            let note = store.put_note(note_id.clone(), source).await?;
            let notes = store.list_notes().await?;
            let backlinks = store.backlinks(&note_id).await?;
            Ok::<_, SheetahError>((note, notes, backlinks))
        }
        .await;

        match result {
            Ok((note, notes, backlinks)) => {
                self.try_apply(expected, |state| {
                    if state.selected.as_ref() != Some(&id) {
                        return;
                    }
                    state.replace_notes(notes);
                    state.load_note(&note);
                    state.backlinks = backlinks;
                    state.status = "saved".to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Create a note and select it. Existing notes with the same id are replaced.
    pub async fn create_note(&self, id: NoteId, source: impl Into<String>) -> Result<()> {
        let source = source.into();
        let expected = self.bump();
        let store = Arc::clone(&self.store);

        let result = async move {
            let mut store = store.write().await;
            let note = store.put_note(id, source).await?;
            let notes = store.list_notes().await?;
            let backlinks = store.backlinks(&note.id).await?;
            Ok::<_, SheetahError>((note, notes, backlinks))
        }
        .await;

        match result {
            Ok((note, notes, backlinks)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    state.load_note(&note);
                    state.backlinks = backlinks;
                    state.status = "saved".to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Delete the selected note and select the next one in list order.
    pub async fn delete_note(&self) -> Result<()> {
        let Some(id) = self
            .state
            .lock()
            .expect("notes state lock")
            .selected
            .clone()
        else {
            return Ok(());
        };
        let expected = self.bump();
        let store = Arc::clone(&self.store);

        let result = async move {
            let mut store = store.write().await;
            store.remove_note(&id).await?;
            let notes = store.list_notes().await?;
            let next = notes.first().map(|note| note.id.clone());
            let (note, backlinks) = match &next {
                Some(next) => {
                    let note = store.get_note(next).await?;
                    let backlinks = store.backlinks(next).await?;
                    (Some(note), backlinks)
                }
                None => (None, Vec::new()),
            };
            Ok::<_, SheetahError>((notes, note, backlinks))
        }
        .await;

        match result {
            Ok((notes, note, backlinks)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    match &note {
                        Some(note) => state.load_note(note),
                        None => state.clear_note(),
                    }
                    state.backlinks = backlinks;
                    state.pending_delete = None;
                    state.status = "saved".to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Rename the selected note to `name`: the note's own frontmatter title becomes the new
    /// name, and every other note's links to it are rewritten, so nothing dangles.
    pub async fn rename_note(&self, name: &str) -> Result<()> {
        let new_id = NoteId::new(name)?;
        let Some(old_id) = self
            .state
            .lock()
            .expect("notes state lock")
            .selected
            .clone()
        else {
            return Ok(());
        };
        if old_id == new_id {
            return Ok(());
        }
        let expected = self.bump();
        let store = Arc::clone(&self.store);

        let result = async move {
            let mut store = store.write().await;
            let note = store.get_note(&old_id).await?;
            let renamed = store
                .put_note(new_id.clone(), retitle_source(&note.source, name))
                .await?;
            // Rewrite inbound links in every other note so `[[Old]]` never dangles.
            for summary in store.list_notes().await? {
                if summary.id == old_id || summary.id == renamed.id {
                    continue;
                }
                let other = store.get_note(&summary.id).await?;
                let rewritten = rewrite_note_links(&other.source, old_id.as_str(), name);
                if rewritten != other.source {
                    store.put_note(summary.id.clone(), rewritten).await?;
                }
            }
            store.remove_note(&old_id).await?;
            let notes = store.list_notes().await?;
            let backlinks = store.backlinks(&renamed.id).await?;
            Ok::<_, SheetahError>((renamed, notes, backlinks))
        }
        .await;

        match result {
            Ok((note, notes, backlinks)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    state.load_note(&note);
                    state.backlinks = backlinks;
                    state.status = "saved".to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Advance the session version and return the value a completion must still see to apply.
    fn bump(&self) -> u64 {
        let mut version = self.version.lock().expect("notes version lock");
        *version += 1;
        *version
    }

    /// Check the captured version and mutate the state atomically. Holding the version lock across
    /// the state write prevents a newer command from bumping the version in between.
    fn try_apply(&self, expected: u64, apply: impl FnOnce(&mut NotesState)) {
        let version = self.version.lock().expect("notes version lock");
        if *version != expected {
            return;
        }
        let mut state = self.state.lock().expect("notes state lock");
        apply(&mut state);
    }

    fn apply_error(&self, expected: u64, error: &SheetahError) {
        let status = error_status(error);
        self.try_apply(expected, |state| state.status = status);
    }
}

fn draft_for(tag: Option<&str>) -> String {
    tag.map_or_else(String::new, |tag| format!("#{tag}"))
}

/// The human title for a note created from a link: the typed target without `./` or `.md`.
fn link_display_name(target: &str) -> String {
    let trimmed = target.trim().strip_prefix("./").unwrap_or(target.trim());
    trimmed
        .strip_suffix(".md")
        .or_else(|| trimmed.strip_suffix(".MD"))
        .unwrap_or(trimmed)
        .to_owned()
}
