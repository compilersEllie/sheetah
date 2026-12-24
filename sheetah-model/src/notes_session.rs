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
    Frontmatter, FrontmatterKey, LinkKind, NoteId, NoteLink, NoteSummary, NoteUid, ParsedNote,
    normalize_note_id, resolve_media_path, retitle_source, rewrite_note_links,
    set_frontmatter_property,
};
use crate::note_search::{SearchHit, body_hits_from_index, unified_search_hits};
use crate::note_store::NoteStore;
use crate::search_index::{SearchQuery, TextSearchIndex, parse_search_query};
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
    Search,
    TagFilter,
    Property,
    Editing,
    List,
}

/// The one find overlay: a single search over titles, aliases, and tags
/// (fuzzy-ranked) merged with body matches (see `note_search`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotesSearchMode {
    Search,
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
    unlinked_mentions: Vec<NoteSummary>,
    media_root: Option<PathBuf>,
    transclusions: BTreeMap<NoteUid, NoteTransclusion>,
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
    /// Notes that mention this note's title/aliases in plain text but do not link to it.
    pub unlinked_mentions: Vec<NoteSummary>,
    /// Markdown headings of the selected note's saved source.
    pub headings: Vec<crate::note::NoteHeading>,
    /// Internal links and embeds parsed from the selected note's body.
    pub links: Vec<NoteLink>,
    /// Embedded notes shown inline, keyed by the target note's uid.
    pub transclusions: BTreeMap<NoteUid, NoteTransclusion>,
    /// Identity repairs the store reported while scanning (duplicate or invalid uids),
    /// most recent scan first-seen order; empty when the vault needed no repairs.
    pub identity_report: Vec<String>,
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
    /// Trashed vault notes (stores that support trash). Empty otherwise.
    pub trash: Vec<crate::note_store::TrashedNote>,
    /// Whether the trash panel is visible.
    pub show_trash: bool,
    /// Selected index in the trash list.
    pub trash_selected: usize,
    /// Trash confirmation: 0 none, 1 purge selected, 2 purge all.
    pub trash_confirm: u8,
    /// User-specific bookmarked note uids (not stored in note files).
    pub bookmarked: BTreeSet<NoteUid>,
    /// User-specific pinned note uids.
    pub pinned: BTreeSet<NoteUid>,
    /// Bookmarked uids explicitly unpinned on this device.
    pub unpinned_bookmarks: BTreeSet<NoteUid>,
    /// Active wikilink query when cursor is inside `[[...]]`.
    pub wikilink_query: Option<String>,
    /// Suggested notes for the active wikilink query.
    pub wikilink_suggestions: Vec<NoteSummary>,
    /// Selected suggestion index.
    pub wikilink_selected: usize,
}

fn fuzzy_match_score(query: &str, candidate: &str) -> Option<i64> {
    let q = query.trim();
    if q.is_empty() {
        return Some(0);
    }
    crate::note_search::fuzzy_score(q, candidate).map(i64::from)
}

fn refresh_wikilink_suggestions(state: &mut NotesState) {
    if !state.editing {
        state.wikilink_query = None;
        state.wikilink_suggestions.clear();
        state.wikilink_selected = 0;
        return;
    }
    let Some(query) = wikilink_query_at_cursor(&state.draft, state.cursor) else {
        state.wikilink_query = None;
        state.wikilink_suggestions.clear();
        state.wikilink_selected = 0;
        return;
    };
    let q = query.trim().to_ascii_lowercase();
    let mut scored: Vec<(i64, NoteSummary)> = Vec::new();
    for note in &state.notes {
        if state.selected.as_ref() == Some(&note.id) {
            continue;
        }
        let mut best: Option<i64> = None;
        for candidate in std::iter::once(note.title.as_str())
            .chain(std::iter::once(note.id.as_str()))
            .chain(note.aliases.iter().map(String::as_str))
        {
            if let Some(score) = fuzzy_match_score(&q, candidate) {
                best = Some(best.map_or(score, |b| b.max(score)));
            }
        }
        if let Some(score) = best {
            scored.push((score, note.clone()));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    scored.truncate(8);
    if state
        .wikilink_query
        .as_ref()
        .is_some_and(|old| old == &query)
        && state.wikilink_suggestions.len() == scored.len()
        && state
            .wikilink_suggestions
            .iter()
            .zip(scored.iter())
            .all(|(a, (_, b))| a.id == b.id)
    {
        state.wikilink_selected = state
            .wikilink_selected
            .min(state.wikilink_suggestions.len().saturating_sub(1));
        return;
    }
    state.wikilink_query = Some(query);
    state.wikilink_suggestions = scored.into_iter().map(|(_, n)| n).collect();
    state.wikilink_selected = 0;
}

fn wikilink_query_at_cursor(draft: &str, cursor: Cursor) -> Option<String> {
    let upto = &draft[..byte_offset(draft, char_offset(draft, cursor)).min(draft.len())];
    let start = upto.rfind("[[")?;
    let after = &upto[start + 2..];
    if after.contains("]]") || after.contains('\n') || after.contains('\r') {
        return None;
    }
    // Stop at alias separator; suggestions target the note name.
    let query = after.split('|').next().unwrap_or(after);
    Some(query.to_string())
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

    /// The draft with frontmatter stripped: the text live-preview rendering
    /// pretty-prints line by line. Equals the saved body when not editing.
    pub fn draft_body(&self) -> &str {
        crate::note::split_body(&self.draft).0
    }

    /// Draft lines before the body starts (the frontmatter block). Body line
    /// `i` is draft line `body_line_offset() + i`.
    pub fn body_line_offset(&self) -> usize {
        crate::note::split_body(&self.draft).1
    }

    /// Draft line range to render as source in live preview: the lines the
    /// cursor/selection touches, clamped to the draft. Every other body line
    /// renders pretty.
    pub fn active_line_range(&self) -> std::ops::Range<usize> {
        let anchor_line = self.selection_anchor.unwrap_or(self.cursor).line;
        let start = anchor_line.min(self.cursor.line);
        let end = anchor_line.max(self.cursor.line);
        let line_count = self.draft.split('\n').count().max(1);
        start.min(line_count - 1)..(end + 1).min(line_count)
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

    /// The note answering to a link target name or alias slug, if one is in the list. Frontends
    /// resolving Markdown targets use this instead of constructing identities from names.
    pub fn note_id_for_name(&self, target: &str) -> Option<NoteId> {
        let slug = normalize_note_id(target)?;
        self.notes
            .iter()
            .find(|note| {
                note.id.as_str() == slug
                    || note
                        .aliases
                        .iter()
                        .filter_map(|alias| normalize_note_id(alias))
                        .any(|alias| alias == slug)
            })
            .map(|note| note.id.clone())
    }

    /// The embedded note a Markdown target points at, resolving name/alias targets through the
    /// note list to their uid.
    pub fn transclusion_for_name(&self, target: &str) -> Option<&NoteTransclusion> {
        if let Some(id) = self.note_id_for_name(target)
            && let Some(embedded) = self.transclusions.get(&id.uid)
        {
            return Some(embedded);
        }
        // Fall back to the embedded note's own cached label (covers a list that has not
        // been reloaded since the embed was resolved).
        let slug = normalize_note_id(target)?;
        self.transclusions
            .values()
            .find(|embedded| embedded.id.as_str() == slug)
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

    /// Whether a note is bookmarked (user-specific, workspace-level).
    pub fn is_bookmarked(&self, uid: &NoteUid) -> bool {
        self.bookmarked.contains(uid)
    }

    /// Whether a note is pinned on this device. Bookmarked notes default to
    /// pinned unless the user explicitly unpinned them.
    pub fn is_pinned(&self, uid: &NoteUid) -> bool {
        self.pinned.contains(uid)
            || (self.bookmarked.contains(uid) && !self.unpinned_bookmarks.contains(uid))
    }

    pub fn input_mode(&self) -> NotesInputMode {
        if self.search_mode.is_some() {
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
        self.refresh_labels();
    }

    /// Lazily refresh every cached [`NoteId`] label in visible state from the note list: a note
    /// renamed outside this session (or by it) keeps its uid, and holders of its id — selection,
    /// backlinks, search hits, transclusions — pick up the new name here instead
    /// of matching on a stale slug. Uids with no list entry keep their last known label.
    fn refresh_labels(&mut self) {
        fn fresh<'a>(notes: &'a [NoteSummary], id: &NoteId) -> Option<&'a NoteSummary> {
            notes.iter().find(|note| note.id.uid == id.uid)
        }

        if let Some(selected) = &mut self.selected
            && let Some(summary) = fresh(&self.notes, selected)
        {
            *selected = summary.id.clone();
        }
        for backlink in &mut self.backlinks {
            if let Some(summary) = fresh(&self.notes, &backlink.id) {
                backlink.id = summary.id.clone();
            }
        }
        for hit in &mut self.search_results {
            if let Some(summary) = fresh(&self.notes, &hit.id) {
                hit.id = summary.id.clone();
            }
        }
        for embedded in self.transclusions.values_mut() {
            if let Some(summary) = fresh(&self.notes, &embedded.id) {
                embedded.id = summary.id.clone();
            }
        }
        for mention in &mut self.unlinked_mentions {
            if let Some(summary) = fresh(&self.notes, &mention.id) {
                mention.id = summary.id.clone();
            }
        }
    }

    /// Show a freshly loaded note: selection, saved source, draft, body, parsed links, and the
    /// store-derived view (backlinks, media root, transclusions).
    fn load_note(&mut self, note: &ParsedNote, view: NoteView) {
        self.selected = Some(note.id.clone());
        self.source.clone_from(&note.source);
        self.body.clone_from(&note.body);
        self.draft.clone_from(&note.source);
        self.links = note.links.clone();
        self.headings = note.headings.clone();
        self.frontmatter = note.frontmatter.clone();
        self.property_edit = None;
        self.backlinks = view.backlinks;
        self.unlinked_mentions = view.unlinked_mentions;
        self.media_root = view.media_root;
        self.transclusions = view.transclusions;
        self.editing = false;
        self.cursor = Cursor::default();
        self.selection_anchor = None;
    }

    /// Clear the selection when the last note is gone.
    fn clear_note(&mut self) {
        self.selected = None;
        self.source.clear();
        self.body.clear();
        self.draft.clear();
        self.links.clear();
        self.headings.clear();
        self.frontmatter = Frontmatter::default();
        self.property_edit = None;
        self.backlinks.clear();
        self.unlinked_mentions.clear();
        self.transclusions.clear();
        self.media_root = None;
        self.editing = false;
        self.cursor = Cursor::default();
        self.selection_anchor = None;
    }
}

/// Load everything derived from a note's stored context: backlinks, the media root, and the
/// bodies of embedded notes. Transclusion is one level deep; embedded notes' own embeds are not
/// expanded, which also makes cycles impossible.
async fn load_note_view<S: NoteStore>(store: &S, note: &ParsedNote) -> Result<NoteView> {
    let backlinks = store.backlinks(&note.id.uid).await?;
    let unlinked_mentions = store.unlinked_mentions(&note.id.uid).await?;
    let media_root = store.media_root();
    let mut transclusions = BTreeMap::new();
    for link in &note.links {
        if !link.embed || link.kind != LinkKind::Note {
            continue;
        }
        let Some(target) = store.resolve_link(&link.target).await? else {
            continue;
        };
        if target.uid == note.id.uid || transclusions.contains_key(&target.uid) {
            continue;
        }
        let embedded = store.get_note(&target.uid).await?;
        transclusions.insert(
            target.uid,
            NoteTransclusion {
                id: target,
                title: embedded.summary().title,
                body: embedded.body,
            },
        );
    }
    Ok(NoteView {
        backlinks,
        unlinked_mentions,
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
    /// Deleted notes kept for undo (most recent last), with their full source
    /// so undo restores the identical file under the same uid.
    deleted_notes: Arc<Mutex<VecDeque<DeletedNote>>>,
    /// Notes restored by undo, kept so redo can delete them again.
    deleted_redo: Arc<Mutex<VecDeque<DeletedNote>>>,
    /// Lazily built body-search index over the loaded summaries (document
    /// id = summary position), rebuilt only on invalidation — never per
    /// keystroke. See `ensure_search_cache`.
    search_cache: Arc<Mutex<Option<SearchCache>>>,
    daily_note_format: Arc<Mutex<String>>,
    daily_note_template_path: Arc<Mutex<Option<PathBuf>>>,
    workspace_root: Arc<Mutex<Option<PathBuf>>>,
}

/// Cached full-text index: document ids index into `summaries`.
struct SearchCache {
    index: crate::search_index::TextSearchIndex,
    summaries: Vec<NoteSummary>,
}

/// A deleted note kept for undo/redo: its identity and full source at deletion.
/// When the backing store moved the file to trash, `trash_name` records the entry
/// so undo can move it back to its original location.
#[derive(Clone)]
struct DeletedNote {
    id: NoteId,
    source: String,
    trash_name: Option<String>,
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

/// Push a deleted note onto an undo/redo stack, bounded like editor history.
fn push_deleted(stack: &Mutex<VecDeque<DeletedNote>>, deleted: DeletedNote) {
    let mut stack = stack.lock().expect("deleted notes lock");
    if stack.len() == HISTORY_LIMIT {
        stack.pop_front();
    }
    stack.push_back(deleted);
}

impl<S: NoteStore> Clone for NotesSession<S> {
    fn clone(&self) -> Self {
        Self {
            store: Arc::clone(&self.store),
            state: Arc::clone(&self.state),
            version: Arc::clone(&self.version),
            undo_stack: Arc::clone(&self.undo_stack),
            redo_stack: Arc::clone(&self.redo_stack),
            deleted_notes: Arc::clone(&self.deleted_notes),
            deleted_redo: Arc::clone(&self.deleted_redo),
            search_cache: Arc::clone(&self.search_cache),
            daily_note_format: Arc::clone(&self.daily_note_format),
            daily_note_template_path: Arc::clone(&self.daily_note_template_path),
            workspace_root: Arc::clone(&self.workspace_root),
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
            deleted_notes: Arc::new(Mutex::new(VecDeque::new())),
            deleted_redo: Arc::new(Mutex::new(VecDeque::new())),
            search_cache: Arc::new(Mutex::new(None)),
            daily_note_format: Arc::new(Mutex::new("[year]-[month]-[day]".to_owned())),
            daily_note_template_path: Arc::new(Mutex::new(None)),
            workspace_root: Arc::new(Mutex::new(None)),
        }
    }

    pub fn set_daily_note_config(
        &self,
        format: impl Into<String>,
        template_path: Option<PathBuf>,
        workspace_root: Option<PathBuf>,
    ) {
        *self
            .daily_note_format
            .lock()
            .expect("daily note format lock") = format.into();
        *self
            .daily_note_template_path
            .lock()
            .expect("daily note template lock") = template_path;
        *self.workspace_root.lock().expect("workspace root lock") = workspace_root;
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
            let report = store.identity_report();
            let Some(first) = notes.first().map(|note| note.id.clone()) else {
                return Ok::<_, SheetahError>((notes, None, NoteView::default(), report));
            };
            let note = store.get_note(&first.uid).await?;
            let view = load_note_view(&*store, &note).await?;
            Ok((notes, Some(note), view, report))
        }
        .await;

        match result {
            Ok((notes, note, view, report)) => {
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
                    state.identity_report = report.clone();
                    state.status = if report.is_empty() {
                        "ready".to_owned()
                    } else {
                        report.join("; ")
                    };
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

    /// Borrow the state briefly without cloning it. The closure runs under
    /// the state lock: it must return small owned values (or a decision),
    /// must not call back into the session (the lock is not re-entrant),
    /// and must not be held across an `await`.
    pub fn with_state<R>(&self, read: impl FnOnce(&NotesState) -> R) -> R {
        read(&self.state.lock().expect("notes state lock"))
    }

    /// Uid of the selected note, if any (last-opened persistence checks).
    pub fn selected_uid(&self) -> Option<NoteUid> {
        self.with_state(|state| state.selected.as_ref().map(|id| id.uid))
    }

    /// The selected note's id, if any.
    pub fn selected_note(&self) -> Option<NoteId> {
        self.with_state(|state| state.selected.clone())
    }

    /// The current input mode (see [`NotesState::input_mode`]).
    pub fn input_mode(&self) -> NotesInputMode {
        self.with_state(NotesState::input_mode)
    }

    /// Draft lines before the body starts (see [`NotesState::body_line_offset`]).
    pub fn body_line_offset(&self) -> usize {
        self.with_state(NotesState::body_line_offset)
    }

    /// Number of notes matching the active tag filter, without cloning
    /// their summaries.
    pub fn visible_note_count(&self) -> usize {
        self.with_state(|state| match &state.tag_filter {
            Some(tag) => state
                .notes
                .iter()
                .filter(|note| note.tags.iter().any(|candidate| candidate == tag))
                .count(),
            None => state.notes.len(),
        })
    }

    /// Id of the `index`th visible note (tag-filtered, in list order).
    pub fn visible_note_id_at(&self, index: usize) -> Option<NoteId> {
        self.with_state(|state| match &state.tag_filter {
            Some(tag) => state
                .notes
                .iter()
                .filter(|note| note.tags.iter().any(|candidate| candidate == tag))
                .nth(index)
                .map(|note| note.id.clone()),
            None => state.notes.get(index).map(|note| note.id.clone()),
        })
    }

    /// All note summaries (titles/tags/aliases only — no note bodies).
    pub fn note_summaries(&self) -> Vec<NoteSummary> {
        self.with_state(|state| state.notes.clone())
    }

    /// The next free `Untitled N` name for a new note.
    pub fn next_note_name(&self) -> String {
        self.with_state(|state| crate::presentation::next_note_name(&state.notes))
    }

    /// One draft line by index (empty when out of range) — the inline
    /// editor's per-line read without cloning the whole draft state.
    pub fn draft_line(&self, index: usize) -> String {
        self.with_state(|state| state.draft.split('\n').nth(index).unwrap_or("").to_string())
    }

    /// Target of the selected note's first note-kind link, if any.
    pub fn first_note_link_target(&self) -> Option<String> {
        self.with_state(|state| {
            state
                .links
                .iter()
                .find(|link| link.kind == LinkKind::Note)
                .map(|link| link.target.clone())
        })
    }

    /// Load one note and its backlinks, replacing the current selection. Selection is by uid:
    /// passing an id whose label is stale still selects the note (and refreshes the label).
    pub async fn select_note(&self, id: NoteId) -> Result<()> {
        {
            let mut state = self.state.lock().expect("notes state lock");
            if state
                .selected
                .as_ref()
                .is_some_and(|selected| selected.uid == id.uid)
            {
                state.selected = Some(id);
                return Ok(());
            }
        }
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let selected = id.clone();

        let result = async move {
            let store = store.read().await;
            let note = store.get_note(&selected.uid).await?;
            let view = load_note_view(&*store, &note).await?;
            Ok::<_, SheetahError>((note, view))
        }
        .await;

        match result {
            Ok((note, view)) => {
                self.try_apply(expected, |state| {
                    state.load_note(&note, view);
                    state.status =
                        crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Resolve a name or alias to its note and select it. The store's name index produces the
    /// note's [`NoteId`]; unknown names are an error (unlike [`NotesSession::follow_link`],
    /// which creates the missing note).
    /// Load one note's stored source by id, without changing the selection.
    /// Frontends building file trees or search indexes use this to read every
    /// note; rendering/input still goes through the selected-note state.
    pub async fn note_source(&self, id: &NoteId) -> Result<String> {
        let store = self.store.read().await;
        Ok(store.get_note(&id.uid).await?.source)
    }

    pub async fn select_note_by_name(&self, name: &str) -> Result<()> {
        let store = Arc::clone(&self.store);
        let wanted = name.to_owned();
        let resolved = async move {
            let store = store.read().await;
            store.resolve_link(&wanted).await
        }
        .await?;
        match resolved {
            Some(id) => self.select_note(id).await,
            None => Err(SheetahError::InvalidNoteId(name.to_owned())),
        }
    }

    /// Restore a previously selected note from its persisted uid string
    /// (see `NotesSettings::last_opened`), selecting it when it still
    /// exists in the loaded list. Returns whether a note was restored;
    /// an unparseable or unknown uid leaves the current selection (the
    /// first note `open` picked) untouched instead of erroring, so a
    /// stale setting from another vault is harmless at startup.
    pub async fn restore_by_uid(&self, uid: &str) -> Result<bool> {
        let Ok(uid) = NoteUid::parse(uid) else {
            return Ok(false);
        };
        let found = self
            .state()
            .notes
            .iter()
            .find(|note| note.id.uid == uid)
            .map(|note| note.id.clone());
        match found {
            Some(id) => {
                self.select_note(id).await?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Follow an internal link target such as `Trip` or `Trip.md`. Frontmatter aliases resolve
    /// to their note; a target no note answers to creates a new note titled after the link.
    pub async fn follow_link(&self, target: &str) -> Result<()> {
        let slug = normalize_note_id(target)
            .ok_or_else(|| SheetahError::InvalidNoteId(target.to_owned()))?;
        let store = Arc::clone(&self.store);
        let wanted = slug.clone();

        let resolved = async move {
            let store = store.read().await;
            store.resolve_link(&wanted).await
        }
        .await?;

        match resolved {
            Some(resolved) => self.select_note(resolved).await,
            None => {
                let title = link_display_name(target);
                self.create_note(&title, format!("---\ntitle: {title}\n---\n\n"))
                    .await
            }
        }
    }

    /// Reload the note list from the store, preserving the selection by uid. Cached labels in
    /// visible state refresh from the reloaded list (an externally renamed note keeps its uid
    /// and picks up its new name); a note that no longer exists clears the selection. While an
    /// edit is in progress — body editor or frontmatter property edit — only the list and labels
    /// refresh: drafts are never clobbered, and an externally deleted note being edited can be
    /// resurrected by saving. An open search re-runs against the new list, and an existing
    /// `error:` status survives a successful refresh. See the refresh spec in
    /// `docs/cross_surface_notes_tables.md` §5.1.
    pub async fn refresh(&self) -> Result<()> {
        // External edits may have changed any body: drop the search cache
        // (rebuilt lazily by the search re-run below or the next keystroke).
        self.invalidate_search_cache();
        let (selected_uid, guarded, search) = {
            let state = self.state.lock().expect("notes state lock");
            (
                state.selected.as_ref().map(|id| id.uid),
                state.editing || state.property_edit.is_some(),
                state.search_mode.map(|_| state.search_query.clone()),
            )
        };
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let search_cache = Arc::clone(&self.search_cache);
        let search_for_apply = search.clone();

        let result = async move {
            let store = store.read().await;
            let notes = store.list_notes().await?;
            let report = store.identity_report();
            let loaded = match selected_uid {
                Some(uid) if !guarded => match store.get_note(&uid).await {
                    Ok(note) => {
                        let view = load_note_view(&*store, &note).await?;
                        Some((note, view))
                    }
                    Err(SheetahError::NoteNotFound(_)) => None,
                    Err(error) => return Err(error),
                },
                _ => None,
            };
            let hits = match &search {
                Some(query) => {
                    let parsed_query = parse_search_query(query);
                    let body_hits = if query.trim().is_empty() {
                        Vec::new()
                    } else {
                        let mut index = TextSearchIndex::new();
                        for (position, summary) in notes.iter().enumerate() {
                            if let Ok(note) = store.get_note(&summary.id.uid).await {
                                index.add(position as u64, note.body);
                            }
                        }
                        let hits = body_hits_from_index(&parsed_query, &notes, &index);
                        *search_cache.lock().expect("search cache lock") = Some(SearchCache {
                            index,
                            summaries: notes.clone(),
                        });
                        hits
                    };
                    Some(match &parsed_query {
                        SearchQuery::Regex(_) => body_hits,
                        SearchQuery::Literal(_) => unified_search_hits(query, &notes, &body_hits),
                    })
                }
                None => None,
            };
            Ok::<_, SheetahError>((notes, loaded, report, hits))
        }
        .await;

        match result {
            Ok((notes, loaded, report, hits)) => {
                self.try_apply(expected, |state| {
                    let was_guarded = state.editing || state.property_edit.is_some();
                    state.replace_notes(notes);
                    state.identity_report = report.clone();
                    if was_guarded {
                        // Labels only: drafts and the saved source stay as they are.
                    } else {
                        match &loaded {
                            Some((note, view)) => state.load_note(note, view.clone()),
                            None => {
                                if state.selected.as_ref().is_some_and(|id| {
                                    !state.notes.iter().any(|n| n.id.uid == id.uid)
                                }) {
                                    state.clear_note();
                                }
                            }
                        }
                    }
                    if let (Some(hits), Some(query)) = (hits, &search_for_apply)
                        && state.search_mode == Some(NotesSearchMode::Search)
                        && &state.search_query == query
                    {
                        state.search_results = hits;
                        state.search_selected = 0;
                    }
                    if !state.status.starts_with("error:") {
                        state.status = if report.is_empty() {
                            "ready".to_owned()
                        } else {
                            report.join("; ")
                        };
                    }
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Open a random visible note (respecting active tag filter), excluding
    /// the given note uids (e.g. open tabs/panes). Prefers a different note.
    pub async fn random_note(&self) -> Result<()> {
        self.random_note_excluding(&[]).await
    }

    /// Open a random visible note excluding `exclude` (open tabs/panes).
    pub async fn random_note_excluding(&self, exclude: &[NoteUid]) -> Result<()> {
        let next = {
            let state = self.state.lock().expect("notes state lock");
            let visible = state.visible_notes();
            if visible.is_empty() {
                return Ok(());
            }
            let excluded: std::collections::BTreeSet<NoteUid> = exclude.iter().copied().collect();
            let mut candidates: Vec<_> = visible
                .iter()
                .filter(|note| !excluded.contains(&note.id.uid))
                .collect();
            if candidates.is_empty() {
                return Ok(());
            }
            let current = state.selected.as_ref().map(|id| id.uid);
            if candidates.len() > 1
                && let Some(current) = current
            {
                let without_current: Vec<_> = candidates
                    .iter()
                    .copied()
                    .filter(|note| note.id.uid != current)
                    .collect();
                if !without_current.is_empty() {
                    candidates = without_current;
                }
            }
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as usize ^ (d.as_secs() as usize).wrapping_mul(31))
                .unwrap_or(0);
            candidates[seed % candidates.len()].id.clone()
        };
        self.select_note(next).await
    }

    /// Toggle bookmark for the selected note. Bookmarked notes default to
    /// pinned on this device unless explicitly unpinned. No note file change.
    pub fn toggle_bookmark(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        let Some(selected) = state.selected.as_ref().map(|id| id.uid) else {
            return;
        };
        if state.bookmarked.contains(&selected) {
            state.bookmarked.remove(&selected);
            state.unpinned_bookmarks.remove(&selected);
            state.status =
                crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_BOOKMARK_REMOVED).to_owned();
        } else {
            state.bookmarked.insert(selected);
            state.unpinned_bookmarks.remove(&selected);
            state.status =
                crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_BOOKMARKED).to_owned();
        }
    }

    /// Toggle pin for the selected note on this device. Unpinning a bookmarked
    /// note keeps the bookmark but marks it explicitly unpinned.
    pub fn toggle_pin(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        let Some(selected) = state.selected.as_ref().map(|id| id.uid) else {
            return;
        };
        if state.is_pinned(&selected) {
            state.pinned.remove(&selected);
            if state.bookmarked.contains(&selected) {
                state.unpinned_bookmarks.insert(selected);
            }
            state.status =
                crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_UNPINNED).to_owned();
        } else {
            state.pinned.insert(selected);
            state.unpinned_bookmarks.remove(&selected);
            state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_PINNED).to_owned();
        }
    }

    /// Load user-specific bookmark/pin preferences (workspace-level effect).
    pub fn set_note_preferences(
        &self,
        bookmarked: impl IntoIterator<Item = NoteUid>,
        pinned: impl IntoIterator<Item = NoteUid>,
        unpinned_bookmarks: impl IntoIterator<Item = NoteUid>,
    ) {
        let mut state = self.state.lock().expect("notes state lock");
        state.bookmarked = bookmarked.into_iter().collect();
        state.pinned = pinned.into_iter().collect();
        state.unpinned_bookmarks = unpinned_bookmarks.into_iter().collect();
    }

    pub fn bookmark_uids(&self) -> Vec<String> {
        let state = self.state.lock().expect("notes state lock");
        state.bookmarked.iter().map(|uid| uid.to_string()).collect()
    }

    pub fn pinned_uids(&self) -> Vec<String> {
        let state = self.state.lock().expect("notes state lock");
        state.pinned.iter().map(|uid| uid.to_string()).collect()
    }

    pub fn unpinned_bookmark_uids(&self) -> Vec<String> {
        let state = self.state.lock().expect("notes state lock");
        state
            .unpinned_bookmarks
            .iter()
            .map(|uid| uid.to_string())
            .collect()
    }

    /// Load bookmark/pin preferences from persisted workspace settings.
    pub fn load_preferences_from_settings(&self, notes: &crate::settings::NotesSettings) {
        let user = crate::settings::NotesSettings::local_user_key();
        let prefs = notes.note_user_state(&user);
        let parse = |values: &[String]| {
            values
                .iter()
                .filter_map(|v| NoteUid::parse(v).ok())
                .collect::<Vec<_>>()
        };
        self.set_note_preferences(
            parse(&prefs.bookmarked),
            parse(&prefs.pinned),
            parse(&prefs.unpinned_bookmarks),
        );
    }

    pub fn note_user_state(&self) -> crate::settings::NoteUserState {
        crate::settings::NoteUserState {
            bookmarked: self.bookmark_uids(),
            pinned: self.pinned_uids(),
            unpinned_bookmarks: self.unpinned_bookmark_uids(),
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

    /// Enter the editing session without resetting cursor, selection, or
    /// history — the live-preview entry point (clicking/typing in the one
    /// rendered surface). The draft already mirrors the saved source while
    /// not editing (load/commit/cancel invariants), so this only flips the
    /// flag and clamps the cursor into the draft.
    pub fn ensure_editing(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        if state.selected.is_none() || state.editing {
            return;
        }
        state.cursor = clamp_cursor(&state.draft, state.cursor);
        state.editing = true;
        if state.status.starts_with("error:") {
            state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
        }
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
            state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
        }
        refresh_wikilink_suggestions(&mut state);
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
        refresh_wikilink_suggestions(&mut state);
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
        refresh_wikilink_suggestions(&mut state);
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

    /// Delete the selection, or the character after the cursor when nothing is selected. At the
    /// end of a line this joins the next line.
    pub fn delete_forward(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        if !state.editing {
            return;
        }
        let snapshot = EditorSnapshot::of(&state);
        let range = state.selected_range();
        let range = if range.is_empty() {
            let offset = char_offset(&state.draft, state.cursor);
            let total = state.draft.chars().count();
            if offset >= total {
                return;
            }
            offset..offset + 1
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

    /// Step back through this edit session's history. A deleted note is
    /// restored first (the most recent destructive action wins); otherwise
    /// the last text edit is undone. Returns whether anything changed.
    pub async fn undo(&self) -> bool {
        // Scope the guard so it drops before any await (the future must stay Send).
        let deleted = self
            .deleted_notes
            .lock()
            .expect("deleted notes lock")
            .pop_back();
        if let Some(deleted) = deleted {
            return if self.restore_deleted(&deleted).await {
                push_deleted(&self.deleted_redo, deleted);
                true
            } else {
                push_deleted(&self.deleted_notes, deleted);
                false
            };
        }
        self.undo_editor()
    }

    /// Step forward through this edit session's history. A note restored by
    /// undo is deleted again first; otherwise the last undone text edit is
    /// reapplied. Returns whether anything changed.
    pub async fn redo(&self) -> bool {
        let deleted = self
            .deleted_redo
            .lock()
            .expect("deleted notes lock")
            .pop_back();
        if let Some(mut deleted) = deleted {
            return if self.redelete(&mut deleted).await {
                push_deleted(&self.deleted_notes, deleted);
                true
            } else {
                push_deleted(&self.deleted_redo, deleted);
                false
            };
        }
        self.redo_editor()
    }

    fn undo_editor(&self) -> bool {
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

    fn redo_editor(&self) -> bool {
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

    /// Restore a deleted note from the store under its original uid and select it.
    /// When the delete moved the file to trash, restore consumes that trash entry so the
    /// file returns to its old location instead of leaving a duplicate in trash.
    async fn restore_deleted(&self, deleted: &DeletedNote) -> bool {
        self.invalidate_search_cache();
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let id = deleted.id.clone();
        let source = deleted.source.clone();
        let trash_name = deleted.trash_name.clone();
        let result = async move {
            let mut store = store.write().await;
            let note = if let Some(trash_name) = trash_name {
                match store.restore_trashed(&trash_name).await {
                    Ok(note) => note,
                    Err(SheetahError::NoteStoreError(_)) => {
                        // Trash entry missing or unsupported: fall back to recreating.
                        store.put_note(&id, source).await?
                    }
                    Err(error) => return Err(error),
                }
            } else {
                store.put_note(&id, source).await?
            };
            let notes = store.list_notes().await?;
            let report = store.identity_report();
            let view = load_note_view(&*store, &note).await?;
            Ok::<_, SheetahError>((notes, note, view, report))
        }
        .await;
        match result {
            Ok((notes, note, view, report)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    state.load_note(&note, view);
                    state.identity_report = report;
                    state.status =
                        crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_RESTORED).to_owned();
                });
                self.clear_history();
                true
            }
            Err(error) => {
                self.apply_error(expected, &error);
                false
            }
        }
    }

    /// Delete a previously restored note again (the redo of a deletion).
    async fn redelete(&self, deleted: &mut DeletedNote) -> bool {
        self.invalidate_search_cache();
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let uid = deleted.id.uid;
        let result = async move {
            let mut store = store.write().await;
            let trashed = store.remove_note(&uid).await?;
            let notes = store.list_notes().await?;
            let report = store.identity_report();
            let next = notes.first().map(|note| note.id.clone());
            let (note, view) = match &next {
                Some(next) => {
                    let note = store.get_note(&next.uid).await?;
                    let view = load_note_view(&*store, &note).await?;
                    (Some(note), view)
                }
                None => (None, NoteView::default()),
            };
            Ok::<_, SheetahError>((notes, note, view, report, trashed))
        }
        .await;
        match result {
            Ok((notes, note, view, report, trashed)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    match &note {
                        Some(note) => state.load_note(note, view),
                        None => state.clear_note(),
                    }
                    state.identity_report = report;
                    state.status =
                        crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_SAVED).to_owned();
                });
                deleted.trash_name = trashed.map(|entry| entry.trash_name);
                self.clear_history();
                true
            }
            Err(error) => {
                self.apply_error(expected, &error);
                false
            }
        }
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
            state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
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
            state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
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
            state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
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
        state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
        Ok(())
    }

    pub async fn clear_tag_filter(&self) -> Result<()> {
        let mut state = self.state.lock().expect("notes state lock");
        state.tag_filter = None;
        state.tag_filter_editing = false;
        state.tag_filter_draft.clear();
        state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
        Ok(())
    }

    /// Open the unified search overlay with an empty query (every note
    /// listed; typing narrows by title/alias/tag and adds body matches).
    pub fn begin_search(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        state.search_mode = Some(NotesSearchMode::Search);
        state.search_query.clear();
        state.search_results.clear();
        state.search_selected = 0;
        if state.status.starts_with("error:") {
            state.status = crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_READY).to_owned();
        }
    }

    /// Open the unified search (alias for the Ctrl+P chord and existing
    /// quick-switch call sites; there is one search UI now).
    pub fn begin_quick_switch(&self) {
        self.begin_search();
    }

    /// Open the unified search (alias for the Ctrl+F chord and existing
    /// full-text call sites; there is one search UI now).
    pub fn begin_full_text_search(&self) {
        self.begin_search();
    }

    /// Drop the cached body index; the next body search rebuilds it.
    /// Called at every mutation funnel (save/create/delete/rename/refresh)
    /// so cached hits never outlive the bodies they came from.
    fn invalidate_search_cache(&self) {
        self.search_cache.lock().expect("search cache lock").take();
    }

    /// Body hits for `query` from the cached index, building it from the
    /// store on first use (or when the loaded summaries have changed).
    /// Keystrokes after the build touch no store IO and no re-indexing.
    async fn search_body_hits(
        &self,
        query: &SearchQuery,
        summaries: &[NoteSummary],
    ) -> Result<Vec<SearchHit>> {
        let fresh = {
            let cache = self.search_cache.lock().expect("search cache lock");
            cache.as_ref().is_some_and(|cache| {
                cache.summaries.len() == summaries.len()
                    && cache
                        .summaries
                        .iter()
                        .zip(summaries)
                        .all(|(cached, current)| cached.id.uid == current.id.uid)
            })
        };
        if !fresh {
            let store = Arc::clone(&self.store);
            let store = store.read().await;
            let mut index = TextSearchIndex::new();
            for (position, summary) in summaries.iter().enumerate() {
                if let Ok(note) = store.get_note(&summary.id.uid).await {
                    index.add(position as u64, note.body);
                }
            }
            drop(store);
            let mut cache = self.search_cache.lock().expect("search cache lock");
            *cache = Some(SearchCache {
                index,
                summaries: summaries.to_vec(),
            });
        }
        let cache = self.search_cache.lock().expect("search cache lock");
        let cache = cache.as_ref().expect("cache just built or verified");
        Ok(body_hits_from_index(query, &cache.summaries, &cache.index))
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

    /// Recompute the unified search results for the current query: fuzzy
    /// title/alias/tag hits ranked first, body hits merged in (regex
    /// queries search bodies only). An empty query lists every note.
    pub async fn run_search(&self) -> Result<()> {
        let (query, notes) = {
            let state = self.state.lock().expect("notes state lock");
            if state.search_mode.is_none() {
                return Ok(());
            }
            (state.search_query.clone(), state.notes.clone())
        };
        let parsed_query = parse_search_query(&query);
        let body_hits = if query.trim().is_empty() {
            Vec::new()
        } else {
            self.search_body_hits(&parsed_query, &notes).await?
        };
        let results = match &parsed_query {
            SearchQuery::Regex(_) => body_hits,
            SearchQuery::Literal(_) => unified_search_hits(&query, &notes, &body_hits),
        };
        let mut state = self.state.lock().expect("notes state lock");
        if state.search_mode == Some(NotesSearchMode::Search) && state.search_query == query {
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
    /// Persist the editor draft and refresh the list title and backlinks.
    pub async fn dispatch(&self, command: crate::notes_command::NotesCommand) -> Result<()> {
        use crate::notes_command::NotesCommand;
        match command {
            NotesCommand::StartEdit => {
                self.ensure_editing();
                let line = self.body_line_offset();
                self.cursor_to_line(line);
            }
            NotesCommand::CancelEdit => self.cancel_edit(),
            NotesCommand::CommitEdit => self.commit_edit().await?,
            NotesCommand::InsertText(text) => self.insert_text(&text),
            NotesCommand::Backspace => self.backspace(),
            NotesCommand::DeleteForward => self.delete_forward(),
            NotesCommand::MoveCursor { movement, extend } => self.move_cursor(movement, extend),
            NotesCommand::SelectAll => self.select_all(),
            NotesCommand::Undo => {
                self.undo().await;
            }
            NotesCommand::Redo => {
                self.redo().await;
            }
            NotesCommand::MoveNoteSelection(direction) => {
                self.select_adjacent_note(direction).await?
            }
            NotesCommand::NewNote => {
                let name = self.next_note_name();
                let source = format!("---\ntitle: {name}\n---\n\n");
                self.create_note(&name, source).await?;
            }
            NotesCommand::DeleteNote => self.delete_note().await?,
            NotesCommand::RandomNote { exclude } => self.random_note_excluding(&exclude).await?,
            NotesCommand::ToggleBookmark => self.toggle_bookmark(),
            NotesCommand::TogglePin => self.toggle_pin(),
            NotesCommand::OpenDailyNote => self.open_daily_note().await?,
            NotesCommand::AcceptWikilinkSuggestion => self.accept_wikilink_suggestion(),
            NotesCommand::MoveWikilinkSuggestion(direction) => {
                self.move_wikilink_suggestion(direction)
            }
            NotesCommand::SelectWikilinkSuggestion(index) => self.select_wikilink_suggestion(index),
            NotesCommand::BeginTagFilter => self.begin_tag_filter(),
            NotesCommand::SetTagFilterDraft(text) => self.set_tag_filter_draft(text),
            NotesCommand::PushTagFilterChar(ch) => self.push_tag_filter_char(ch),
            NotesCommand::PopTagFilterChar => self.pop_tag_filter_char(),
            NotesCommand::ApplyTagFilter => self.apply_tag_filter().await?,
            NotesCommand::CancelTagFilter => self.cancel_tag_filter(),
            NotesCommand::ClearTagFilter => self.clear_tag_filter().await?,
            NotesCommand::BeginQuickSwitch => self.begin_quick_switch(),
            NotesCommand::BeginFullTextSearch => self.begin_full_text_search(),
            NotesCommand::SetSearchQuery(text) => self.set_search_query(text),
            NotesCommand::PushSearchChar(ch) => {
                self.push_search_char(ch);
                self.run_search().await?;
            }
            NotesCommand::PopSearchChar => {
                self.pop_search_char();
                self.run_search().await?;
            }
            NotesCommand::MoveSearchSelection(direction) => self.move_search_selection(direction),
            NotesCommand::OpenSearchResult => self.open_selected_search_result().await?,
            NotesCommand::CancelSearch => self.cancel_search(),
            NotesCommand::RunSearch => self.run_search().await?,
            NotesCommand::BeginPropertyEdit(key) => self.begin_property_edit(key),
            NotesCommand::SetPropertyDraft(text) => self.set_property_draft(text),
            NotesCommand::PushPropertyChar(text) => self.push_property_text(&text),
            NotesCommand::PopPropertyChar => self.pop_property_char(),
            NotesCommand::CommitProperty => self.commit_property_edit().await?,
            NotesCommand::CancelProperty => self.cancel_property_edit(),
            NotesCommand::Save => self.commit_edit().await?,
            NotesCommand::FollowLink(target) => self.follow_link(&target).await?,
            NotesCommand::SelectNoteByName(name) => self.select_note_by_name(&name).await?,
            NotesCommand::Refresh => self.refresh().await?,
            NotesCommand::BeginSearch => self.begin_search(),
            NotesCommand::SelectNote(id) => self.select_note(id).await?,
            NotesCommand::RestoreByUid(uid) => {
                self.restore_by_uid(&uid).await?;
            }
            NotesCommand::CreateNote { name, source } => self.create_note(&name, source).await?,
            NotesCommand::CursorToLine(line) => self.cursor_to_line(line),
            NotesCommand::EnsureEditing => self.ensure_editing(),
            NotesCommand::ToggleTask(index) => self.toggle_task(index).await?,
            NotesCommand::RenameNote(name) => self.rename_note(&name).await?,
            NotesCommand::SetDraft(text) => self.set_draft(text),
            NotesCommand::ShowTrash => self.show_trash().await?,
            NotesCommand::HideTrash => {
                let mut state = self.state.lock().expect("notes state lock");
                state.show_trash = false;
            }
            NotesCommand::MoveTrashSelection(direction) => {
                let mut state = self.state.lock().expect("notes state lock");
                let len = state.trash.len();
                if len == 0 {
                    state.trash_selected = 0;
                } else {
                    let cur = state.trash_selected.min(len - 1) as i32;
                    let next = (cur + direction).clamp(0, len as i32 - 1) as usize;
                    state.trash_selected = next;
                }
            }
            NotesCommand::RestoreSelectedTrash => self.restore_selected_trash().await?,
            NotesCommand::PurgeSelectedTrash => self.purge_selected_trash().await?,
            NotesCommand::PurgeAllTrash => self.purge_all_trash().await?,
            NotesCommand::SelectTrash(index) => {
                let mut state = self.state.lock().expect("notes state lock");
                if state.trash.is_empty() {
                    state.trash_selected = 0;
                } else {
                    state.trash_selected = index.min(state.trash.len() - 1);
                }
            }
        }
        self.refresh_wikilink_suggestions_state();
        Ok(())
    }

    pub fn refresh_wikilink_suggestions_state(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        refresh_wikilink_suggestions(&mut state);
    }

    pub fn move_wikilink_suggestion(&self, direction: i32) {
        let mut state = self.state.lock().expect("notes state lock");
        let len = state.wikilink_suggestions.len();
        if len == 0 {
            state.wikilink_selected = 0;
            return;
        }
        let current = state.wikilink_selected.min(len - 1) as i32;
        let next = (current + direction).rem_euclid(len as i32) as usize;
        state.wikilink_selected = next;
    }

    pub fn select_wikilink_suggestion(&self, index: usize) {
        let mut state = self.state.lock().expect("notes state lock");
        let len = state.wikilink_suggestions.len();
        state.wikilink_selected = if len == 0 { 0 } else { index.min(len - 1) };
    }

    pub fn accept_wikilink_suggestion(&self) {
        let mut state = self.state.lock().expect("notes state lock");
        if !state.editing {
            return;
        }
        let Some(_query) = state.wikilink_query.clone() else {
            return;
        };
        let Some(selected) = state
            .wikilink_suggestions
            .get(state.wikilink_selected)
            .cloned()
        else {
            return;
        };
        let cursor = state.cursor;
        let upto_end =
            byte_offset(&state.draft, char_offset(&state.draft, cursor)).min(state.draft.len());
        let upto = &state.draft[..upto_end];
        let Some(start_rel) = upto.rfind("[[") else {
            return;
        };
        let after = &upto[start_rel + 2..];
        let replace_start = start_rel + 2;
        let replace_end = replace_start + after.len();
        let needs_close = !state.draft[replace_end..].starts_with("]]");
        let insert = if needs_close {
            format!("{}]]", selected.title)
        } else {
            selected.title.clone()
        };
        let snapshot = EditorSnapshot::of(&state);
        state
            .draft
            .replace_range(replace_start..replace_end, &insert);
        let new_byte = replace_start + insert.len();
        state.cursor =
            cursor_for_char_offset(&state.draft, state.draft[..new_byte].chars().count());
        state.selection_anchor = None;
        push_undo(&self.undo_stack, &self.redo_stack, snapshot);
        refresh_wikilink_suggestions(&mut state);
    }

    pub async fn commit_edit(&self) -> Result<()> {
        let (id, source) = {
            let state = self.state.lock().expect("notes state lock");
            let Some(id) = state.selected.clone() else {
                return Ok(());
            };
            (id, state.draft.clone())
        };
        self.save_source(&id, source).await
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
        self.save_source(&id, toggled).await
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
        self.save_source(&id, source).await
    }

    /// Write `source` for note `id`, reload the note list, and refresh the selected view.
    async fn save_source(&self, id: &NoteId, source: String) -> Result<()> {
        self.invalidate_search_cache();
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let note_id = id.clone();
        let note_uid = id.uid;

        let result = async move {
            let mut store = store.write().await;
            let note = store.put_note(&note_id, source).await?;
            let notes = store.list_notes().await?;
            let report = store.identity_report();
            let view = load_note_view(&*store, &note).await?;
            Ok::<_, SheetahError>((note, notes, view, report))
        }
        .await;

        match result {
            Ok((note, notes, view, report)) => {
                self.try_apply(expected, |state| {
                    if !state
                        .selected
                        .as_ref()
                        .is_some_and(|selected| selected.uid == note_uid)
                    {
                        return;
                    }
                    state.replace_notes(notes);
                    state.load_note(&note, view);
                    state.identity_report = report;
                    state.status =
                        crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_SAVED).to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Create a note under `name` and select it. The store assigns a fresh uid unless a note
    /// already answering to that name is replaced through a save.
    /// Copy or move all notes from this session's store into `target`.
    /// The session is refreshed after a successful migration.
    pub async fn migrate_to(
        &self,
        target: &mut (dyn crate::note_store::NoteStore + '_),
        mode: crate::note_store::MigrationMode,
    ) -> Result<crate::note_store::MigrationReport> {
        let report = {
            let mut store = self.store.write().await;
            crate::note_store::migrate_notes(&mut *store, target, mode).await?
        };
        self.refresh().await?;
        Ok(report)
    }

    /// Migrate notes into `target`, then switch this session to `target`.
    pub async fn migrate_into(
        &self,
        mut target: S,
        mode: crate::note_store::MigrationMode,
    ) -> Result<crate::note_store::MigrationReport> {
        let report = {
            let mut store = self.store.write().await;
            crate::note_store::migrate_notes(&mut *store, &mut target, mode).await?
        };
        {
            let mut store = self.store.write().await;
            *store = target;
        }
        self.refresh().await?;
        Ok(report)
    }

    fn daily_note_name(date: time::Date, format: &str) -> String {
        let format = if format.trim().is_empty() {
            "[year]-[month]-[day]"
        } else {
            format
        };
        #[allow(deprecated)]
        let parsed = time::format_description::parse(format);
        match parsed {
            Ok(desc) => date.format(&desc).unwrap_or_else(|_| date.to_string()),
            Err(_) => date.to_string(),
        }
    }

    fn render_daily_note_template(template: &str, title: &str, date: &str) -> String {
        template
            .replace("{{title}}", title)
            .replace("{{date}}", date)
    }

    pub async fn open_daily_note(&self) -> Result<()> {
        let (format, template_path, workspace_root) = {
            (
                self.daily_note_format
                    .lock()
                    .expect("daily note format lock")
                    .clone(),
                self.daily_note_template_path
                    .lock()
                    .expect("daily note template lock")
                    .clone(),
                self.workspace_root
                    .lock()
                    .expect("workspace root lock")
                    .clone(),
            )
        };
        let date = time::OffsetDateTime::now_utc().date();
        let title = Self::daily_note_name(date, &format);
        let date_text = date.to_string();

        let existing = {
            let store = Arc::clone(&self.store);
            let title = title.clone();
            async move {
                let store = store.read().await;
                store.resolve_link(&title).await
            }
            .await?
        };
        if let Some(id) = existing {
            self.select_note(id).await?;
            return Ok(());
        }

        let template = if let Some(path) = template_path {
            let resolved = if path.is_absolute() {
                path
            } else if let Some(root) = workspace_root {
                root.join(path)
            } else {
                path
            };
            std::fs::read_to_string(&resolved)
                .unwrap_or_else(|_| format!("---\ntitle: {title}\n---\n\n"))
        } else {
            format!("---\ntitle: {title}\n---\n\n")
        };
        let source = Self::render_daily_note_template(&template, &title, &date_text);
        self.create_note(&title, source).await
    }

    pub async fn create_note(&self, name: &str, source: impl Into<String>) -> Result<()> {
        self.invalidate_search_cache();
        NoteId::new(NoteUid::new(), name)?;
        let source = source.into();
        let name = name.to_owned();
        let expected = self.bump();
        let store = Arc::clone(&self.store);

        let result = async move {
            let mut store = store.write().await;
            let note = store.create_note(&name, source).await?;
            let notes = store.list_notes().await?;
            let report = store.identity_report();
            let view = load_note_view(&*store, &note).await?;
            Ok::<_, SheetahError>((note, notes, view, report))
        }
        .await;

        match result {
            Ok((note, notes, view, report)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    state.load_note(&note, view);
                    state.identity_report = report;
                    state.status =
                        crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_SAVED).to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Delete the selected note immediately and select the next one in list
    /// order. No confirmation: the deletion is stashed first-class so undo
    /// (see [`NotesSession::undo`]) restores the note under the same uid.
    pub async fn delete_note(&self) -> Result<()> {
        self.invalidate_search_cache();
        let (id, source) = {
            let state = self.state.lock().expect("notes state lock");
            let Some(id) = state.selected.clone() else {
                return Ok(());
            };
            let source = if state.editing {
                state.draft.clone()
            } else {
                state.source.clone()
            };
            (id, source)
        };
        let expected = self.bump();
        let store = Arc::clone(&self.store);

        let result = async move {
            let mut store = store.write().await;
            let trashed = store.remove_note(&id.uid).await?;
            let notes = store.list_notes().await?;
            let report = store.identity_report();
            let next = notes.first().map(|note| note.id.clone());
            let (note, view) = match &next {
                Some(next) => {
                    let note = store.get_note(&next.uid).await?;
                    let view = load_note_view(&*store, &note).await?;
                    (Some(note), view)
                }
                None => (None, NoteView::default()),
            };
            Ok::<_, SheetahError>((notes, note, view, report, trashed))
        }
        .await;

        match result {
            Ok((notes, note, view, report, trashed)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    match &note {
                        Some(note) => state.load_note(note, view),
                        None => state.clear_note(),
                    }
                    state.identity_report = report;
                    state.status =
                        crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_SAVED).to_owned();
                });
                push_deleted(
                    &self.deleted_notes,
                    DeletedNote {
                        id,
                        source,
                        trash_name: trashed.map(|entry| entry.trash_name),
                    },
                );
                self.deleted_redo
                    .lock()
                    .expect("deleted notes lock")
                    .clear();
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Rename the selected note to `name`: the note's uid does not change (the store moves the
    /// file/index entry), its frontmatter title becomes the new name, and every other note's
    /// name-based links to it are rewritten so nothing dangles. Cached labels refresh lazily
    /// with the reloaded list.
    pub async fn rename_note(&self, name: &str) -> Result<()> {
        self.invalidate_search_cache();
        let Some(old_id) = self
            .state
            .lock()
            .expect("notes state lock")
            .selected
            .clone()
        else {
            return Ok(());
        };
        let new_id = old_id.with_name(name)?;
        if old_id.as_str() == new_id.as_str() {
            return Ok(());
        }
        let expected = self.bump();
        let store = Arc::clone(&self.store);

        let result = async move {
            let mut store = store.write().await;
            let note = store.get_note(&old_id.uid).await?;
            let renamed = store
                .put_note(&new_id, retitle_source(&note.source, name))
                .await?;
            // Rewrite inbound links in every other note so `[[Old]]` never dangles.
            for summary in store.list_notes().await? {
                if summary.id.uid == renamed.id.uid {
                    continue;
                }
                let other = store.get_note(&summary.id.uid).await?;
                let rewritten = rewrite_note_links(&other.source, old_id.as_str(), name);
                if rewritten != other.source {
                    store.put_note(&other.id, rewritten).await?;
                }
            }
            let notes = store.list_notes().await?;
            let report = store.identity_report();
            let view = load_note_view(&*store, &renamed).await?;
            Ok::<_, SheetahError>((renamed, notes, view, report))
        }
        .await;

        match result {
            Ok((note, notes, view, report)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    state.load_note(&note, view);
                    state.identity_report = report;
                    state.status =
                        crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_SAVED).to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// List trashed vault notes (file-backed stores only; others return empty).
    pub async fn list_trash(&self) -> Result<Vec<crate::note_store::TrashedNote>> {
        let store = Arc::clone(&self.store);
        let store = store.read().await;
        store.list_trash().await
    }

    /// Restore a trashed note by trash entry name and select it.
    pub async fn restore_trashed(&self, trash_name: &str) -> Result<()> {
        self.invalidate_search_cache();
        let expected = self.bump();
        let store = Arc::clone(&self.store);
        let trash_name = trash_name.to_owned();
        let result = async move {
            let mut store = store.write().await;
            let restored = store.restore_trashed(&trash_name).await?;
            let notes = store.list_notes().await?;
            let report = store.identity_report();
            let view = load_note_view(&*store, &restored).await?;
            Ok::<_, SheetahError>((restored, notes, view, report))
        }
        .await;
        match result {
            Ok((note, notes, view, report)) => {
                self.try_apply(expected, |state| {
                    state.replace_notes(notes);
                    state.load_note(&note, view);
                    state.identity_report = report;
                    state.status =
                        crate::i18n::t("en", crate::i18n::keys::NOTES_STATUS_RESTORED).to_owned();
                });
                Ok(())
            }
            Err(error) => {
                self.apply_error(expected, &error);
                Err(error)
            }
        }
    }

    /// Permanently delete one trashed entry, or the whole trash when `trash_name` is None.
    /// Returns the number of removed entries.
    pub async fn purge_trash(&self, trash_name: Option<&str>) -> Result<usize> {
        let store = Arc::clone(&self.store);
        let mut store = store.write().await;
        store.purge_trash(trash_name).await
    }

    async fn refresh_trash_state(&self) -> Result<()> {
        let items = self.list_trash().await?;
        let mut state = self.state.lock().expect("notes state lock");
        let selected = state.trash_selected;
        state.trash = items;
        let len = state.trash.len();
        state.trash_selected = if len == 0 { 0 } else { selected.min(len - 1) };
        Ok(())
    }

    async fn show_trash(&self) -> Result<()> {
        let items = self.list_trash().await?;
        let mut state = self.state.lock().expect("notes state lock");
        state.trash = items;
        state.show_trash = true;
        state.trash_confirm = 0;
        if state.trash_selected >= state.trash.len() {
            state.trash_selected = state.trash.len().saturating_sub(1);
        }
        Ok(())
    }

    /// Set trash confirmation prompt state (0 none, 1 purge selected, 2 purge all).
    pub fn set_trash_confirm(&self, confirm: u8) {
        let mut state = self.state.lock().expect("notes state lock");
        state.trash_confirm = confirm;
    }

    async fn restore_selected_trash(&self) -> Result<()> {
        let (name, show) = {
            let state = self.state.lock().expect("notes state lock");
            let name = state
                .trash
                .get(state.trash_selected)
                .map(|t| t.trash_name.clone());
            (name, state.show_trash)
        };
        let Some(name) = name else {
            return Ok(());
        };
        self.restore_trashed(&name).await?;
        // refresh trash list but keep panel state
        let items = self.list_trash().await?;
        let mut state = self.state.lock().expect("notes state lock");
        let selected = state.trash_selected;
        state.trash = items;
        let len = state.trash.len();
        state.trash_selected = if len == 0 { 0 } else { selected.min(len - 1) };
        state.show_trash = show;
        Ok(())
    }

    async fn purge_selected_trash(&self) -> Result<()> {
        let name = {
            let state = self.state.lock().expect("notes state lock");
            state
                .trash
                .get(state.trash_selected)
                .map(|t| t.trash_name.clone())
        };
        let Some(name) = name else {
            return Ok(());
        };
        self.purge_trash(Some(&name)).await?;
        self.refresh_trash_state().await?;
        Ok(())
    }

    async fn purge_all_trash(&self) -> Result<()> {
        self.purge_trash(None).await?;
        self.refresh_trash_state().await?;
        Ok(())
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
