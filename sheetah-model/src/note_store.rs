//! Note persistence seam shared by every frontend.
//!
//! Stores receive and return raw Markdown sources; parsing stays in [`crate::note`] so every
//! adapter applies the same frontmatter and link rules. Notes are keyed by their [`NoteUid`];
//! the cached name label on [`NoteId`] (and frontmatter aliases) form the name index that
//! [`NoteStore::resolve_link`] searches. Implementations must return the same uid for a note
//! across calls — the file store persists it in frontmatter, the in-memory store as its map key.

use crate::backend::{Backend, ensure_reserved_table, find_reserved_table, next_row_field_id};
use crate::editor::{Index, Pos};
use crate::error::{Result, SheetahError};
use crate::note::{
    LinkKind, NoteId, NoteSummary, NoteUid, ParsedNote, UidStatus, ensure_note_uid,
    frontmatter_uid_status, normalize_note_id, parse_note,
};
use crate::table::TableId;
use crate::value::{Value, Values, Values2D};
use async_trait::async_trait;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tokio::sync::RwLock;

/// Whether `path` names a Markdown note file (case-insensitive `.md`), the
/// predicate vault watchers use to decide whether a filesystem event matters.
pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
}

/// A vault note moved to trash instead of being deleted permanently.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrashedNote {
    /// Opaque trash entry name used to restore or purge this item.
    pub trash_name: String,
    /// Note uid at the time it was trashed (parsed from the file when available).
    pub uid: Option<NoteUid>,
    /// Note name/slug at the time it was trashed (parsed from the file when available).
    pub note_name: Option<String>,
    /// Human title at the time it was trashed.
    pub title: Option<String>,
    /// Unix timestamp (milliseconds) when the entry was moved to trash.
    pub deleted_at_ms: u128,
}

#[async_trait]
pub trait NoteStore: Debug + Send + Sync {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>>;
    /// Load the note with this uid, whatever name it currently has.
    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote>;
    /// Insert or replace the note identified by `id`. The uid is the identity: saving under the
    /// same uid with a different name is a rename (the file/index entry moves, the uid stays).
    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote>;
    /// Create a note under `name` (normalized to a slug) with a freshly generated uid.
    /// A note already answering to that name is kept: its uid is the identity, so the
    /// source is overwritten through the existing id.
    async fn create_note(&mut self, name: &str, source: String) -> Result<ParsedNote> {
        if let Ok(Some(existing)) = self.resolve_link(name).await {
            return self.put_note(&existing, source).await;
        }
        let id = NoteId::new(NoteUid::new(), name)?;
        self.put_note(&id, source).await
    }
    /// Remove a note. File-backed stores may move it to trash and return the trash entry.
    async fn remove_note(&mut self, uid: &NoteUid) -> Result<Option<TrashedNote>>;
    /// Bodies for `uids` in request order, skipping notes that fail to
    /// load. The default reads one by one; vault-backed stores override
    /// with a single snapshot pass so index rebuilds do not rescan the
    /// vault per note.
    async fn bodies_for(&self, uids: &[NoteUid]) -> Vec<(NoteUid, String)> {
        let mut bodies = Vec::with_capacity(uids.len());
        for uid in uids {
            if let Ok(note) = self.get_note(uid).await {
                bodies.push((*uid, note.body));
            }
        }
        bodies
    }
    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>>;
    /// Resolve a link target to the note it points at. A parseable uid string wins first
    /// (stored-id resolution order), then the normalized name and frontmatter aliases.
    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>>;
    /// Human-readable lines about identity repairs made while scanning (duplicate uids
    /// reassigned to copies, invalid uids replaced). Empty for stores that never repair.
    fn identity_report(&self) -> Vec<String> {
        Vec::new()
    }
    /// Root directory media embeds resolve against, for stores backed by a vault directory.
    fn media_root(&self) -> Option<PathBuf> {
        None
    }
    /// Trashed notes, newest first. Stores without a trash return an empty list.
    async fn list_trash(&self) -> Result<Vec<TrashedNote>> {
        Ok(Vec::new())
    }
    /// Restore a trashed note by trash entry name. Stores without a trash report unsupported.
    async fn restore_trashed(&mut self, _trash_name: &str) -> Result<ParsedNote> {
        Err(SheetahError::NoteStoreError(
            "trash is not supported by this note store".to_owned(),
        ))
    }
    /// Permanently delete trashed notes. `None` purges the whole trash. Returns the number of
    /// entries removed. Stores without a trash report unsupported.
    async fn purge_trash(&mut self, _trash_name: Option<&str>) -> Result<usize> {
        Err(SheetahError::NoteStoreError(
            "trash is not supported by this note store".to_owned(),
        ))
    }
}

/// Every normalized name a note answers to: its cached name plus each normalized alias.
fn note_names(note: &ParsedNote) -> Vec<String> {
    let mut names = vec![note.id.as_str().to_owned()];
    for alias in &note.frontmatter.aliases {
        if let Some(slug) = normalize_note_id(alias) {
            names.push(slug);
        }
    }
    names
}

fn is_backlink(note: &ParsedNote, names: &[String]) -> bool {
    note.links
        .iter()
        .any(|link| link.kind == LinkKind::Note && names.contains(&link.target))
}

/// Sort summaries by cached name (then uid), the order note lists have always shown.
fn sort_summaries(summaries: &mut [NoteSummary]) {
    summaries.sort_by(|left, right| {
        left.id
            .name
            .cmp(&right.id.name)
            .then_with(|| left.id.uid.cmp(&right.id.uid))
    });
}

fn resolve_in_notes(notes: &[&ParsedNote], target: &str) -> Option<NoteId> {
    if let Ok(uid) = NoteUid::parse(target)
        && let Some(note) = notes.iter().find(|note| note.id.uid == uid)
    {
        return Some(note.id.clone());
    }
    let slug = normalize_note_id(target)?;
    notes
        .iter()
        .find(|note| note_names(note).iter().any(|name| name == &slug))
        .map(|note| note.id.clone())
}

// ---------------------------------------------------------------------------
// In-memory store

#[derive(Debug)]
struct MemoryNote {
    /// Cached name slug (the parsed note in `parsed` carries the source).
    name: String,
}

/// Volatile note store used by tests and previews. Uids live in the map keys; sources are kept
/// verbatim (no `uid:` line is injected), so parsed notes are bound to their key uid on write
/// and cached: reads never re-parse a note whose source has not been replaced.
#[derive(Debug, Default)]
pub struct InMemoryNoteStore {
    notes: BTreeMap<NoteUid, MemoryNote>,
    parsed: BTreeMap<NoteUid, Arc<ParsedNote>>,
}

impl InMemoryNoteStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn all_notes(&self) -> Vec<Arc<ParsedNote>> {
        self.parsed.values().cloned().collect()
    }
}

#[async_trait]
impl NoteStore for InMemoryNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        let mut summaries: Vec<_> = self.all_notes().iter().map(|note| note.summary()).collect();
        sort_summaries(&mut summaries);
        Ok(summaries)
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        match self.parsed.get(uid) {
            Some(note) => Ok(note.as_ref().clone()),
            None => Err(SheetahError::NoteNotFound(*uid)),
        }
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        let mut parsed = parse_note(id.as_str(), &source)?;
        parsed.bind_uid(id.uid);
        // Names stay unique across the store, as they were when the slug was the key: saving
        // under a name another uid holds replaces that note.
        if let Some(old_uid) = self
            .notes
            .iter()
            .find(|(uid, record)| **uid != id.uid && record.name == id.name.as_str())
            .map(|(uid, _)| *uid)
        {
            self.notes.remove(&old_uid);
            self.parsed.remove(&old_uid);
        }
        self.parsed.insert(id.uid, Arc::new(parsed.clone()));
        self.notes.insert(
            id.uid,
            MemoryNote {
                name: id.name.to_string(),
            },
        );
        Ok(parsed)
    }

    async fn remove_note(&mut self, uid: &NoteUid) -> Result<Option<TrashedNote>> {
        self.parsed.remove(uid);
        self.notes
            .remove(uid)
            .map(|_| None)
            .ok_or_else(|| SheetahError::NoteNotFound(*uid))
    }

    async fn bodies_for(&self, uids: &[NoteUid]) -> Vec<(NoteUid, String)> {
        uids.iter()
            .filter_map(|uid| self.parsed.get(uid).map(|note| (*uid, note.body.clone())))
            .collect()
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let all = self.all_notes();
        let names = all
            .iter()
            .find(|note| note.id.uid == *uid)
            .map(|note| note_names(note))
            .unwrap_or_default();
        let mut backlinks: Vec<_> = all
            .iter()
            .filter(|note| is_backlink(note, &names))
            .map(|note| note.summary())
            .collect();
        sort_summaries(&mut backlinks);
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        let all = self.all_notes();
        let refs: Vec<&ParsedNote> = all.iter().map(|note| note.as_ref()).collect();
        Ok(resolve_in_notes(&refs, target))
    }
}

// ---------------------------------------------------------------------------
// File store

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileStamp {
    len: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

#[derive(Clone, Debug)]
struct CachedNotes {
    files: BTreeMap<PathBuf, FileStamp>,
    /// Shared so a cache snapshot is a refcount bump per note, not a deep
    /// clone of every parsed note (perf slice 4). Path order.
    notes: Vec<Arc<ParsedNote>>,
    paths: BTreeMap<NoteUid, PathBuf>,
    /// Indexes built once per snapshot (rebuilds and own-write updates):
    /// uid → position in `notes`.
    by_uid: HashMap<NoteUid, usize>,
    /// Normalized name/alias slug → uid (first note in path order wins).
    by_name: HashMap<String, NoteUid>,
    /// Link target slug → indices of notes linking to it.
    links_by_target: HashMap<String, Vec<usize>>,
    /// Summaries in display order, computed once per snapshot.
    summaries: Vec<NoteSummary>,
}

impl CachedNotes {
    fn new(
        files: BTreeMap<PathBuf, FileStamp>,
        notes: Vec<Arc<ParsedNote>>,
        paths: BTreeMap<NoteUid, PathBuf>,
    ) -> Self {
        let mut cached = Self {
            files,
            notes,
            paths,
            by_uid: HashMap::new(),
            by_name: HashMap::new(),
            links_by_target: HashMap::new(),
            summaries: Vec::new(),
        };
        cached.rebuild_indexes();
        cached
    }

    fn rebuild_indexes(&mut self) {
        self.by_uid.clear();
        self.by_name.clear();
        self.links_by_target.clear();
        for (index, note) in self.notes.iter().enumerate() {
            self.by_uid.entry(note.id.uid).or_insert(index);
            for name in note_names(note) {
                self.by_name.entry(name).or_insert(note.id.uid);
            }
            for link in &note.links {
                if link.kind == LinkKind::Note {
                    self.links_by_target
                        .entry(link.target.clone())
                        .or_default()
                        .push(index);
                }
            }
        }
        self.summaries = self.notes.iter().map(|note| note.summary()).collect();
        sort_summaries(&mut self.summaries);
    }
}

/// Markdown files in a directory. The files remain the source of truth; the store only applies the
/// shared note parser and naming rules.
///
/// Identity: a note's uid is persisted in its frontmatter. Scanning adopts notes that lack a
/// valid uid (fresh uid written back, silently for a missing key) and repairs duplicates: when
/// two files carry the same uid (a copied file), the file created first — by filesystem creation
/// time, then path order — keeps it, and each later copy receives a fresh uid, is rewritten, and
/// is named in [`FileNoteStore::identity_report`].
#[derive(Clone, Debug)]
pub struct FileNoteStore {
    root: PathBuf,
    cache: Arc<std::sync::Mutex<Option<Arc<CachedNotes>>>>,
    report: Arc<std::sync::Mutex<Vec<String>>>,
}

impl FileNoteStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            cache: Arc::new(std::sync::Mutex::new(None)),
            report: Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    fn invalidate_cache(&self) {
        *self.cache.lock().expect("note cache lock") = None;
    }

    /// Fold an own write into the cache instead of invalidating it: the next
    /// scan's stamps still match, so listing does not re-read the vault.
    /// A populated cache stays path-ordered like a fresh scan; an absent
    /// cache stays absent (the next scan builds it). Falls back to full
    /// invalidation when the written file cannot be stamped.
    async fn update_cache_after_put(
        &self,
        id: &NoteId,
        target: &Path,
        previous: Option<&Path>,
        parsed: Arc<ParsedNote>,
    ) {
        let stamp = match tokio::fs::metadata(target).await {
            Ok(metadata) => FileStamp {
                len: metadata.len(),
                modified: metadata.modified().ok(),
                created: metadata.created().ok(),
            },
            Err(_) => {
                self.invalidate_cache();
                return;
            }
        };
        let mut guard = self.cache.lock().expect("note cache lock");
        let Some(current) = guard.as_mut() else {
            return;
        };
        let mut next = (**current).clone();
        let cached = &mut next;
        if let Some(previous) = previous {
            cached.files.remove(previous);
        }
        // Saving under a name another uid holds overwrites that note's file;
        // evict the overwritten note from the cache with the file.
        let evicted: Vec<NoteUid> = cached
            .paths
            .iter()
            .filter(|(uid, path)| **uid != id.uid && *path == target)
            .map(|(uid, _)| *uid)
            .collect();
        for uid in &evicted {
            cached.paths.remove(uid);
        }
        cached
            .notes
            .retain(|note| note.id.uid != id.uid && !evicted.contains(&note.id.uid));
        cached.files.insert(target.to_path_buf(), stamp);
        cached.paths.insert(id.uid, target.to_path_buf());
        cached.notes.push(parsed);
        // Restore fresh-scan order (by path) after the in-place update.
        let mut by_uid: std::collections::HashMap<NoteUid, Arc<ParsedNote>> = cached
            .notes
            .iter()
            .map(|note| (note.id.uid, Arc::clone(note)))
            .collect();
        let mut by_path: Vec<(&PathBuf, &NoteUid)> =
            cached.paths.iter().map(|(uid, path)| (path, uid)).collect();
        by_path.sort();
        cached.notes = by_path
            .into_iter()
            .filter_map(|(_, uid)| by_uid.remove(uid))
            .collect();
        cached.rebuild_indexes();
        *current = Arc::new(next);
    }

    /// Evict a removed note (and its stamp/path) from the cache in place.
    fn update_cache_after_remove(&self, uid: &NoteUid, path: &Path) {
        let mut guard = self.cache.lock().expect("note cache lock");
        let Some(current) = guard.as_mut() else {
            return;
        };
        let mut next = (**current).clone();
        next.files.remove(path);
        next.paths.remove(uid);
        next.notes.retain(|note| note.id.uid != *uid);
        next.rebuild_indexes();
        *current = Arc::new(next);
    }

    fn push_report(&self, line: String) {
        let mut report = self.report.lock().expect("note report lock");
        if !report.contains(&line) {
            report.push(line);
        }
    }

    fn path_for_name(&self, slug: &str) -> PathBuf {
        self.root.join(format!("{slug}.md"))
    }

    fn trash_dir(&self) -> PathBuf {
        self.root.join(".sheetah-trash")
    }

    fn trash_entry_name(slug: &str, ms: u128, n: u32) -> String {
        if n == 0 {
            format!("{slug}--{ms}.md")
        } else {
            format!("{slug}--{ms}-{n}.md")
        }
    }

    fn parse_trash_entry_name(name: &str) -> Option<(Option<String>, u128)> {
        let stem = name.strip_suffix(".md")?;
        let (slug, rest) = stem.rsplit_once("--")?;
        let mut parts = rest.split('-');
        let ms = parts.next()?.parse::<u128>().ok()?;
        // optional collision counter
        if let Some(extra) = parts.next() {
            extra.parse::<u32>().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let slug = if slug.is_empty() {
            None
        } else {
            Some(slug.to_owned())
        };
        Some((slug, ms))
    }

    async fn move_to_trash(&self, path: &Path) -> Result<TrashedNote> {
        let source = tokio::fs::read_to_string(path).await.map_err(store_error)?;
        let trash_dir = self.trash_dir();
        tokio::fs::create_dir_all(&trash_dir)
            .await
            .map_err(store_error)?;
        let slug = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(normalize_note_id)
            .unwrap_or_else(|| "note".to_owned());
        let ms = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let mut n = 0u32;
        loop {
            let name = Self::trash_entry_name(&slug, ms, n);
            let target = trash_dir.join(&name);
            match tokio::fs::rename(path, &target).await {
                Ok(()) => {
                    let (slug_hint, deleted_at_ms) =
                        Self::parse_trash_entry_name(&name).unwrap_or((Some(slug.clone()), ms));
                    let mut uid = None;
                    let mut note_name = slug_hint;
                    let mut title = None;
                    if let Ok(parsed) = parse_note(note_name.as_deref().unwrap_or("note"), &source)
                    {
                        uid = Some(parsed.id.uid);
                        note_name = Some(parsed.id.name.to_string());
                        title = parsed.frontmatter.title;
                    } else if let UidStatus::Present(found) = frontmatter_uid_status(&source) {
                        uid = Some(found);
                    }
                    return Ok(TrashedNote {
                        trash_name: name,
                        uid,
                        note_name,
                        title,
                        deleted_at_ms,
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    n = n.saturating_add(1);
                    if n > 1000 {
                        return Err(SheetahError::NoteStoreError(
                            "could not allocate a unique trash entry name".to_owned(),
                        ));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Err(store_error(error));
                }
                Err(_) => {
                    // rename can fail across filesystems; fall back to copy+remove.
                    match tokio::fs::write(&target, &source).await {
                        Ok(()) => {
                            tokio::fs::remove_file(path).await.map_err(store_error)?;
                            let (slug_hint, deleted_at_ms) = Self::parse_trash_entry_name(&name)
                                .unwrap_or((Some(slug.clone()), ms));
                            let mut uid = None;
                            let mut note_name = slug_hint;
                            let mut title = None;
                            if let Ok(parsed) =
                                parse_note(note_name.as_deref().unwrap_or("note"), &source)
                            {
                                uid = Some(parsed.id.uid);
                                note_name = Some(parsed.id.name.to_string());
                                title = parsed.frontmatter.title;
                            } else if let UidStatus::Present(found) =
                                frontmatter_uid_status(&source)
                            {
                                uid = Some(found);
                            }
                            return Ok(TrashedNote {
                                trash_name: name,
                                uid,
                                note_name,
                                title,
                                deleted_at_ms,
                            });
                        }
                        Err(write_error)
                            if write_error.kind() == std::io::ErrorKind::AlreadyExists =>
                        {
                            n = n.saturating_add(1);
                            if n > 1000 {
                                return Err(SheetahError::NoteStoreError(
                                    "could not allocate a unique trash entry name".to_owned(),
                                ));
                            }
                        }
                        Err(write_error) => return Err(store_error(write_error)),
                    }
                }
            }
        }
    }

    async fn read_trash_entry(&self, trash_name: &str) -> Result<(PathBuf, String, TrashedNote)> {
        let name = Path::new(trash_name)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| {
                SheetahError::NoteStoreError(format!("invalid trash entry: {trash_name}"))
            })?;
        if name != trash_name || !name.ends_with(".md") {
            return Err(SheetahError::NoteStoreError(format!(
                "invalid trash entry: {trash_name}"
            )));
        }
        let path = self.trash_dir().join(name);
        let source = match tokio::fs::read_to_string(&path).await {
            Ok(source) => source,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(SheetahError::NoteStoreError(format!(
                    "trashed note not found: {trash_name}"
                )));
            }
            Err(error) => return Err(store_error(error)),
        };
        let (slug_hint, deleted_at_ms) = Self::parse_trash_entry_name(name).unwrap_or((None, 0));
        let mut uid = None;
        let mut note_name = slug_hint;
        let mut title = None;
        // Best-effort parse: trashed files are still markdown notes.
        if let Ok(parsed) = parse_note(note_name.as_deref().unwrap_or("note"), &source) {
            uid = Some(parsed.id.uid);
            note_name = Some(parsed.id.name.to_string());
            title = parsed.frontmatter.title;
        } else if let UidStatus::Present(found) = frontmatter_uid_status(&source) {
            uid = Some(found);
        }
        Ok((
            path,
            source,
            TrashedNote {
                trash_name: name.to_owned(),
                uid,
                note_name,
                title,
                deleted_at_ms,
            },
        ))
    }

    async fn scan_note_files(&self) -> Result<BTreeMap<PathBuf, FileStamp>> {
        let mut entries = match tokio::fs::read_dir(&self.root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(BTreeMap::new());
            }
            Err(error) => return Err(store_error(error)),
        };

        let mut dir_entries = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(store_error)? {
            let path = entry.path();
            let is_markdown = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| extension.eq_ignore_ascii_case("md"));
            if !is_markdown {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if normalize_note_id(stem).is_none() {
                continue;
            }
            dir_entries.push(entry);
        }
        // Metadata stats are independent; issue them concurrently instead
        // of one round-trip per file on this per-call hot path.
        let metadatas =
            futures::future::join_all(dir_entries.iter().map(|entry| entry.metadata())).await;
        let mut files = BTreeMap::new();
        for (entry, metadata) in dir_entries.into_iter().zip(metadatas) {
            let metadata = metadata.map_err(store_error)?;
            files.insert(
                entry.path(),
                FileStamp {
                    len: metadata.len(),
                    modified: metadata.modified().ok(),
                    created: metadata.created().ok(),
                },
            );
        }
        Ok(files)
    }

    /// Rebuild the cache from a fresh stamp scan, reusing parsed notes for
    /// files whose stamps are unchanged and reading only changed/new
    /// files. Identity repair (adopt missing uids, reassign duplicates so
    /// the earliest-created file keeps the uid) runs over the combined
    /// reused + freshly-read set exactly as the old read-everything scan
    /// did; a reused note whose assigned uid changes (only possible when a
    /// new earlier-created duplicate appears) falls back to re-reading and
    /// repairing its own file.
    async fn rebuild_notes(
        &self,
        mut files: BTreeMap<PathBuf, FileStamp>,
        old: Option<Arc<CachedNotes>>,
    ) -> Result<CachedNotes> {
        struct Raw {
            path: PathBuf,
            source: String,
            name: String,
            status: UidStatus,
        }
        enum EntryKind {
            Reused(Arc<ParsedNote>),
            Fresh(Raw),
        }
        struct Entry {
            path: PathBuf,
            created: Option<SystemTime>,
            kind: EntryKind,
        }
        impl Entry {
            fn current_uid(&self) -> Option<NoteUid> {
                match &self.kind {
                    EntryKind::Reused(note) => Some(note.id.uid),
                    EntryKind::Fresh(raw) => match &raw.status {
                        UidStatus::Present(uid) => Some(*uid),
                        _ => None,
                    },
                }
            }
        }

        // Reusable parses from the previous snapshot, keyed by path.
        let reused_by_path: BTreeMap<PathBuf, Arc<ParsedNote>> = old
            .as_ref()
            .map(|cached| {
                cached
                    .paths
                    .iter()
                    .filter_map(|(uid, path)| {
                        cached
                            .by_uid
                            .get(uid)
                            .map(|&index| (path.clone(), Arc::clone(&cached.notes[index])))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let mut entries: Vec<Entry> = Vec::with_capacity(files.len());
        for (path, stamp) in files.iter() {
            let reused = old
                .as_ref()
                .filter(|cached| cached.files.get(path) == Some(stamp))
                .and_then(|_| reused_by_path.get(path).cloned());
            let kind = match reused {
                Some(note) => EntryKind::Reused(note),
                None => {
                    let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                        continue;
                    };
                    let source = tokio::fs::read_to_string(path).await.map_err(store_error)?;
                    let status = frontmatter_uid_status(&source);
                    EntryKind::Fresh(Raw {
                        path: path.clone(),
                        source,
                        name: stem.to_owned(),
                        status,
                    })
                }
            };
            entries.push(Entry {
                path: path.clone(),
                created: stamp.created,
                kind,
            });
        }

        // Decide the uid each file ends up with, then persist any changes.
        let mut assigned: Vec<Option<NoteUid>> = entries.iter().map(Entry::current_uid).collect();

        let mut by_uid: BTreeMap<NoteUid, Vec<usize>> = BTreeMap::new();
        for (index, uid) in assigned.iter().enumerate() {
            if let Some(uid) = uid {
                by_uid.entry(*uid).or_default().push(index);
            }
        }
        for (uid, indices) in &by_uid {
            if indices.len() < 2 {
                continue;
            }
            // The earliest-created file is the original; later copies are the duplicates.
            let mut ordered = indices.clone();
            ordered.sort_by(|&left, &right| {
                created_key(entries[left].created)
                    .cmp(&created_key(entries[right].created))
                    .then_with(|| entries[left].path.cmp(&entries[right].path))
            });
            let keeper = ordered[0];
            for &copy in &ordered[1..] {
                let fresh = NoteUid::new();
                let keeper_name = slug_of(&entries[keeper].path);
                let copy_name = slug_of(&entries[copy].path);
                self.push_report(format!(
                    "duplicate uid {uid} in '{copy_name}' reassigned to {fresh}; '{keeper_name}' keeps {uid}"
                ));
                assigned[copy] = Some(fresh);
            }
        }
        for (index, entry) in entries.iter().enumerate() {
            if let EntryKind::Fresh(raw) = &entry.kind {
                match &raw.status {
                    UidStatus::Present(_) if assigned[index].is_some() => {}
                    _ => {
                        let fresh = assigned[index].unwrap_or_default();
                        if let UidStatus::Invalid(value) = &raw.status {
                            self.push_report(format!(
                                "invalid uid '{value}' in '{}' replaced with {fresh}",
                                slug_of(&raw.path)
                            ));
                        }
                        assigned[index] = Some(fresh);
                    }
                }
            }
        }

        let mut notes: Vec<Arc<ParsedNote>> = Vec::with_capacity(entries.len());
        let mut paths: BTreeMap<NoteUid, PathBuf> = BTreeMap::new();
        for (index, entry) in entries.into_iter().enumerate() {
            let uid = assigned[index].expect("every scanned note gets a uid");
            let note: Arc<ParsedNote> = match &entry.kind {
                EntryKind::Reused(note) if note.id.uid == uid => note.clone(),
                _ => {
                    let raw = match entry.kind {
                        EntryKind::Fresh(raw) => raw,
                        EntryKind::Reused(_) => {
                            let source = tokio::fs::read_to_string(&entry.path)
                                .await
                                .map_err(store_error)?;
                            let status = frontmatter_uid_status(&source);
                            let stem = entry
                                .path
                                .file_stem()
                                .and_then(|stem| stem.to_str())
                                .unwrap_or_default()
                                .to_owned();
                            Raw {
                                path: entry.path.clone(),
                                source,
                                name: stem,
                                status,
                            }
                        }
                    };
                    // The status was computed from this exact source when
                    // it was read, so repair is needed iff it does not
                    // already declare the assigned uid.
                    let needs_repair = match &raw.status {
                        UidStatus::Present(existing) => *existing != uid,
                        _ => true,
                    };
                    let source = if !needs_repair {
                        raw.source
                    } else {
                        let repaired = ensure_note_uid(&raw.source, &uid);
                        tokio::fs::write(&raw.path, &repaired)
                            .await
                            .map_err(store_error)?;
                        if let Ok(metadata) = tokio::fs::metadata(&raw.path).await
                            && let Some(stamp) = files.get_mut(&raw.path)
                        {
                            stamp.len = metadata.len();
                            stamp.modified = metadata.modified().ok();
                        }
                        repaired
                    };
                    let mut parsed = parse_note(&raw.name, &source)?;
                    parsed.bind_uid(uid);
                    Arc::new(parsed)
                }
            };
            paths.insert(uid, entry.path);
            notes.push(note);
        }
        Ok(CachedNotes::new(files, notes, paths))
    }

    /// The indexed vault snapshot, rebuilding only when stamps changed
    /// (reusing unchanged files' parsed notes on external edits).
    async fn snapshot(&self) -> Result<Arc<CachedNotes>> {
        let current_files = self.scan_note_files().await?;
        {
            let cache = self.cache.lock().expect("note cache lock");
            if let Some(cached) = cache.as_ref()
                && cached.files == current_files
            {
                return Ok(Arc::clone(cached));
            }
        }
        let old = self.cache.lock().expect("note cache lock").take();
        match self.rebuild_notes(current_files, old.clone()).await {
            Ok(fresh) => {
                let snapshot = Arc::new(fresh);
                *self.cache.lock().expect("note cache lock") = Some(Arc::clone(&snapshot));
                Ok(snapshot)
            }
            Err(error) => {
                *self.cache.lock().expect("note cache lock") = old;
                Err(error)
            }
        }
    }

    /// Tolerant single-note load used only when a full snapshot rebuild
    /// fails (e.g. an unreadable neighbour file): a broken unrelated file
    /// must not block loading this note.
    async fn get_note_tolerant(&self, uid: &NoteUid) -> Result<ParsedNote> {
        let mut located = Vec::new();
        for (path, _) in self.scan_uid_locations().await? {
            let Ok(source) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            if frontmatter_uid_status(&source) != UidStatus::Present(*uid) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if let Ok(mut note) = parse_note(stem, &source) {
                note.bind_uid(*uid);
                located.push(note);
            }
        }
        // scan_uid_locations is earliest-created first, so duplicates resolve to the original.
        located
            .into_iter()
            .next()
            .ok_or(SheetahError::NoteNotFound(*uid))
    }

    /// Find the vault file currently holding `uid`, tolerating unrelated broken files. Used by
    /// the single-note paths, which must not fail because a neighbour does not parse.
    async fn find_path_for_uid(&self, uid: &NoteUid) -> Result<Option<PathBuf>> {
        if let Some(cached) = self.cache.lock().expect("note cache lock").as_ref()
            && let Some(path) = cached.paths.get(uid)
            && path.is_file()
        {
            return Ok(Some(path.clone()));
        }
        Ok(self
            .scan_uid_locations()
            .await?
            .into_iter()
            .find(|(_, found)| found.as_ref() == Some(uid))
            .map(|(path, _)| path))
    }

    /// Every vault file with the uid its frontmatter declares, if any, earliest-created first.
    async fn scan_uid_locations(&self) -> Result<Vec<(PathBuf, Option<NoteUid>)>> {
        let files = self.scan_note_files().await?;
        let mut located = Vec::new();
        for (path, stamp) in &files {
            let Ok(source) = tokio::fs::read_to_string(path).await else {
                continue;
            };
            let uid = match frontmatter_uid_status(&source) {
                UidStatus::Present(uid) => Some(uid),
                _ => None,
            };
            located.push((stamp.created, path.clone(), uid));
        }
        located.sort_by(|left, right| {
            created_key(left.0)
                .cmp(&created_key(right.0))
                .then_with(|| left.1.cmp(&right.1))
        });
        Ok(located
            .into_iter()
            .map(|(_, path, uid)| (path, uid))
            .collect())
    }
}

#[async_trait]
impl NoteStore for FileNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        Ok(self.snapshot().await?.summaries.clone())
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        // Snapshot path reuses unchanged files (and populates the cache);
        // only a rebuild failure (e.g. an unreadable neighbour) falls back
        // to the tolerant per-file scan below.
        match self.snapshot().await {
            Ok(snapshot) => snapshot
                .by_uid
                .get(uid)
                .map(|&index| snapshot.notes[index].as_ref().clone())
                .ok_or(SheetahError::NoteNotFound(*uid)),
            Err(_) => self.get_note_tolerant(uid).await,
        }
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        let ensured = ensure_note_uid(&source, &id.uid);
        let mut parsed = parse_note(id.as_str(), &ensured)?;
        parsed.bind_uid(id.uid);
        tokio::fs::create_dir_all(&self.root)
            .await
            .map_err(store_error)?;
        let target = self.path_for_name(id.as_str());
        // A known uid saved under a new name moves the file; the uid itself never changes.
        let previous = self.find_path_for_uid(&id.uid).await?;
        tokio::fs::write(&target, ensured)
            .await
            .map_err(store_error)?;
        if let Some(previous) = &previous
            && *previous != target
        {
            match tokio::fs::remove_file(previous).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(store_error(error)),
            }
        }
        let parsed = Arc::new(parsed);
        self.update_cache_after_put(id, &target, previous.as_deref(), Arc::clone(&parsed))
            .await;
        Ok(parsed.as_ref().clone())
    }

    async fn remove_note(&mut self, uid: &NoteUid) -> Result<Option<TrashedNote>> {
        let Some(path) = self.find_path_for_uid(uid).await? else {
            return Err(SheetahError::NoteNotFound(*uid));
        };
        match self.move_to_trash(&path).await {
            Ok(entry) => {
                self.update_cache_after_remove(uid, &path);
                Ok(Some(entry))
            }
            Err(error) => {
                if tokio::fs::metadata(&path).await.is_err() {
                    return Err(SheetahError::NoteNotFound(*uid));
                }
                Err(error)
            }
        }
    }

    async fn bodies_for(&self, uids: &[NoteUid]) -> Vec<(NoteUid, String)> {
        match self.snapshot().await {
            Ok(snapshot) => uids
                .iter()
                .filter_map(|uid| {
                    snapshot
                        .by_uid
                        .get(uid)
                        .map(|&index| (*uid, snapshot.notes[index].body.clone()))
                })
                .collect(),
            // A failed snapshot (e.g. an unreadable neighbour) degrades to
            // the tolerant per-note reads, matching `get_note`.
            Err(_) => {
                let mut bodies = Vec::with_capacity(uids.len());
                for uid in uids {
                    if let Ok(note) = self.get_note_tolerant(uid).await {
                        bodies.push((*uid, note.body));
                    }
                }
                bodies
            }
        }
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let snapshot = self.snapshot().await?;
        let Some(&target_index) = snapshot.by_uid.get(uid) else {
            return Ok(Vec::new());
        };
        let names = note_names(&snapshot.notes[target_index]);
        // Candidate sources come from the link index; the `is_backlink`
        // predicate re-check keeps the result identical to a full scan.
        let mut candidates: Vec<usize> = Vec::new();
        for name in &names {
            if let Some(indices) = snapshot.links_by_target.get(name) {
                candidates.extend(indices.iter().copied());
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        let mut backlinks: Vec<_> = candidates
            .into_iter()
            .filter(|&index| is_backlink(&snapshot.notes[index], &names))
            .map(|index| snapshot.notes[index].summary())
            .collect();
        sort_summaries(&mut backlinks);
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        let snapshot = self.snapshot().await?;
        if let Ok(uid) = NoteUid::parse(target)
            && let Some(&index) = snapshot.by_uid.get(&uid)
        {
            return Ok(Some(snapshot.notes[index].id.clone()));
        }
        let Some(slug) = normalize_note_id(target) else {
            return Ok(None);
        };
        Ok(snapshot
            .by_name
            .get(&slug)
            .and_then(|uid| snapshot.by_uid.get(uid))
            .map(|&index| snapshot.notes[index].id.clone()))
    }

    fn identity_report(&self) -> Vec<String> {
        self.report.lock().expect("note report lock").clone()
    }

    fn media_root(&self) -> Option<PathBuf> {
        Some(self.root.clone())
    }

    async fn list_trash(&self) -> Result<Vec<TrashedNote>> {
        let trash_dir = self.trash_dir();
        let mut entries = match tokio::fs::read_dir(&trash_dir).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(store_error(error)),
        };
        let mut items = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(store_error)? {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".md") {
                continue;
            }
            let Ok((_, _, item)) = self.read_trash_entry(name).await else {
                continue;
            };
            items.push(item);
        }
        items.sort_by(|a, b| {
            b.deleted_at_ms
                .cmp(&a.deleted_at_ms)
                .then_with(|| a.trash_name.cmp(&b.trash_name))
        });
        Ok(items)
    }

    async fn restore_trashed(&mut self, trash_name: &str) -> Result<ParsedNote> {
        let (path, source, entry) = self.read_trash_entry(trash_name).await?;
        let name = entry
            .note_name
            .clone()
            .unwrap_or_else(|| "restored-note".to_owned());
        let id = if let Some(uid) = entry.uid {
            NoteId::new(uid, &name)?
        } else {
            NoteId::new(NoteUid::new(), &name)?
        };
        let restored = self.put_note(&id, source).await?;
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(store_error(error)),
        }
        Ok(restored)
    }

    async fn purge_trash(&mut self, trash_name: Option<&str>) -> Result<usize> {
        let Some(trash_name) = trash_name else {
            let trash_dir = self.trash_dir();
            let mut entries = match tokio::fs::read_dir(&trash_dir).await {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
                Err(error) => return Err(store_error(error)),
            };
            let mut removed = 0usize;
            while let Some(entry) = entries.next_entry().await.map_err(store_error)? {
                let path = entry.path();
                let is_md = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("md"));
                if !is_md {
                    continue;
                }
                match tokio::fs::remove_file(&path).await {
                    Ok(()) => removed += 1,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(store_error(error)),
                }
            }
            // remove dir if empty; ignore errors
            let _ = tokio::fs::remove_dir(&trash_dir).await;
            return Ok(removed);
        };
        let (path, _, _) = self.read_trash_entry(trash_name).await?;
        match tokio::fs::remove_file(&path).await {
            Ok(()) => Ok(1),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(store_error(error)),
        }
    }
}

/// Sort key for filesystem creation times: known times first (earliest wins), unknown last.
fn created_key(created: Option<SystemTime>) -> (bool, Option<SystemTime>) {
    (created.is_none(), created)
}

fn slug_of(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(normalize_note_id)
        .unwrap_or_default()
}

fn store_error(error: impl std::fmt::Display) -> SheetahError {
    SheetahError::NoteStoreError(error.to_string())
}

// ---------------------------------------------------------------------------
// Backend store
//
// Notes in a reserved table through the plain `Backend` trait, for platforms
// without a filesystem or for indexed search (spec:
// docs/cross_surface_notes_tables.md §6.1). No new Backend methods: the table
// is a normal table, lazily created, with the column order below as its
// contract. Desktop keeps the file store as the source of truth; a frontend
// or platform selects this adapter instead.

/// The reserved table name the store owns. Hidden from the session's table
/// list by [`crate::backend::user_tables`].
pub const RESERVED_NOTES_TABLE: &str = "_sheetah_notes";

/// Column order of the reserved table: the store's storage contract.
const COL_UID: usize = 0;
const COL_NAME: usize = 1;
const COL_SOURCE: usize = 2;
const COL_TITLE: usize = 3;
const COL_TAGS: usize = 4;
const COL_UPDATED: usize = 5;
const NOTE_COLUMNS: u32 = 6;

/// One row of the reserved table, in storage order.
struct NoteRow {
    /// Grid row position, for update and remove calls.
    index: u32,
    uid: String,
    name: String,
    source: String,
    #[allow(dead_code)]
    title: String,
    #[allow(dead_code)]
    tags: String,
    #[allow(dead_code)]
    updated: String,
}

/// Read every stored row. Rows whose uid cell does not parse are skipped and
/// reported (a hidden table should still explain its holes); the report
/// reflects the most recent scan.
async fn scan_rows(
    backend: &dyn Backend,
    table: &TableId,
    report: &Mutex<Vec<String>>,
) -> Result<Vec<NoteRow>> {
    let grid = backend.snapshot(table).await?;
    let mut skipped = Vec::new();
    let rows = grid
        .into_iter()
        .enumerate()
        .filter_map(|(index, cells)| {
            let cell = |column: usize| cells.get(column).cloned().unwrap_or_default();
            let row = NoteRow {
                index: index as u32,
                uid: cell(COL_UID),
                name: cell(COL_NAME),
                source: cell(COL_SOURCE),
                title: cell(COL_TITLE),
                tags: cell(COL_TAGS),
                updated: cell(COL_UPDATED),
            };
            if NoteUid::parse(&row.uid).is_err() {
                skipped.push(format!(
                    "notes table row {}: invalid uid {:?}",
                    index + 1,
                    row.uid
                ));
                return None;
            }
            Some(row)
        })
        .collect();
    *report.lock().expect("notes report lock") = skipped;
    Ok(rows)
}

/// Parse stored rows into notes, applying the shared frontmatter and link
/// rules exactly like the file store's scan.
fn parse_rows(rows: &[NoteRow]) -> Vec<ParsedNote> {
    rows.iter()
        .filter_map(|row| {
            let uid = NoteUid::parse(&row.uid).ok()?;
            let mut parsed = parse_note(&row.name, &row.source).ok()?;
            parsed.bind_uid(uid);
            Some(parsed)
        })
        .collect()
}

/// The stored row for one note: six text cells in contract order.
fn note_row_values(parsed: &ParsedNote, updated: &str) -> Result<Values> {
    let cells = vec![
        parsed.id.uid.to_string(),
        parsed.id.as_str().to_owned(),
        parsed.source.clone(),
        parsed.title().to_owned(),
        parsed.frontmatter.tags.join(","),
        updated.to_owned(),
    ];
    Ok(cells
        .into_iter()
        .map(|cell| Box::new(cell) as Box<dyn Value>)
        .collect())
}

/// Notes in a backend's reserved table. Clones share the backend and the
/// scan report, mirroring how sessions clone their store handle.
#[derive(Clone, Debug)]
pub struct BackendNoteStore {
    backend: Arc<RwLock<dyn Backend>>,
    /// Rows skipped by the most recent scan: uid cells that did not parse.
    report: Arc<Mutex<Vec<String>>>,
}

impl BackendNoteStore {
    /// A store over a backend the workspace (or platform) also uses for tables;
    /// notes and tables then share one database and one flush lifecycle.
    pub fn new(backend: Arc<RwLock<dyn Backend>>) -> Self {
        Self {
            backend,
            report: Arc::default(),
        }
    }

    fn report(&self) -> Vec<String> {
        self.report.lock().expect("notes report lock").clone()
    }
}

#[async_trait]
impl NoteStore for BackendNoteStore {
    async fn list_notes(&self) -> Result<Vec<NoteSummary>> {
        let backend = self.backend.read().await;
        let Some(table) = find_reserved_table(&*backend, RESERVED_NOTES_TABLE).await? else {
            return Ok(Vec::new());
        };
        let rows = scan_rows(&*backend, &table, &self.report).await?;
        let mut summaries: Vec<_> = parse_rows(&rows)
            .iter()
            .map(|note| note.summary())
            .collect();
        sort_summaries(&mut summaries);
        Ok(summaries)
    }

    async fn get_note(&self, uid: &NoteUid) -> Result<ParsedNote> {
        let backend = self.backend.read().await;
        let Some(table) = find_reserved_table(&*backend, RESERVED_NOTES_TABLE).await? else {
            return Err(SheetahError::NoteNotFound(*uid));
        };
        let rows = scan_rows(&*backend, &table, &self.report).await?;
        let wanted = uid.to_string();
        let row = rows
            .iter()
            .find(|row| row.uid == wanted)
            .ok_or(SheetahError::NoteNotFound(*uid))?;
        let mut parsed = parse_note(&row.name, &row.source)?;
        parsed.bind_uid(*uid);
        Ok(parsed)
    }

    async fn put_note(&mut self, id: &NoteId, source: String) -> Result<ParsedNote> {
        // Parse before writing: an invalid source never reaches storage.
        let mut parsed = parse_note(id.as_str(), &source)?;
        parsed.bind_uid(id.uid);
        let updated = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default();
        let values = note_row_values(&parsed, &updated)?;

        let mut backend = self.backend.write().await;
        let table =
            ensure_reserved_table(&mut *backend, RESERVED_NOTES_TABLE, NOTE_COLUMNS).await?;
        let rows = scan_rows(&*backend, &table, &self.report).await?;
        let uid = id.uid.to_string();

        // A different uid holding this name loses it, exactly like the other
        // stores: the uid is the identity, the name only a label.
        let mut holder_removed = false;
        if let Some(holder) = rows
            .iter()
            .find(|row| row.name == id.as_str() && row.uid != uid)
        {
            backend.remove_row(table, Index::new(holder.index)).await?;
            holder_removed = true;
        }
        // Row positions shifted above; re-read before choosing update or append.
        let rows = if holder_removed {
            scan_rows(&*backend, &table, &self.report).await?
        } else {
            rows
        };
        match rows.iter().find(|row| row.uid == uid) {
            Some(row) => {
                backend
                    .set_data(
                        table,
                        &Pos {
                            column: Index::new(0),
                            row: Index::new(row.index),
                        },
                        Values2D::new(Index::new(NOTE_COLUMNS), Index::new(1), values)?,
                    )
                    .await?;
            }
            None => {
                let field_id = next_row_field_id(&*backend, &table).await?;
                backend
                    .add_row(table, field_id, Index::new(rows.len() as u32), values)
                    .await?;
            }
        }
        backend.flush().await?;
        Ok(parsed)
    }

    async fn remove_note(&mut self, uid: &NoteUid) -> Result<Option<TrashedNote>> {
        let mut backend = self.backend.write().await;
        let Some(table) = find_reserved_table(&*backend, RESERVED_NOTES_TABLE).await? else {
            return Err(SheetahError::NoteNotFound(*uid));
        };
        let rows = scan_rows(&*backend, &table, &self.report).await?;
        let wanted = uid.to_string();
        let row = rows
            .iter()
            .find(|row| row.uid == wanted)
            .ok_or(SheetahError::NoteNotFound(*uid))?;
        backend.remove_row(table, Index::new(row.index)).await?;
        backend.flush().await?;
        Ok(None)
    }

    async fn bodies_for(&self, uids: &[NoteUid]) -> Vec<(NoteUid, String)> {
        let backend = self.backend.read().await;
        let Ok(Some(table)) = find_reserved_table(&*backend, RESERVED_NOTES_TABLE).await else {
            return Vec::new();
        };
        let Ok(rows) = scan_rows(&*backend, &table, &self.report).await else {
            return Vec::new();
        };
        let by_uid: HashMap<NoteUid, String> = parse_rows(&rows)
            .iter()
            .map(|note| (note.id.uid, note.body.clone()))
            .collect();
        uids.iter()
            .filter_map(|uid| by_uid.get(uid).map(|body| (*uid, body.clone())))
            .collect()
    }

    async fn backlinks(&self, uid: &NoteUid) -> Result<Vec<NoteSummary>> {
        let backend = self.backend.read().await;
        let Some(table) = find_reserved_table(&*backend, RESERVED_NOTES_TABLE).await? else {
            return Ok(Vec::new());
        };
        let rows = scan_rows(&*backend, &table, &self.report).await?;
        let all = parse_rows(&rows);
        let names = all
            .iter()
            .find(|note| note.id.uid == *uid)
            .map(note_names)
            .unwrap_or_default();
        let mut backlinks: Vec<_> = all
            .iter()
            .filter(|note| is_backlink(note, &names))
            .map(|note| note.summary())
            .collect();
        sort_summaries(&mut backlinks);
        Ok(backlinks)
    }

    async fn resolve_link(&self, target: &str) -> Result<Option<NoteId>> {
        let backend = self.backend.read().await;
        let Some(table) = find_reserved_table(&*backend, RESERVED_NOTES_TABLE).await? else {
            return Ok(None);
        };
        let rows = scan_rows(&*backend, &table, &self.report).await?;
        let all = parse_rows(&rows);
        let refs: Vec<&ParsedNote> = all.iter().collect();
        Ok(resolve_in_notes(&refs, target))
    }

    fn identity_report(&self) -> Vec<String> {
        self.report()
    }
}
