//! Shared notes session used by every frontend.
//!
//! Frontends own input mapping and rendering only. Opening notes, selecting, editing, saving,
//! deleting, and backlink lookup live here so the GPUI shell and TUI cannot drift.

use crate::cursor::{
    Cursor, CursorMovement, byte_offset, char_offset, clamp_cursor, cursor_for_char_offset,
    selection_range,
};
use crate::error::{Result, SheetahError};
use crate::note::{
    Frontmatter, FrontmatterKey, LinkKind, NoteId, NoteLink, NoteSummary, ParsedNote,
    resolve_media_path, retitle_source, rewrite_note_links, set_frontmatter_property,
};
use crate::note_search::{SearchHit, body_search_hits, quick_switch_hits};
use crate::note_store::NoteStore;
use crate::session::error_status;
use crate::tags::parse_tag_query;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::RwLock;

/// Which input mode a notes frontend is in. Both frontends use this instead of re-deriving mode
/// priority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotesInputMode {
    ConfirmDelete,
    Search,
    TagFilter,
    Property,
    Editing,
    List,
}

/// Which find overlay is open, if any. The quick switcher ranks titles and aliases; full-text
/// search matches note bodies and shows a snippet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotesSearchMode {
    QuickSwitch,
    FullText,
}

/// One embedded note shown inline by the selected note.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NoteTransclusion {
    pub id: NoteId,
    pub title: String,
    /// Rendered-document text of the embedded note, excluding frontmatter.
    pub body: String,
}

/// An in-progress edit of one frontmatter property.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PropertyEdit {
    pub key: FrontmatterKey,
    pub draft: String,
}

/// Everything a frontend renders alongside the selected note, derived from the note store.
#[derive(Clone, Debug, Default)]
struct NoteView {
    backlinks: Vec<NoteSummary>,
    media_root: Option<PathBuf>,
    transclusions: BTreeMap<String, NoteTransclusion>,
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
    /// Embedded notes shown inline, keyed by the normalized target id.
    pub transclusions: BTreeMap<String, NoteTransclusion>,
    /// Root directory media embeds resolve against, when the store is backed by a vault.
    pub media_root: Option<PathBuf>,
    /// Every tag used by a note, sorted and deduplicated.
    pub available_tags: Vec<String>,
    pub tag_filter: Option<String>,
    pub tag_filter_draft: String,
    pub tag_filter_editing: bool,
    /// Active find overlay, if any.
    pub search_mode: Option<NotesSearchMode>,
    pub search_query: String,
    pub search_results: Vec<SearchHit>,
    pub search_selected: usize,
    pub pending_delete: Option<NoteId>,
    /// Parsed frontmatter of the selected note, shown in the properties panel.
    pub frontmatter: Frontmatter,
    /// Inline property edit in progress, if any.
    pub property_edit: Option<PropertyEdit>,
    /// Editing cursor: line and character column within the draft.
    pub cursor: Cursor,
    /// Selection anchor; the selection runs from here to [`NotesState::cursor`].
    pub selection_anchor: Option<Cursor>,
    /// User-visible command result: `loading`, `ready`, `saved`, or `error: ...`.
    pub status: String,
}

impl NotesState {
    /// Filesystem path for an embedded media target, when the note store has a vault root. Targets
    /// that escape the vault or are URLs do not resolve.
    pub fn media_path(&self, target: &str) -> Option<PathBuf> {
        resolve_media_path(self.media_root.as_deref()?, target)
    }

    /// True while an edit session has changes the note does not yet have on disk.
    pub fn is_dirty(&self) -> bool {
        self.editing && self.draft != self.source
    }

    /// The ordered character range of the current selection, empty when nothing is selected.
    fn selected_range(&self) -> std::ops::Range<usize> {
        match self.selection_anchor {
            Some(anchor) => selection_range(&self.draft, anchor, self.cursor),
            None => {
                let offset = char_offset(&self.draft, self.cursor);
                offset..offset
            }
        }
    }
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
        } else if self.search_mode.is_some() {
            NotesInputMode::Search
        } else if self.tag_filter_editing {
            NotesInputMode::TagFilter
        } else if self.property_edit.is_some() {
            NotesInputMode::Property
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

    /// Show a freshly loaded note: selection, saved source, draft, body, parsed links, and the
    /// store-derived view (backlinks, media root, transclusions).
    fn load_note(&mut self, note: &ParsedNote, view: NoteView) {
        self.selected = Some(note.id.clone());
        self.source.clone_from(&note.source);
        self.body.clone_from(&note.body);
        self.draft.clone_from(&note.source);
        self.links = note.links.clone();
        self.frontmatter = note.frontmatter.clone();
        self.property_edit = None;
        self.backlinks = view.backlinks;
        self.media_root = view.media_root;
        self.transclusions = view.transclusions;
        self.editing = false;
    }

    /// Clear the selection when the last note is gone.
    fn clear_note(&mut self) {
        self.selected = None;
        self.source.clear();
        self.body.clear();
        self.draft.clear();
        self.links.clear();
        self.frontmatter = Frontmatter::default();
        self.property_edit = None;
        self.backlinks.clear();
        self.transclusions.clear();
        self.media_root = None;
        self.editing = false;
    }
}

/// Load everything derived from a note's stored context: backlinks, the media root, and the
/// bodies of embedded notes. Transclusion is one level deep; embedded notes' own embeds are not
/// expanded, which also makes cycles impossible.
async fn load_note_view<S: NoteStore>(store: &S, note: &ParsedNote) -> Result<NoteView> {
    let backlinks = store.backlinks(&note.id).await?;
    let media_root = store.media_root();
    let mut transclusions = BTreeMap::new();
    for link in &note.links {
        if !link.embed || link.kind != LinkKind::Note {
            continue;
        }
        let Some(target) = store.resolve_link(&link.target).await? else {
            continue;
        };
        if target == note.id || transclusions.contains_key(target.as_str()) {
            continue;
        }
        let embedded = store.get_note(&target).await?;
        transclusions.insert(
            target.as_str().to_owned(),
            NoteTransclusion {
                id: target,
                title: embedded.summary().title,
                body: embedded.body,
            },
        );
    }
    Ok(NoteView {
        backlinks,
        media_root,
        transclusions,
    })
}

/// A cloneable handle to one notes session. State is shared so async commands can run while the
/// UI keeps rendering the latest snapshot.
pub struct NotesSession<S: NoteStore> {
    store: Arc<RwLock<S>>,
    state: Arc<Mutex<NotesState>>,
    version: Arc<Mutex<u64>>,
    undo_stack: Arc<Mutex<VecDeque<EditorSnapshot>>>,
    redo_stack: Arc<Mutex<VecDeque<EditorSnapshot>>>,
}

/// One restorable point of an edit session.
#[derive(Clone)]
struct EditorSnapshot {
    draft: String,
    cursor: Cursor,
    selection_anchor: Option<Cursor>,
}

impl EditorSnapshot {
    fn of(state: &NotesState) -> Self {
        Self {
            draft: state.draft.clone(),
            cursor: state.cursor,
            selection_anchor: state.selection_anchor,
        }
    }

    fn apply(&self, state: &mut NotesState) {
        state.draft = self.draft.clone();
        state.cursor = self.cursor;
        state.selection_anchor = self.selection_anchor;
    }
}

/// Undo history per edit session, bounded so long typing sessions cannot grow without limit.
const HISTORY_LIMIT: usize = 100;

fn push_undo(
    undo: &Mutex<VecDeque<EditorSnapshot>>,
    redo: &Mutex<VecDeque<EditorSnapshot>>,
    snapshot: EditorSnapshot,
) {
    let mut undo = undo.lock().expect("undo lock");
    if undo.len() == HISTORY_LIMIT {
        undo.pop_front();
    }
    undo.push_back(snapshot);
    drop(undo);
    redo.lock().expect("redo lock").clear();
}

impl<S: NoteStore> Clone for NotesSession<S> {
    fn clone(&self) -> Self {
        Self {
            store: Arc::clone(&self.store),
            state: Arc::clone(&self.state),
            version: Arc::clone(&self.version),
            undo_stack: Arc::clone(&self.undo_stack),
            redo_stack: Arc::clone(&self.redo_stack),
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
            undo_stack: Arc::new(Mutex::new(VecDeque::new())),
            redo_stack: Arc::new(Mutex::new(VecDeque::new())),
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
                return Ok::<_, SheetahError>((notes, None, NoteView::default()));
            };
            let note = store.get_note(&first).await?;
            let view = load_note_view(&*store, &note).await?;
            Ok((notes, Some(note), view))
        }
        .await;

        match result {
            Ok((notes, note, view)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    match &note {
                        Some(note) => state.load_note(note, view),
                        None => state.clear_note(),
                    }
                    state.tag_filter = None;
                    state.tag_filter_editing = false;
                    state.tag_filter_draft.clear();
                    state.search_mode = None;
                    state.search_query.clear();
                    state.search_results.clear();
                    state.search_selected = 0;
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
            let view = load_note_view(&*store, &note).await?;
            Ok::<_, SheetahError>((note, view))
        }
        .await;

        match result {
            Ok((note, view)) => {
                self.try_apply(expected, |state| {
                    state.load_note(&note, view);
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
        state.cursor = Cursor::default();
        state.selection_anchor = None;
        if state.status.starts_with("error:") {
            state.status = "ready".to_owned();
        }
        self.clear_history();
    }

    /// Replace the whole editor draft, used by single-line widgets. The cursor moves to the end.
    pub fn set_draft(&self, text: impl Into<String>) {
        let mut state = self.state.lock().expect("notes state lock");
        let text = text.into();
        state.cursor = cursor_for_char_offset(&text, usize::MAX);
        state.selection_anchor = None;
        state.editing = true;
        state.draft = text;
    }

    /// Insert text at the cursor, replacing any selection. The cursor lands after the insert, so
    /// pasting multi-line text works like every editor.
    pub fn insert_text(&self, text: &str) {
        let mut state = self.state.lock().expect("notes state lock");
        if !state.editing {
            return;
        }
        let snapshot = EditorSnapshot::of(&state);
        let range = state.selected_range();
        let start = byte_offset(&state.draft, range.start);
        let end = byte_offset(&state.draft, range.end);
        let inserted_chars = text.chars().count();
        state.draft.replace_range(start..end, text);
        state.cursor = cursor_for_char_offset(&state.draft, range.start + inserted_chars);
        state.selection_anchor = None;
        push_undo(&self.undo_stack, &self.redo_stack, snapshot);
    }

    /// Delete the selection, or the character before the cursor when nothing is selected. At
    /// column zero this joins the previous line.
    pub fn backspace(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        if !state.editing {
            return;
        }
        let snapshot = EditorSnapshot::of(&state);
        let range = state.selected_range();
        let range = if range.is_empty() {
            let offset = char_offset(&state.draft, state.cursor);
            if offset == 0 {
                return;
            }
            offset - 1..offset
        } else {
            range
        };
        let start = byte_offset(&state.draft, range.start);
        let end = byte_offset(&state.draft, range.end);
        state.draft.replace_range(start..end, "");
        state.cursor = cursor_for_char_offset(&state.draft, range.start);
        state.selection_anchor = None;
        push_undo(&self.undo_stack, &self.redo_stack, snapshot);
    }

    /// Move the cursor; `extend` turns the movement into a selection edit, anchored where it
    /// started.
    pub fn move_cursor(&self, movement: CursorMovement, extend: bool) {
        let mut state = self.state.lock().expect("notes state lock");
        let origin = state.cursor;
        state.cursor = crate::cursor::move_cursor(&state.draft, state.cursor, movement);
        state.selection_anchor = if extend {
            state.selection_anchor.or(Some(origin))
        } else {
            None
        };
    }

    /// Select the whole draft.
    pub fn select_all(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        state.selection_anchor = Some(Cursor::default());
        state.cursor = cursor_for_char_offset(&state.draft, usize::MAX);
    }

    /// Place the cursor on a line, keeping the column where the line allows it. Line clicks use
    /// this; a plain click also clears the selection.
    pub fn cursor_to_line(&self, line: usize) {
        let mut state = self.state.lock().expect("notes state lock");
        state.cursor = clamp_cursor(
            &state.draft,
            Cursor {
                line,
                column: state.cursor.column,
            },
        );
        state.selection_anchor = None;
    }

    /// Step back through this edit session's history. Returns whether anything changed.
    pub fn undo(&self) -> bool {
        let mut state = self.state.lock().expect("notes state lock");
        if !state.editing {
            return false;
        }
        let Some(previous) = self.undo_stack.lock().expect("undo lock").pop_back() else {
            return false;
        };
        let current = EditorSnapshot::of(&state);
        previous.apply(&mut state);
        self.redo_stack
            .lock()
            .expect("redo lock")
            .push_back(current);
        true
    }

    /// Step forward through this edit session's history. Returns whether anything changed.
    pub fn redo(&self) -> bool {
        let mut state = self.state.lock().expect("notes state lock");
        if !state.editing {
            return false;
        }
        let Some(next) = self.redo_stack.lock().expect("redo lock").pop_back() else {
            return false;
        };
        let current = EditorSnapshot::of(&state);
        next.apply(&mut state);
        self.undo_stack
            .lock()
            .expect("undo lock")
            .push_back(current);
        true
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
        state.cursor = Cursor::default();
        state.selection_anchor = None;
        if state.status.starts_with("error:") {
            state.status = "ready".to_owned();
        }
        self.clear_history();
    }

    fn clear_history(&self) {
        self.undo_stack.lock().expect("undo lock").clear();
        self.redo_stack.lock().expect("redo lock").clear();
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

    /// Open the quick switcher with an empty query.
    pub fn begin_quick_switch(&self) {
        self.begin_search(NotesSearchMode::QuickSwitch);
    }

    /// Open the full-text search overlay with an empty query.
    pub fn begin_full_text_search(&self) {
        self.begin_search(NotesSearchMode::FullText);
    }

    fn begin_search(&self, mode: NotesSearchMode) {
        let mut state = self.state.lock().expect("notes state lock");
        state.search_mode = Some(mode);
        state.search_query.clear();
        state.search_results.clear();
        state.search_selected = 0;
        if state.status.starts_with("error:") {
            state.status = "ready".to_owned();
        }
    }

    pub fn push_search_char(&self, character: char) {
        let mut state = self.state.lock().expect("notes state lock");
        if state.search_mode.is_none() {
            return;
        }
        state.search_query.push(character);
    }

    pub fn pop_search_char(&self) {
        self.state
            .lock()
            .expect("notes state lock")
            .search_query
            .pop();
    }

    /// Replace the whole search query, used by single-line widgets and paste handlers.
    pub fn set_search_query(&self, text: impl Into<String>) {
        let mut state = self.state.lock().expect("notes state lock");
        if state.search_mode.is_none() {
            return;
        }
        state.search_query = text.into();
    }

    /// Close the find overlay and discard its results.
    pub fn cancel_search(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        state.search_mode = None;
        state.search_query.clear();
        state.search_results.clear();
        state.search_selected = 0;
    }

    /// Move the highlighted search result, wrapping around the list.
    pub fn move_search_selection(&self, direction: i32) {
        let mut state = self.state.lock().expect("notes state lock");
        let count = state.search_results.len();
        if count == 0 {
            state.search_selected = 0;
            return;
        }
        let next = state.search_selected as i32 + direction;
        state.search_selected = next.rem_euclid(count as i32) as usize;
    }

    /// Recompute the find-overlay results for the current mode and query.
    pub async fn run_search(&self) -> Result<()> {
        let (mode, query, notes) = {
            let state = self.state.lock().expect("notes state lock");
            let Some(mode) = state.search_mode else {
                return Ok(());
            };
            (mode, state.search_query.clone(), state.notes.clone())
        };
        let results = match mode {
            NotesSearchMode::QuickSwitch => quick_switch_hits(&query, &notes),
            NotesSearchMode::FullText if query.trim().is_empty() => Vec::new(),
            NotesSearchMode::FullText => {
                let store = Arc::clone(&self.store);
                let store = store.read().await;
                let mut parsed = Vec::new();
                for summary in &notes {
                    if let Ok(note) = store.get_note(&summary.id).await {
                        parsed.push(note);
                    }
                }
                body_search_hits(&query, &parsed)
            }
        };
        let mut state = self.state.lock().expect("notes state lock");
        if state.search_mode == Some(mode) && state.search_query == query {
            state.search_results = results;
            state.search_selected = 0;
        }
        Ok(())
    }

    /// Open the highlighted search result and close the overlay.
    pub async fn open_selected_search_result(&self) -> Result<()> {
        let id = {
            let state = self.state.lock().expect("notes state lock");
            state
                .search_results
                .get(state.search_selected)
                .map(|hit| hit.id.clone())
        };
        let Some(id) = id else {
            return Ok(());
        };
        self.cancel_search();
        self.select_note(id).await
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
        self.save_source(id, source).await
    }

    /// Toggle the `index`-th task checkbox in the selected note and persist the result. The
    /// rendered view and the source stay in sync without entering the editor.
    pub async fn toggle_task(&self, index: usize) -> Result<()> {
        let (id, source) = {
            let state = self.state.lock().expect("notes state lock");
            let Some(id) = state.selected.clone() else {
                return Ok(());
            };
            (id, state.source.clone())
        };
        let Some(toggled) = crate::markdown::toggle_task_marker(&source, index) else {
            return Ok(());
        };
        self.save_source(id, toggled).await
    }

    /// Start editing one frontmatter property inline, seeding the draft from its current value.
    pub fn begin_property_edit(&self, key: FrontmatterKey) {
        let mut state = self.state.lock().expect("notes state lock");
        let draft = key.display_value(&state.frontmatter);
        state.property_edit = Some(PropertyEdit { key, draft });
    }

    pub fn set_property_draft(&self, value: impl Into<String>) {
        if let Some(edit) = self
            .state
            .lock()
            .expect("notes state lock")
            .property_edit
            .as_mut()
        {
            edit.draft = value.into();
        }
    }

    pub fn push_property_text(&self, text: &str) {
        if let Some(edit) = self
            .state
            .lock()
            .expect("notes state lock")
            .property_edit
            .as_mut()
        {
            edit.draft.push_str(text);
        }
    }

    pub fn pop_property_char(&self) {
        if let Some(edit) = self
            .state
            .lock()
            .expect("notes state lock")
            .property_edit
            .as_mut()
        {
            edit.draft.pop();
        }
    }

    pub fn cancel_property_edit(&self) {
        self.state.lock().expect("notes state lock").property_edit = None;
    }

    /// Persist the in-progress property edit through the selected note.
    pub async fn commit_property_edit(&self) -> Result<()> {
        let (id, source, key, draft) = {
            let state = self.state.lock().expect("notes state lock");
            let Some(edit) = state.property_edit.clone() else {
                return Ok(());
            };
            let Some(id) = state.selected.clone() else {
                return Ok(());
            };
            (id, state.source.clone(), edit.key, edit.draft)
        };
        let source = set_frontmatter_property(&id, &source, key, &draft)?;
        self.save_source(id, source).await
    }

    /// Write `source` for note `id`, reload the note list, and refresh the selected view.
    async fn save_source(&self, id: NoteId, source: String) -> Result<()> {
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let note_id = id.clone();

        let result = async move {
            let mut store = store.write().await;
            let note = store.put_note(note_id.clone(), source).await?;
            let notes = store.list_notes().await?;
            let view = load_note_view(&*store, &note).await?;
            Ok::<_, SheetahError>((note, notes, view))
        }
        .await;

        match result {
            Ok((note, notes, view)) => {
                self.try_apply(expected, |state| {
                    if state.selected.as_ref() != Some(&id) {
                        return;
                    }
                    state.replace_notes(notes);
                    state.load_note(&note, view);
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
            let view = load_note_view(&*store, &note).await?;
            Ok::<_, SheetahError>((note, notes, view))
        }
        .await;

        match result {
            Ok((note, notes, view)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    state.load_note(&note, view);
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
            let (note, view) = match &next {
                Some(next) => {
                    let note = store.get_note(next).await?;
                    let view = load_note_view(&*store, &note).await?;
                    (Some(note), view)
                }
                None => (None, NoteView::default()),
            };
            Ok::<_, SheetahError>((notes, note, view))
        }
        .await;

        match result {
            Ok((notes, note, view)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    match &note {
                        Some(note) => state.load_note(note, view),
                        None => state.clear_note(),
                    }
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
            let view = load_note_view(&*store, &renamed).await?;
            Ok::<_, SheetahError>((renamed, notes, view))
        }
        .await;

        match result {
            Ok((note, notes, view)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    state.load_note(&note, view);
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
